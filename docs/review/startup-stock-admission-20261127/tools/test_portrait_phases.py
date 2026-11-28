#!/usr/bin/env python3
"""Check timing constraints and drive both supervisors in isolated Linux fixtures."""

import argparse
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
SOURCES = runpy.run_path(str(HERE / 'portrait_phase_sources.py'))
REPORT = runpy.run_path(str(HERE / 'portrait_phase_report.py'))
summarize = REPORT['summarize']


def publisher_names(session='aq2', sensor='present', combined=True):
    return (*REPORT['PUBLISHER_HEAD'], 'session_' + session,
            *(('sleep_begin', 'sleep_end') if combined else ()), *REPORT['PUBLISHER_STATE'],
            'sensor_' + sensor, *REPORT['PUBLISHER_TAIL'])


def log(mode='shell', session='aq2', sensor='present', combined=True, done_return=True):
    rows = []

    def emit(source, name, stamp):
        shell = source == 'worker' or (source == 'supervisor' and mode == 'shell')
        stamp = f'{stamp // 1_000_000}.{stamp // 10_000 % 100:02d}' if shell else str(stamp)
        reader = 0 if source == 'worker' and name.startswith('mode_') else 44
        emitter = dict(worker=42, supervisor=44, publisher=45)[source]
        rows.append(f'aidoku: portrait-phase v1 {source} {name} {stamp} 42 1 {reader} {emitter}')

    def outer(name, stamp):
        rows.append(f'aidoku: launcher-diag v1 {name} {stamp}')

    outer('worker_enter', '0.95')
    rows.append('aidoku: Launcher worker started (pid=42).')
    for name in ('observer_start', 'observer_wait_begin', 'observer_ready'):
        outer(name, '0.98')
    outer('portrait_begin', '1.00')
    emit('worker', 'mode_' + mode, 1_004_000)
    emit('worker', 'reader_fork_returned', 1_007_000)
    emit('worker', 'permit_publish_begin', 1_008_000)
    # The supervisor may acquire permission before the parent logs its return.
    emit('supervisor', 'permit_accepted', 1_022_035)
    emit('worker', 'permit_publish_returned', 1_034_000)
    for i, stage in enumerate(publisher_names(session, sensor, combined)):
        emit('publisher', stage, 1_030_003 + 1_700 * i)
    emit('supervisor', 'publisher_wait_returned', 1_081_001)
    emit('supervisor', 'done_rename_begin', 1_093_000)
    emit('worker', 'done_accepted', 1_113_000)
    if done_return:
        # Accept the atomic record before the publisher of that record logs its
        # successful return. A later logged return is not the visibility point.
        emit('supervisor', 'done_rename_returned', 1_121_000)
    emit('worker', 'reader_cleanup_returned', 1_130_000)
    rows.append(f'aidoku: Startup portrait supervisor: {mode}.')
    emit('worker', 'reply_combined' if combined else 'reply_plain', 1_134_000)
    for name in REPORT['OUTER_ORDER'][5:]:
        outer(name, '1.14')
    rows.append(REPORT['STOP'].decode('ascii'))
    return ('\n'.join(rows) + '\n').encode('ascii')


class Timeline(unittest.TestCase):
    def test_shell_bounds_are_conservative_across_processes(self):
        data = summarize(log(), 42)
        self.assertEqual(data['portrait_total_us'], [130_000, 150_000])
        self.assertEqual(data['calibration_rename_call_us'], [1699, 1701])
        self.assertEqual(data['phases_us']['permit_to_supervisor_accept'], [0, 30_000])
        self.assertEqual(data['done_rename_start_to_visibility_us'], [0, 30_000])
        self.assertEqual(data['phases_us']['done_visibility_to_acceptance'], [0, 30_000])
        self.assertEqual(data['phases_us']['stdout_decode_and_reply'], [0, 10_000])

    def test_native_clock_and_missing_rename_return_are_accepted(self):
        data = summarize(log(mode='native', done_return=False), 42)
        self.assertEqual(data['supervisor'], 'native')
        self.assertEqual(data['phases_us']['supervisor_to_rust_main'], [7967, 7969])
        self.assertFalse(data['done_rename_return_seen'])
        self.assertLess(data['helper_exit_to_done_visible_us'][0], data['helper_exit_to_done_visible_us'][1])

    def test_fixed_sensor_and_plain_reply_do_not_invent_queries(self):
        data = summarize(log(sensor='fixed', session='legacy', combined=False), 42)
        self.assertEqual(data['query_session'], 'legacy')
        self.assertFalse(data['sensor_present'])
        self.assertIsNone(data['sleep_capability_us'])
        self.assertIn('sensor_observation', data['native_operations_us'])
        self.assertFalse(any('wm_direction' in key for key in data['native_operations_us']))

    def test_refuses_missing_failed_repeated_and_cross_transaction_rows(self):
        raw = log()
        lines = raw.splitlines(keepends=True)
        entry = next(line for line in lines if b' publisher rust_entry ' in line)
        output = next(line for line in lines if b' publisher publisher_finishing ' in line)
        permit = next(line for line in lines if b' supervisor permit_accepted ' in line)
        done = next(line for line in lines if b' supervisor done_rename_returned ' in line)
        for case, changed in (
                ('truncated', raw[:-1]), ('two visits', raw + raw),
                ('missing row', raw.replace(entry, b'')), ('duplicate row', raw.replace(entry, entry + entry)),
                ('sequence', raw.replace(entry, entry.replace(b'42 1 44 45', b'42 2 44 45'))),
                ('reader', raw.replace(entry, entry.replace(b'42 1 44 45', b'42 1 46 45'))),
                ('worker', raw.replace(entry, entry.replace(b'42 1 44 45', b'43 1 44 45'))),
                ('clock source', raw.replace(entry, entry.replace(b'1030003', b'1.03'))),
                ('impossible clock', raw.replace(entry, entry.replace(b'1030003', b'1019999'))),
                ('reordered row', raw.replace(entry, b'').replace(output, output + entry)),
                ('late permit', raw.replace(permit, permit.replace(b'1.02', b'2.00'))),
                ('rename return after retirement', raw.replace(done, done.replace(b'1.12', b'1.15'))),
                ('failed publisher', raw.replace(output, output.replace(b'finishing', b'failed'))),
                ('failed worker', raw.replace(REPORT['STOP'], b'aidoku: Launcher worker exited with status 1.')),
        ):
            with self.subTest(case=case):
                self.assertNotEqual(changed, raw)
                with self.assertRaises(ValueError):
                    summarize(changed, 42)

    def test_generator_rejects_source_drift(self):
        with self.assertRaisesRegex(ValueError, 'source anchor'):
            SOURCES['reversible']('#!/bin/sh\n', SOURCES['SHELL'])


APP_PROBE = '''    if epoch is None and os.environ.get("AIDOKU_PORTRAIT_PHASES") == "portrait-phases-v1":
        worker = int((directory / "pid").read_text())
        group, sequence, token = (directory / "native-read-go").read_text().strip().split(":")
        assert int(group) == os.getpgrp() == os.getsid(0) and token == nonce
        (root / "fixture-reader").write_text(group)
        us = time.clock_gettime_ns(time.CLOCK_BOOTTIME) // 1000
        marks = __MARKS__ if arguments.capture_sleep_capability and "AIDOKU_FAKE_CAPTURE_SLEEP_CAPABILITY" in os.environ else __PLAIN__
        os.write(5, "".join(f"aidoku: portrait-phase v1 publisher {stage} {us} {worker} {sequence} {group} {pid}\\n"
                            for stage in marks).encode("ascii"))
        if (root / "hang-publisher").exists():
            time.sleep(20)
'''


def host_suite(source, work):
    generated = work / 'overlays'
    SOURCES['generate'](source, generated)
    subprocess.run(['sh', '-n', str(generated / SOURCES['LAUNCHER'])], check=True, timeout=5)
    helper = work / 'aidoku-startup-portrait'
    subprocess.run(['cc', '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
                    str(generated / SOURCES['SUPERVISOR']), '-lrt', '-o', str(helper)], check=True, timeout=15)
    fixture = runpy.run_path(str(source / 'packaging/tests/launcher_test.py'))

    class Launcher(fixture['LauncherTests']):
        def setUp(self):
            super().setUp()
            self.environment.pop('AIDOKU_STARTUP_PORTRAIT', None)
            self.environment.update(AIDOKU_LAUNCHER_DIAGNOSTICS=SOURCES['OPT_IN'],
                                    AIDOKU_FAKE_CAPTURE_SLEEP_CAPABILITY='1',
                                    AIDOKU_FAKE_EXIT_AFTER='0.8', AIDOKU_FAKE_EXIT_CODE='0')
            self.shell(self.bin / 'usleep', 'exec python3 -c \'import sys,time; time.sleep(int(sys.argv[1])/1000000)\' "$@"')
            launcher = self.fixture_launcher.read_text()
            self.fixture_launcher.write_text(SOURCES['reversible'](launcher, SOURCES['SHELL']))
            app = self.home / 'app/aidoku'
            fake = APP_PROBE.replace('__MARKS__', repr(publisher_names())).replace(
                '__PLAIN__', repr(publisher_names(session='aq1', combined=False)))
            self.python(app, SOURCES['change'](app.read_text(), '    sys.stdout.flush()\n    raise SystemExit(0)\n',
                                               '    sys.stdout.flush()\n' + fake + '    raise SystemExit(0)\n'))

        def start_failure(self):
            self.log = (self.root / 'launcher.log').open('ab')
            self.launcher = subprocess.Popen(['sh', str(self.fixture_launcher), '--foreground'],
                                             env=self.environment, stdout=self.log, stderr=subprocess.STDOUT,
                                             start_new_session=True)
            self.assertEqual(self.complete(timeout=8), 1)
            self.assertFalse(self.lock.exists())
            self.assertEqual(self.operations.read_bytes(), b'')
            self.assertNotIn(b' display_begin ', (self.root / 'launcher.log').read_bytes())
            reader = int((self.root / 'fixture-reader').read_text())
            for entry in Path('/proc').iterdir():
                if entry.name.isdigit():
                    try:
                        fields = (entry / 'stat').read_bytes().rsplit(b') ', 1)[1].split()
                    except (FileNotFoundError, ProcessLookupError):
                        continue
                    self.assertTrue(fields[2:4] != [str(reader).encode()] * 2 or fields[0] in (b'Z', b'X'))

        def run_visit(self):
            self.start_library_entry()
            self.assertEqual(self.complete(), 0)
            self.assert_recovered()
            return (self.home / 'data/logs/launcher.log').read_bytes()

        def test_shell_managed_visit(self):
            data = summarize(self.run_visit(), self.library_worker)
            self.assertEqual(data['supervisor'], 'shell')
            self.assertTrue(data['combined_capability'])
            self.assertFalse((self.root / 'cover-queries').exists())

        def test_native_managed_visit(self):
            shutil.copy2(helper, self.home / 'app' / helper.name)
            self.environment['AIDOKU_STARTUP_PORTRAIT'] = 'native'
            self.assertEqual(summarize(self.run_visit(), self.library_worker)['supervisor'], 'native')

        def test_plain_reply_keeps_followup_query_uninstrumented(self):
            del self.environment['AIDOKU_FAKE_CAPTURE_SLEEP_CAPABILITY']
            data = summarize(self.run_visit(), self.library_worker)
            self.assertFalse(data['combined_capability'])
            self.assertEqual((self.root / 'cover-queries').read_bytes().count(b'blanket load'), 1)

        def test_no_opt_in_stays_silent(self):
            del self.environment['AIDOKU_LAUNCHER_DIAGNOSTICS']
            # The internal enable flag alone must not opt in descendants.
            self.environment['AIDOKU_PORTRAIT_PHASES'] = SOURCES['OPT_IN']
            self.assertFalse(any(row.startswith(b'aidoku: portrait-phase ') for row in self.run_visit().splitlines()))
            self.assertFalse((self.root / 'fixture-reader').exists())

        def test_bad_reply_does_not_take_display(self):
            self.environment['AIDOKU_FAKE_CAPTURE_SLEEP_CAPABILITY'] = '1 malformed'
            self.start_failure()

        def test_shell_watchdog_cleans_up_timed_out_publisher(self):
            (self.root / 'hang-publisher').touch()
            self.start_failure()

        def test_native_watchdog_cleans_up_timed_out_publisher(self):
            shutil.copy2(helper, self.home / 'app' / helper.name)
            self.environment['AIDOKU_STARTUP_PORTRAIT'] = 'native'
            (self.root / 'hang-publisher').touch()
            self.start_failure()

    tests = unittest.defaultTestLoader.loadTestsFromTestCase(Timeline)
    # Only the probe's Launcher tests, not the inherited base suite. The
    # unmodified launcher and C supervisor have their own regression entrypoints.
    tests.addTests(Launcher(name) for name in Launcher.__dict__ if name.startswith('test_'))
    ok = unittest.TextTestRunner(verbosity=2).run(tests).wasSuccessful()
    if ok:
        environment = dict(os.environ, AIDOKU_TEST_PORTRAIT_SUPERVISOR=str(helper))
        subprocess.run(['python3', '-IB', '-m', 'unittest', 'discover', '-s', str(source / 'packaging/tests'),
                        '-p', 'startup_portrait_supervisor_test.py', '-v'], env=environment, check=True, timeout=70)
    return ok


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='aidoku-portrait-phases-') as tmp:
        raise SystemExit(0 if host_suite(args.source.resolve(strict=True), Path(tmp)) else 1)
