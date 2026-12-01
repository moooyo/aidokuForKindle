#!/usr/bin/env python3
"""Run one I/O control on a disposable overlay of the local Scribe guest."""

import argparse
import fcntl
import json
from pathlib import Path
import re
import shlex
import signal
import socket
import subprocess
import time

from draw_wait_io_report import TRACE_LIMIT, require, summarize


ROOT = Path('/root/aidoku-emulator')
EMU = ROOT/'eink-emulator'
MACHINE = 'aidoku-scribe1-5201'
MACHINE_DIR = EMU/'machines'/MACHINE
DISK = MACHINE_DIR/'disk.qcow2'
DRIVE = 'aidoku-io-control'
GUEST_SSH = ROOT/'guest-ssh-scribe1'
BOOT = 'cat /proc/sys/kernel/random/boot_id'
BOOT_UUID = re.compile(rb'[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\n')
SCHED = '/proc/sys/kernel/sched_schedstats'


class Qmp:
    def __init__(self, path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(8)
        try:
            self.sock.connect(str(path))
            self.stream = self.sock.makefile('rwb')
            require('QMP' in self.receive(), 'wrong_private_qmp_greeting')
            self.ask('qmp_capabilities')
        except BaseException:
            self.close()
            raise

    def receive(self):
        raw = self.stream.readline(128 * 1024)
        require(raw.endswith(b'\n'), 'missing_or_oversized_qmp_reply')
        return json.loads(raw)

    def ask(self, command, **arguments):
        self.stream.write(json.dumps({'execute': command, 'arguments': arguments, 'id': command}).encode()+b'\n')
        self.stream.flush()
        for _ in range(32):
            reply = self.receive()
            if 'event' in reply:
                continue
            require(reply.get('id') == command and 'return' in reply, f'qmp_{command}_failed: {reply.get("error")}')
            return reply['return']
        raise ValueError(f'qmp_{command}_too_many_events')

    def close(self):
        if hasattr(self, 'stream'):
            self.stream.close()
        self.sock.close()


def guest(command, payload=None, *, timeout=10):
    p = subprocess.run([GUEST_SSH, command], input=payload, stdout=subprocess.PIPE,
                       stderr=subprocess.PIPE, timeout=timeout, check=False)
    require(p.returncode == 0, f'guest_command_failed: {p.returncode}: {p.stderr[-1800:].decode(errors="replace")}')
    return p.stdout


def qemu_command(work):
    args = shlex.split(subprocess.check_output([
        './eink', 'run', MACHINE, '--headless', '--qmp-socket', '--serial-socket',
        '--ssh-port', '4032', '--wifi-ssh-port', '4033', '--dry-run',
    ], cwd=EMU, text=True, timeout=15))

    def replace(key, expected, actual):
        require(args.count(key) == 1 and args[args.index(key)+1] == expected, f'unexpected_emulator_argument: {key}')
        args[args.index(key)+1] = actual

    require(Path(args[0]) == EMU/'qemu/build/qemu-system-aarch64' and args[args.index('-name')+1] == MACHINE,
            'wrong_emulator_or_profile')
    replace('-accel', 'tcg,thread=multi,tb-size=2048', 'tcg,thread=multi,tb-size=256')
    replace('-drive', f'file={DISK},if=sd,index=0,format=qcow2,cache=writethrough',
            f'file={work}/disk.qcow2,if=sd,index=0,format=qcow2,cache=writethrough,id={DRIVE}')
    replace('-qmp', f'unix:{MACHINE_DIR}/{MACHINE}.qmp.sock,server=on,wait=off', f'unix:{work}/qmp.sock,server=on,wait=off')
    replace('-chardev', f'socket,id=serial0,path={MACHINE_DIR}/{MACHINE}.serial.sock,server=on,wait=off,logfile={MACHINE_DIR}/{MACHINE}.serial.log',
            f'file,id=serial0,path={work}/serial.log')
    require(args.count('-netdev') == 2, 'unexpected_guest_networks')
    for i, option in enumerate(args[:-1]):
        if option == '-netdev':
            value = args[i+1]
            require(value.startswith('user,') and 'hostfwd=tcp:127.0.0.1:' in value and value.count('hostfwd=') == 1,
                    'not_a_loopback_guest_network')
            args[i+1] += ',restrict=on'
    return [*args, '-L', str(EMU/'qemu/pc-bios')]


def drive_state(qmp, work):
    rows = qmp.ask('query-block')
    hit = [row['inserted'] for row in rows if row['device'] == DRIVE and row.get('inserted')]
    require(len(hit) == 1 and hit[0]['file'] == str(work/'disk.qcow2'), 'wrong_private_disk_backend')
    return hit[0]


def ready(proc, qmp):
    deadline = time.monotonic()+145
    while proc.poll() is None and time.monotonic() < deadline:
        require(qmp.ask('query-status').get('running') is True, 'private_scribe_not_running')
        try:
            info = guest('cat /var/local/aidoku-emulator-id; cat /etc/prettyversion.txt; uname -r; '+BOOT, timeout=6)
        except (ValueError, subprocess.TimeoutExpired):
            time.sleep(2)
            continue
        rows = info.splitlines(keepends=True)
        require(rows[0] == MACHINE.encode()+b'\n' and any(b'Kindle 5.20.1 ' in line for line in rows[1:-2])
                and rows[-2] == b'4.9.77-lab126\n' and BOOT_UUID.fullmatch(rows[-1]), 'wrong_scribe_boot_identity')
        return rows[-1].strip().decode('ascii')
    raise ValueError('private_scribe_ssh_not_ready')


def wait_qmp(proc, work):
    deadline = time.monotonic()+16
    while proc.poll() is None and time.monotonic() < deadline:
        try:
            return Qmp(work/'qmp.sock')
        except OSError:
            time.sleep(0.25)
    raise ValueError('private_scribe_qmp_not_ready')


def run_guest(work, proc, qmp, program):
    boot = ready(proc, qmp)
    guard = f'set -eu\ntest "$({BOOT})" = {boot}\n'
    tag = work.name
    ram = f'/tmp/{tag}'
    trace = f'{ram}/trace/instances/{tag}'
    quiet = 'test ! -e /tmp/aidoku-launcher.lock && test ! -L /tmp/aidoku-launcher.lock || exit 1\n'
    original = guest(guard+quiet+f'cat {SCHED}')
    require(original in (b'0\n', b'1\n'), 'missing_kernel_scheduler_statistics_switch')
    drive_state(qmp, work)
    owns_ram = sched_may_have_changed = False
    try:
        guest(guard+quiet+f'umask 077; mkdir {ram}')
        owns_ram = True
        guest(guard+quiet+f'mkdir {ram}/trace {ram}/fixture; mount -t tracefs -o nosuid,nodev,noexec tracefs {ram}/trace; mkdir {trace}')
        guest(guard+f'umask 077; set -C; cat >{ram}/aidoku-iowait; chmod 700 {ram}/aidoku-iowait', program)
        require(guest(guard+f'cat {ram}/aidoku-iowait') == program, 'guest_control_bytes_changed')
        fuse = guest(guard+'if [ -c /dev/fuse ] && [ ! -L /dev/fuse ]; then printf native; fi')
        if fuse != b'native':
            guest(guard+f'grep -Eq "^ *229 +fuse$" /proc/misc; mknod -m 600 {ram}/fuse c 10 229')
        device = '/dev/fuse' if fuse == b'native' else f'{ram}/fuse'
        for name, needle in (('sched_stat_iowait', b'field:u64 delay;'), ('sched_blocked_reason', b'field:bool io_wait;')):
            data = guest(guard+f'cat {trace}/events/sched/{name}/format')
            (work/f'{name}.format').write_bytes(data)
            require(b'field:pid_t pid;' in data and needle in data, f'wrong_scribe_trace_format: {name}')
        sched_may_have_changed = True
        guest(guard+quiet+f'printf "1\\n" >{SCHED}; test "$(cat {SCHED})" = 1')
        output = guest(guard+quiet+f'exec timeout -s KILL 12 {ram}/aidoku-iowait {trace} {device} {ram}/fixture', timeout=20)
        (work/'control.txt').write_bytes(output)
        require(b'[global]' in guest(guard+f'cat {trace}/trace_clock'), 'not_the_qualified_trace_clock')
        raw = guest(guard+f'LC_ALL=C head -c {TRACE_LIMIT} {trace}/trace')
        (work/'trace.txt').write_bytes(raw)
        return summarize(output, raw)
    finally:
        failures = []
        if owns_ram:
            try:
                # Only this control executable can carry this name on the private boot.
                guest(guard+f'''for p in /proc/[0-9]*/comm; do
    if IFS= read -r name 2>/dev/null <"$p"; then test "$name" != aidoku-iowait || exit 1; fi
done
if [ -f {trace}/tracing_on ]; then printf "0\\n" >{trace}/tracing_on; rmdir {trace}; fi
# Use the command's exact private mountpoint, not grep against procfs path aliases.
if [ -d {ram}/fixture ]; then umount {ram}/fixture 2>/dev/null || :; rmdir {ram}/fixture; fi
if [ -d {ram}/trace ]; then umount {ram}/trace 2>/dev/null || :; rmdir {ram}/trace; fi
rm -f {ram}/aidoku-iowait {ram}/fuse
# Retire only the mkdir-owned root, after both mountpoint directories are gone.
rm -rf {ram}
test ! -e {ram} && test ! -L {ram}
''', timeout=15)
            except Exception as error:
                failures.append(f'private trace and executable: {error}')
        if sched_may_have_changed:
            try:
                saved = original.strip().decode('ascii')
                guest(guard+f'printf "{saved}\\n" >{SCHED}; test "$(cat {SCHED})" = {saved}', timeout=12)
            except Exception as error:
                failures.append(f'scheduler setting: {error}')
        if owns_ram:
            print('Private guest cleanup:', '; '.join(failures) if failures else 'trace, FUSE fixture and scheduler setting closed', flush=True)
        if failures:
            raise ValueError('; '.join(failures))


def one_run(work):
    require(work.parent == Path('/root') and re.fullmatch(r'aidoku-io-wait\.[A-Za-z0-9]{8}', work.name)
            and work.is_dir() and work.resolve(strict=True) == work and work.stat().st_mode & 0o777 == 0o700,
            'use_a_new_private_io_control_workspace_on_test_env')
    leaves = ('disk.qcow2', 'qmp.sock', 'serial.log', 'qemu.log', 'control.txt', 'trace.txt',
              'sched_stat_iowait.format', 'sched_blocked_reason.format')
    require(not any((work/leaf).exists() or (work/leaf).is_symlink() for leaf in leaves), 'io_control_workspace_already_used')
    binary = work/'aidoku-iowait'
    require(binary.is_file() and not binary.is_symlink() and 0 < binary.stat().st_size < 1_000_000,
            'wrong_arm_io_control_program')
    program = binary.read_bytes()
    require(program.startswith(b'\x7fELF\x01\x01') and program[18:20] == b'\x28\x00', 'wrong_arm_io_control_program')
    with (ROOT/'run'/f'{MACHINE}-startup-retest.lock').open('r+b') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        require(not (ROOT/'run'/f'{MACHINE}.pid').exists() and not (MACHINE_DIR/f'{MACHINE}.qmp.sock').exists(),
                'shared_scribe_already_running')
        command = qemu_command(work)
        subprocess.run([EMU/'qemu/build/qemu-img', 'create', '-q', '-f', 'qcow2', '-F', 'qcow2', '-b', DISK, work/'disk.qcow2'],
                       check=True, timeout=15)
        with (work/'qemu.log').open('xb') as log:
            proc = subprocess.Popen(command, cwd=EMU, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                                    pass_fds=(lock.fileno(),), start_new_session=True)
            qmp = None
            try:
                qmp = wait_qmp(proc, work)
                result = run_guest(work, proc, qmp, program)
            finally:
                graceful = False
                try:
                    if qmp is not None and proc.poll() is None:
                        qmp.ask('quit')
                        graceful = proc.wait(timeout=12) == 0
                finally:
                    if qmp is not None:
                        qmp.close()
                    if proc.poll() is None:
                        proc.terminate()
                        try:
                            proc.wait(timeout=4)
                        except subprocess.TimeoutExpired:
                            proc.kill()
                            proc.wait(timeout=5)
                    print('Private Scribe exited:', 'QMP quit verified' if graceful else 'not a qualified QMP quit', flush=True)
                require(graceful, 'private_guest_did_not_quit_cleanly')
    return result


def interrupted(signum, _frame):
    raise KeyboardInterrupt(f'interrupted by signal {signum}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('work', type=Path)
    args = parser.parse_args()
    signal.signal(signal.SIGHUP, interrupted)
    signal.signal(signal.SIGTERM, interrupted)
    print(json.dumps(one_run(args.work.absolute()), sort_keys=True))
