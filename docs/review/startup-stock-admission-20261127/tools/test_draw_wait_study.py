#!/usr/bin/env python3
"""Exercise the scheduler accounting, controls and same-frame join."""

from pathlib import Path
import runpy
import unittest


HERE = Path(__file__).resolve().parent
P = runpy.run_path(str(HERE/'draw_wait_study.py'))
BASE = runpy.run_path(str(HERE/'test_first_library_draw_report.py'))
worker = BASE['WORKER']
exit_row = b'aidoku: Launcher worker exited with status 0.'
wait_row = (b'aidoku: startup_draw_wait v1 sequence=4 marker=7 submitted_us=1900000 '
            b'outer_ns=331000000 ready_ns=45000000 sleep_ns=180000000 io_ns=175000000\n')
sleep = b'sleep 240100000 241000000 100000 240000000 0\n'
busy = b'contended 240100000 241000000 110000000 0 0\n'


def summarize(log):
    return P['summarize'](log, worker, P['DRAW']['summarize'](log, worker))


class DrawWait(unittest.TestCase):
    def test_bounds_and_io_is_included_in_sleep_not_added_again(self):
        log = BASE['log']().replace(exit_row, wait_row+exit_row)
        result = summarize(log)
        self.assertEqual(result['envelope_over_draw_ns'], 1_000_000)
        self.assertEqual(result['render_intervals_ns'], {'runnable_queue': [44_000_000, 45_000_000],
                                                        'not_runnable': [179_000_000, 180_000_000],
                                                        'kernel_io_wait': [174_000_000, 175_000_000],
                                                        'other_not_runnable': [4_000_000, 6_000_000]})
        self.assertEqual(result['wall_minus_thread_cpu_us'], 233_000)
        self.assertEqual(result['wall_minus_cpu_and_scheduler_deltas_ns'], 8_000_000)

    def test_refuse_missing_mixed_or_reordered_rows(self):
        baseline = BASE['log']()
        for row in (b'', wait_row+wait_row, wait_row.replace(b'v1', b'v2'),
                    wait_row.replace(b'sequence=4', b'sequence=5'), wait_row.replace(b'marker=7', b'marker=8'),
                    wait_row.replace(b'submitted_us=1900000', b'submitted_us=1900001'),
                    wait_row.replace(b'io_ns=175000000', b'io_ns=none')):
            with self.subTest(row=row), self.assertRaises(ValueError):
                summarize(baseline.replace(exit_row, row+exit_row))
        with self.assertRaisesRegex(ValueError, 'mixed_or_reordered'):
            summarize(baseline+wait_row)

    def test_refuse_impossible_accounting_or_large_probe_edge(self):
        for source, target in ((b'io_ns=175000000', b'io_ns=180000001'), (b'outer_ns=331000000', b'outer_ns=329999999'),
                               (b'outer_ns=331000000', b'outer_ns=355000000'), (b'ready_ns=45000000', b'ready_ns=160000000'),
                               (b'ready_ns=45000000', b'ready_ns=100000000')):
            with self.subTest(target=target), self.assertRaises(ValueError):
                summarize(BASE['log']().replace(exit_row, wait_row.replace(source, target)+exit_row))
        with self.assertRaisesRegex(ValueError, 'missing_draw_scheduler_thread_clock'):
            summarize(BASE['log']().replace(b'thread_us=97000', b'thread_us=none').replace(exit_row, wait_row+exit_row))

    def test_controls_require_both_expected_effects_not_all_zeroes(self):
        result = P['controls'](sleep+busy)
        self.assertEqual(result['sleep']['render_intervals_ns']['kernel_io_wait'], [0, 0])
        self.assertEqual(result['contended']['render_intervals_ns']['not_runnable'], [0, 0])
        for bad in (sleep, busy+sleep, sleep+busy.replace(b'110000000', b'0'),
                    sleep.replace(b'240000000', b'0')+busy, sleep+busy+b'\n'):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                P['controls'](bad)


if __name__ == '__main__':
    unittest.main(verbosity=2)
