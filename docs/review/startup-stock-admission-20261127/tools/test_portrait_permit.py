#!/usr/bin/env python3
"""Check the permit clock joins and run the stock ordering guards with the probe on."""

import argparse
import os
from pathlib import Path
import runpy
import unittest


P = runpy.run_path(str(Path(__file__).with_name('portrait_permit_probe.py')))
WORKER, READER = 42, 44


def fixture(*, reader_first=True):
    start = ('aidoku: launcher-diag v1 worker_enter 1.00',
             'aidoku: Launcher worker started (pid=42).',
             'aidoku: launcher-diag v1 observer_start 1.01',
             'aidoku: launcher-diag v1 observer_wait_begin 1.03',
             'aidoku: launcher-diag v1 observer_ready 1.03',
             'aidoku: launcher-diag v1 portrait_begin 1.03')
    worker = ('aidoku: portrait-permit v1 worker reader_spawn_request 1.04 42 1 44',
              'aidoku: portrait-permit v1 worker fork_returned 1.05 42 1 44',
              'aidoku: portrait-permit v1 worker group_confirmed 1.08 42 1 44',
              'aidoku: portrait-permit v1 worker rename_begin 1.09 42 1 44',
              'aidoku: portrait-permit v1 worker publish_returned 1.11 42 1 44')
    reader = ('aidoku: portrait-permit v1 reader shell_entered 1.06 42 1 44',
              'aidoku: portrait-permit v1 reader permit_accepted 1.10 42 1 44')
    end = ('aidoku: Startup portrait supervisor: shell.',
           'aidoku: launcher-diag v1 portrait_ready 1.30',
           'aidoku: launcher-diag v1 display_begin 1.30',
           'aidoku: launcher-diag v1 display_ready 1.32',
           'aidoku: launcher-diag v1 app_spawn_begin 1.32',
           'aidoku: launcher-diag v1 app_spawn_returned 1.33',
           'aidoku: Launcher worker exited with status 0.', '')
    return '\n'.join(start + (reader+worker if reader_first else worker+reader) + end).encode('ascii')


class Clocks(unittest.TestCase):
    def test_group_formation_is_only_bounded_by_two_observations(self):
        result = P['summarize'](fixture(), WORKER)['phases_us']
        self.assertEqual(result['reader_spawn_request_to_group_formation'], [0, 30000])
        self.assertEqual(result['group_formation_to_parent_confirmation'], [10000, 50000])
        self.assertEqual(result['reader_spawn_request_to_parent_confirmation'], [30000, 50000])
        self.assertEqual(result['reader_spawn_request_to_reader_acceptance'], [50000, 70000])

    def test_reader_can_accept_before_parent_return_is_recorded(self):
        a, b = [P['summarize'](fixture(reader_first=first), WORKER) for first in (True, False)]
        self.assertEqual(a, b)
        self.assertEqual(a['reader_acceptance_minus_parent_publish_return_us'], [-20000, 0])
        self.assertEqual(a['phases_us']['visible_permit_to_reader_acceptance'], [0, 20000])

    def test_late_child_witness_is_possible_and_same_bucket_is_not_zero(self):
        data = fixture().replace(b'shell_entered 1.06', b'shell_entered 1.10')
        result = P['summarize'](data, WORKER)['phases_us']
        self.assertEqual(result['reader_spawn_request_to_group_formation'], [0, 50000])
        self.assertEqual(result['remaining_observer_wait'], [0, 10000])

    def test_unbound_incomplete_or_impossible_stream_refused(self):
        data = fixture()
        for bad in (data[:-1], data+data, data.replace(b'worker group_confirmed', b'worker other'),
                    data.replace(b'worker group_confirmed 1.08', b'worker group_confirmed 0.99'),
                    data.replace(b'permit_accepted 1.10', b'permit_accepted 1.08'),
                    data.replace(b'42 1 44', b'42 2 44', 1), data.replace(b'42 1 44', b'42 1 45', 1),
                    data.replace(b'with status 0.', b'with status 1.'), data.replace(b'supervisor: shell.', b'supervisor: native.')):
            with self.subTest(bad=bad[:100]), self.assertRaises(ValueError):
                P['summarize'](bad, WORKER)
        with self.assertRaises(ValueError):
            P['summarize'](data, WORKER, other_owned_pids=(READER,))

    def test_source_anchor_changes_are_refused(self):
        with self.assertRaisesRegex(ValueError, 'source anchor'):
            P['launcher'](b'#!/bin/sh\n')


def suite(source):
    base = runpy.run_path(str(source/'packaging/tests/launcher_test.py'))['LauncherTests']

    class PermitLauncher(base):
        def setUp(self):
            super().setUp()
            self.environment.pop('AIDOKU_STARTUP_PORTRAIT', None)
            self.environment.update(AIDOKU_LAUNCHER_DIAGNOSTICS=P['OPT_IN'], AIDOKU_FAKE_CAPTURE_SLEEP_CAPABILITY='1')
            self.fixture_launcher.write_bytes(P['launcher'](self.fixture_launcher.read_bytes()))
            app = self.home/'app/aidoku'
            text = app.read_text()
            anchor = '    if not valid:\n        raise SystemExit(1)\n\n    def portrait_trace'
            check = '''    if not valid:
        raise SystemExit(1)
    if epoch is None:
        worker = int((directory / "pid").read_text())
        reader, sequence, token = (directory / "native-read-go").read_text().strip().split(":")
        assert int(reader) == os.getpgrp() == os.getsid(0) and sequence == "1" and token == nonce
        assert (directory / "observer-command").is_file()
        assert Path(f"/proc/{reader}/stat").read_text().rsplit(") ", 1)[1].split()[1] == str(worker)
        assert "AIDOKU_PORTRAIT_PERMIT_OWNER" not in os.environ
        try:
            os.readlink("/proc/self/fd/5")
        except FileNotFoundError:
            pass
        else:
            raise AssertionError("The diagnostic fd reached the actual getter")
        (root / "owned-reader").write_text(reader)
        if (root / "hang-test-reader").exists():
            time.sleep(20)

    def portrait_trace'''
            self.python(app, P['SOURCES']['change'](text, anchor, check))

        def test_managed_probe_uses_normal_stdout_and_scope(self):
            self.environment.update(AIDOKU_FAKE_EXIT_AFTER='1.0', AIDOKU_FAKE_EXIT_CODE='0')
            self.start_library_entry()
            self.assertEqual(self.complete(), 0)
            self.assert_recovered()
            raw = (self.home/'data/logs/launcher.log').read_bytes()
            result = P['summarize'](raw, self.library_worker)
            self.assertEqual(result['supervisor'], 'shell')
            self.assertEqual(len([s for s in raw.splitlines() if s.startswith(b'aidoku: portrait-permit ')]), 7)

        def test_without_opt_in_the_ordinary_launcher_is_silent(self):
            self.environment.update(AIDOKU_FAKE_EXIT_AFTER='1.0', AIDOKU_FAKE_EXIT_CODE='0')
            self.environment.pop('AIDOKU_LAUNCHER_DIAGNOSTICS')
            self.environment['AIDOKU_PORTRAIT_PERMIT_OWNER'] = '42'
            self.start_library_entry()
            self.assertEqual(self.complete(), 0)
            self.assert_recovered()
            self.assertNotIn(b'aidoku: portrait-permit ', (self.home/'data/logs/launcher.log').read_bytes())

        def test_hung_publisher_does_not_take_display_or_leave_a_live_reader_group(self):
            (self.root/'hang-test-reader').touch()
            self.spawn_launcher()
            self.assertEqual(self.complete(timeout=8), 1)
            self.assertFalse(self.lock.exists())
            self.assertEqual(self.operations.read_bytes(), b'')
            raw = (self.root/'launcher.log').read_bytes()
            self.assertNotIn(b' display_begin ', raw)
            self.assertNotIn(b'portrait-permit v1 worker ', raw)
            reader = (self.root/'owned-reader').read_bytes()
            for entry in Path('/proc').iterdir():
                if entry.name.isdigit():
                    try:
                        fields = (entry/'stat').read_bytes().rsplit(b') ', 1)[1].split()
                    except FileNotFoundError:
                        continue
                    self.assertTrue(fields[2:4] != [reader, reader] or fields[0] in (b'Z', b'X'))

    tests = unittest.defaultTestLoader.loadTestsFromTestCase(Clocks)
    tests.addTests(PermitLauncher(name) for name in (
        'test_managed_probe_uses_normal_stdout_and_scope',
        'test_without_opt_in_the_ordinary_launcher_is_silent',
        'test_hung_publisher_does_not_take_display_or_leave_a_live_reader_group',
        'test_native_startup_waits_for_owned_observer_command',
        'test_partial_or_multiline_observer_identity_cannot_authorize_native_reads',
        'test_observer_failure_before_publication_prevents_takeover',
        'test_startup_portrait_failure_does_not_repaint_untaken_display',
        'test_window_manager_is_paused_before_statusbar_is_stopped',
    ))
    return unittest.TextTestRunner(verbosity=2).run(tests).wasSuccessful()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    args = parser.parse_args()
    raise SystemExit(0 if suite(args.source.resolve(strict=True)) else 1)
