#!/usr/bin/env python3
"""Check generated-source anchors, version separation, and nested receipt arithmetic."""

import argparse
from pathlib import Path
import runpy
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
SOURCES = runpy.run_path(str(HERE / 'slint_constructor_sources.py'))
REPORT = runpy.run_path(str(HERE / 'slint_constructor_report.py'))
BASE = runpy.run_path(str(HERE / 'test_gui_phases.py'))


def fixture(*, mode='detail', parent='globals_allocated', overrides=None):
    report = BASE['fixture'](window_detail=True)
    report = report.replace(b' app_window_cpu_us=70\n', b' app_window_cpu_us=60\n')
    if mode == 'outer':
        return report + b'aidoku: gui-constructor v1 mode=outer pid=45 sequence=3 marker=10 submitted_us=103232\n'
    chain = REPORT['CHAIN']
    wall = 101_520
    cells = {key: (wall + 7*i, 110 + 4*i, wall + 7*i+1) for i, key in enumerate(chain)}
    start, cpu, _ = cells[parent]
    cells.update(adapter_begin=(start+2, cpu+1, start+3), adapter_end=(start+4, cpu+2, start+5))
    cells.update(overrides or {})
    suffix = ''.join(f' {k}={a},{c},{b}' for k, (a, c, b) in cells.items())
    return report + f'aidoku: gui-constructor v1 mode=detail pid=45 sequence=3 marker=10 submitted_us=103232{suffix}\n'.encode('ascii')


def analyze(log, mode='detail'):
    return REPORT['summarize'](log, 45, 'scribe', mode=mode, initial=(1, 4), expected_projection=('nonempty', 'nonempty'))


class Wire(unittest.TestCase):
    def test_outer_control_does_not_claim_inner_marks(self):
        self.assertEqual(analyze(fixture(mode='outer'), 'outer')['slint_constructor'], {'mode': 'outer'})
        for log, mode in ((fixture(mode='outer'), 'detail'), (fixture(), 'outer')):
            with self.assertRaises(ValueError):
                analyze(log, mode)

    def test_nested_adapter_can_enter_during_global_init_or_public_lookup(self):
        for stop, parent in (('globals_allocated', 'initialize_shared_globals'), ('inner_returned', 'acquire_window_adapter')):
            r = analyze(fixture(parent=stop))['slint_constructor']
            self.assertEqual(r['adapter_initialization'], {'parent':parent,'wall_us':[1, 3],'thread_cpu_us':1})
            self.assertEqual(r['generated'], {'wall_us':[76, 78],'thread_cpu_us':44})
            self.assertEqual(sum(p['thread_cpu_us'] for p in r['phases'].values()), r['generated']['thread_cpu_us'])
            self.assertEqual(r['clock_bracket_wall_us'], {'sum':14,'maximum':1})

    def test_rejects_bad_record_binding_and_extension(self):
        original = fixture()
        for altered in (original[:-1], original + original[original.index(REPORT['PREFIX']):],
                        original.replace(b'mode=detail pid=45',b'mode=detail pid=51'),
                        original.replace(b'pid=45 sequence=3 marker=10 submitted_us=103232 begin',
                                         b'pid=45 sequence=3 marker=11 submitted_us=103232 begin'),
                        original.replace(b' adapter_end=',b' adapter_begin='),
                        original[:original.index(REPORT['PREFIX'])]):
            with self.subTest(altered=altered[-180:]), self.assertRaises(ValueError):
                analyze(altered)

    def test_rejects_wall_reversal_and_outside_parent(self):
        for di, message in (({'begin':(101_522,110,101_520)}, 'out of sequence'),
                            ({'begin':(100_912,110,100_913)}, 'outside AppWindow'),
                            ({'adapter_end':(101_582,142,101_583)}, 'not nested')):
            with self.subTest(di=di), self.assertRaisesRegex(ValueError, message):
                analyze(fixture(overrides=di))

    def test_rejects_impossible_thread_cpu_and_unexpected_adapter_phase(self):
        with self.assertRaisesRegex(ValueError, 'CPU stamps are out of sequence'):
            analyze(fixture(overrides={'root_allocated':(101_534,50,101_535)}))
        with self.assertRaisesRegex(ValueError, 'thread CPU exceeds'):
            analyze(fixture(overrides={'tree_instantiated':(101_597,200,101_598)}))
        with self.assertRaisesRegex(ValueError, 'Unexpected adapter activation'):
            analyze(fixture(parent='begin'))


class Sources(unittest.TestCase):
    def test_real_generated_code_round_trips_byte_for_byte(self):
        annotated = GENERATED.read_text(encoding='utf-8')
        import re
        stamp = r'^ +crate::gui_phase_trace::constructor::stamp\(crate::gui_phase_trace::constructor::Stage::(\w+)\);\n'
        self.assertCountEqual(re.findall(stamp,annotated,re.M),SOURCES['STAGES'].keys())
        plain = re.sub(stamp,'',annotated,flags=re.M)
        self.assertEqual(SOURCES['instrument_generated'](plain),annotated)
        with self.assertRaises(ValueError):
            SOURCES['instrument_generated'](annotated)
        with self.assertRaises(ValueError):
            SOURCES['instrument_generated'](plain.replace(SOURCES['INNER'][1][0], 'let globals = changed ;',1))

    def test_source_overlay_is_separate_and_has_only_the_expected_extra_files(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            before = (SOURCE / 'build.rs').read_bytes()
            SOURCES['generate'](SOURCE,root/'ctor')
            SOURCES['BASE']['generate'](SOURCE,root/'window',window_detail=True)
            expected = {'build.rs',SOURCES['TRACE'],SOURCES['CONSTRUCTOR']}
            diff = {p.relative_to(root/'ctor').as_posix() for p in (root/'ctor').rglob('*') if p.is_file()
                    and (not (q := root/'window'/p.relative_to(root/'ctor')).is_file() or p.read_bytes()!=q.read_bytes())}
            self.assertEqual(diff,expected)
            self.assertEqual((SOURCE/'build.rs').read_bytes(),before)
            self.assertIn(b'Run constructor probe generator',(root/'ctor/build.rs').read_bytes())

    def test_trace_fields_match_rust(self):
        import re
        text=(HERE/'slint_constructor_trace.rs').read_text(encoding='utf-8')
        self.assertEqual(tuple(re.findall(r'"([a-z_]+)"',text.split('const FIELDS',1)[1].split('];',1)[0])),REPORT['CHAIN']+REPORT['ADAPTER'])


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('generated', type=Path)
    args = parser.parse_args()
    SOURCE, GENERATED = args.source.resolve(strict=True), args.generated.resolve(strict=True)
    unittest.main(argv=[__name__], verbosity=2)
