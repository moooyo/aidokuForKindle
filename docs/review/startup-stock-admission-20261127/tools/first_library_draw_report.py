#!/usr/bin/env python3
"""Join the existing startup stage and draw accounting to one accepted Library frame."""

import re


STAMPS = ('fence_us', 'metadata_ready_us', 'metadata_received_us', 'fonts_ready_us',
          'fonts_received_us', 'fonts_registered_us', 'attach_enter_us', 'attach_exit_us',
          'view_enter_us', 'view_exit_us', 'scene_requested_us')
COSTS = ('render_us', 'settle_us', 'write_us', 'send_us')
COUNTERS = ('minflt', 'majflt', 'nvcsw', 'nivcsw')
FRAME = ('sequence', 'marker', 'submitted_us')


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def unsigned(token, limit=10**15 - 1, *, optional=False, positive=False):
    if optional and token == b'none':
        return None
    require(re.fullmatch(rb'0|[1-9][0-9]{0,14}', token) is not None, 'invalid_draw_number')
    n = int(token)
    require(int(positive) <= n <= limit, 'invalid_draw_number')
    return n


def record(lines, name, keys):
    prefix = b'aidoku: ' + name.encode('ascii')
    hits = [(i, line) for i, line in enumerate(lines) if line.startswith(prefix)]
    require(len(hits) == 1, f'missing_or_repeated_{name}')
    i, line = hits[0]
    tokens = line[len(prefix)+1:].split(b' ')
    require(line.startswith(prefix+b' ') and len(line) <= 1024 and len(tokens) == len(keys), f'invalid_{name}')
    fields = {}
    for key, token in zip(keys, tokens, strict=True):
        label = key.encode('ascii')+b'='
        require(token.startswith(label) and len(token) > len(label), f'invalid_{name}_field')
        fields[key] = token[len(label):]
    return i, fields


def frame_identity(fields, time_key):
    return (unsigned(fields['sequence'], positive=True),
            unsigned(fields['marker'], 2**32-1, positive=True),
            unsigned(fields[time_key], positive=True))


def summarize(raw, worker, *, projection=('empty', 'empty')):
    """Validate a scoped log. Custody and projection must be checked separately."""
    require(0 < len(raw) <= 1_048_576 and raw.endswith(b'\n'), 'invalid_draw_log_envelope')
    require(type(worker) is int and 1 < worker < 2**31, 'invalid_draw_worker')
    lines = raw.split(b'\n')[:-1]
    starts = [(i, l) for i, l in enumerate(lines) if l.startswith(b'aidoku: Launcher worker started')]
    ends = [(i, l) for i, l in enumerate(lines) if l.startswith(b'aidoku: Launcher worker exited')]
    require(len(starts) == len(ends) == 1 and starts[0][1] == f'aidoku: Launcher worker started (pid={worker}).'.encode()
            and ends[0][1] == b'aidoku: Launcher worker exited with status 0.', 'wrong_draw_worker_or_exit')
    s, submitted = record(lines, 'startup_library_submitted', ('boottime_us', 'sequence', 'marker', 'layout', 'library', 'grid'))
    a, stages = record(lines, 'startup_stage_diag', ('main_us', 'initial_us', 'submitted_us'))
    t, transition = record(lines, 'startup_transition', (*FRAME, *STAMPS, *COSTS))
    d, draw = record(lines, 'startup_draw_cpu', (*FRAME, 'wall_us', 'thread_us', *COUNTERS, 'width', 'height', 'format'))
    require(starts[0][0] < s < a < t < d < ends[0][0], 'draw_records_out_of_order')
    require(projection in (('empty', 'empty'), ('nonempty', 'nonempty')) and submitted['layout'] == b'large'
            and (submitted['library'], submitted['grid']) == tuple(p.encode('ascii') for p in projection), 'unexpected_library_projection')
    sequence, marker, end = frame_identity(submitted, 'boottime_us')
    require(frame_identity(transition, 'submitted_us') == frame_identity(draw, 'submitted_us') == (sequence, marker, end)
            and unsigned(stages['submitted_us'], positive=True) == end, 'records_are_not_from_the_same_library_frame')
    main, initial = (unsigned(stages[key], positive=True) for key in ('main_us', 'initial_us'))
    times = {key: unsigned(transition[key], positive=True) for key in STAMPS}
    fence, attach, scene = (times[key] for key in ('fence_us', 'attach_enter_us', 'scene_requested_us'))
    require(main <= initial <= fence <= attach <= times['attach_exit_us'] <= times['view_enter_us']
            <= times['view_exit_us'] <= scene <= end and end-main <= 120_000_000, 'invalid_library_stage_order')
    require(main <= times['metadata_ready_us'] <= times['metadata_received_us'] <= attach
            and main <= times['fonts_ready_us'] <= times['fonts_received_us'] <= times['fonts_registered_us'] <= attach,
            'invalid_resource_stage_order')
    costs = {key: unsigned(transition[key], 120_000_000) for key in COSTS}
    require(costs['render_us'] == unsigned(draw['wall_us'], 120_000_000) > 0, 'wrong_same_frame_draw_wall')
    remaining = end-scene-sum(costs.values())
    require(remaining >= 0, 'frame_costs_exceed_request_to_submission')
    cpu = unsigned(draw['thread_us'], 120_000_000, optional=True)
    counters = {key: unsigned(draw[key], optional=True) for key in COUNTERS}
    require(sum(v is None for v in counters.values()) in (0, len(COUNTERS)), 'partial_draw_counters')
    require((draw['width'], draw['height']) == (b'1860', b'2480') and draw['format'] in (b'gray8', b'rgb8'), 'wrong_draw_geometry')
    return {
        'private_frame': (sequence, marker, end), 'private_loading_us': initial, 'private_fence_us': fence,
        'private_scene_requested_us': scene,
        'timing': {
            'rust_main_to_loading_us': initial-main,
            'loading_to_initial_input_fence_us': fence-initial,
            'input_fence_to_scene_requested_us': scene-fence,
            'scene_requested_to_library_send_us': end-scene,
            'rust_main_to_library_send_us': end-main,
            'same_frame_cost_us': costs | {'unaccounted_us': remaining},
            'draw_thread_cpu_us': cpu,
            'draw_wall_minus_thread_cpu_us': None if cpu is None else costs['render_us']-cpu,
            'draw_counters': counters,
            'target_format': draw['format'].decode('ascii'),
        },
    }


def check_guest_frame(sample, trace, gui):
    """Reject mixed visits and mismatched native checkpoints before export."""
    require(type(gui) is int and gui > 1 and trace['process_id'] == gui and trace['success'] is True
            and trace['finished'] is True and trace['dropped_events'] == 0, 'unclosed_or_unbound_trace')
    expected = ('startup_initial_frame_submitted', 'startup_initial_input_ready', 'startup_library_frame_submitted')
    selected = [event for event in trace['events'] if event['name'] in expected]
    require(tuple(e['name'] for e in selected) == expected, 'missing_or_reordered_guest_frame')
    initial, fence, library = selected
    ids = [(e['frame_sequence'], e['marker']) for e in selected]
    seq, marker, submitted = sample['private_frame']
    require(initial['full'] is True and ids[0] == ids[1] and 0 < ids[0][0] < seq and 0 < ids[0][1] != marker
            and ids[-1] == (seq, marker), 'guest_frame_identity_mismatch')
    require(sample['private_loading_us'] <= initial['boottime_us'] <= sample['private_fence_us']
            <= fence['boottime_us'] <= sample['private_scene_requested_us'] <= submitted <= library['boottime_us'],
            'guest_frame_clock_mismatch')
    require(library['frame_cost_us'] == [sample['timing']['same_frame_cost_us'][key] for key in COSTS],
            'guest_same_frame_cost_mismatch')
    return sample['timing']
