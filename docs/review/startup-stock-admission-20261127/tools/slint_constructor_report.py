#!/usr/bin/env python3
"""Join nested Slint timestamps to a checked v2 GUI frame without double counting."""

from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parent
PARSER = runpy.run_path(str(HERE / 'gui_phase_report.py'))
require, integer = (PARSER[k] for k in ('require', 'integer'))
PREFIX = b'aidoku: gui-constructor'
IDENTITY = ('mode', 'pid', 'sequence', 'marker', 'submitted_us')
PHASES = (
    ('backend_confirmation', 'backend_ensured'), ('allocate_root', 'root_allocated'),
    ('allocate_shared_globals', 'globals_allocated'), ('initialize_shared_globals', 'globals_initialized'),
    ('register_item_tree', 'items_registered'), ('install_root_bindings', 'root_bindings_initialized'),
    ('return_inner_component', 'inner_returned'), ('acquire_window_adapter', 'adapter_acquired'),
    ('user_init_and_focus', 'user_initialized'), ('reacquire_window_adapter', 'adapter_reacquired'),
    ('instantiate_initial_tree', 'tree_instantiated'),
)
CHAIN = ('begin', *(stage for _, stage in PHASES))
ADAPTER = ('adapter_begin', 'adapter_end')


def summarize(log, app_pid, profile, *, mode, initial, expected_projection):
    base = PARSER['summarize'](log, app_pid, profile, window_detail=True, initial=initial, expected_projection=expected_projection)
    lines = log.split(b'\n')
    index, = [i for i, line in enumerate(lines) if line.startswith(PARSER['PHASE'])]
    ctor = [i for i, line in enumerate(lines) if line.startswith(PREFIX)]
    require(ctor == [index + 1] and index + 1 < len(lines) - 1, 'Expected one complete bound constructor receipt')
    gui = PARSER['read_record'](lines[index], PARSER['PHASE'] + b' v2', PARSER['WINDOW_FIELDS'])
    require(mode in ('outer', 'detail'), 'Unknown constructor diagnostic mode')
    raw = lines[ctor[0]]
    require(len(raw) <= 2048 and raw.startswith(PREFIX + b' v1 '), 'Invalid constructor receipt envelope')
    cells = raw[len(PREFIX) + len(b' v1 '):].split(b' ')
    field_names = CHAIN + ADAPTER if mode == 'detail' else ()
    require(len(cells) == len(IDENTITY) + len(field_names), 'Wrong constructor receipt field count')
    expected = [f'{key}={gui[key]}'.encode('ascii') for key in IDENTITY[1:]]
    require(cells[:len(IDENTITY)] == [f'mode={mode}'.encode('ascii'), *expected],
            'Constructor receipt does not match the owned GUI/SEND/mode')
    stamps = {}
    for key, cell in zip(field_names, cells[len(IDENTITY):], strict=True):
        name, _, value = cell.partition(b'=')
        parts = value.split(b',')
        require(name == key.encode('ascii') and len(parts) == 3 and all(p.isascii() for p in parts),
                'Invalid or misplaced constructor timestamp tuple')
        stamps[key] = tuple(integer(p.decode('ascii')) for p in parts)
    result = {'mode': mode}
    base['slint_constructor'] = result
    if mode == 'outer':
        return base

    causal = [(stamps[k][0], stamps[k][2]) for k in CHAIN]
    require(all(before <= after for before, _, after in stamps.values())
            and all(a[1] <= b[0] for a, b in zip(causal, causal[1:])), 'Constructor wall brackets are out of sequence')
    require(integer(gui['wakeup_connected']) <= causal[0][0] and causal[-1][1] <= integer(gui['app_window_created']),
            'Constructor stamps fall outside AppWindow::new')
    activation = [(stamps[k][0], stamps[k][2]) for k in ADAPTER]
    # The adapter's initializing closure can be entered earlier than the
    # public lookup, e.g. when a global binding first needs the window.
    intervals = [(a[1], b[0]) for a, b in zip(causal, causal[1:])]
    containing = [i for i, (a, b) in enumerate(intervals) if a <= activation[0][0] <= activation[1][1] <= b]
    require(len(containing) == 1 and activation[0][1] <= activation[1][0], 'Adapter initialization is not nested in one constructor phase')
    i = containing[0]
    require(PHASES[i][0] in ('initialize_shared_globals', 'register_item_tree', 'install_root_bindings',
                              'acquire_window_adapter'), 'Unexpected adapter activation phase')
    nested_order = CHAIN[:i+1] + ADAPTER + CHAIN[i+1:]
    require(all(stamps[a][1] <= stamps[b][1] for a, b in zip(nested_order, nested_order[1:])),
            'Constructor thread CPU stamps are out of sequence')

    def span(a, b):
        start, stop = stamps[a], stamps[b]
        lower, upper = stop[0] - start[2], stop[2] - start[0]
        cpu = stop[1] - start[1]
        require(0 <= lower <= upper and 0 <= cpu <= upper, 'Constructor thread CPU exceeds enclosing wall interval')
        return {'wall_us': [lower, upper], 'thread_cpu_us': cpu}

    inside = span(CHAIN[0], CHAIN[-1])
    ctor = base['software_interval_us']
    require(inside['wall_us'][1] <= ctor['construct_app_window'] and inside['thread_cpu_us'] <= ctor['construct_app_window_thread_cpu'],
            'Generated constructor exceeds the original constructor bracket')
    result.update(
        generated=inside,
        phases={name: span(a, b) for a, (name, b) in zip(CHAIN[:-1], PHASES, strict=True)},
        adapter_initialization={'parent': PHASES[i][0], **span(*ADAPTER)},
        clock_bracket_wall_us={'sum': sum(s[2]-s[0] for s in stamps.values()), 'maximum': max(s[2]-s[0] for s in stamps.values())},
    )
    return base
