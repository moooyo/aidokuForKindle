#!/usr/bin/env python3
"""Check sensor timing counts, independent clocks and fixed cohort admission."""

from pathlib import Path
import runpy
import unittest


SENSOR = runpy.run_path(str(Path(__file__).with_name('portrait_sensor_guests.py')))
STEPS, ARMS, PAIRS = (SENSOR[k] for k in ('STEPS', 'ARMS', 'PAIRS'))
parse, summarize = SENSOR['parse_trial'], SENSOR['summarize']


def trial(arm, route='fallback_no_candidate', wall=1000):
    if arm == 'a':
        return [f'sensor-probe-v1 plain absent none {wall} 900']
    spans = {'metadata': (1, 200, 200)}
    if route == 'metadata_selected':
        outcome = 'up'
        spans.update({key: (1, 100, 100) for key in ('metadata_recheck', 'candidate_open',
                      'candidate_identity', 'candidate_inspect', 'read_pose', 'selected_drop')})
    else:
        outcome = 'absent'
        spans.update(fallback_scan=(1, 700, 700), fallback_open=(2, 100, 60), fallback_missing=(30, 200, 10),
                     fallback_inspect=(2, 200, 100), fallback_drop=(2, 100, 90))
    return [f'sensor-probe-v1 timed {outcome} {route} {wall} 900',
            *(f'sensor-span-v1 {key} {count} {total} {maximum}' for key, (count, total, maximum) in
              ((k, spans.get(k, (0, 0, 0))) for k in STEPS))]


def cohort():
    return ('\n'.join(row for i, arm in enumerate(ARMS, 1) for row in
                      (f'sensor-trial-v1 {i:02} {arm}', *trial(arm, wall=1000 + (arm == 'b') * 5))) + '\n').encode()


class SensorReport(unittest.TestCase):
    def test_private_directory_receipt_requires_numeric_identity_and_mode(self):
        receipt = SENSOR['DIRECTORY_ID']
        self.assertEqual(receipt.fullmatch(b'15:168:0:700\n')[1], b'15:168:0:700')
        for raw in (b'15:168:0:755\n', b'15:168:1:700\n', b'15:168:0:700\n15:168:0:700\n',
                    b'15:168:0:0700\n', b'path\n15:168:0:700\n', b'15::0:700\n'):
            self.assertIsNone(receipt.fullmatch(raw))

    def test_shortlist_needs_one_recheck_read_and_selected_drop(self):
        rows = trial('b', route='metadata_selected')
        report = parse(rows, 'b')
        self.assertEqual(report['spans']['read_pose'], (1, 100, 100))
        self.assertEqual(report['spans']['selected_drop'], (1, 100, 100))
        self.assertEqual(report['spans']['fallback_scan'], (0, 0, 0))
        bad = [row.replace('selected_drop 1 100 100', 'selected_drop 0 0 0') for row in rows]
        with self.assertRaises(ValueError):
            parse(bad, 'b')

    def test_fallback_is_an_inclusive_boundary(self):
        report = parse(trial('b'), 'b')
        self.assertEqual(report['spans']['fallback_scan'], (1, 700, 700))
        self.assertEqual(report['spans']['fallback_missing'][0], 30)
        self.assertEqual(report['spans']['selected_drop'][0], 0)
        for old, new in (('fallback_scan 1 700 700', 'fallback_scan 1 500 500'),
                         ('fallback_missing 30', 'fallback_missing 29'),
                         ('fallback_drop 2', 'fallback_drop 1'),
                         ('metadata 1 200 200', 'metadata 1 220 200')):
            with self.subTest(old=old), self.assertRaises(ValueError):
                parse([row.replace(old, new) for row in trial('b')], 'b')

    def test_warmups_are_excluded_and_pair_order_is_preserved(self):
        data = summarize(cohort())
        self.assertEqual(data['excluded_warmups'], 2)
        self.assertEqual(data['successful_pairs'], 8)
        self.assertEqual(data['median_plain_wall_ns'], 1000)
        self.assertEqual(data['median_timed_minus_plain_ns'], 5)
        self.assertAlmostEqual(data['median_fallback_drop_share'], 100 / 1005)
        self.assertEqual(tuple(p['order'] for p in data['pairs']), PAIRS)
        self.assertEqual(data['phases']['fallback_drop']['median_per_visit_sum_ns'], 100)

    def test_missing_wrong_arm_and_changed_outcome_are_refused(self):
        good = cohort()
        for changed in (good[:-1], good + good, good.replace(b'sensor-trial-v1 01 a', b'sensor-trial-v1 01 b'),
                        good.replace(b'plain absent', b'plain down', 1), good.replace(b'fallback_missing', b'fallback_open')):
            with self.assertRaises(ValueError):
                summarize(changed)


if __name__ == '__main__':
    unittest.main(verbosity=2)
