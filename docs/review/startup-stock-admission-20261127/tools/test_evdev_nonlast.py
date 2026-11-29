#!/usr/bin/env python3
"""Validate complete, single-endpoint paired close receipts."""

from pathlib import Path
import runpy
import unittest


MODULE = runpy.run_path(str(Path(__file__).with_name('evdev_nonlast.py')))
parse = MODULE['summarize']
ORDERS = MODULE['ORDERS']


def fixture():
    rows = [f'evdev-close-v1 scribe-power keeper-verified {len(ORDERS)}']
    for i, order in enumerate(ORDERS, 1):
        clocks = '3 6 40000001 100' if i > 2 else '2 4 80000000 200'
        rows.append(f'evdev-close-pair-v1 {i:02} {order} {clocks}')
    return ('\n'.join(rows) + '\n').encode()


class CloseCohort(unittest.TestCase):
    def test_paired_delta_and_warmup_exclusion(self):
        report = parse(fixture(), 'scribe-power')
        self.assertTrue(report['retained_independent_keeper'])
        self.assertEqual(report['excluded_warmup_pairs'], 2)
        self.assertEqual(report['measured_pairs'], 24)
        self.assertEqual(report['pair_orders'].count('ab'), 12)
        self.assertEqual(report['pair_orders'].count('ba'), 12)
        self.assertEqual(report['durations']['duplicate_wall']['median_ns'], 3)
        self.assertEqual(report['independent_minus_duplicate_wall_ns']['median'], 39999998)
        self.assertEqual(report['pairs_independent_slower'], 24)

    def test_refuse_endpoint_or_keeper_conflict(self):
        with self.assertRaises(ValueError):
            parse(fixture(), 'scribe-kx132')
        with self.assertRaises(ValueError):
            parse(fixture().replace(b'keeper-verified', b'keeper-unknown'), 'scribe-power')

    def test_refuse_missing_duplicate_reordered_and_bad_clocks(self):
        correct = fixture()
        for raw in (correct[:-1], correct + correct,
                    correct.replace(b'pair-v1 01 ab', b'pair-v1 01 ba'),
                    correct.replace(b'pair-v1 04 ba', b'pair-v1 03 ba'),
                    correct.replace(b'40000001', b'-1'),
                    correct.replace(b'40000001', b'20000000001')):
            with self.assertRaises(ValueError):
                parse(raw, 'scribe-power')


if __name__ == '__main__':
    unittest.main(verbosity=2)
