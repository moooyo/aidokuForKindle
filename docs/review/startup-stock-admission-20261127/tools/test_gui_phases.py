#!/usr/bin/env python3
"""Exercise the scratch overlay and the software checkpoint join without a guest."""

import argparse
from pathlib import Path
import re
import runpy
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
PARSER = runpy.run_path(str(HERE / 'gui_phase_report.py'))
SOURCES = runpy.run_path(str(HERE / 'gui_phase_sources.py'))
STAGES = PARSER['STAGES']
PHASE_FIELDS = PARSER['PHASE_FIELDS']
summarize = PARSER['summarize']


def fixture(*, mode='automatic', layout='large', count='nonempty', window_detail=False, **changes):
    timeline, fields, version = (PARSER['WINDOW_TIMELINE'], PARSER['WINDOW_FIELDS'], 2) if window_detail else (STAGES, PHASE_FIELDS, 1)
    report = {name: 100_000 + 101 * i for i, name in enumerate(timeline)}
    report.update(pid=45, mode=mode, sequence=3, marker=10, loading_sequence=1, loading_marker=4, app_window_cpu_us=70)
    send = ('unrelated line\n'
            f'aidoku: startup_library_submitted boottime_us={report["submitted_us"]} sequence=3 marker=10 '
            f'layout={layout} library={count} grid={count}\n')
    report.update(changes)
    return (send + f'aidoku: gui-phase v{version} ' + ' '.join(f'{key}={report[key]}' for key in fields) + '\n').encode('ascii')


class GuiPhaseReport(unittest.TestCase):
    def test_subdivision_and_same_process(self):
        data = summarize(fixture(), 45, 'scribe', initial=(1, 4), birth_bounds_us=(90_000, 100_000))
        self.assertEqual(data['calibration_mode'], 'automatic')
        self.assertEqual(data['birth_to_main_bounds_us'], [0, 10_001])
        self.assertEqual(data['software_interval_us']['backend_install'], 10 * 101)
        self.assertEqual(data['software_interval_us']['main_to_loading_send'], 26 * 101)
        self.assertEqual(sum(data['adjacent_phase_us'].values()), 28 * 101)
        self.assertNotIn('pid', data)

    def test_pw6_and_empty_library(self):
        data = summarize(fixture(mode='fixed', layout='compact', count='empty'), 45, 'pw6')
        self.assertEqual((data['calibration_mode'], data['library_projection']), ('fixed', 'empty'))
        self.assertNotIn('birth_to_loading_send_bounds_us', data)
        filtered = fixture().replace(b'grid=nonempty', b'grid=empty')
        self.assertEqual(summarize(filtered, 45, 'scribe')['library_projection'], 'nonempty')
        with self.assertRaisesRegex(ValueError, 'projection'):
            summarize(fixture(count='empty'), 45, 'scribe', expected_projection=('nonempty', 'nonempty'))

    def test_equal_adjacent_clock_buckets_are_allowed(self):
        data = summarize(fixture(holding_checked=100_000 + 101 * 6), 45, 'scribe')
        self.assertEqual(data['software_interval_us']['calibration_holding_path'], 0)

    def test_refuse_wrong_process_or_impossible_birth(self):
        with self.assertRaisesRegex(ValueError, 'owned application'):
            summarize(fixture(), 46, 'scribe')
        with self.assertRaisesRegex(ValueError, 'same clock'):
            summarize(fixture(), 45, 'scribe', birth_bounds_us=(100_001, 110_001))

    def test_refuse_inconsistent_library_stamp_or_marker(self):
        for changes in (dict(submitted_us=103_000), dict(marker=9), dict(sequence=5)):
            with self.subTest(changes), self.assertRaisesRegex(ValueError, 'does not match'):
                summarize(fixture(**changes), 45, 'scribe')

    def test_refuse_wrong_initial_marker_or_order(self):
        with self.assertRaisesRegex(ValueError, 'input fence'):
            summarize(fixture(), 45, 'scribe', initial=(1, 5))
        for changes in (dict(loading_sequence=3), dict(loading_marker=10)):
            with self.subTest(changes), self.assertRaisesRegex(ValueError, 'frame identity'):
                summarize(fixture(**changes), 45, 'scribe')
        for changes in (dict(fence_us=100_000), dict(calibration_observed=101_000_000)):
            with self.subTest(changes), self.assertRaisesRegex(ValueError, 'clock order'):
                summarize(fixture(**changes), 45, 'scribe')

    def test_refuse_malformed_unbound_or_duplicate_output(self):
        log = fixture()
        for bad in (log[:-1], log + log, log.splitlines(keepends=True)[-1],
                    log.replace(b'gui-phase v1', b'gui-phase v2'), log.replace(b'pid=45', b'pid=045'),
                    log.replace(b'main=100000', b'main=0'), log.replace(b'mode=automatic', b'mode=unknown'),
                    log.replace(b' marker=10 submitted_us', b' pid=45 submitted_us'),
                    log.replace(b'aidoku: gui-phase', b'interleaved\naidoku: gui-phase'),
                    log.replace(b'library=nonempty', b'library=empty')):
            with self.subTest(bad=bad[-80:]), self.assertRaises(ValueError):
                summarize(bad, 45, 'scribe')


class WindowDetail(unittest.TestCase):
    def test_partitions_the_original_window_interval_without_adding_thread_cpu(self):
        data = summarize(fixture(window_detail=True, mode='fixed', layout='compact'), 45, 'pw6',
                         initial=(1, 4), window_detail=True)
        phases = data['software_interval_us']
        for name in ('backend_ready_to_window_init', 'connect_signal_wakeup', 'construct_app_window',
                     'configure_initial_projection', 'projection_to_window_mark'):
            self.assertEqual(phases[name], 101)
        self.assertEqual(phases['backend_ready_to_window_constructed'], 505)
        self.assertEqual(phases['construct_app_window_thread_cpu'], 70)
        self.assertEqual(sum(data['adjacent_phase_us'].values()), 32 * 101)

    def test_schema_is_explicit_in_both_directions(self):
        v1 = fixture()
        v2 = fixture(window_detail=True)
        for log, detail in ((v1, True), (v2, False), (v2.replace(b'gui-phase v2', b'gui-phase v1'), True)):
            with self.subTest(detail=detail), self.assertRaises(ValueError):
                summarize(log, 45, 'scribe', window_detail=detail)

    def test_refuses_missing_or_reversed_window_marks(self):
        v2 = fixture(window_detail=True)
        missing = re.sub(rb' wakeup_connected=[0-9]+', b'', v2)
        self.assertNotEqual(missing, v2)
        with self.assertRaisesRegex(ValueError, 'field count'):
            summarize(missing, 45, 'scribe', window_detail=True)
        with self.assertRaisesRegex(ValueError, 'clock order'):
            summarize(fixture(window_detail=True, window_init_begin=102_000), 45, 'scribe', window_detail=True)

    def test_thread_cpu_is_bounded_and_can_share_a_clock_bucket(self):
        shared_stamp = 100_000 + 101 * PARSER['WINDOW_TIMELINE'].index('wakeup_connected')
        v2 = fixture(window_detail=True, app_window_created=shared_stamp, app_window_cpu_us=0)
        self.assertEqual(summarize(v2, 45, 'scribe', window_detail=True)['software_interval_us']['construct_app_window'], 0)
        for val, error in ((102, 'enclosing wall'), ('00', 'canonical integer'), ('-1', 'misplaced field')):
            with self.subTest(cpu=val), self.assertRaisesRegex(ValueError, error):
                summarize(fixture(window_detail=True, app_window_cpu_us=val), 45, 'scribe', window_detail=True)


class GuiOverlay(unittest.TestCase):
    def test_reversible_and_separate_from_production(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            sources = SOURCES['CHANGES']
            snapshot = {name: (SOURCE / name).read_bytes() for name in sources}
            output = root / 'overlay'
            SOURCES['generate'](SOURCE, output)
            self.assertEqual({str(p.relative_to(output)) for p in output.rglob('*') if p.is_file()},
                             set(sources) | {SOURCES['TRACE']})
            for name, old in snapshot.items():
                new = (output / name).read_bytes()
                self.assertEqual((SOURCE / name).read_bytes(), old)
                self.assertNotEqual(new, old)
                self.assertEqual(SOURCES['BASE']['reversible'](new.decode('utf-8'),
                    tuple((b, a) for a, b in reversed(sources[name]))).encode('utf-8'), old)
            for path in (output, SOURCE / 'do-not-write'):
                with self.assertRaises((ValueError, FileExistsError)):
                    SOURCES['generate'](SOURCE, path)

    def test_clock_fields_match_the_rust_writer(self):
        original = (HERE / 'gui_phase_trace.rs').read_text()
        for trace, timeline in ((original, STAGES), (SOURCES['make_window_trace'](original), PARSER['WINDOW_TIMELINE'])):
            self.assertEqual(tuple(re.findall(r'^    \w+ => "(\w+)",', trace, re.M)), timeline[:-3])

    def test_window_overlay_changes_only_main_anchors_and_probe(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            original = (SOURCE / 'src/main.rs').read_bytes()
            SOURCES['generate'](SOURCE, root / 'base')
            SOURCES['generate'](SOURCE, root / 'detail', window_detail=True)
            different = {p.relative_to(root / 'detail').as_posix() for p in (root / 'detail').rglob('*')
                         if p.is_file() and p.read_bytes() != (root / 'base' / p.relative_to(root / 'detail')).read_bytes()}
            self.assertEqual(different, {'src/main.rs', SOURCES['TRACE']})
            self.assertEqual((SOURCE / 'src/main.rs').read_bytes(), original)
            patches = SOURCES['CHANGES']['src/main.rs'] + SOURCES['WINDOW_MARKS']
            detailed = (root / 'detail/src/main.rs').read_text()
            self.assertEqual(SOURCES['BASE']['reversible'](detailed, tuple((b, a) for a, b in reversed(patches))).encode(), original)


if __name__ == '__main__':
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument('source', type=Path)
    SOURCE = args.parse_args().source.resolve(strict=True)
    unittest.main(argv=[__name__], verbosity=2)
