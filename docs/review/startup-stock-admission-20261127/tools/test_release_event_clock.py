#!/usr/bin/env python3
"""Exercise the clock mapping without X11, a camera, or a Kindle."""

from pathlib import Path
import random
import runpy
import unittest


CLOCK = runpy.run_path(str(Path(__file__).with_name('release_event_clock.py')))
Probe, ms, wrap = (CLOCK[name] for name in ('Probe', 'TICK_NS', 'WRAP'))
bounds, witness = (CLOCK[name] for name in ('event_bounds', 'witnessed_pair'))
MODEL = {'stamp_span_ns':2*ms, 'rate_error_ppm':100}
TARGET = (390,605)
PAIR = ((4,1,*TARGET,0),(5,1,*TARGET,0x100))


def observations(*, epoch=501_000, ppm=0, age_ns=0):
    start = epoch*ms
    host = 123_456_000_000

    def to_reference(ns):
        return host + ns + ns*ppm//1_000_000

    def stamp(ns):
        return (start + ns - age_ns)//ms

    def probe(ns, lead, lag):
        t = to_reference(ns)
        return Probe(stamp(ns),t-lead,t+lag)

    before = [probe(1_100_000,53_000,71_000),probe(5_900_000,91_000,20_000)]
    after = [probe(77_400_000,204_000,89_000),probe(80_200_000,38_000,111_000)]
    events = list(zip(PAIR,(stamp(13_030_000)%wrap,stamp(64_930_000)%wrap)))
    helper = (to_reference(12*ms)//1000,to_reference(65*ms)//1000)
    return events,helper,before,after,to_reference(64_930_000)


class ClockIntervals(unittest.TestCase):
    def test_bounds_cover_actual_release_and_do_not_use_nominal_delay(self):
        for epoch in (501_000,wrap-37,2*wrap+4):
            for ppm in (-100,0,100):
                for age_ns in (0,400_000,1_000_000):
                    with self.subTest(epoch=epoch,ppm=ppm,age_ns=age_ns):
                        events,helper,pre,post,actual = observations(epoch=epoch,ppm=ppm,age_ns=age_ns)
                        lo,hi = witness(events,TARGET,helper,pre,post,**MODEL)
                        self.assertLessEqual(lo,actual)
                        self.assertLessEqual(actual,hi)
                        self.assertLess(hi-lo,4*ms)
                        self.assertGreater(hi,helper[1]*1000)  # Do not clip to the helper's final reply.

    def test_varied_round_trips_phase_and_rates_keep_ground_truth(self):
        rng = random.Random(58)
        for _ in range(300):
            rate = rng.randint(-100,100)
            epoch = rng.choice((501_000, wrap-40, wrap+20))*ms
            offset = rng.randint(2**45,2**47)
            actual = rng.randrange(45*ms,65*ms,10_000)
            spacings = [rng.randrange(lo*ms,hi*ms,10_000) for lo,hi in ((0,3),(5,8),(75,78),(82,85))]

            def reference(ns):
                return offset+ns+ns*rate//1_000_000

            def stamp(ns):
                return (epoch+ns-rng.randrange(0,ms+1,10_000))//ms

            probes = [Probe(stamp(ns),reference(ns)-rng.randint(0,1*ms),reference(ns)+rng.randint(0,1*ms))
                      for ns in spacings]
            lo,hi = bounds(stamp(actual)%wrap,probes[:2],probes[2:],**MODEL)
            self.assertLessEqual(lo,reference(actual))
            self.assertLessEqual(reference(actual),hi)

    def test_wrap_epoch_is_bound_to_both_probe_sets(self):
        events,_,pre,post,actual = observations(epoch=wrap-40)
        self.assertLess(events[1][1], events[0][1])
        lo,hi = bounds(events[1][1],pre,post,**MODEL)
        self.assertLessEqual(lo,actual)
        self.assertLessEqual(actual,hi)
        for bad in ((pre[-1].counter_ms-2)%wrap,(post[0].counter_ms+2)%wrap):
            with self.assertRaisesRegex(ValueError,'event_outside_clock_probes'):
                bounds(bad,pre,post,**MODEL)

    def test_slow_truncated_and_reordered_probes_fail_closed(self):
        events,_,pre,post,_ = observations()
        tick = events[1][1]
        for a,b,reason in (
                (pre[:1],post,'missing_clock_probes'), (pre,[],'missing_clock_probes'),
                (pre,list(reversed(post)),'clock_probe_order_changed'),
                ([pre[0]._replace(received_ns=pre[0].sent_ns+5*ms+1),pre[1]],post,'clock_probe_too_slow'),
                (pre,[post[0]._replace(received_ns=post[0].sent_ns-1),post[1]],'invalid_clock_probe'),
                (pre,[p._replace(sent_ns=p.sent_ns+5_000*ms,received_ns=p.received_ns+5_000*ms) for p in post],
                 'clock_span_unverified')):
            with self.subTest(reason=reason):
                with self.assertRaisesRegex(ValueError,reason):
                    bounds(tick,a,b,**MODEL)

    def test_inconsistent_drift_and_counter_reset_refuse(self):
        events,_,pre,post,_ = observations()
        tick = events[1][1]
        for step in (15*ms,-15*ms):
            shifted = [p._replace(sent_ns=p.sent_ns+step,received_ns=p.received_ns+step) for p in post]
            with self.assertRaisesRegex(ValueError,'clock_probes_disagree'):
                bounds(tick,pre,shifted,**MODEL)
        with self.assertRaisesRegex(ValueError,'clock_probe_order_changed'):
            bounds(tick,pre,[p._replace(counter_ms=i+1) for i,p in enumerate(post)],**MODEL)

    def test_one_matching_pair_and_intact_helper_receipt_are_required(self):
        events,helper,pre,post,_ = observations()
        for bad in (events[:1],events+events, [events[0],((5,1,366,605,0x100),events[-1][1])]):
            with self.assertRaisesRegex(ValueError,'not_one_matching_button_pair'):
                witness(bad,TARGET,helper,pre,post,**MODEL)
        for bad in (None,(helper[0],helper[0]+12_000)):
            with self.assertRaisesRegex(ValueError,'click_helper_receipt_missing'):
                witness(events,TARGET,bad,pre,post,**MODEL)
        # A nearby but unrelated release timestamp does not fit the helper's envelope.
        with self.assertRaisesRegex(ValueError,'clock_and_helper_disagree'):
            witness([events[0],(PAIR[1],events[1][1]+9)],TARGET,helper,pre,post,**MODEL)
        with self.assertRaisesRegex(ValueError,'button_timestamps_reversed'):
            witness([(PAIR[0],events[1][1]),(PAIR[1],events[0][1])],TARGET,helper,pre,post,**MODEL)

    def test_model_and_wire_timestamp_are_never_inferred_from_the_reply(self):
        events,_,pre,post,_ = observations()
        with self.assertRaisesRegex(ValueError,'invalid_clock_model'):
            bounds(events[1][1],pre,post,stamp_span_ns=0,rate_error_ppm=0)
        for bad in (None,-1,wrap,True):
            with self.assertRaisesRegex(ValueError,'invalid_event_timestamp'):
                bounds(bad,pre,post,**MODEL)


if __name__ == '__main__':
    unittest.main(verbosity=2)
