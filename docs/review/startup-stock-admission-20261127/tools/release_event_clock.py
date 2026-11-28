#!/usr/bin/env python3
"""Conservative mapping of X event milliseconds to a reference clock, for bench use."""

from typing import NamedTuple


TICK_NS = 1_000_000
WRAP = 1 << 32
MAX_PROBE_NS = 5_000_000
MAX_WINDOW_NS = 5_000_000_000


class Probe(NamedTuple):
    counter_ms: int
    sent_ns: int
    received_ns: int


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def event_bounds(event_ms, before, after, *, stamp_span_ns, rate_error_ppm):
    """Use enclosing request/reply times, conditional on the supplied clock model.

    At either kind of observation, the continuous server clock is assumed to
    lie in [stamp * TICK_NS, stamp * TICK_NS + stamp_span_ns]. The span includes
    millisecond rounding and any age of the sampled timestamp. Over this short
    witness, reference elapsed time differs from continuous server elapsed
    time by at most rate_error_ppm of the latter. This function does not
    establish those assumptions or infer them from an apparently good fit.
    """
    require(type(event_ms) is int and 0 <= event_ms < WRAP, 'invalid_event_timestamp')
    require(type(stamp_span_ns) is int and TICK_NS <= stamp_span_ns <= 10*TICK_NS
            and type(rate_error_ppm) is int and 0 <= rate_error_ppm <= 10_000, 'invalid_clock_model')
    require(2 <= len(before) <= 8 and 2 <= len(after) <= 8, 'missing_clock_probes')
    probes = (*before, *after)
    require(all(type(p) is Probe and all(type(value) is int for value in p)
                and 0 <= p.counter_ms < (1 << 63) and 0 < p.sent_ns <= p.received_ns for p in probes),
            'invalid_clock_probe')
    require(all(p.received_ns-p.sent_ns <= MAX_PROBE_NS for p in probes), 'clock_probe_too_slow')
    require(all(a.received_ns <= b.sent_ns and a.counter_ms <= b.counter_ms for a,b in zip(probes,probes[1:])),
            'clock_probe_order_changed')
    require(probes[-1].received_ns-probes[0].sent_ns <= MAX_WINDOW_NS
            and 0 < probes[-1].counter_ms-probes[0].counter_ms <= MAX_WINDOW_NS//TICK_NS,
            'clock_span_unverified')

    def delta_range(ticks):
        delta = ticks*TICK_NS
        drift = ((abs(delta)+stamp_span_ns)*rate_error_ppm + 999_999)//1_000_000
        slack = stamp_span_ns+drift
        return delta-slack, delta+slack

    # Consecutive probes alone can miss an accumulated clock/suspend step.
    for i,a in enumerate(probes):
        for b in probes[i+1:]:
            low,high = delta_range(b.counter_ms-a.counter_ms)
            require(a.sent_ns+low <= b.received_ns and b.sent_ns <= a.received_ns+high, 'clock_probes_disagree')

    # Lift the 32-bit wire timestamp into the one epoch consistent with these
    # nearby 64-bit SERVERTIME reads. A wrap inside the visit is fine.
    first,last = before[-1].counter_ms,after[0].counter_ms
    tick = first+(event_ms-first)%WRAP
    require(tick <= last, 'event_outside_clock_probes')
    bands = []
    for anchor in probes:
        low,high = delta_range(tick-anchor.counter_ms)
        bands.append((anchor.sent_ns+low,anchor.received_ns+high))
    lower,upper = max(a for a,_ in bands),min(b for _,b in bands)
    require(lower <= upper and lower <= after[0].sent_ns and before[-1].received_ns <= upper,
            'clock_brackets_disagree')
    # No clipping to helper start/end times; those are independent cross-checks.
    return lower,upper


def witnessed_pair(events, target, helper, before, after, *, stamp_span_ns, rate_error_ppm):
    """Bind exactly one matched core press/release pair and its original helper receipt."""
    col,row = target
    require(len(events) == 2 and [tuple(e[0]) for e in events] == [(4,1,col,row,0),(5,1,col,row,0x100)],
            'not_one_matching_button_pair')
    require(isinstance(helper,tuple) and len(helper) == 2 and all(type(p) is int for p in helper)
            and 0 < helper[0] and 50_000 <= helper[1]-helper[0] <= 100_000, 'click_helper_receipt_missing')
    start,end = helper[0]*1000,(helper[1]+1)*1000  # The paired ARM helper truncates boot-clock readings to us.
    model = {'stamp_span_ns':stamp_span_ns, 'rate_error_ppm':rate_error_ppm}
    press,release = [event_bounds(event_ms,before,after,**model) for _,event_ms in events]
    require(before[-1].received_ns <= start and end <= after[0].sent_ns
            and all(a <= end and start <= b for a,b in (press,release)), 'clock_and_helper_disagree')
    require(0 < (events[1][1]-events[0][1])%WRAP <= MAX_WINDOW_NS//TICK_NS, 'button_timestamps_reversed')
    return release
