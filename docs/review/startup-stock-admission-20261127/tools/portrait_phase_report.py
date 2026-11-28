#!/usr/bin/env python3
"""Bound the software phases of one closed startup portrait visit."""

import argparse
import json
from pathlib import Path
import re


MAX_LOG_BYTES = 1_048_576
SHELL_BIN_US = 10_000
ROW = re.compile(rb'aidoku: portrait-phase v1 (worker|supervisor|publisher) ([a-z0-9_]{1,36}) '
                 rb'([0-9]{1,18}(?:\.[0-9]{2})?) ([1-9][0-9]{0,9}) ([1-9][0-9]{0,19}) '
                 rb'(0|[1-9][0-9]{0,9}) ([1-9][0-9]{0,9})')
OUTER = re.compile(rb'aidoku: launcher-diag v1 ([a-z_]+) ([0-9]{1,14}\.[0-9]{2})')
START = re.compile(rb'aidoku: Launcher worker started \(pid=([1-9][0-9]{0,9})\)\.')
STOP = b'aidoku: Launcher worker exited with status 0.'
MODE = re.compile(rb'aidoku: Startup portrait supervisor: (shell|native)\.')
OUTER_ORDER = ('worker_enter', 'observer_start', 'observer_wait_begin', 'observer_ready',
               'portrait_begin', 'portrait_ready', 'display_begin', 'display_ready',
               'app_spawn_begin', 'app_spawn_returned')
WORKER = ('reader_fork_returned', 'permit_publish_begin', 'permit_publish_returned',
          'done_accepted', 'reader_cleanup_returned')
SUPERVISOR = ('permit_accepted', 'publisher_wait_returned', 'done_rename_begin')
PUBLISHER_HEAD = ('rust_entry', 'capture_begin', 'session_open_begin')
PUBLISHER_STATE = ('native_state_begin', 'power_before', 'mode_before', 'fb_before')
PUBLISHER_TAIL = ('direction_before', 'fb_after', 'direction_after', 'mode_after', 'power_after',
                  'session_closed', 'calibration_publish_begin', 'calibration_rename_begin',
                  'calibration_rename_returned', 'calibration_checked', 'publisher_finishing')


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def clock(stamp, shell):
    require((b'.' in stamp) == shell, 'Wrong clock for portrait marker source')
    if shell:
        seconds, fraction = stamp.split(b'.')
        start = (int(seconds) * 100 + int(fraction)) * SHELL_BIN_US
        return [start, start + SHELL_BIN_US]
    return [int(stamp), int(stamp) + 1]


def summarize(raw, worker_pid, *, constrain=None):
    """Use a same-boot log of a fresh, externally bound worker; not a visit attestation."""
    require(isinstance(raw, bytes) and 0 < len(raw) <= MAX_LOG_BYTES
            and raw.endswith(b'\n') and b'\0' not in raw, 'Invalid worker log')
    require(type(worker_pid) is int and 1 < worker_pid < 2**31, 'Invalid expected worker')
    times, where, outer, identities = {}, {}, [], {}
    tracks = {name: [] for name in ('worker', 'supervisor', 'publisher')}
    start = end = supervisor_notice = mode_notice_at = None

    def add(name, window):
        require(name not in times, 'Repeated portrait or launcher marker')
        times[name] = window
        where[name] = index

    for index, line in enumerate(raw.split(b'\n')):
        if line.startswith(b'aidoku: Launcher worker started'):
            match = START.fullmatch(line)
            require(start is None and match is not None and int(match[1]) == worker_pid, 'Wrong or repeated worker start')
            start = index
        elif line.startswith(b'aidoku: Launcher worker exited'):
            require(end is None and line == STOP, 'Unsuccessful or repeated worker exit')
            end = index
        elif line.startswith(b'aidoku: Startup portrait supervisor:'):
            match = MODE.fullmatch(line)
            require(supervisor_notice is None and match is not None, 'Repeated or invalid supervisor notice')
            supervisor_notice, mode_notice_at = match[1].decode('ascii'), index
        elif line.startswith(b'aidoku: launcher-diag'):
            match = OUTER.fullmatch(line)
            require(match is not None, 'Invalid launcher marker')
            name = match[1].decode('ascii')
            add(name, clock(match[2], True))
            outer.append(name)
        elif line.startswith(b'aidoku: portrait-phase'):
            match = ROW.fullmatch(line)
            require(match is not None, 'Invalid portrait marker')
            source, name = (part.decode('ascii') for part in match.groups()[:2])
            owner, sequence, reader, emitter = map(int, match.groups()[3:])
            require(owner == worker_pid and sequence == 1, 'Wrong portrait worker or first-reader sequence')
            require(1 < emitter < 2**31 and (reader == 0 or 1 < reader < 2**31), 'Invalid reader or emitter identity')
            # Select the supervisor clock from its recorded mode; validate below
            # before using this lexical clock discrimination for any interval.
            add(name, clock(match[3], b'.' in match[3]))
            identities[name] = (reader, emitter, b'.' in match[3])
            tracks[source].append(name)

    require(tuple(outer) == OUTER_ORDER and start is not None and end is not None
            and where['worker_enter'] < start < where['observer_start'] < where['app_spawn_returned'] < end,
            'Incomplete or unclosed outer startup log')
    worker, supervisor, publisher = (tuple(tracks[k]) for k in tracks)
    require(supervisor_notice in ('shell', 'native') and len(worker) == len(WORKER) + 2
            and worker[0] == 'mode_' + supervisor_notice and worker[1:-1] == WORKER
            and worker[-1] in ('reply_combined', 'reply_plain'), 'Incomplete or reordered worker stream')
    require(supervisor in (SUPERVISOR, (*SUPERVISOR, 'done_rename_returned')), 'Incomplete or reordered supervisor stream')
    sessions = set(publisher) & {'session_aq2', 'session_aq1', 'session_legacy'}
    sensors = set(publisher) & {'sensor_present', 'sensor_fixed'}
    require(len(sessions) == len(sensors) == 1, 'Missing or ambiguous query or sensor path')
    session_name, = sessions
    sensor_name, = sensors
    sleep = ('sleep_begin', 'sleep_end') if worker[-1] == 'reply_combined' else ()
    require(publisher == (*PUBLISHER_HEAD, session_name, *sleep, *PUBLISHER_STATE, sensor_name, *PUBLISHER_TAIL),
            'Incomplete, failed or reordered Rust publisher stream')
    require(session_name != 'session_aq2' or sleep, 'AQ2 without a combined capability request')
    require(where[worker[-2]] < mode_notice_at < where[worker[-1]] and
            all(where['portrait_begin'] < where[name] < where['portrait_ready'] for name in identities),
            'Portrait evidence escaped its worker transaction')
    reader, _, _ = identities[WORKER[0]]
    _, app, _ = identities[publisher[0]]
    require(len({reader, app, worker_pid}) == 3 and reader > 1, 'Publisher and supervisor identities not distinct')
    require(identities[worker[0]] == (0, worker_pid, True)
            and all(identities[k] == (reader, worker_pid, True) for k in worker[1:])
            and all(identities[k] == (reader, reader, supervisor_notice == 'shell') for k in supervisor)
            and all(identities[k] == (reader, app, False) for k in publisher), 'Mixed portrait readers or clock sources')
    # The publisher appends its timed batch before exiting; unlike its earlier
    # timestamps, its presence in this stream precedes the supervisor's wait.
    require(where['permit_accepted'] < where[publisher[0]]
            and where[publisher[-1]] < where['publisher_wait_returned'], 'Publisher log not bracketed by its supervisor')

    # Atomic rename and process exit are latent points. In particular a parent
    # can read a new file before the writer gets scheduled to log its return.
    # Cross-process log line order does not order the timestamps themselves.
    times.update({key: [times['portrait_begin'][0], times['portrait_ready'][1]] for key in
                  ('permit_visible', 'calibration_visible', 'publisher_exit', 'done_visible')})
    edges = [*zip(outer, outer[1:]), *zip(worker, worker[1:]),
             *zip(supervisor, supervisor[1:]), *zip(publisher, publisher[1:]),
             ('portrait_begin', worker[0]), (worker[0], 'permit_accepted'),
             ('permit_publish_begin', 'permit_visible'), ('permit_visible', 'permit_publish_returned'),
             ('permit_visible', 'permit_accepted'), ('permit_accepted', 'rust_entry'),
             ('calibration_rename_begin', 'calibration_visible'), ('calibration_visible', 'calibration_rename_returned'),
             ('publisher_finishing', 'publisher_exit'), ('publisher_exit', 'publisher_wait_returned'),
             ('done_rename_begin', 'done_visible'), ('done_visible', 'done_accepted'),
             (worker[-1], 'portrait_ready')]
    if 'done_rename_returned' in times:
        edges.extend((('done_visible', 'done_rename_returned'),
                      ('done_rename_returned', 'reader_cleanup_returned')))
    extra = ()
    if constrain is not None:
        more_edges, extra = constrain(times, where, identities, worker_pid, supervisor_notice, session_name, bool(sleep))
        edges.extend(more_edges)
    for _ in range(len(times)):
        for earlier, later in edges:
            a, b = times[earlier], times[later]
            b[0] = max(a[0], b[0])
            a[1] = min(a[1], b[1])
    require(all(lo < hi for lo, hi in times.values()), 'Impossible cross-process portrait clocks')

    def span(first, last):
        lo, hi = times[first], times[last]
        return [max(0, hi[0] - lo[1]), hi[1] - lo[0]]

    split = (
        ('reader_setup_and_selection', 'portrait_begin', worker[0]),
        ('launch_and_permit_publication', worker[0], 'permit_visible'),
        ('permit_to_supervisor_accept', 'permit_visible', 'permit_accepted'),
        ('supervisor_to_rust_main', 'permit_accepted', 'rust_entry'),
        ('rust_entry_to_calibration', 'rust_entry', 'capture_begin'),
        ('publisher_admission', 'capture_begin', 'session_open_begin'),
        ('query_session_open', 'session_open_begin', session_name),
        ('native_state_and_sensor', 'native_state_begin', 'power_after'),
        ('query_session_finish', 'power_after', 'session_closed'),
        ('final_lease_and_record_setup', 'session_closed', 'calibration_publish_begin'),
        ('prepare_calibration_commit', 'calibration_publish_begin', 'calibration_rename_begin'),
        ('verify_committed_calibration', 'calibration_rename_returned', 'calibration_checked'),
        ('calibration_checked_to_finishing', 'calibration_checked', 'publisher_finishing'),
        ('finishing_to_wait_return', 'publisher_finishing', 'publisher_wait_returned'),
        ('wait_return_to_done_rename', 'publisher_wait_returned', 'done_rename_begin'),
        ('done_visibility_to_acceptance', 'done_visible', 'done_accepted'),
        ('reader_retirement_and_cleanup', 'done_accepted', 'reader_cleanup_returned'),
        ('stdout_decode_and_reply', 'reader_cleanup_returned', worker[-1]),
        ('reply_to_portrait_ready', worker[-1], 'portrait_ready'),
    )
    state_names = (*PUBLISHER_STATE, sensor_name, *PUBLISHER_TAIL[:5])
    native = ('power_before', 'mode_before', 'framebuffer_before', 'sensor_observation',
              'wm_direction_before', 'framebuffer_after_and_compare', 'wm_direction_after_and_compare',
              'mode_after_and_compare', 'power_after')
    report = {
        'schema_version': 1, 'scope': 'one software portrait transaction; not input, panel or first-screen timing',
        'supervisor': supervisor_notice, 'query_session': session_name.removeprefix('session_'),
        'sensor_present': sensor_name == 'sensor_present', 'combined_capability': bool(sleep),
        'done_rename_return_seen': 'done_rename_returned' in times,
        'shell_clock_bin_us': SHELL_BIN_US, 'boottime_stamp_unit_us': 1,
        'portrait_total_us': span('portrait_begin', 'portrait_ready'),
        'launch_to_native_state_us': span('portrait_begin', 'native_state_begin'),
        'calibration_visible_to_parent_acceptance_us': span('calibration_visible', 'done_accepted'),
        'calibration_visible_to_helper_exit_us': span('calibration_visible', 'publisher_exit'),
        'helper_exit_to_done_visible_us': span('publisher_exit', 'done_visible'),
        'calibration_rename_call_us': span('calibration_rename_begin', 'calibration_rename_returned'),
        'done_rename_start_to_visibility_us': span('done_rename_begin', 'done_visible'),
        'sleep_capability_us': span(*sleep) if sleep else None,
        'phases_us': {name: span(a, b) for name, a, b in split},
        'native_operations_us': {name: span(a, b) for name, a, b in zip(native, state_names[:-1], state_names[1:], strict=True)
                                 if sensor_name == 'sensor_present' or not name.startswith('wm_direction')},
    }
    if extra:
        report['additional_phases_us'] = {name: span(a, b) for name, a, b in extra}
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('log', type=Path)
    parser.add_argument('--worker', required=True, type=int, help='Worker PID from the isolated visit record')
    args = parser.parse_args()
    try:
        with args.log.open('rb') as stream:
            print(json.dumps(summarize(stream.read(MAX_LOG_BYTES + 1), args.worker), indent=2))
    except (OSError, ValueError) as error:
        parser.error(str(error))
