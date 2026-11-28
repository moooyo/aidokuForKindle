#!/usr/bin/env python3
"""Check real Clap process results and pair handling before starting either guest."""

import argparse
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
FIXTURE = runpy.run_path(str(HERE / 'test_portrait_phases.py'))
REPORT = runpy.run_path(str(HERE / 'portrait_argv_report.py'))
REFUSED = runpy.run_path(str(HERE / 'qualify_portrait_argv.py'))['refused_boundary']


def trace(arm='a'):
    rows = bytearray()
    log = FIXTURE['log']().replace(b'sensor_present', b'sensor_fixed')
    for row in log.splitlines(keepends=True):
        rows += row
        if b' supervisor permit_accepted ' in row:
            rows += b'aidoku: portrait-preread v1 wrapper pre_wrapper_entry 1.02 45\n'
            rows += b'aidoku: portrait-preread v1 wrapper pre_wrapper_exec 1.03 45\n'
        elif b' publisher rust_entry ' in row:
            kind = b'full' if arm == 'a' else b'fast'
            rows += b'aidoku: portrait-argv v1 publisher argv_begin 1030040 42 1 44 45\n'
            rows += b'aidoku: portrait-argv v1 publisher argv_' + kind + b' 1031540 42 1 44 45\n'
        elif b' publisher calibration_checked ' in row:
            rows += b'aidoku: portrait-argv v1 publisher argv_reply_supported 1064800 42 1 44 45\n'
        elif b' reply_combined ' in row:
            rows += b'aidoku: portrait-argv-reply v1 supported\n'
        elif b' app_spawn_returned ' in row:
            rows += b'aidoku: startup_library_submitted boottime_us=1210999 sequence=2 marker=3 layout=large library=nonempty grid=nonempty\n'
    return bytes(rows)


class Timing(unittest.TestCase):
    def test_strictly_bound_parser_and_send(self):
        for arm in 'ab':
            value = REPORT['sample'](trace(arm), 42, arm)
            self.assertEqual(value['qa_wrapper_us'], [0, 10004])
            self.assertEqual(value['parser_us'], [1499, 1501])
            self.assertEqual(value['portrait_to_library_send_us'], [200999, 211000])
            self.assertEqual(value['capability_reply'], 'supported')

    def test_wrong_arm_publisher_reply_or_send_is_not_a_sample(self):
        raw = trace()
        for label, changed, arm in (
                ('wrong arm', raw, 'b'),
                ('fallback', raw.replace(b'argv_full', b'argv_fallback'), 'a'),
                ('other transaction', raw.replace(b' 1031540 42 1 44 45', b' 1031540 42 1 44 46'), 'a'),
                ('wrong wrapper', raw.replace(b'pre_wrapper_exec 1.03 45', b'pre_wrapper_exec 1.03 46'), 'a'),
                ('changed exact reply', raw.replace(b'v1 supported\n', b'v1 unsupported\n'), 'a'),
                ('impossible clock', raw.replace(b'1031540', b'1031800'), 'a'),
                ('missing send', raw.replace(b'aidoku: startup_library_submitted ', b'ignored: '), 'a'),
                ('empty Library', raw.replace(b'library=nonempty', b'library=empty'), 'a'),
        ):
            with self.subTest(case=label), self.assertRaises(ValueError):
                REPORT['sample'](changed, 42, arm)

    def test_refusal_keeps_last_evidence_without_claiming_timeout(self):
        rows = (b'aidoku: portrait-phase v1 supervisor permit_accepted 1.02 42 1 44 44\n'
                b'aidoku: portrait-phase v1 worker reader_cleanup_returned 3.42 42 1 44 42\n')
        self.assertEqual(REFUSED(rows, b'')['furthest_recorded_boundary'], 'permit_accepted')
        self.assertFalse(REFUSED(rows, b'')['refusal_trigger_identified'])
        publisher = b'aidoku: portrait-phase v1 publisher publisher_finishing 1030000 42 1 44 45\n'
        self.assertTrue(REFUSED(rows + publisher, b'')['rust_batch_flushed'])
        self.assertEqual(REFUSED(rows + publisher, None)['stderr'], 'not_retained')
        with self.assertRaises(ValueError):
            REFUSED(rows + b'aidoku: launcher-diag v1 display_begin 3.44\n', b'')

    def visits(self):
        return [dict(arm=arm, passed=True, query_session='aq2', sensor_present=False, capability_reply='supported',
                     **{k: [140_000, 160_000] if arm == 'a' else [80_000, 95_000] for k in REPORT['METRICS']})
                for arm in REPORT['SCHEDULE']]

    def test_only_matched_intervals_subtract_and_balance_pair_order(self):
        view = REPORT['paired'](self.visits())
        self.assertTrue(view['screen_passed'])
        self.assertEqual([row['order'] for row in view['pairs']], ['ab', 'ba', 'ba', 'ab'])
        self.assertEqual(view['statistics']['whole_portrait_us']['median_savings_us'], [45000, 80000])
        self.assertEqual(view['statistics']['whole_portrait_us']['clear_faster'], 4)

    def test_missing_failed_or_changed_path_does_not_pass_screen(self):
        tests = self.visits()
        tests[0]['passed'] = False
        tests[2]['capability_reply'] = 'unsupported'
        view = REPORT['paired'](tests)
        self.assertEqual(view['valid_pairs'], 2)
        self.assertFalse(view['screen_passed'])
        self.assertEqual([p['state'] for p in view['pairs']], ['failed_visit', 'changed_calibration_path', 'valid', 'valid'])
        with self.assertRaises(ValueError):
            REPORT['paired'](tests[:-1])


def process_check(binary):
    env = dict(os.environ, NO_COLOR='1')
    env.pop('AIDOKU_TEST_FAST', None)
    fast = dict(env, AIDOKU_TEST_FAST='1')
    canonical = ['--kindle', '--device', 'scribe', '--capture-native-portrait']
    options = (
        [], ['--help'], ['--version'], ['--print-startup-options'], ['--native-power-state'],
        ['--kindle', '--authorize-native-portrait-resume', '9'],
        ['--capture-native-portrait', '--device', 'paperwhite6', '--kindle'],
        ['--kindle', '--device=scribe', '--capture-native-portrait'],
        ['--kindle', '--device', 'scribe1', '--capture-native-portrait'],
        ['--kindle', '--device', b'\xff', '--capture-native-portrait'],
        ['--kindle', '--device', 'unknown', '--capture-native-portrait'],
        ['--kindle', '--device', 'scribe', '--data-dir', '/tmp/unused'],
        [*canonical, '--capture-sleep-capability', '--capture-sleep-capability'],
        [*canonical, '--capture-native-portrait'], [*canonical, '--help'], [*canonical, '--version'],
        [*canonical, '--print-startup-options'], [*canonical, '--unknown'],
        [*canonical, '--performance-trace', '/tmp/unused'], [*canonical, '--', 'trailing'],
    )
    for i, words in enumerate(options):
        a, b = [subprocess.run([str(binary), *words], env=which, capture_output=True, timeout=5) for which in (env, fast)]
        # Only the fixture's successful route line may differ. Clap help, error
        # text, stdout, stderr and process exit status are compared byte for byte.
        expected = a.stderr.replace(b'argv_full\n', b'argv_fallback\n')
        if (a.returncode, a.stdout, expected) != (b.returncode, b.stdout, b.stderr):
            raise AssertionError(f'Noncanonical case {i} changed process behavior')
    print(f'{len(options)} noncanonical process cases matched')


def arm_owner_check(binary):
    cmd = ['qemu-arm', str(binary), '--kindle', '--device']
    env = dict(os.environ, AIDOKU_PORTRAIT_PHASES='portrait-phases-v1')
    for key in ('AIDOKU_LAUNCHER_DIR', 'AIDOKU_LAUNCH_NONCE', 'AIDOKU_LAUNCH_GENERATION'):
        env.pop(key, None)

    def expect(opts, setup, message):
        for arm in ('full', 'fast'):
            result = subprocess.run([*cmd, *opts], env=dict(env, AIDOKU_PORTRAIT_ARGV=arm, **setup),
                                    capture_output=True, timeout=10)
            if (result.returncode, result.stdout, result.stderr) != (1, b'', f'aidoku: {message}\n'.encode()):
                raise AssertionError(f'Changed owner refusal for {opts!r} in {arm}: {result!r}')

    profiles = ('pw5', 'pw6', 'scribe', 'scribe2', 'scribe3', 'scribe3-nofrontlight')
    for profile in profiles:
        args = [profile, '--capture-native-portrait']
        expect(args, {}, 'Missing portrait publication directory')
        expect([*args, '--capture-sleep-capability'], {}, 'Missing portrait publication directory')
    with tempfile.TemporaryDirectory(prefix='aidoku-argv-owner-') as name:
        directory = Path(name)
        opts = ['scribe', '--capture-native-portrait', '--capture-sleep-capability']
        nonce = 'b' * 32
        setup = dict(AIDOKU_LAUNCHER_DIR=name, AIDOKU_LAUNCH_NONCE=nonce, AIDOKU_LAUNCH_GENERATION='1')
        expect(opts, dict(setup, AIDOKU_LAUNCH_NONCE='invalid'), 'Invalid portrait publication nonce')
        expect(opts, dict(setup, AIDOKU_LAUNCH_GENERATION='01'), 'Invalid portrait publication generation')
        for leaf, text in (('generation', f'2:{nonce}'), ('nonce', nonce), ('pid', str(os.getpid())),
                           ('native-read-go', f'123:1:{nonce}')):
            (directory / leaf).write_text(text + '\n')
            (directory / leaf).chmod(0o600)
        expect(opts, setup, 'Portrait publication belongs to another launch')
        (directory / 'generation').write_text(f'1:{nonce}\n')
        (directory / 'native-read-go').write_text(f'123:1:{"c" * 32}\n')
        expect(opts, setup, 'Native-reader permission belongs to another launch')
    print(f'{2 * len(profiles) + 4} ARM owner-refusal cases matched')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path, help='Built host fixture binary')
    parser.add_argument('--arm-binary', type=Path, help='Also exercise the actual ARM binary under qemu-arm')
    args = parser.parse_args()
    result = unittest.TextTestRunner(verbosity=2).run(unittest.defaultTestLoader.loadTestsFromTestCase(Timing))
    if not result.wasSuccessful():
        raise SystemExit(1)
    process_check(args.binary.resolve(strict=True))
    if args.arm_binary:
        arm_owner_check(args.arm_binary.resolve(strict=True))
