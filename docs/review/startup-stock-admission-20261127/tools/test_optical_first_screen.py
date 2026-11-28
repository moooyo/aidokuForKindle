#!/usr/bin/env python3
"""Synthetic footage metadata tests; no camera or Kindle connection."""

import copy
from fractions import Fraction
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest


TOOL = Path(__file__).with_name('optical_first_screen.py')
OPTICAL = runpy.run_path(str(TOOL))


def fixture():
    probe = {'streams':[{'time_base':'1/240'}], 'frames':[{'pts':123+i} for i in range(180)]}
    review = {'release_marker':[10,11], 'loading_on':[60,61], 'loading_off':[120,121],
              'library':[120,121], 'library_through':150}
    record = {'schema':1, 'clock_rate_error_ppm':0, 'frame_padding_us':0,
              'marker_minus_release_us':[2000,2500], 'reviews':[review,copy.deepcopy(review)]}
    return probe,record


class OpticalFirstScreen(unittest.TestCase):
    def test_bounds_subtract_visible_loading_without_equating_two_edges(self):
        report = OPTICAL['measure'](*fixture())
        self.assertEqual(report['release_bounds_us'],(39166,43834))
        self.assertEqual(report['release_to_library_us'],(456166,465001))
        self.assertEqual(report['loading_visible_us'],(245833,254167))
        self.assertEqual(report['first_screen_excluding_visible_loading_us'],(206166,219168))
        self.assertEqual(report['two_visit_width_budget_us'],26004)
        self.assertTrue(report['precision_screen_met'])
        # The two edges can be anywhere inside that shared frame bracket.
        for marker in (Fraction(10_000_000,240), Fraction(11_000_000,240)):
            for delay in (2000,2500):
                for loading_on in (Fraction(60_000_000,240),Fraction(61_000_000,240)):
                    for after in (0,Fraction(1_000_000,240)):
                        elapsed = loading_on-(marker-delay)+after
                        low,high = report['first_screen_excluding_visible_loading_us']
                        self.assertLessEqual(low,elapsed)
                        self.assertGreaterEqual(high,elapsed)

    def test_post_loading_wait_remains_in_the_primary_metric(self):
        probe,record = fixture()
        for review in record['reviews']:
            review.update(library=[126,127],library_through=160)
        result = OPTICAL['measure'](probe,record)
        low,high = result['first_screen_excluding_visible_loading_us']
        self.assertEqual((low,high),(226999,244168))
        self.assertFalse(result['precision_screen_met'])

    def test_uncertainty_is_the_union_of_independent_reviews(self):
        probe,record = fixture()
        one = OPTICAL['measure'](probe,record)
        record['reviews'][1]['loading_on'] = [59,62]
        both = OPTICAL['measure'](probe,record)
        self.assertGreater(both['visit_width_us'],one['visit_width_us'])
        self.assertFalse(both['precision_screen_met'])

    def test_exposure_and_clock_drift_are_applied_outwards(self):
        probe,record = fixture()
        before = OPTICAL['measure'](probe,record)
        record.update(frame_padding_us=600,clock_rate_error_ppm=1200)
        after = OPTICAL['measure'](probe,record)
        lo,hi = 'first_screen_excluding_visible_loading_us','release_bounds_us'
        self.assertLess(after[lo][0],before[lo][0])
        self.assertGreater(after[lo][1],before[lo][1])
        self.assertLess(after[hi][0],before[hi][0])
        self.assertGreater(after[hi][1],before[hi][1])
        self.assertFalse(after['precision_screen_met'])

    def test_timing_quality_cannot_be_recovered_from_a_nominal_input_delay(self):
        probe,record = fixture()
        for review in record['reviews']:
            review['release_marker'] = [20,21]
        record['marker_minus_release_us'] = [0,53_000]
        result = OPTICAL['measure'](probe,record)
        self.assertGreater(result['release_width_us'],53_000)
        self.assertFalse(result['precision_screen_met'])

    def test_actual_gap_must_pass_even_when_fps_is_labeled_fast(self):
        for problem in ('missing','duplicate','reverse','dropped','60fps'):
            with self.subTest(problem=problem):
                probe,record = fixture()
                probe['streams'][0]['avg_frame_rate']='240/1'
                frames=probe['frames']
                if problem == 'missing':
                    pts=frames[59].pop('pts')
                    frames[59].update(pkt_dts=pts,best_effort_timestamp=pts)
                elif problem == 'duplicate':
                    frames[59]['pts']=frames[58]['pts']
                elif problem == 'reverse':
                    frames[59]['pts']=frames[57]['pts']
                elif problem == 'dropped':
                    del frames[59]
                else:
                    probe['streams'][0]['time_base']='1/60'
                with self.assertRaises(ValueError):
                    OPTICAL['measure'](probe,record)

    def test_irregular_real_timestamps_not_nominal_frame_numbers(self):
        probe,record=fixture()
        probe['streams'][0]['time_base']='1/1000000'
        probe['frames']=[{'pts':-20_000+4000*i+min(i,60)*500} for i in range(180)]
        result=OPTICAL['measure'](probe,record)
        self.assertEqual(result['loading_visible_us'],(236_000,244_000))
        self.assertEqual(result['release_bounds_us'],(42_500,47_500))

    def test_rejects_missing_loading_or_unreadable_unordered_evidence(self):
        for name,value in (('loading_on',None),('loading_on',[121,122]),('loading_off',[61,120]),
                           ('library',[119,120]),('library_through',122),('library_through',180),
                           ('release_marker',[10,10]),('release_marker',[True,11])):
            with self.subTest(name=name,value=value):
                probe,record=fixture()
                record['reviews'][0][name]=value
                with self.assertRaises(ValueError):
                    OPTICAL['measure'](probe,record)

    def test_rejects_an_unbound_marker_or_missing_second_review(self):
        for name,value in (('marker_minus_release_us',[-50,50]),('marker_minus_release_us',[40000,50000]),
                           ('marker_minus_release_us',[3000,2000]),('reviews',[]),('clock_rate_error_ppm',False)):
            with self.subTest(name=name,value=value):
                probe,record=fixture()
                record[name]=value
                with self.assertRaises(ValueError):
                    OPTICAL['measure'](probe,record)

    def test_cli_accepts_metadata_without_device_or_video_access(self):
        probe,record=fixture()
        with tempfile.TemporaryDirectory(prefix='optical-metadata-') as name:
            paths=[Path(name)/f'{i}.json' for i in range(2)]
            for path,data in zip(paths,(probe,record)):
                path.write_text(json.dumps(data),encoding='ascii')
            reply=subprocess.run([sys.executable,'-IB',str(TOOL),*paths],capture_output=True,timeout=5,check=True)
            self.assertEqual(json.loads(reply.stdout)['first_screen_excluding_visible_loading_us'],[206166,219168])
            self.assertIn('does not certify',json.loads(reply.stdout)['scope'])


if __name__ == '__main__':
    unittest.main(verbosity=2)
