#!/usr/bin/env python3
"""Join a GUI startup phase line to the owned process and its accepted Library SEND."""

import argparse
import json
from pathlib import Path
import re


PHASE = b'aidoku: gui-phase'
LIBRARY = b'aidoku: startup_library_submitted'
LIMIT = 2 * 1024 * 1024
STAGES = (
    'main', 'gui_admission', 'platform_begin', 'platform_ready', 'context_loaded',
    'proof_before_probe', 'framebuffer_checked', 'holding_checked', 'calibration_observed',
    'default_font_staged', 'slint_installed', 'backend_bound', 'device_policy_started',
    'backend_ready', 'window_constructed', 'bootstrap_font_registered', 'window_configured',
    'startup_preferences_read', 'loading_scene_configured', 'window_shown', 'event_loop_call',
    'ownership_accepted', 'framebuffer_opened', 'touch_opened', 'input_boundary_opened',
    'event_loop_prepared', 'loading_us', 'fence_us', 'submitted_us',
)
PREFIX = ('pid', 'mode', 'sequence', 'marker', 'submitted_us', 'loading_sequence',
          'loading_marker', 'loading_us', 'fence_us')
PHASE_FIELDS = PREFIX + STAGES[:-3]
WINDOW_STAGES = ('window_init_begin', 'wakeup_connected', 'app_window_created', 'projection_configured')
WINDOW_INDEX = STAGES.index('window_constructed')
WINDOW_TIMELINE = STAGES[:WINDOW_INDEX] + WINDOW_STAGES + STAGES[WINDOW_INDEX:]
WINDOW_FIELDS = PREFIX + WINDOW_TIMELINE[:-3] + ('app_window_cpu_us',)
WINDOW_INTERVALS = {
    'backend_ready_to_window_init': ('backend_ready', 'window_init_begin'),
    'connect_signal_wakeup': ('window_init_begin', 'wakeup_connected'),
    'construct_app_window': ('wakeup_connected', 'app_window_created'),
    'configure_initial_projection': ('app_window_created', 'projection_configured'),
    'projection_to_window_mark': ('projection_configured', 'window_constructed'),
    'backend_ready_to_window_constructed': ('backend_ready', 'window_constructed'),
}
SUMMARY = {
    'main_to_loading_send': ('main', 'loading_us'),
    'main_to_backend_install': ('main', 'platform_ready'),
    'backend_install': ('platform_ready', 'backend_ready'),
    'calibration': ('platform_ready', 'calibration_observed'),
    'calibration_record_load': ('platform_ready', 'context_loaded'),
    'calibration_pre_probe_checks': ('context_loaded', 'proof_before_probe'),
    'calibration_framebuffer': ('proof_before_probe', 'framebuffer_checked'),
    'calibration_holding_path': ('framebuffer_checked', 'holding_checked'),
    'calibration_post_probe_checks': ('holding_checked', 'calibration_observed'),
    'default_font_staging': ('calibration_observed', 'default_font_staged'),
    'slint_install_after_staging': ('default_font_staged', 'slint_installed'),
    'backend_handle_wiring': ('slint_installed', 'backend_bound'),
    'service_thread_startup': ('backend_bound', 'backend_ready'),
    'backend_to_event_loop': ('backend_ready', 'event_loop_call'),
    'loading_style_read': ('window_configured', 'startup_preferences_read'),
    'event_loop_to_loading_send': ('event_loop_call', 'loading_us'),
    'owned_framebuffer_open': ('ownership_accepted', 'framebuffer_opened'),
    'touch_discovery': ('framebuffer_opened', 'touch_opened'),
    'initial_input_epoch_setup': ('touch_opened', 'input_boundary_opened'),
    'retained_scene_and_loop_setup': ('input_boundary_opened', 'event_loop_prepared'),
    'prepared_to_loading_send': ('event_loop_prepared', 'loading_us'),
    'loading_send_to_initial_input_fence': ('loading_us', 'fence_us'),
    'initial_input_fence_to_library_send': ('fence_us', 'submitted_us'),
}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def read_record(line, prefix, fields):
    require(line.startswith(prefix + b' ') and len(line) <= 2048, 'Invalid diagnostic record envelope')
    items = line[len(prefix) + 1:].split(b' ')
    require(len(items) == len(fields), 'Wrong diagnostic field count')
    values = {}
    for key, cell in zip(fields, items, strict=True):
        left, _, value = cell.partition(b'=')
        require(left == key.encode('ascii') and re.fullmatch(rb'[A-Za-z0-9_]+', value),
                f'Invalid or misplaced field {key}')
        values[key] = value.decode('ascii')
    return values


def integer(value, maximum=2**64 - 1, *, allow_zero=False):
    pattern = r'0|[1-9][0-9]{0,19}' if allow_zero else r'[1-9][0-9]{0,19}'
    require(re.fullmatch(pattern, value) is not None, 'Expected a canonical integer')
    result = int(value)
    require(result <= maximum, 'Diagnostic number out of range')
    return result


def summarize(log, app_pid, profile, *, birth_bounds_us=None, initial=None, expected_projection=None, window_detail=False):
    require(0 < len(log) <= LIMIT, 'Invalid diagnostic log size')
    layout = {'scribe': 'large', 'pw6': 'compact'}.get(profile)
    require(layout is not None and type(app_pid) is int and app_pid > 0, 'Unknown profile or missing verified application PID')
    lines = log.split(b'\n')
    phase, library = ([i for i, line in enumerate(lines) if line.startswith(prefix)] for prefix in (PHASE, LIBRARY))
    require(len(phase) == len(library) == 1 and phase[0] == library[0] + 1
            and phase[0] < len(lines) - 1, 'Expected one complete GUI report directly after the accepted Library SEND')
    timeline, fields, version = (WINDOW_TIMELINE, WINDOW_FIELDS, b' v2') if window_detail else (STAGES, PHASE_FIELDS, b' v1')
    record = read_record(lines[phase[0]], PHASE + version, fields)
    receipt = read_record(lines[library[0]], LIBRARY, ('boottime_us', 'sequence', 'marker', 'layout', 'library', 'grid'))
    projection = receipt['library'], receipt['grid']
    require(receipt['layout'] == layout and projection in {('empty', 'empty'), ('nonempty', 'empty'), ('nonempty', 'nonempty')}
            and (expected_projection is None or projection == expected_projection), 'Wrong Library projection')
    require(record['mode'] in {'fixed', 'automatic'}, 'Unrecognized calibration mode')
    value = {key: integer(raw, allow_zero=(key == 'app_window_cpu_us')) for key, raw in record.items() if key != 'mode'}
    require(value['pid'] == app_pid, 'GUI report was not from the owned application')
    require((value['submitted_us'], value['sequence'], value['marker']) == tuple(
        integer(receipt[key]) for key in ('boottime_us', 'sequence', 'marker')), 'GUI report does not match the Library SEND')
    require(value['loading_sequence'] < value['sequence'] and value['loading_marker'] != value['marker']
            and max(value['loading_marker'], value['marker']) < 2**32, 'Wrong initial full/Library frame identity')
    if initial is not None:
        # The guest verifies the same checked fence in its independent performance trace.
        require((value['loading_sequence'], value['loading_marker']) == initial, 'Wrong initial full-frame/input fence')
    require(all(value[a] <= value[b] for a, b in zip(timeline, timeline[1:])), 'GUI phases are out of clock order')
    require(value['submitted_us'] > value['main'], 'Zero-length startup')
    definitions = SUMMARY | WINDOW_INTERVALS if window_detail else SUMMARY
    intervals = {name: value[b] - value[a] for name, (a, b) in definitions.items()}
    if window_detail:
        cpu = value['app_window_cpu_us']
        require(cpu <= intervals['construct_app_window'], 'Window thread CPU exceeds its enclosing wall interval')
        intervals['construct_app_window_thread_cpu'] = cpu
    result = {
        'calibration_mode': record['mode'],
        'library_projection': receipt['library'],
        'checked_initial_full_and_fence': True,
        'adjacent_phase_us': {f'{a}_to_{b}': value[b] - value[a] for a, b in zip(timeline, timeline[1:])},
        'software_interval_us': intervals,
    }
    if birth_bounds_us is not None:
        low, high = birth_bounds_us
        require(0 < low < high and low <= value['main'], 'Owned process birth cannot precede this GUI report on the same clock')
        result['birth_to_main_bounds_us'] = [max(0, value['main'] - high), value['main'] + 1 - low]
        result['birth_to_loading_send_bounds_us'] = [max(0, value['loading_us'] - high), value['loading_us'] + 1 - low]
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('log', type=Path)
    parser.add_argument('profile', choices=('scribe', 'pw6'))
    parser.add_argument('pid', type=int, help='PID verified by the managed visit operator')
    parser.add_argument('--birth-us', nargs=2, type=int, metavar=('LOW', 'HIGH'))
    parser.add_argument('--window-detail', action='store_true', help='Require the guest-only v2 window record')
    args = parser.parse_args()
    with args.log.open('rb') as stream:
        print(json.dumps(summarize(stream.read(LIMIT + 1), args.pid, args.profile,
                                   birth_bounds_us=args.birth_us, window_detail=args.window_detail), indent=2))
