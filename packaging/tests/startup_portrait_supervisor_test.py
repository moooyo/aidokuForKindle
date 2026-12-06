"""Exercise the single-process native startup portrait calibrator on Linux."""

import ctypes
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest


SOURCE = Path(__file__).resolve().parents[2] / 'src/native_query/startup_portrait.c'
DBUS_SOURCE = Path(__file__).resolve().parents[2] / 'third_party/kindle-dev-kit/c/dbus_lipc/kindle_dbus.c'
EVDEV_SOURCE = Path(__file__).resolve().parents[2] / 'third_party/kindle-dev-kit/c/native_query/kindle_evdev_probe.c'
NATIVE_QUERY_SOURCE = Path(__file__).resolve().parents[2] / 'third_party/kindle-dev-kit/c/native_query/kindle_native_query.c'
SNAPSHOT_SOURCE = Path(__file__).resolve().parents[2] / 'third_party/kindle-dev-kit/c/native_query/kindle_startup_snapshot.c'
NAME = 'aidoku-startup-portrait'
NONCE = 'de12345678abcdef0123456789abcdef'
SEQ = '17'
CAP = '--capture-sleep-capability'

MOCK_LIB_C = r'''
#define _GNU_SOURCE
#include <fcntl.h>
#include <linux/fb.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int call_count_power = 0;
static int call_count_mode = 0;
static int call_count_accel = 0;
static int call_count_fb = 0;

static void record_event(const char *event) {
    const char *dir = getenv("PORTRAIT_FIXTURE");
    if (!dir || !*dir) return;
    char path[512];
    snprintf(path, sizeof(path), "%s/events.log", dir);
    int fd = open(path, O_WRONLY | O_CREAT | O_APPEND, 0600);
    if (fd >= 0) {
        if (write(fd, event, strlen(event)) < 0 || write(fd, "\n", 1) < 0) {}
        close(fd);
    }
}

static bool read_file_trimmed(const char *leaf, char *buf, size_t cap) {
    const char *dir = getenv("PORTRAIT_FIXTURE");
    if (!dir || !*dir) return false;
    char path[512];
    snprintf(path, sizeof(path), "%s/%s", dir, leaf);
    int fd = open(path, O_RDONLY);
    if (fd < 0) return false;
    ssize_t n = read(fd, buf, cap - 1);
    close(fd);
    if (n < 0) return false;
    buf[n] = '\0';
    while (n > 0 && (buf[n - 1] == '\n' || buf[n - 1] == '\r')) buf[--n] = '\0';
    return true;
}

void *LipcOpenNoName(void) {
    record_event("lipc_open");
    char delay[32] = {0};
    if (read_file_trimmed("lipc_open_delay_ms", delay, sizeof(delay))) {
        unsigned ms = (unsigned)strtoul(delay, NULL, 10);
        if (ms > 0) usleep(ms * 1000);
    }
    char mode[64] = {0};
    if (read_file_trimmed("mode", mode, sizeof(mode))) {
        if (strcmp(mode, "hang") == 0) {
            for (;;) sleep(12);
        }
        if (strcmp(mode, "hold") == 0) {
            const char *dir = getenv("PORTRAIT_FIXTURE");
            char finish[512];
            snprintf(finish, sizeof(finish), "%s/finish", dir);
            while (access(finish, F_OK) != 0) usleep(5000);
        }
        if (strcmp(mode, "open-fail") == 0) return NULL;
    }
    return (void *)0x1234;
}

void LipcClose(void *handle) {
    (void)handle;
    record_event("lipc_close");
}

void LipcFreeString(char *s) {
    free(s);
}

int LipcGetStringProperty(void *handle, const char *service, const char *prop, char **out) {
    (void)handle;
    char ev[128];
    snprintf(ev, sizeof(ev), "lipc:%s/%s", service, prop);
    record_event(ev);
    char val[256] = {0};
    if (strcmp(service, "com.lab126.blanket") == 0 && strcmp(prop, "load") == 0) {
        if (!read_file_trimmed("blanket", val, sizeof(val))) return 1;
        *out = strdup(val);
        return *out ? 0 : 1;
    }
    if (strcmp(service, "com.lab126.powerd") == 0 && strcmp(prop, "state") == 0) {
        call_count_power++;
        if (call_count_power == 2 && read_file_trimmed("power2", val, sizeof(val))) {
            *out = strdup(val);
            return *out ? 0 : 1;
        }
        if (!read_file_trimmed("power", val, sizeof(val))) strcpy(val, "active");
        *out = strdup(val);
        return *out ? 0 : 1;
    }
    if (strcmp(service, "com.lab126.winmgr") == 0 && strcmp(prop, "epdcMode") == 0) {
        call_count_mode++;
        if (call_count_mode == 2 && read_file_trimmed("epdc2", val, sizeof(val))) {
            *out = strdup(val);
            return *out ? 0 : 1;
        }
        if (!read_file_trimmed("epdc", val, sizeof(val))) strcpy(val, "Y8");
        *out = strdup(val);
        return *out ? 0 : 1;
    }
    if (strcmp(service, "com.lab126.winmgr") == 0 && strcmp(prop, "accelerometer") == 0) {
        call_count_accel++;
        if (call_count_accel == 2 && read_file_trimmed("accel2", val, sizeof(val))) {
            *out = strdup(val);
            return *out ? 0 : 1;
        }
        if (!read_file_trimmed("accel", val, sizeof(val))) strcpy(val, "U");
        *out = strdup(val);
        return *out ? 0 : 1;
    }
    return 1;
}

int aidoku_test_fb_probe(struct fb_var_screeninfo *var, struct fb_fix_screeninfo *fix) {
    call_count_fb++;
    record_event("fb_probe");
    char val[64] = {0};
    unsigned rot = 0;
    if (read_file_trimmed("fb_rot", val, sizeof(val))) rot = (unsigned)strtoul(val, NULL, 10);
    if (call_count_fb >= 3 && read_file_trimmed("fb_rot2", val, sizeof(val)))
        rot = (unsigned)strtoul(val, NULL, 10);
    unsigned bpp = 8;
    if (read_file_trimmed("fb_bpp", val, sizeof(val))) bpp = (unsigned)strtoul(val, NULL, 10);
    var->xres = 1860;
    var->yres = 2480;
    var->xres_virtual = 1860;
    var->yres_virtual = 2480;
    var->bits_per_pixel = bpp;
    var->grayscale = 1;
    var->rotate = rot;
    fix->line_length = 1860 * (bpp == 32 ? 4 : 1);
    fix->smem_len = fix->line_length * var->yres;
    return 0;
}

int aidoku_test_sensor_observe(bool *automatic) {
    record_event("sensor_observe");
    char delay[32] = {0};
    if (read_file_trimmed("sensor_delay_ms", delay, sizeof(delay))) {
        unsigned ms = (unsigned)strtoul(delay, NULL, 10);
        if (ms > 0) usleep(ms * 1000);
    }
    char val[64] = {0};
    if (read_file_trimmed("sensor", val, sizeof(val))) {
        if (strcmp(val, "error") == 0) return -1;
        if (strcmp(val, "fixed") == 0) { *automatic = false; return 0; }
    }
    *automatic = true;
    return 0;
}
'''


def eventually(check, seconds=3.0):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(.01)
    raise AssertionError(f'Condition did not hold within {seconds}s: {check}')


def ident(pid):
    try:
        fields = Path(f'/proc/{pid}/stat').read_text().rsplit(') ', 1)[1].split()
        return fields[0], int(fields[1]), int(fields[2]), int(fields[3])
    except FileNotFoundError:
        return None


def group_members(group):
    for entry in Path('/proc').iterdir():
        if entry.name.isdigit():
            pid = int(entry.name)
            state = ident(pid)
            if state and state[2:4] == (group, group):
                yield pid, state[0]


@unittest.skipUnless(sys.platform == 'linux', 'Run through ssh test-env')
class StartupPortraitSupervisorTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory(prefix='aidoku-portrait-host-')
        cls.addClassCleanup(tmp.cleanup)
        cls.build_dir = Path(tmp.name)
        cls.binary = cls.build_dir / NAME
        cls.prod_binary = cls.build_dir / (NAME + '.prod')
        cls.mock_lib = cls.build_dir / 'libmock_lipc.so'
        mock_src = cls.build_dir / 'mock_lipc.c'
        mock_src.write_text(MOCK_LIB_C)
        subprocess.run(['cc', '-shared', '-fPIC', '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                        str(mock_src), '-o', str(cls.mock_lib)], check=True)
        subprocess.run(['cc', '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                        '-DAIDOKU_STARTUP_PORTRAIT_TEST', str(SOURCE), str(DBUS_SOURCE), str(EVDEV_SOURCE),
                        str(NATIVE_QUERY_SOURCE), str(SNAPSHOT_SOURCE), '-ldl', '-pthread', '-o', str(cls.binary)], check=True)
        subprocess.run(['cc', '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                        str(SOURCE), str(DBUS_SOURCE), str(EVDEV_SOURCE),
                        str(NATIVE_QUERY_SOURCE), str(SNAPSHOT_SOURCE), '-o', str(cls.prod_binary)], check=True)
        libc = ctypes.CDLL(None, use_errno=True)
        previous = ctypes.c_int()
        # Adopt and reap orphaned fixture descendants when simulating parent loss.
        if libc.prctl(37, ctypes.byref(previous), 0, 0, 0) or libc.prctl(36, 1, 0, 0, 0):
            raise OSError(ctypes.get_errno(), 'Cannot adopt fixture children')
        cls.addClassCleanup(libc.prctl, 36, previous.value, 0, 0, 0)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix='aidoku-portrait-case-')
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.app = self.root / 'app'
        self.app.mkdir()
        self.lock = self.root / 'lock'
        self.lock.mkdir(mode=0o700)
        self.helper = self.app / NAME
        shutil.copy2(self.binary, self.helper)
        self.env = dict(os.environ,
                        AIDOKU_LAUNCHER_DIR=str(self.lock),
                        AIDOKU_LAUNCH_NONCE=NONCE,
                        AIDOKU_LAUNCH_GENERATION='1',
                        AIDOKU_TEST_LIPC_LIBRARY=str(self.mock_lib),
                        PORTRAIT_FIXTURE=str(self.root))
        self.events = self.root / 'events.log'
        self.output = self.root / 'output'
        self.done = self.lock / 'native-read-done'
        self.calibration = self.lock / 'native-portrait-calibration'
        (self.root / 'mode').write_text('success')
        (self.root / 'power').write_text('active')
        (self.root / 'epdc').write_text('Y8')
        (self.root / 'accel').write_text('U')
        (self.root / 'blanket').write_text('screensaver blankwindow')
        (self.root / 'sensor').write_text('auto')
        (self.root / 'fb_rot').write_text('1')
        for name, value in [('pid', str(os.getpid())), ('nonce', NONCE),
                            ('generation', '1:' + NONCE), ('phase', 'starting'), ('epoch', '0')]:
            self.private(name, value + '\n')

    def private(self, name, value, mode=0o600):
        pending = self.lock / (name + '.tmp')
        pending.write_text(value)
        pending.chmod(mode)
        pending.replace(self.lock / name)

    def launch(self, owner=None, caps=False, profile='scribe', env_override=None):
        args = [str(self.helper), str(os.getpid() if owner is None else owner), SEQ, profile]
        if caps:
            args.append(CAP)
        env = self.env if env_override is None else env_override
        with self.output.open('wb') as output:
            worker = subprocess.Popen(args, env=env, stdout=output)
        self.addCleanup(self.retire, worker)
        return worker

    def reap(self, group):
        def empty():
            members = list(group_members(group))
            for pid, status in members:
                if status == 'Z':
                    try:
                        os.waitpid(pid, os.WNOHANG)
                    except ChildProcessError:
                        pass
            return not members
        eventually(empty)

    def retire(self, worker):
        state = ident(worker.pid)
        if state and state[1:4] == (os.getpid(), worker.pid, worker.pid):
            os.killpg(worker.pid, signal.SIGKILL)
        elif worker.poll() is None:
            worker.kill()
        worker.wait(timeout=2)
        self.reap(worker.pid)

    def gate(self, worker, sequence=SEQ, nonce=NONCE, mode=0o600):
        pid = worker.pid
        eventually(lambda: (state := ident(pid)) and state[2:4] == (pid, pid))
        self.private('native-read-go', f'{pid}:{sequence}:{nonce}\n', mode)

    def was_success(self):
        return self.done.is_file() and self.done.read_bytes() == f'{SEQ}:{NONCE}:0\n'.encode()

    def test_production_build_excludes_test_hooks(self):
        self.assertNotIn(b'AIDOKU_TEST_LIPC_LIBRARY', self.prod_binary.read_bytes())

    def test_exact_publication_and_schema(self):
        worker = self.launch(caps=False, profile='scribe')
        self.assertFalse(self.events.exists())
        self.gate(worker)
        eventually(self.done.is_file)
        self.assertTrue(self.was_success())
        self.assertEqual(self.output.read_bytes(), b'PUBLISHED\n')
        self.assertIsNone(worker.poll(), 'The group leader must live through parent retirement')
        raw = self.calibration.read_bytes()
        self.assertTrue(raw.endswith(b'\n'))
        self.assertEqual(raw.count(b'\n'), 1)
        st = self.calibration.lstat()
        self.assertEqual(st.st_mode & 0o777, 0o600)
        self.assertEqual(st.st_nlink, 1)
        record = json.loads(raw.decode('utf-8'))
        helper_st = self.helper.stat()
        self.assertEqual(record['version'], 1)
        self.assertEqual(record['generation'], 1)
        self.assertEqual(record['nonce'], NONCE)
        self.assertEqual(record['profile'], 'scribe')
        self.assertEqual(record['native_mode'], 'Y8')
        self.assertEqual(record['native_direction'], 'U')
        self.assertEqual(record['raw_rotation'], 1)
        self.assertEqual(len(record['layout'].split(':')), 35)
        self.assertEqual(record['launcher']['pid'], os.getpid())
        self.assertEqual(record['publisher'], {
            'path': str(self.helper.resolve()),
            'device': helper_st.st_dev,
            'inode': helper_st.st_ino,
        })

    def test_combined_sleep_capability_true_and_false(self):
        worker = self.launch(caps=True, profile='scribe')
        self.gate(worker)
        eventually(self.done.is_file)
        self.assertTrue(self.was_success())
        self.assertEqual(self.output.read_bytes(), b'PUBLISHED 1\n')

    def test_unknown_blanket_module_reports_sleep_unsupported(self):
        (self.root / 'blanket').write_text('screensaver adviewer')
        worker = self.launch(caps=True, profile='scribe')
        self.gate(worker)
        eventually(self.done.is_file)
        self.assertTrue(self.was_success())
        self.assertEqual(self.output.read_bytes(), b'PUBLISHED 0\n')

    def test_scribe_landscape_mapping_and_pw6_refusal(self):
        (self.root / 'accel').write_text('R')
        (self.root / 'epdc').write_text('Y8INV')
        worker = self.launch(caps=True, profile='scribe')
        self.gate(worker)
        eventually(self.done.is_file)
        self.assertTrue(self.was_success())
        record = json.loads(self.calibration.read_text())
        self.assertEqual(record['native_mode'], 'Y8INV')
        self.assertEqual(record['native_direction'], 'D')

    def test_pw6_rejects_landscape_wm_direction(self):
        (self.root / 'accel').write_text('L')
        worker = self.launch(caps=True, profile='pw6')
        self.gate(worker)
        eventually(self.done.is_file)
        self.assertFalse(self.was_success())
        self.assertEqual(self.output.read_bytes(), b'')
        self.assertFalse(self.calibration.exists())

    def test_fixed_sensor_skips_wm_accelerometer_query(self):
        (self.root / 'sensor').write_text('fixed')
        (self.root / 'accel').write_text('INVALID')
        worker = self.launch(caps=True, profile='pw6')
        self.gate(worker)
        eventually(self.done.is_file)
        self.assertTrue(self.was_success())
        record = json.loads(self.calibration.read_text())
        self.assertEqual(record['native_direction'], 'FIXED')
        self.assertNotIn('lipc:com.lab126.winmgr/accelerometer', self.events.read_text())

    def test_sensor_probe_overlaps_lipc_open(self):
        (self.root / 'lipc_open_delay_ms').write_text('150')
        (self.root / 'sensor_delay_ms').write_text('150')
        worker = self.launch(caps=True, profile='scribe')
        self.gate(worker)
        started = time.monotonic()
        eventually(self.done.is_file)
        elapsed_ms = (time.monotonic() - started) * 1000.0
        self.assertTrue(self.was_success())
        self.assertLess(elapsed_ms, 260.0, f'Expected concurrent sensor+LIPC overlap, took {elapsed_ms:.1f}ms')

    def test_changing_power_mode_direction_or_framebuffer_is_rejected(self):
        cases = [
            ('power', 'screenSaver'),
            ('power2', 'screenSaver'),
            ('epdc', 'RGB565'),
            ('epdc2', 'Y8INV'),
            ('accel2', 'D'),
            ('fb_rot2', '3'),
            ('fb_bpp', '16'),
            ('sensor', 'error'),
        ]
        for key, value in cases:
            with self.subTest(key=key, value=value):
                self.setUp()
                (self.root / key).write_text(value)
                worker = self.launch(caps=True, profile='scribe')
                self.gate(worker)
                eventually(self.done.is_file)
                self.assertFalse(self.was_success())
                self.assertEqual(self.output.read_bytes(), b'')
                self.assertFalse(self.calibration.exists())
                self.retire(worker)

    def test_existing_calibration_is_never_overwritten(self):
        self.private('native-portrait-calibration', '{"existing":true}\n')
        worker = self.launch(caps=True, profile='scribe')
        self.gate(worker)
        eventually(self.done.is_file)
        self.assertFalse(self.was_success())
        self.assertEqual(self.output.read_bytes(), b'')
        self.assertEqual(self.calibration.read_text(), '{"existing":true}\n')

    def test_application_pid_present_refuses_startup_calibration(self):
        self.private('application-pid', '12345\n')
        worker = self.launch(caps=True, profile='scribe')
        self.gate(worker)
        eventually(self.done.is_file)
        self.assertFalse(self.was_success())
        self.assertFalse(self.calibration.exists())

    def test_wrong_parent_or_profile_or_generation_rejected(self):
        worker = self.launch(owner=1)
        self.assertNotEqual(worker.wait(timeout=3), 0)
        self.assertFalse(self.events.exists())

        worker = self.launch(profile='other')
        self.assertNotEqual(worker.wait(timeout=3), 0)
        self.assertFalse(self.events.exists())

        bad_env = dict(self.env, AIDOKU_LAUNCH_GENERATION='0')
        worker = self.launch(env_override=bad_env)
        self.assertNotEqual(worker.wait(timeout=3), 0)
        self.assertFalse(self.events.exists())

    def test_wrong_or_public_permission_never_admits_native_calls(self):
        worker = self.launch()
        self.gate(worker, sequence='18', nonce='0' * 32)
        worker.wait(timeout=3.2)
        self.assertFalse(self.events.exists())
        self.assertFalse(self.was_success())

        self.setUp()
        worker = self.launch()
        self.gate(worker, mode=0o644)
        worker.wait(timeout=3.2)
        self.assertFalse(self.events.exists())
        self.assertFalse(self.was_success())

    def test_revoked_permission_during_calibration_prevents_publication(self):
        (self.root / 'mode').write_text('hold')
        worker = self.launch()
        self.gate(worker)
        eventually(lambda: self.events.exists() and 'lipc_open' in self.events.read_text())
        self.private('native-read-go', f'{worker.pid}:18:{NONCE}\n')
        (self.root / 'finish').touch()
        worker.wait(timeout=3.2)
        self.assertFalse(self.was_success())
        self.assertEqual(self.output.read_bytes(), b'')
        self.assertFalse(self.calibration.exists())

    def test_hung_native_call_is_retired_by_watchdog(self):
        (self.root / 'mode').write_text('hang')
        worker = self.launch()
        self.gate(worker)
        eventually(lambda: self.events.exists() and 'lipc_open' in self.events.read_text())
        self.assertNotEqual(worker.wait(timeout=3.2), 0)
        self.reap(worker.pid)
        self.assertFalse(self.was_success())

    def test_killing_leader_leaves_no_group_member(self):
        (self.root / 'mode').write_text('hang')
        worker = self.launch()
        self.gate(worker)
        eventually(lambda: self.events.exists() and 'lipc_open' in self.events.read_text())
        worker.kill()
        worker.wait(timeout=1)
        self.reap(worker.pid)

    def test_killing_launcher_retires_its_reader_tree(self):
        (self.root / 'mode').write_text('hang')
        driver = '''import os, signal, subprocess, sys, time
from pathlib import Path
root, helper, nonce, seq = sys.argv[1:]
lock = Path(root) / 'lock'
(lock / 'pid').write_text(str(os.getpid()) + '\\n')
worker = subprocess.Popen([helper, str(os.getpid()), seq, 'scribe'])
while os.getsid(worker.pid) != worker.pid: time.sleep(.005)
os.umask(0o077)
pending = lock / 'driver-go'
pending.write_text(f'{worker.pid}:{seq}:{nonce}\\n')
pending.replace(lock / 'native-read-go')
(Path(root) / 'leader').write_text(str(worker.pid))
signal.pause()
'''
        with self.output.open('wb') as output:
            parent = subprocess.Popen([sys.executable, '-c', driver, str(self.root),
                                       str(self.helper), NONCE, SEQ], env=self.env, stdout=output)
        try:
            eventually(lambda: self.events.exists() and 'lipc_open' in self.events.read_text())
            leader = int((self.root / 'leader').read_text())
            parent.kill()
            parent.wait(timeout=1)
            self.reap(leader)
        finally:
            if parent.poll() is None:
                parent.kill()
            parent.wait(timeout=1)

    def _run_mock_dbus_server(self, sock_path, replies, inject_signal=True, reverse_first_batch=0):
        def pad(buf, align):
            rem = len(buf) % align
            if rem:
                buf.extend(b'\x00' * (align - rem))

        def enc_str(buf, s):
            b = s.encode('utf-8')
            pad(buf, 4)
            buf.extend(struct.pack('<I', len(b)))
            buf.extend(b + b'\x00')

        def enc_hdr_field(buf, code, sig, val):
            pad(buf, 8)
            buf.extend(bytes([code, 1, ord(sig), 0]))
            if sig == 'u':
                pad(buf, 4)
                buf.extend(struct.pack('<I', val))
            elif sig == 'g':
                b = val.encode('ascii')
                buf.extend(bytes([len(b)]) + b + b'\x00')
            else:
                enc_str(buf, val)

        def build_msg(mtype, serial, fields, body):
            fbuf = bytearray()
            for code, sig, val in fields:
                enc_hdr_field(fbuf, code, sig, val)
            hdr = bytearray(struct.pack('<BBBBIII', ord('l'), mtype, 0, 1, len(body), serial, len(fbuf)))
            hdr.extend(fbuf)
            pad(hdr, 8)
            hdr.extend(body)
            return bytes(hdr)

        def read_exact(rfile, n):
            out = bytearray()
            while len(out) < n:
                chunk = rfile.read(n - len(out))
                if not chunk:
                    return None
                out.extend(chunk)
            return bytes(out)

        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        srv.bind(str(sock_path))
        srv.listen(1)
        srv.settimeout(3.0)
        seen_calls = []

        def serve():
            try:
                conn, _ = srv.accept()
            except OSError:
                return
            with conn:
                conn.settimeout(3.0)
                rfile = conn.makefile('rb', buffering=0)
                nul = read_exact(rfile, 1)
                if nul != b'\x00':
                    return
                auth_line = rfile.readline()
                if not auth_line.startswith(b'AUTH EXTERNAL ') or not auth_line.endswith(b'\r\n'):
                    return
                conn.sendall(b'OK 0123456789abcdef0123456789abcdef\r\n')
                begin_line = rfile.readline()
                if begin_line != b'BEGIN\r\n':
                    return
                out_serial = 1
                pending_batch = []
                remaining_reverse = reverse_first_batch
                while True:
                    hdr = read_exact(rfile, 16)
                    if not hdr:
                        break
                    _, _, _, _, body_len, serial, fields_len = struct.unpack('<BBBBIII', hdr)
                    padded = (fields_len + 7) & ~7
                    payload = read_exact(rfile, padded + body_len)
                    if payload is None:
                        break
                    # Parse member (code 3) and dest (code 6)
                    pos = 0
                    dest = member = ''
                    while pos < fields_len:
                        pos = (pos + 7) & ~7
                        code = payload[pos]
                        slen = payload[pos + 1]
                        sig = chr(payload[pos + 2])
                        pos += 2 + slen + 1
                        if sig in ('s', 'o'):
                            pos = (pos + 3) & ~3
                            n = struct.unpack_from('<I', payload, pos)[0]
                            pos += 4
                            val = payload[pos:pos + n].decode('utf-8')
                            pos += n + 1
                            if code == 3:
                                member = val
                            elif code == 6:
                                dest = val
                        elif sig == 'u':
                            pos = (pos + 3) & ~3
                            pos += 4
                        elif sig == 'g':
                            n = payload[pos]
                            pos += 1 + n + 1
                    seen_calls.append((dest, member))
                    if member == 'Hello':
                        if inject_signal:
                            sig_body = bytearray()
                            enc_str(sig_body, ':1.42')
                            out_serial += 1
                            conn.sendall(build_msg(4, out_serial, [(1, 'o', '/org/freedesktop/DBus'), (2, 's', 'org.freedesktop.DBus'), (3, 's', 'NameAcquired'), (8, 'g', 's')], sig_body))
                        body = bytearray()
                        enc_str(body, ':1.42')
                        out_serial += 1
                        conn.sendall(build_msg(2, out_serial, [(5, 'u', serial), (8, 'g', 's')], body))
                    else:
                        status, text = replies[(dest, member)]
                        body = bytearray(struct.pack('<I', status))
                        enc_str(body, text)
                        out_serial += 1
                        msg = build_msg(2, out_serial, [(5, 'u', serial), (8, 'g', 'us')], body)
                        if remaining_reverse > 0:
                            pending_batch.append(msg)
                            if len(pending_batch) == remaining_reverse:
                                for queued in reversed(pending_batch):
                                    conn.sendall(queued)
                                pending_batch.clear()
                                remaining_reverse = 0
                        else:
                            conn.sendall(msg)
            srv.close()

        thread = threading.Thread(target=serve, daemon=True)
        thread.start()
        return thread, seen_calls

    def test_direct_dbus_wire_protocol_publishes_calibration_and_skips_signals(self):
        sock_path = self.root / 'dbus.sock'
        replies = {
            ('com.lab126.blanket', 'getloadStr'): (0, 'screensaver blankwindow'),
            ('com.lab126.powerd', 'getstateStr'): (0, 'active'),
            ('com.lab126.winmgr', 'getepdcModeStr'): (0, 'Y8'),
            ('com.lab126.winmgr', 'getaccelerometerStr'): (0, 'U'),
        }
        thread, seen = self._run_mock_dbus_server(sock_path, replies, inject_signal=True)
        env = dict(self.env, AIDOKU_TEST_DBUS_SOCKET=str(sock_path))
        worker = self.launch(caps=True, profile='scribe', env_override=env)
        self.gate(worker)
        eventually(lambda: self.done.exists())
        thread.join(timeout=2)
        self.assertTrue(self.was_success())
        self.assertEqual(self.output.read_bytes(), b'PUBLISHED 1\n')
        record = json.loads(self.calibration.read_text())
        self.assertEqual(record['native_mode'], 'Y8')
        self.assertEqual(record['native_direction'], 'U')
        self.assertIn(('org.freedesktop.DBus', 'Hello'), seen)
        self.assertIn(('com.lab126.winmgr', 'getaccelerometerStr'), seen)

    def test_direct_dbus_nonzero_lipc_status_is_rejected(self):
        sock_path = self.root / 'dbus-err.sock'
        replies = {
            ('com.lab126.blanket', 'getloadStr'): (0, 'screensaver'),
            ('com.lab126.powerd', 'getstateStr'): (2, ''),
            ('com.lab126.winmgr', 'getepdcModeStr'): (0, 'Y8'),
            ('com.lab126.winmgr', 'getaccelerometerStr'): (0, 'U'),
        }
        thread, _ = self._run_mock_dbus_server(sock_path, replies, inject_signal=False)
        env = dict(self.env, AIDOKU_TEST_DBUS_SOCKET=str(sock_path))
        worker = self.launch(caps=True, profile='scribe', env_override=env)
        self.gate(worker)
        eventually(lambda: self.done.exists())
        thread.join(timeout=2)
        self.assertFalse(self.was_success())

    def test_direct_dbus_pipelined_out_of_order_batch_replies(self):
        sock_path = self.root / 'dbus-ooo.sock'
        replies = {
            ('com.lab126.blanket', 'getloadStr'): (0, 'screensaver blankwindow'),
            ('com.lab126.powerd', 'getstateStr'): (0, 'active'),
            ('com.lab126.winmgr', 'getepdcModeStr'): (0, 'Y8INV'),
            ('com.lab126.winmgr', 'getaccelerometerStr'): (0, 'D'),
        }
        # Server buffers all 3 pre-fb pipelined calls before replying in reverse order.
        thread, seen = self._run_mock_dbus_server(
            sock_path, replies, inject_signal=True, reverse_first_batch=3
        )
        env = dict(self.env, AIDOKU_TEST_DBUS_SOCKET=str(sock_path))
        worker = self.launch(caps=True, profile='scribe', env_override=env)
        self.gate(worker)
        eventually(lambda: self.done.exists())
        thread.join(timeout=2)
        self.assertTrue(self.was_success())
        self.assertEqual(self.output.read_bytes(), b'PUBLISHED 1\n')
        record = json.loads(self.calibration.read_text())
        self.assertEqual(record['native_mode'], 'Y8INV')
        self.assertEqual(record['native_direction'], 'D')
        self.assertEqual(seen[:4], [
            ('org.freedesktop.DBus', 'Hello'),
            ('com.lab126.blanket', 'getloadStr'),
            ('com.lab126.powerd', 'getstateStr'),
            ('com.lab126.winmgr', 'getepdcModeStr'),
        ])


if __name__ == '__main__':
    unittest.main(verbosity=2)
