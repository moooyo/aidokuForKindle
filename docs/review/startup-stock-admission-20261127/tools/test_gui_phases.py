#!/usr/bin/env python3
"""Exercise the scratch overlay and the software checkpoint join without a guest."""

import argparse
from pathlib import Path
import runpy
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
PARSER = runpy.run_path(str(HERE / 'gui_phase_report.py'))
SOURCES = runpy.run_path(str(HERE / 'gui_phase_sources.py'))
STAGES = PARSER['STAGES']
PHASE_FIELDS = PARSER['PHASE_FIELDS']
summarize = PARSER['summarize']


def fixture(*, mode='automatic', layout='large', count='nonempty', **changes):
    report = {name: 100_000 + 101 * i for i, name in enumerate(STAGES)}
    report.update(pid=45, mode=mode, sequence=3, marker=10, loading_sequence=1, loading_marker=4)
    send = ('unrelated line\n'
            f'aidoku: startup_library_submitted boottime_us={report["submitted_us"]} sequence=3 marker=10 '
            f'layout={layout} library={count} grid={count}\n')
    report.update(changes)
    return (send + 'aidoku: gui-phase v1 ' + ' '.join(f'{key}={report[key]}' for key in PHASE_FIELDS) + '\n').encode('ascii')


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
        from re import findall
        fields = findall(r'^    \w+ => "(\w+)",', (HERE / 'gui_phase_trace.rs').read_text(), 8)
        self.assertEqual(tuple(fields), STAGES[:-3])


if __name__ == '__main__':
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument('source', type=Path)
    SOURCE = args.parse_args().source.resolve(strict=True)
    unittest.main(argv=[__name__], verbosity=2)
