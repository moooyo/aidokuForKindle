#!/usr/bin/env python3
"""Bound the loading-excluded first screen from one annotated external recording."""

import argparse
from fractions import Fraction
import json
from math import ceil, floor
from pathlib import Path
import re


MAX_GAP_US = 5_000
MAX_CLIP_US = 30_000_000
STABLE_US = 100_000
MAX_RELEASE_WIDTH_US = 8_000
# Leave margin: two passing visit widths must sum to less than the target.
MAX_VISIT_WIDTH_US = 14_000
TARGET_DIFFERENCE_US = 30_000
EVENTS = ('release_marker', 'loading_on', 'loading_off', 'library')


def require(ok, message):
    if not ok:
        raise ValueError(message)


def integer(value, low, high, name):
    require(type(value) is int and low <= value <= high, f'invalid {name}')
    return value


def interval(value, low, high, name):
    require(isinstance(value, list) and len(value) == 2, f'invalid {name}')
    a, b = (integer(x, low, high, name) for x in value)
    require(a <= b, f'reversed {name}')
    return a, b


def frame_clock(probe, rate_error_ppm, padding_us):
    """Use actual presentation timestamps, not fps, DTS or a filled-in PTS."""
    streams, frames = probe.get('streams'), probe.get('frames')
    require(isinstance(streams, list) and len(streams) == 1 and isinstance(streams[0], dict),
            'select exactly one video stream')
    require(isinstance(frames, list) and 2 <= len(frames) <= 60_000, 'invalid frame count')
    base = streams[0].get('time_base')
    require(isinstance(base, str) and re.fullmatch(r'[1-9][0-9]{0,8}/[1-9][0-9]{0,8}', base), 'invalid time base')
    step = Fraction(base) * 1_000_000
    pts = []
    for frame in frames:
        require(isinstance(frame, dict), 'invalid frame record')
        pts.append(integer(frame.get('pts'), -(2**63), 2**63-1, 'frame PTS'))
    scale_error = Fraction(rate_error_ppm, 1_000_000)
    elapsed = (pts[-1]-pts[0]) * step
    require(0 < elapsed * (1+scale_error) <= MAX_CLIP_US, 'invalid clip duration')
    require(all(0 < (b-a)*step*(1+scale_error) <= MAX_GAP_US for a,b in zip(pts, pts[1:])),
            'nonmonotonic PTS or frame gap exceeds budget')
    times = [(p-pts[0]) * step for p in pts]
    return [(floor(t*(1-scale_error)-padding_us), ceil(t*(1+scale_error)+padding_us)) for t in times]


def duration(start, end):
    """Conservative difference of endpoints known to be physically ordered."""
    high = end[1]-start[0]
    require(high >= 0, 'event order is impossible')
    return max(0,end[0]-start[1]), high


def width(bounds):
    return bounds[1]-bounds[0]


def observation(clock, review):
    require(isinstance(review, dict) and set(review) == {*EVENTS, 'library_through'}, 'invalid review fields')
    indices = {name:interval(review[name],0,len(clock)-1,name) for name in EVENTS}
    for name,(before, after) in indices.items():
        require(before < after, f'missing distinct before and after frames: {name}')
    on, off, library = (indices[name] for name in ('loading_on','loading_off','library'))
    through = integer(review['library_through'],0,len(clock)-1,'library dwell frame')
    require(on[1] <= off[0] and off[0] <= library[0] and off[1] <= library[1] <= through,
            'ambiguous loading or Library order')
    require(clock[through][0]-clock[library[1]][1] >= STABLE_US, 'Library dwell not confirmed')
    # The change can fall inside an exposure or between frames. Do not treat
    # PTS as the time of the transition or discard a reviewer's uncertainty.
    return {name:(clock[a][0],clock[b][1]) for name,(a,b) in indices.items()}


def measure(probe, record):
    require(isinstance(probe, dict), 'invalid video metadata')
    require(isinstance(record, dict) and set(record) == {
        'schema','clock_rate_error_ppm','frame_padding_us','marker_minus_release_us','reviews'}, 'invalid optical record')
    integer(record['schema'],1,1,'schema')
    rate = integer(record['clock_rate_error_ppm'],0,10_000,'clock rate error')
    padding = integer(record['frame_padding_us'],0,MAX_GAP_US,'frame padding')
    delay = interval(record['marker_minus_release_us'],0,MAX_CLIP_US,'marker delay')
    reviews = record['reviews']
    require(isinstance(reviews,list) and len(reviews)==2, 'two independent reviews required')
    clock = frame_clock(probe,rate,padding)
    a,b = (observation(clock,r) for r in reviews)
    edges = {name:(min(a[name][0],b[name][0]),max(a[name][1],b[name][1])) for name in EVENTS}
    marker, on, off, library = (edges[name] for name in EVENTS)
    release = marker[0]-delay[1], marker[1]-delay[0]
    require(clock[0][1] <= release[0] <= release[1] <= on[0] and on[1] < off[0],
            'release or visible loading is not bounded inside the recording')
    # Not loading time: the time before loading and the time after it. If the
    # last loading and first usable frame share a bracket, the latter gap can
    # be anywhere from zero to the bracket width; it is not assumed to be zero.
    before, after = duration(release,on), duration(off,library)
    primary = before[0]+after[0], before[1]+after[1]
    return {
        'release_bounds_us':release,
        'release_to_library_us':duration(release,library),
        'loading_visible_us':duration(on,off),
        'first_screen_excluding_visible_loading_us':primary,
        'release_width_us':width(release),
        'visit_width_us':width(primary),
        'two_visit_width_budget_us':2*width(primary),
        'target_difference_us':TARGET_DIFFERENCE_US,
        'precision_screen_met':width(release)<=MAX_RELEASE_WIDTH_US and width(primary)<=MAX_VISIT_WIDTH_US,
        'scope':'Interval arithmetic only; does not certify the recording, release witness, or handback.',
    }


def read_record(path, limit):
    with path.open('rb') as file:
        raw = file.read(limit+1)
    require(len(raw)<=limit, 'metadata exceeds size limit')
    return json.loads(raw)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('ffprobe_json', type=Path)
    parser.add_argument('observation_json', type=Path)
    args = parser.parse_args()
    try:
        report = measure(read_record(args.ffprobe_json,8*1024**2), read_record(args.observation_json,4096))
    except (ValueError,OSError) as exc:
        parser.error(str(exc))
    print(json.dumps(report,indent=2))


if __name__ == '__main__':
    main()
