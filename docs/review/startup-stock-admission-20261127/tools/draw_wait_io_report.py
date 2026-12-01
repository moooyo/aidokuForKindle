#!/usr/bin/env python3
"""Join a delayed page reply to that thread's independent sched trace."""

from pathlib import Path
import re
import runpy


WAIT = runpy.run_path(str(Path(__file__).with_name('draw_wait_study.py')))
require = WAIT['require']
number = WAIT['DRAW']['unsigned']
FIXTURE_BYTES = 4096
TRACE_LIMIT = 128 * 1024
WINDOWS = (b'sleep begin', b'sleep end', b'fuse begin', b'fuse request', b'fuse reply', b'fuse end')
EVENT = re.compile(rb'\s*.*-([0-9]+)\s+(?:\([^)]*\)\s+)?\[[0-9]+\].*?\b([0-9]+)\.([0-9]{6}): ([a-z_]*): (.*)')


def trace_events(raw, pid):
    require(0 < len(raw) < TRACE_LIMIT and raw.endswith(b'\n'), 'invalid_io_trace_envelope')
    counts = re.findall(rb'^# entries-in-buffer/entries-written: ([0-9]+)/([0-9]+)\b', raw, re.M)
    require(len(counts) == 1 and counts[0][0] == counts[0][1] and b'LOST EVENTS' not in raw,
            'lost_or_unaccounted_io_trace_events')
    windows, active, seen, stamps = [], None, 0, {}
    reasons, delay_events = [], []
    phases = {name: {'io_flagged_blocks': 0, 'io_trace_events': 0, 'io_trace_ns': 0} for name in ('sleep', 'fuse')}
    for line in raw.split(b'\n'):
        if not line.strip() or line.startswith(b'#'):
            continue
        seen += 1
        row = EVENT.fullmatch(line)
        require(row is not None, 'invalid_io_trace_event')
        context, seconds, micros, event, payload = row.groups()
        stamp = int(seconds)*1_000_000 + int(micros)
        if event in (b'', b'tracing_mark_write'):
            prefix = b'aidoku-iowait '
            require(payload.startswith(prefix), 'foreign_io_trace_marker')
            mark = payload[len(prefix):]
            require(len(windows) < len(WINDOWS) and mark == WINDOWS[len(windows)], 'misordered_io_trace_window')
            server = mark in (b'fuse request', b'fuse reply')
            require((int(context) != pid if server else int(context) == pid) and int(context) > 0,
                    'wrong_io_trace_marker_thread')
            if mark == b'fuse request':
                server_pid = context
            elif mark == b'fuse reply':
                require(context == server_pid, 'mixed_fuse_control_threads')
            windows.append(mark)
            stamps[mark] = stamp
            if mark.endswith(b' begin'):
                active = mark.split()[0].decode('ascii')
            if mark.endswith(b' end'):
                active = None
        elif event == b'sched_stat_iowait':
            fields = re.fullmatch(rb'comm=aidoku-iowait\s+pid=([0-9]+) delay=([0-9]+)\s+\[ns\]', payload)
            require(fields is not None and int(fields[1]) == pid and active in phases, 'unbound_io_wait_event')
            phases[active]['io_trace_events'] += 1
            phases[active]['io_trace_ns'] += number(fields[2], WAIT['MAX_NS'])
            delay_events.append(stamp)
        elif event == b'sched_blocked_reason':
            fields = re.fullmatch(rb'pid=([0-9]+) iowait=([01]) caller=.+', payload)
            require(fields is not None and int(fields[1]) == pid, 'unbound_io_block_event')
            if fields[2] == b'1':
                require(active in phases, 'io_block_outside_control')
                phases[active]['io_flagged_blocks'] += 1
                reasons.append(stamp)
        else:
            raise ValueError('unexpected_io_trace_event')
    require(tuple(windows) == WINDOWS and seen == int(counts[0][0]), 'incomplete_io_trace')
    require(all(stamps[a] <= stamps[b] for a, b in zip(WINDOWS, WINDOWS[1:])), 'backward_io_trace_markers')
    require(all(stamps[b'fuse reply'] <= t <= stamps[b'fuse end'] for t in reasons+delay_events), 'io_wakeup_outside_fuse_reply')
    held = stamps[b'fuse reply']-stamps[b'fuse request']
    require(220_000 <= held <= 1_500_000, 'missing_controlled_fuse_reply_delay')
    return phases, held


def summarize(output, trace):
    require(0 < len(output) < 1024 and output.endswith(b'\n'), 'invalid_io_control_envelope')
    rows = output.split(b'\n')[:-1]
    require(len(rows) == 4, 'incomplete_io_control')
    pid = re.fullmatch(rb'aidoku-iowait-fuse-v1 ([1-9][0-9]{0,9})', rows[0])
    require(pid is not None and rows[3] == b'verified-bytes 4096', 'unverified_io_control_identity_or_data')
    phases, held = trace_events(trace, number(pid[1], 2**31-1, positive=True))
    result = {}
    for label, row in zip(('sleep', 'fuse'), rows[1:3], strict=True):
        case, *parts = row.split(b' ')
        require(case == label.encode('ascii') and len(parts) == 5, 'wrong_io_control_row')
        wall, *sample = (number(v, WAIT['MAX_NS']) for v in parts)
        require(235_000_000 <= wall <= 3_000_000_000, 'invalid_io_control_wall')
        result[label] = WAIT['intervals'](wall, *sample) | phases[label] | {'wall_ns': wall}
    calm, positive = result['sleep'], result['fuse']
    require(calm['io_flagged_blocks'] == calm['io_trace_events'] == calm['scheduler_deltas_ns']['io_ns'] == 0
            and calm['render_estimates_ns']['cfs_accounted_sleep'][0] >= 180_000_000,
            'timed_sleep_is_not_a_valid_io_negative_control')
    require(0 < positive['io_trace_events'] == positive['io_flagged_blocks']
            and positive['io_trace_ns'] == positive['scheduler_deltas_ns']['io_ns']
            and positive['render_estimates_ns']['kernel_io_wait'][0] >= 50_000_000,
            'io_wait_positive_control_not_corroborated')
    return {'verified_file_bytes': FIXTURE_BYTES, 'fuse_request_to_reply_trace_us': held, 'controls': result}
