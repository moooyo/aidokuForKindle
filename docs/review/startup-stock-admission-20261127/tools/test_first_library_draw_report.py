#!/usr/bin/env python3
"""Exercise the bounded, same-frame startup accounting without a device."""

import copy
from pathlib import Path
import runpy
import unittest


P = runpy.run_path(str(Path(__file__).with_name('first_library_draw_report.py')))
WORKER, GUI = 42, 45


def log():
    return b'\n'.join((
        b'aidoku: Launcher worker started (pid=42).',
        b'aidoku: startup_library_submitted boottime_us=1900000 sequence=4 marker=7 layout=large library=empty grid=empty',
        b'aidoku: startup_stage_diag main_us=1000000 initial_us=1100000 submitted_us=1900000',
        b'aidoku: startup_transition sequence=4 marker=7 submitted_us=1900000 fence_us=1450000 '
        b'metadata_ready_us=1240000 metadata_received_us=1451000 fonts_ready_us=1190000 '
        b'fonts_received_us=1300000 fonts_registered_us=1410000 attach_enter_us=1460000 '
        b'attach_exit_us=1470000 view_enter_us=1480000 view_exit_us=1500000 scene_requested_us=1520000 '
        b'render_us=330000 settle_us=21000 write_us=9200 send_us=800',
        b'aidoku: startup_toolbar_stage private fixture record not exported',
        b'aidoku: startup_draw_cpu sequence=4 marker=7 submitted_us=1900000 wall_us=330000 '
        b'thread_us=97000 minflt=13 majflt=5 nvcsw=9 nivcsw=31 width=1860 height=2480 format=gray8',
        b'aidoku: Launcher worker exited with status 0.',
        b'',
    ))


def trace():
    return dict(process_id=GUI, success=True, finished=True, dropped_events=0, events=[
        dict(name='startup_initial_frame_submitted', boottime_us=1100005, frame_sequence=1, marker=1, full=True),
        dict(name='startup_initial_input_ready', boottime_us=1450005, frame_sequence=1, marker=1),
        dict(name='startup_library_frame_submitted', boottime_us=1900010, frame_sequence=4, marker=7,
             frame_cost_us=[330000, 21000, 9200, 800]),
    ])


class FirstLibraryDraw(unittest.TestCase):
    def test_exact_frame_budget_and_non_cpu_time(self):
        row = P['summarize'](log(), WORKER)
        measurements = P['check_guest_frame'](row, trace(), GUI)
        self.assertEqual(measurements['scene_requested_to_library_send_us'], 380000)
        self.assertEqual(measurements['same_frame_cost_us'], dict(render_us=330000, settle_us=21000,
                                                                 write_us=9200, send_us=800, unaccounted_us=19000))
        self.assertEqual(measurements['draw_wall_minus_thread_cpu_us'], 233000)
        self.assertEqual(measurements['input_fence_to_scene_requested_us'], 70000)
        self.assertNotIn('private_frame', measurements)

    def test_signed_residual_missing_values_and_real_zeroes_are_not_confused(self):
        first = log().replace(b'thread_us=97000', b'thread_us=330001')
        self.assertEqual(P['summarize'](first, WORKER)['timing']['draw_wall_minus_thread_cpu_us'], -1)
        zero = log().replace(b'settle_us=21000', b'settle_us=0').replace(b'thread_us=97000', b'thread_us=none')
        zero = zero.replace(b'minflt=13 majflt=5 nvcsw=9 nivcsw=31', b'minflt=none majflt=none nvcsw=none nivcsw=none')
        measured = P['summarize'](zero, WORKER)['timing']
        self.assertEqual(measured['same_frame_cost_us']['settle_us'], 0)
        self.assertIsNone(measured['draw_thread_cpu_us'])
        self.assertIsNone(measured['draw_wall_minus_thread_cpu_us'])
        self.assertTrue(all(v is None for v in measured['draw_counters'].values()))

    def test_bad_frame_keys_and_wall_mismatch_are_refused(self):
        for bad in (log().replace(b'marker=7 submitted_us', b'marker=8 submitted_us', 1),
                    log().replace(b'submitted_us=1900000 wall_us', b'submitted_us=1900001 wall_us'),
                    log().replace(b'wall_us=330000', b'wall_us=329999'),
                    log().replace(b'render_us=330000', b'render_us=780000').replace(b'wall_us=330000', b'wall_us=780000')):
            with self.assertRaises(ValueError):
                P['summarize'](bad, WORKER)

    def test_refuses_missing_duplicate_failed_foreign_or_reordered_rows(self):
        start, send, stages, trans, toolbar, draw, exit = log().splitlines()
        for rows in ((start, send, stages, trans, toolbar, exit),
                     (start, send, stages, trans, toolbar, draw, draw, exit),
                     (start, send, stages, draw, trans, toolbar, exit),
                     (start, send, stages, trans, toolbar, draw, exit.replace(b'0.', b'1.')),
                     (start.replace(b'42', b'41'), send, stages, trans, toolbar, draw, exit)):
            with self.assertRaises(ValueError):
                P['summarize'](b'\n'.join(rows)+b'\n', WORKER)

    def test_refuses_unclear_geometry_projection_or_stage_order(self):
        for source, target in ((b'width=1860', b'width=1872'), (b'grid=empty', b'grid=nonempty'),
                               (b'majflt=5', b'majflt=none'), (b'render_us=330000', b'render_us=none'),
                               (b'metadata_ready_us=1240000', b'metadata_ready_us=1490000'),
                               (b'scene_requested_us=1520000', b'scene_requested_us=1459000')):
            with self.assertRaises(ValueError):
                P['summarize'](log().replace(source, target), WORKER)

    def test_guest_trace_must_bind_the_same_process_marker_and_costs(self):
        sample = P['summarize'](log(), WORKER)
        for container, key, value in ((None, 'process_id', GUI+1), (None, 'dropped_events', 1),
                                      (1, 'marker', 2), (2, 'frame_sequence', 5), (2, 'boottime_us', 1899999),
                                      (2, 'frame_cost_us', [330000, 0, 9200, 800])):
            with self.subTest(field=key), self.assertRaises(ValueError):
                other = copy.deepcopy(trace())
                (other if container is None else other['events'][container])[key] = value
                P['check_guest_frame'](sample, other, GUI)


if __name__ == '__main__':
    unittest.main(verbosity=2)
