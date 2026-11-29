#!/usr/bin/env python3
"""Join synthetic stock timing and exercise only disposable measurement packets."""

import base64
import gzip
from pathlib import Path
import re
import runpy
import shutil
import struct
import subprocess
import tarfile
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
P = runpy.run_path(str(HERE / 'stock_preload_report.py'))
D = runpy.run_path(str(HERE / 'stock_preload_device.py'))
PREP = runpy.run_path(str(HERE / 'prepare_stock_generation.py'))
HOST = runpy.run_path(str(HERE / 'run_stock_generation.py'))
INPUTS = runpy.run_path(str(HERE / 'prepare_stock_preload.py'))
GUI = runpy.run_path(str(HERE / 'test_gui_phases.py'))


def fixture(*, automatic=True, supervisor='shell', session='aq2', library='empty', layout='large'):
    lines = []
    for i, stage in enumerate(P['P']['OUTER_ORDER']):
        stamp = ['0.07'] * 4 + ['0.08'] + ['0.09'] * 5
        lines.append(f'aidoku: launcher-diag v1 {stage} {stamp[i]}')
        if i == 0:
            lines.append('aidoku: Launcher worker started (pid=42).')
        if stage == 'portrait_begin':
            lines.append('aidoku: stock-preload-reader v1 42 1 43')
            names = ('rust_entry', f'session_{session}', 'sensor_present' if automatic else 'sensor_fixed',
                     'calibration_checked', 'publisher_finishing')
            for k, name in enumerate(names):
                lines.append(f'aidoku: stock-preload-publisher v1 {name} {82_000 + k * 1_701} 42 1 43 44')
            lines.append(f'aidoku: Startup portrait supervisor: {supervisor}.')
    gui = GUI['fixture'](mode='automatic' if automatic else 'fixed', count=library, layout=layout)
    lines.extend(gui.decode().replace('aidoku: gui-phase v1', 'aidoku: stock-preload-gui v1').splitlines())
    lines.extend(('aidoku: Catalog notification completed.', 'aidoku: Launcher worker exited with status 0.'))
    return ('\n'.join(lines) + '\n').encode('ascii')


def sample():
    return {'name': 'control-01', 'release_before_us': 8000, 'release_after_us': 63000,
            'library_send_us': 102828, 'sequence': 3, 'marker': 10, 'library': 'empty', 'grid': 'empty',
            'clock_ticks_per_second': 100, 'worker_birth_tick': 7, 'gui_birth_tick': 9}


def bounds(raw, **changes):
    args = dict(waiter=40, worker=42, gui=45, birth_ticks=(6, 7, 9), rate=100, release=(8000, 63000),
                submitted_frame=(102828, 3, 10))
    return P['intervals'](raw, changes.pop('profile', 'scribe'), **(args | changes))


def filtered(log):
    return subprocess.run(['awk', '-v', 'worker=42', '-v', 'gui=45', D['export_awk']()], input=log,
                          capture_output=True, timeout=5)


def frame(kind, value):
    tag = f'STOCK_FILE {kind} control-01 '.encode('ascii')
    return tag + b'BEGIN\n' + base64.encodebytes(gzip.compress(value)) + tag + b'END\n'


class Wire(unittest.TestCase):
    def test_partition_has_direct_bounds_and_no_false_release_order(self):
        row = bounds(fixture())
        self.assertEqual(row['calibration'], {'supervisor': 'shell', 'query_session': 'aq2', 'automatic': True})
        for name, expected in (
            ('waiter_to_worker', [0, 20_000]), ('worker_preparation', [0, 12001]),
            ('calibration_process_startup', [0, 2001]), ('calibration_and_publication', [5102, 5104]),
            ('result_acceptance_and_reap', [2896, 12897]), ('display_takeover', [0, 10_000]),
        ):
            self.assertEqual(row['adjacent_us'][name], expected, name)
        self.assertEqual(row['envelopes_us']['worker_to_gui_birth'], [10_000, 30_000])
        self.assertEqual(row['envelopes_us']['release_bracket_to_waiter_birth'], [-3000, 62000])
        self.assertEqual(row['envelopes_us']['release_bracket_to_loading_send'], [39626, 94627])
        self.assertEqual(row['release_bracket_width_us'], 55_000)
        self.assertEqual(row['loading_send_to_same_marker_fence_us'], [100, 102])
        self.assertNotIn('pid', str(row))

    def test_optional_native_supervisor_and_query_fallback_paths_keep_the_same_endpoints(self):
        for session in ('aq2', 'aq1', 'legacy'):
            raw = fixture(automatic=False, supervisor='native', session=session, library='nonempty', layout='compact')
            row = bounds(raw, profile='pw6', release=None, initial=(1, 4), projection=('nonempty', 'nonempty'))
            self.assertEqual(row['calibration'], {'supervisor': 'native', 'query_session': session, 'automatic': False})
            self.assertTrue(all('release_bracket' not in key for key in row['envelopes_us']))

    def test_refuses_stale_clock_wrong_owner_or_invalid_publisher(self):
        raw = fixture()
        for change in (dict(rate=250), dict(gui=44), dict(worker=43), dict(birth_ticks=(8, 7, 9)),
                       dict(release=(100000, 151000)), dict(birth_ticks=(1, 7, 9), release=(20000, 73000))):
            with self.subTest(change=change), self.assertRaises(ValueError):
                bounds(raw, **change)
        for old, new in ((b'42 1 43 44', b'42 2 43 44'), (b' 43 44\n', b' 43 46\n'),
                         (b'rust_entry 82000', b'rust_entry 79000'), (b'exited with status 0', b'exited with status 1'),
                         (b'app_spawn_returned 0.09', b'app_spawn_returned 0.08'),
                         (b'calibration_checked', b'rust_entry')):
            if old == b' 43 44\n':
                damaged = raw.replace(old, new, 1)
            else:
                damaged = raw.replace(old, new)
            with self.subTest(old=old), self.assertRaises(ValueError):
                bounds(damaged)

    def test_refuses_mixed_frames_modes_missing_lines_and_a_second_start(self):
        raw = fixture()
        for bad in (raw[:-1], raw + raw, raw.replace(b' loading_marker=4', b' loading_marker=10'),
                    raw.replace(b' mode=automatic', b' mode=fixed'), raw.replace(b' marker=10 submitted_us', b' marker=11 submitted_us'),
                    raw.replace(b'aidoku: stock-preload-gui', b'aidoku: gui-phase'),
                    raw.replace(b'aidoku: stock-preload-gui', b'wrong frame boundary\naidoku: stock-preload-gui'),
                    raw.replace(P['NOTIFY'] + b'\n', b'')):
            with self.subTest(bad=bad[-130:]), self.assertRaises(ValueError):
                bounds(bad)

    def test_export_is_only_typed_data_and_fails_closed_for_wrong_shape(self):
        raw = fixture().replace(b'unrelated line', b'private book text and an arbitrary path')
        good = filtered(raw)
        self.assertEqual(good.returncode, 0, good.stderr)
        self.assertEqual(len(good.stdout.splitlines()), 22)
        self.assertNotIn(b'private book text', good.stdout)
        for bad in (raw + raw, raw.replace(b'pid=45', b'pid=46'), raw.replace(b'pid=45', b'pid=045'),
                    raw.replace(b'main=100000', b'main=100000SENSITIVE'), raw.replace(b'sensor_present', b'private_text'),
                    raw.replace(b'82000 42 1 43', b'82000 42 1 99')):
            refused = filtered(bad)
            self.assertEqual((refused.returncode, refused.stdout), (1, b''))

    def test_wire_joins_the_real_birth_geometry_and_restoration_parser(self):
        raw = (b'STOCK_SAMPLE control-01 8000 63000 102828 3 10 empty empty\n'
               b'STOCK_BIRTH control-01 100 7 9\nSTOCK_PRELOAD_BIND control-01 40 6 42 45\n'
               + filtered(fixture()).stdout + frame('trace', b'AFW2 1 1860 2480 0 0 0 0 0\ntrace\n')
               + frame('library', b'AFR2 1 1860 2480 0 0 0\n' + b'\xf1' * (1860 * 2480))
               + b'STOCK_PRELOAD_RESTORED\n')
        rows, fields = HOST['frame_decode'](HERE, raw, 'measure')
        self.assertEqual(rows, [sample() | {'launcher_preload': bounds(fixture())}])
        self.assertEqual(set(fields), {('trace', 'control-01'), ('library', 'control-01')})
        for invalid in (raw.replace(b'control-01 40 6 42 45', b'control-01 40 6 43 45'),
                        raw.replace(b'8000 63000 102828', b'8000 63000 102829'),
                        raw.replace(b'STOCK_PRELOAD_RESTORED\n', b''),
                        raw + b'STOCK_GUI_BIND control-01 45\n',
                        raw.replace(b'AFR2', b'AFW2') + frame('trace', b'duplicate')):
            with self.assertRaises(ValueError):
                HOST['frame_decode'](HERE, invalid, 'measure')
        for line in (b'STOCK_PRELOAD_RESTORED\n', b'STOCK_PRELOAD_BIND control-01 40 6 42 45\n'):
            with self.assertRaises(ValueError):
                P['attach'](line, [])


class Preparation(unittest.TestCase):
    def test_same_size_private_executable_change_is_not_qualified(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            path = root / 'trace-program.elf'
            path.write_bytes(b'old probe')
            path.chmod(0o700)
            identity = INPUTS['executable_identity'](root)
            self.assertEqual(INPUTS['executable_identity'](root, expected=identity), identity)
            replacement = root / 'different.elf'
            replacement.write_bytes(b'new probe')
            replacement.chmod(0o700)
            replacement.replace(path)
            with self.assertRaisesRegex(ValueError, 'Qualified diagnostic executable file changed'):
                INPUTS['executable_identity'](root, expected=identity)

    def test_no_input_locator_and_pre_target_check_before_both_binds(self):
        loc = (HERE / 'locator-template.sh').read_bytes()
        self.assertNotIn(b'mount -o bind ', loc)
        self.assertNotIn(b'input/dispatch.sh', loc)
        text = (HERE / 'measure-template.sh').read_text(encoding='ascii')
        run = text[text.index('run_slot() {'):text.index('\nno_owned_mount()')]
        code = run[run.index('    target_before_program\n'):run.index('    "$stage/input/framewatch"')]
        guard = D['GUI']['TARGET_GUARD']
        for result, want in (('qualified', 0), ('failed', 1)):
            with tempfile.TemporaryDirectory() as name:
                root = Path(name)
                (root / 'input').mkdir()
                (root / 'input/dispatch.sh').write_text('''#!/bin/sh
[ "$CASE" = qualified ] || { printf 'refused verify_tile\n' >&2; exit 1; }
printf '%s\n' "$3" >"$OUT/unique-tile"
printf 'unique_library_artwork\n'
''')
                script = '''set -efu
stage=$1 out=$1 label=cafe name=control-01; OUT=$1 CASE=$2; export OUT CASE
no_overlay() { [ ! -e "$out/bind" ]; }
fail() { exit 1; }
line() { [ "$(cat "$1")" = "$2" ]; }
bind_preload() { : >"$out/bind"; }
''' + guard + code
                got = subprocess.run(['sh', '-s', '--', str(root), result], input=script.encode(), timeout=5)
                self.assertEqual(got.returncode, want)
                self.assertEqual((root / 'bind').exists(), want == 0)
        self.assertEqual(text.count('input/dispatch.sh" tap '), 1)
        self.assertIn('require_traced_launcher "/proc/$worker/mountinfo"', text)
        self.assertIn('finish_one_owned_tap || fail click_completion_unverified\n    restore_launcher', run)

    def test_synthetic_measurement_cannot_supply_a_live_locator(self):
        self.assertFalse((HERE / 'measure').exists())
        with self.assertRaises((ValueError, FileNotFoundError)):
            PREP['seal'](HERE, Path('/tmp/attempt-0000000000000000'))
        with self.assertRaises((ValueError, FileNotFoundError)):
            HOST['verify_locator'](HERE)
        with tempfile.TemporaryDirectory(prefix='preload-measure-fixture-') as name:
            root = Path(name)
            for leaf in ('measure-template.sh', 'diagnostic-launch.sh', 'trace-program.elf'):
                shutil.copy2(HERE / leaf, root / leaf)
            guard = root / 'fresh-artwork.guard'
            # Deliberately synthetic; never copied to the physical workspace.
            guard.write_bytes(struct.pack('<8s6I', b'AIDOTAP1', 42, 200, 60, 80, 2380, 90)
                              + b'\xf1' * (60 * 80 + 1860 * 90))
            PREP['stage'](root, 'measure', guard)
            source, payload, _ = HOST['check_plan'](root, 'measure')
            with payload.open('rb') as stream:
                self.assertEqual(stream.read(len(source)), source)
                with tarfile.open(fileobj=stream, mode='r|gz') as archive:
                    selected = {member.name: archive.extractfile(member).read() for member in archive
                                if member.name in ('trace-program.elf', 'trace-launch.sh')}
            app = selected['trace-program.elf']
            self.assertEqual(app, INPUTS['program_data'](root))
            self.assertEqual(selected['trace-launch.sh'], INPUTS['launcher_data'](root))
            with self.assertRaises((ValueError, FileNotFoundError)):
                HOST['verify_locator'](root)
            path = root / 'trace-program.elf'
            path.write_bytes(app[:-1] + bytes([app[-1] ^ 1]))
            with self.assertRaisesRegex(ValueError, 'changed_preload_programs'):
                HOST['check_plan'](root, 'measure')
        self.assertFalse(any((HERE / name).exists() for name in ('measure', 'fresh-artwork.guard', 'locator-sent.json')))

    def test_firmware_proof_requires_an_intact_scribe_cohort_and_no_other_profile(self):
        import json

        original = INPUTS['verify_guests'](HERE)
        first = next(p for p in original['profiles'] if all(v['passed'] for v in p['visits']))
        refused = first | {'cohort': 'refused', 'visits': [first['visits'][0], {'slot': 'reopen', 'passed': False}]}
        complementary = first | {'cohort': 'other-refusal', 'visits': [{'slot': 'first', 'passed': False}, first['visits'][1]]}
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            (root / 'trace-program.elf').symlink_to(HERE / 'trace-program.elf')
            report = root / 'preload-firmware.json'
            for profiles in ([first], [refused, first]):
                expected = original | {'profiles': profiles}
                report.write_text(json.dumps(expected))
                self.assertEqual(INPUTS['verify_guests'](root), expected)
            for changes in ({'profiles': []}, {'profiles': [refused, complementary]}, {'profiles': [first, first]},
                            {'profiles': [first | {'guest_stopped': False}]}, {'profiles': [first | {'geometry': [1272, 1696]}]},
                            {'profiles': [first | {'profile': 'pw6'}]}, {'target_profile': 'pw6'},
                            {'profiles': [first, first | {'profile': 'pw6', 'cohort': 'other'}]}):
                with self.subTest(changes=changes):
                    report.write_text(json.dumps(original | changes))
                    with self.assertRaises(ValueError):
                        INPUTS['verify_guests'](root)


if __name__ == '__main__':
    unittest.main(verbosity=2)
