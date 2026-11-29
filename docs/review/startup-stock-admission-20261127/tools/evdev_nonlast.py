#!/usr/bin/env python3
"""Collect paired close timings in the existing isolated Kindle firmware guests."""

import argparse
import json
from pathlib import Path
import os
import re
import runpy
import secrets
import shlex
import stat
import statistics
import subprocess


HERE = Path(__file__).resolve().parent
SENSOR = runpy.run_path(str(HERE / 'portrait_sensor_guests.py'))
require = SENSOR['require']
EMULATOR = SENSOR['EMULATOR']
PROFILES = SENSOR['PROFILES']
KERNEL = {'scribe': '4.9.77-lab126', 'pw6': '5.15.41-lab126'}
BUILD = {'scribe': '050-juno_2001_barolo_bellatrix3-489393', 'pw6': '050-juno_2001_sangria_bellatrix4-489390'}
ENDPOINTS = {'scribe': ('scribe-power', 'scribe-kx132'), 'pw6': ('pw6-power', 'pw6-touch')}
ORDERS = ('ab', 'ba') + ('ab', 'ba', 'ba', 'ab') * 6
ROW = re.compile(rb'evdev-close-pair-v1 ([0-9]{2}) (ab|ba) ([0-9]{1,11}) ([0-9]{1,11}) ([0-9]{1,11}) ([0-9]{1,11})')


def summarize(raw, endpoint):
    require(endpoint in (*ENDPOINTS['scribe'], *ENDPOINTS['pw6']) and 0 < len(raw) <= 8192
            and raw.endswith(b'\n'), 'Invalid close cohort envelope')
    banner, *rows = raw[:-1].split(b'\n')
    require(banner == f'evdev-close-v1 {endpoint} keeper-verified {len(ORDERS)}'.encode()
            and len(rows) == len(ORDERS), 'Missing keeper proof or close pairs')
    paired = []
    for i, (row, order) in enumerate(zip(rows, ORDERS, strict=True), 1):
        match = ROW.fullmatch(row)
        require(match is not None and int(match[1]) == i and match[2].decode() == order, 'Malformed or reordered close pair')
        clocks = list(map(int, match.groups()[2:]))
        require(max(clocks) <= 20_000_000_000, 'Close duration exceeds the probe deadline')
        paired.append(clocks)
    timed = paired[2:]
    names = ('duplicate_wall', 'duplicate_thread_cpu', 'independent_wall', 'independent_thread_cpu')
    parts = {name: {'median_ns': statistics.median(values), 'range_ns': [min(values), max(values)]}
             for name, values in zip(names, zip(*timed, strict=True), strict=True)}
    delta = [p[2] - p[0] for p in timed]
    return {
        'endpoint': endpoint, 'retained_independent_keeper': True,
        'excluded_warmup_pairs': 2, 'measured_pairs': len(timed),
        'clock_columns': [name + '_ns' for name in names],
        'pair_orders': ORDERS[2:], 'pairs': timed, 'durations': parts,
        'independent_minus_duplicate_wall_ns': {'median': statistics.median(delta), 'range': [min(delta), max(delta)]},
        'pairs_independent_slower': sum(d > 0 for d in delta),
    }


def require_guest_lock(machine):
    lock = EMULATOR / 'run' / f'{machine}-startup-retest.lock'
    held, named = os.fstat(8), lock.lstat()
    require(stat.S_ISREG(named.st_mode) and held.st_dev == named.st_dev and held.st_ino == named.st_ino,
            'Inherited emulator lock does not match the selected guest')
    require(any(re.match(r'^lock:\s+\d+:\s+FLOCK\s+ADVISORY\s+WRITE\s', row)
                for row in Path('/proc/self/fdinfo/8').read_text().splitlines()), 'Missing inherited exclusive emulator lock')


def collect(work, profile, suffix):
    machine, guest = PROFILES[profile]
    require_guest_lock(machine)
    with (work / 'bin/evdev-nonlast').open('rb') as binary:
        data = binary.read(1_048_577)
    require(52 <= len(data) <= 1_048_576 and data[:6] == b'\x7fELF\x01\x01'
            and data[18:20] == b'\x28\x00', 'Use the reviewed ARM close probe')
    output = work / f'evdev-close-{profile}-{suffix}.json'
    require(not output.exists() and not output.is_symlink(), 'Refusing to overwrite an existing report')

    def run(stage, command, payload=None, timeout=30):
        result = subprocess.run([str(EMULATOR / guest), command], input=payload, capture_output=True, timeout=timeout)
        require(result.returncode == 0, f'{profile} {stage} refused ({result.returncode}): {result.stderr[-384:]!r}')
        return result.stdout

    check = f'''test "$(cat /var/local/aidoku-emulator-id)" = {shlex.quote(machine)} || exit 21;
        test "$(uname -r)" = {shlex.quote(KERNEL[profile])} || exit 22;
        grep -Fxq {shlex.quote('System Software Version: ' + BUILD[profile])} /etc/version.txt || exit 23;
        test ! -e /tmp/aidoku-launcher.lock || exit 24;
        status statusbar | grep -q start/running || exit 25;
        pidof awesome >/dev/null || exit 26;
        test "$(lipc-get-prop -s com.lab126.powerd state)" = active || exit 27;'''
    boot = run('admission', f'set -eu; {check} cat /proc/sys/kernel/random/boot_id')
    require(re.fullmatch(rb'[a-f0-9-]{36}\n', boot) is not None, 'Invalid guest boot identifier')
    same_boot = f'test "$(cat /proc/sys/kernel/random/boot_id)" = {shlex.quote(boot.decode().strip())};'
    d = shlex.quote('/tmp/aidoku-evdev-nonlast.' + secrets.token_hex(8))
    receipt = run('private directory', f'''set -eu; umask 077; {check} {same_boot}
        mkdir -m 700 {d};
        id=$(stat -c %d:%i:%u:%a {d}) || {{ rmdir {d}; exit 32; }}
        case "$id" in *:0:700) ;; *) rmdir {d}; exit 33 ;; esac
        printf '%s\\n' "$id"''')
    match = SENSOR['DIRECTORY_ID'].fullmatch(receipt)
    require(match is not None, 'Invalid private directory receipt')
    owned = f'''{same_boot} test -d {d}; test ! -L {d};
        test "$(stat -c %d:%i:%u:%a {d})" = {match[1].decode()};'''
    results = []
    try:
        run('copy probe', f'set -euC; umask 077; {owned} cat > {d}/probe; chmod 700 {d}/probe', data)
        run('compare probe', f'set -eu; {owned} cmp -s - {d}/probe', data)
        run('firmware timeout', f'set -eu; {owned} timeout -s KILL 2 /bin/true')
        # Do not toggle idle inhibition, enable kernel tracing or send input.
        for endpoint in ENDPOINTS[profile]:
            commands = f'set -eu; {check} {owned} timeout -s KILL 20 {d}/probe {endpoint}; {owned} {check} :'
            raw = run(endpoint, commands, timeout=34)
            with (work / 'logs' / f'{endpoint}-{suffix}.log').open('xb') as log:
                log.write(raw)
            results.append(summarize(raw, endpoint))
    finally:
        run('owned cleanup', f'set -eu; {owned} rm -f {d}/probe; rmdir {d}; test ! -e {d}; test ! -L {d}')
    with output.open('x') as out:
        json.dump({'profile': profile, 'kernel_release': KERNEL[profile], 'firmware_build': BUILD[profile],
                   'owned_directory_removed': True, 'same_boot_and_desktop_checked': True, 'endpoints': results}, out, indent=2)
        out.write('\n')
    print(f'PASS {profile}: {len(results)} endpoints with {len(ORDERS) - 2} measured pairs each')


def prepare(work):
    SENSOR['prepare'](work)
    old = 'python3 -IB "$w/tooling/portrait_sensor_guests.py" "$w" "$profile" "$suffix" || status=1'
    source = (work / 'verify-sensor-firmware.sh').read_text()
    ready = '''ready=no
log_base=$w/logs/guest-$profile-$suffix
for n in $(seq 1 120); do
    if timeout 8 "$root/$guest" 'cat /var/local/aidoku-emulator-id; status statusbar; pidof awesome' >"$log_base-ready.log" 2>&1 &&
        grep -Fxq "$machine" "$log_base-ready.log" && grep -q 'start/running' "$log_base-ready.log"; then
        ready=yes
        break
    fi
    sleep 2
done
'''
    stable = '''ready=no
stable=0
log_base=$w/logs/guest-$profile-$suffix
for n in $(seq 1 120); do
    if timeout 8 "$root/$guest" 'set -eu; cat /var/local/aidoku-emulator-id; status statusbar | grep start/running; pidof awesome; test "$(lipc-get-prop -s com.lab126.powerd state)" = active' >"$log_base-ready.log" 2>&1 &&
        grep -Fxq "$machine" "$log_base-ready.log"; then
        stable=$((stable + 1))
        if [ "$stable" -eq 3 ]; then ready=yes; break; fi
    else
        stable=0
    fi
    sleep 2
done
'''
    script = SENSOR['BASE']['reversible'](source, (
        (old, old.replace('portrait_sensor_guests.py', 'evdev_nonlast.py')),
        (ready, stable),
    ))
    with (work / 'verify-evdev-close.sh').open('x') as out:
        out.write(script)


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('work', type=Path)
    ap.add_argument('profile', choices=('prepare', *PROFILES))
    ap.add_argument('suffix', nargs='?', default='initial')
    args = ap.parse_args()
    try:
        work = args.work.resolve(strict=True)
        require(work.parent == Path('/var/tmp') and work.name.startswith('aidoku-evdev-nonlast.')
                and not work.stat().st_mode & 0o077 and re.fullmatch(r'[a-z0-9-]{1,48}', args.suffix),
                'Use a new private evdev close lab on test-env')
        if args.profile == 'prepare':
            prepare(work)
        else:
            collect(work, args.profile, args.suffix)
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        ap.error(str(error))
