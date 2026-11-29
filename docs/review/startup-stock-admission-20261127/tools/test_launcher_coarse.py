#!/usr/bin/env python3
"""Exercise the guest join, the unrounded phase bounds and pair refusal cases."""

import copy
from pathlib import Path
import runpy
import subprocess
import unittest


HERE = Path(__file__).resolve().parent
P = runpy.run_path(str(HERE / 'launcher_coarse_report.py'))
PREP = runpy.run_path(str(HERE / 'prepare_launcher_coarse_guest.py'))
QUALIFY = runpy.run_path(str(HERE / 'qualify_launcher_coarse.py'))
FIXTURE = runpy.run_path(str(HERE / 'test_portrait_phases.py'))
LIVE = b'40 93 42 94 43 46 114 8:100:1000:10:10 8:101\n'


def fixture():
    report = FIXTURE['log'](sensor='fixed')
    sent = (b'aidoku: startup_library_submitted boottime_us=1310000 '
            b'sequence=3 marker=11 layout=large library=nonempty grid=nonempty\n')
    raw = report.replace(P['BASE']['STOP'], sent + P['BASE']['STOP'])
    identity = P['read_identity'](LIVE)
    trace = {'process_id': 46, 'finished': True, 'success': True, 'dropped_events': 0}
    frames = {'initial_frame': {'full': True, 'frame_sequence': 1, 'marker': 10, 'boottime_us': 1_151_000},
              'input_ready': {'full': True, 'frame_sequence': 1, 'marker': 10, 'boottime_us': 1_307_000},
              'library_frame': {'frame_sequence': 3, 'marker': 11, 'boottime_us': 1_310_010}}
    return raw, identity, trace, frames


def summarize(data=None, profile='scribe', rate=100):
    return P['summarize'](*(fixture() if data is None else data), profile, rate)


class Join(unittest.TestCase):
    def test_guest_observers_are_valid_shell_and_tick_query_is_bounded(self):
        for name in ('IDENTITY', 'TICK_RATE'):
            subprocess.run(['sh', '-n'], input=PREP[name].encode('ascii'), check=True, timeout=3)
        reported = subprocess.check_output(['getconf', 'CLK_TCK'], timeout=3)
        query = subprocess.run(['sh', '-s'], input=PREP['TICK_RATE'].encode('ascii'), timeout=3, capture_output=True)
        if reported == b'100\n':
            self.assertEqual((query.returncode, query.stdout), (0, reported))
        else:
            self.assertNotEqual(query.returncode, 0)

    def test_coarse_endpoints_use_direct_common_clock_bounds(self):
        data = summarize()
        self.assertEqual(data['adjacent_us']['waiter_to_worker'], [0, 20_000])
        self.assertEqual(data['adjacent_us']['calibration_process_startup'], [20_003, 30_004])
        self.assertEqual(data['adjacent_us']['calibration_and_publication'], [33_999, 34_001])
        self.assertEqual(data['adjacent_us']['result_acceptance_and_reap'], [75_996, 85_997])
        self.assertEqual(data['envelopes_us']['portrait_transaction'], [130_000, 150_000])
        self.assertEqual(data['envelopes_us']['worker_to_gui_birth'], [190_000, 210_000])
        self.assertEqual(data['envelopes_us']['waiter_to_loading_send'], [211_000, 221_001])
        self.assertEqual(data['envelopes_us']['loading_send_to_library_send'], [158_999, 159_001])

    def test_shared_time_buckets_do_not_imply_zero(self):
        raw, identities, trace, frames = fixture()
        identities['birth_ticks'] = [94, 94, 114]
        same = summarize((raw, identities, trace, frames))
        self.assertEqual(same['adjacent_us']['waiter_to_worker'], [0, 10_000])
        self.assertEqual(same['adjacent_us']['launch_gui'], [0, 10_000])

    def test_gui_must_be_born_before_spawn_return_but_can_draw_before_it(self):
        raw, identity, trace, frames = fixture()
        for change in (b'1.13', b'1.16'):
            altered = raw.replace(b'app_spawn_returned 1.14', b'app_spawn_returned ' + change)
            if change == b'1.13':
                with self.assertRaisesRegex(ValueError, 'Impossible cross-process portrait clocks'):
                    summarize((altered, identity, trace, frames))
            else:
                self.assertEqual(summarize((altered, identity, trace, frames)), summarize())

    def test_live_identity_receipt_rejects_mismatched_or_noncanonical_rows(self):
        for blob in (LIVE[:-1], LIVE + LIVE, LIVE.replace(b'46 114', b'42 114'),
                     LIVE.replace(b'40 93', b'40 97'), LIVE.replace(b'8:100:', b'-8:100:')):
            with self.subTest(blob=blob), self.assertRaises(ValueError):
                P['read_identity'](blob)

    def test_rejects_wrong_publisher_or_nonclosing_or_mixed_clock_streams(self):
        raw, identity, trace, frames = fixture()
        for blob, own, error in (
            (raw, {**identity, 'gui': 45}, 'trace is not the owned closed launch'),
            (raw, {**identity, 'runner': 45}, 'distinct processes'),
            (raw, {**identity, 'birth_ticks': [93, 94, 116]}, 'Impossible cross-process portrait clocks'),
            (raw.replace(b'exited with status 0', b'exited with status 1'), identity, 'Unsuccessful or repeated worker exit'),
            (raw.replace(b' sensor_fixed ', b' sensor_present '), identity, 'fixed shell/AQ2'),
        ):
            with self.subTest(error=error), self.assertRaisesRegex(ValueError, error):
                summarize((blob, own, trace, frames))
        with self.assertRaisesRegex(ValueError, 'tick rate'):
            summarize(rate=250)

    def test_rejects_wrong_loading_fence_library_or_trace(self):
        raw, identity, trace, frames = fixture()
        for frame, field, value, error in (
            ('input_ready', 'marker', 99, 'same initial full frame'),
            ('initial_frame', 'full', False, 'same initial full frame'),
            ('library_frame', 'boottime_us', 1_309_999, 'outside matching checkpoint'),
            ('library_frame', 'marker', 12, 'incorrect Library submission'),
        ):
            altered = copy.deepcopy(frames)
            altered[frame][field] = value
            with self.subTest(frame=frame, field=field), self.assertRaisesRegex(ValueError, error):
                summarize((raw, identity, trace, altered))
        for blob, profile in ((raw, 'pw6'), (raw.replace(b'layout=large', b'layout=compact'), 'scribe')):
            with self.assertRaisesRegex(ValueError, 'incorrect Library submission'):
                summarize((blob, identity, trace, frames), profile=profile)
        with self.assertRaisesRegex(ValueError, 'owned closed launch'):
            summarize((raw, identity, {**trace, 'finished': False}, frames))
        self.assertEqual(summarize((raw.replace(b'layout=large', b'layout=compact'), identity, trace, frames), profile='pw6'), summarize())

    def test_replay_rejects_replaced_or_repeated_frame_event(self):
        _, _, trace, frames = fixture()
        checks = {key: {'name': name, **frames[key]} for name, key in QUALIFY['FRAME_EVENTS'].items()}
        trace['events'] = list(copy.deepcopy(checks).values())
        self.assertEqual(QUALIFY['checked_frames'](trace, checks), checks)
        changed = copy.deepcopy(checks)
        changed['input_ready']['boottime_us'] += 10
        with self.assertRaisesRegex(ValueError, 'Saved frame differs'):
            QUALIFY['checked_frames'](trace, changed)
        trace['events'].append(trace['events'][0])
        with self.assertRaisesRegex(ValueError, 'repeated source frame event'):
            QUALIFY['checked_frames'](trace, checks)

    def test_pair_keeps_direction_and_does_not_subtract_separate_medians(self):
        a = summarize()
        b = copy.deepcopy(a)
        b['envelopes_us']['worker_to_loading_send'] = [160_000, 175_000]
        self.assertEqual(P['compare'](a, b)['envelopes_us']['worker_to_loading_send'], [26_000, 51_001])
        self.assertEqual(P['compare'](a, a)['adjacent_us']['waiter_to_worker'], [-20_000, 20_000])
        b['path']['supervisor'] = 'native'
        with self.assertRaisesRegex(ValueError, 'changed calibration paths'):
            P['compare'](a, b)


if __name__ == '__main__':
    unittest.main(verbosity=2)
