#!/usr/bin/env python3
"""Validate the parser arm and report bounded, within-guest A/B differences."""

import argparse
import json
from pathlib import Path
import re
import runpy
from functools import partial


BASE = runpy.run_path(str(Path(__file__).with_name('portrait_phase_report.py')))
require, clock = BASE['require'], BASE['clock']
ROW = re.compile(rb'aidoku: portrait-argv v1 publisher '
                 rb'(argv_(?:begin|full|fast|fallback|reply_supported|reply_unsupported|reply_plain)) '
                 rb'([0-9]{1,18}) ([1-9][0-9]{0,9}) 1 ([1-9][0-9]{0,9}) ([1-9][0-9]{0,9})')
SCHEDULE = ('a', 'b', 'b', 'a', 'b', 'a', 'a', 'b')
METRICS = ('qa_wrapper_us', 'parser_us', 'before_first_power_us', 'whole_portrait_us', 'portrait_to_library_send_us')
WRAPPER = re.compile(rb'aidoku: portrait-preread v1 wrapper (pre_wrapper_entry|pre_wrapper_exec) '
                     rb'([0-9]{1,14}\.[0-9]{2}) ([1-9][0-9]{0,9})')
SEND = re.compile(rb'aidoku: startup_library_submitted boottime_us=([1-9][0-9]{0,17}) '
                  rb'sequence=[1-9][0-9]* marker=[1-9][0-9]* layout=(?:large|compact) library=nonempty grid=nonempty')


def extend(raw, arm, times, where, base_ids, worker, mode, session, combined):
    require(mode == 'shell' and session == 'session_aq2' and combined and 'sensor_fixed' in times,
            'Unexpected calibration path for the fixed default-shell guest cohort')
    parser = 'argv_full' if arm == 'a' else 'argv_fast'
    expected = ('argv_begin', parser, 'sleep_reply')
    seen = []
    reader, publisher, _ = base_ids['rust_entry']
    visible = None
    for i, line in enumerate(raw.split(b'\n')):
        if line.startswith(b'aidoku: portrait-preread '):
            m = WRAPPER.fullmatch(line)
            require(m is not None and int(m[3]) == publisher, 'Malformed/unbound QA wrapper mark')
            name = m[1].decode('ascii')
            require(name not in times, 'Repeated QA wrapper mark')
            times[name] = clock(m[2], True)
            where[name] = i
        if line.startswith(b'aidoku: startup_library_submitted '):
            m = SEND.fullmatch(line)
            require(m is not None and 'library_send' not in times, 'Missing or repeated populated Library SEND')
            times['library_send'] = clock(m[1], False)
            where['library_send'] = i
        if not line.startswith(b'aidoku: portrait-argv '):
            continue
        m = ROW.fullmatch(line)
        require(m is not None and tuple(map(int, m.groups()[2:])) == (worker, reader, publisher),
                'Malformed or unrelated argv timing row')
        name = m[1].decode('ascii')
        if name.startswith('argv_reply_'):
            visible = name.removeprefix('argv_reply_')
            name = 'sleep_reply'
        require(name not in times, 'Repeated argv timing row')
        times[name] = clock(m[2], False)
        where[name] = i
        seen.append(name)
    require(tuple(seen) == expected and visible in ('supported', 'unsupported'), 'Wrong parser or publication reply')
    require('library_send' in times and where['display_ready'] < where['library_send'], 'Library SEND outside display visit')
    order = ('permit_accepted', 'pre_wrapper_entry', 'pre_wrapper_exec', 'rust_entry', *expected[:2],
             'capture_begin', 'calibration_checked', 'sleep_reply', 'publisher_finishing')
    require(all(name in where for name in order) and all(where[a] < where[b] for a, b in zip(order, order[1:])),
            'Incomplete or reordered wrapper and argv marks')
    # The reply is checked against the exact bytes accepted by the launcher,
    # independently of the publisher's record of the capability result.
    replies = re.findall(rb'^aidoku: portrait-argv-reply v1 (supported|unsupported)$', raw, re.M)
    require(replies == [visible.encode('ascii')], 'Changed or missing exact supervisor reply')
    return [*zip(order, order[1:]), ('app_spawn_begin', 'library_send')], (
        ('qa_wrapper_us', 'pre_wrapper_entry', 'pre_wrapper_exec'),
        ('parser_us', 'argv_begin', parser),
        ('publisher_to_first_power_us', 'rust_entry', 'native_state_begin'),
        ('portrait_to_library_send_us', 'portrait_begin', 'library_send'),
    )


def sample(raw, worker, arm):
    require(arm in ('a', 'b'), 'Unknown parser arm')
    data = BASE['summarize'](raw, worker, constrain=partial(extend, raw, arm))
    return {
        'arm': arm, 'parser': 'clap' if arm == 'a' else 'canonical',
        'supervisor': data['supervisor'], 'query_session': data['query_session'],
        'sensor_present': data['sensor_present'],
        'capability_reply': 'supported' if b'portrait-argv-reply v1 supported\n' in raw else 'unsupported',
        **data['additional_phases_us'],
        'before_first_power_us': data['launch_to_native_state_us'],
        'whole_portrait_us': data['portrait_total_us'],
    }


def difference(a, b):
    return [a[0] - b[1], a[1] - b[0]]


def median(values):
    values = sorted(values)
    n = len(values)
    return values[n // 2] if n % 2 else (values[n // 2 - 1] + values[n // 2]) / 2


def paired(visits):
    require(len(visits) == len(SCHEDULE) and tuple(v['arm'] for v in visits) == SCHEDULE,
            'Missing or changed predeclared sequence')
    pairs = []
    for first, last in zip(visits[::2], visits[1::2], strict=True):
        a, b = (first, last) if first['arm'] == 'a' else (last, first)
        compatible = all(a.get(k) == b.get(k) for k in ('query_session', 'sensor_present', 'capability_reply'))
        if not (a['passed'] and b['passed'] and compatible):
            state = 'failed_visit' if not (a['passed'] and b['passed']) else 'changed_calibration_path'
            pairs.append({'order': first['arm'] + last['arm'], 'state': state})
            continue
        pairs.append({'order': first['arm'] + last['arm'], 'state': 'valid',
                      'savings_us': {k: difference(a[k], b[k]) for k in METRICS}})
    valid = [pair['savings_us'] for pair in pairs if pair['state'] == 'valid']
    stats = {k: {'median_savings_us': [median([p[k][j] for p in valid]) for j in (0, 1)],
                 'clear_faster': sum(p[k][0] > 0 for p in valid),
                 'clear_slower': sum(p[k][1] < 0 for p in valid)} for k in METRICS} if valid else {}
    complete = len(valid) == len(pairs)
    return {'pairs': pairs, 'valid_pairs': len(valid), 'complete': complete, 'statistics': stats,
            'screen_passed': complete and stats['whole_portrait_us']['median_savings_us'][0] >= 30_000
                             and stats['whole_portrait_us']['clear_faster'] >= 3}


if __name__ == '__main__':
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument('log', type=Path)
    args.add_argument('--worker', required=True, type=int)
    args.add_argument('--arm', required=True, choices=('a', 'b'))
    params = args.parse_args()
    try:
        with params.log.open('rb') as stream:
            print(json.dumps(sample(stream.read(BASE['MAX_LOG_BYTES'] + 1), params.worker, params.arm), indent=2))
    except (OSError, ValueError) as error:
        args.error(str(error))
