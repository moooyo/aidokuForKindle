#!/usr/bin/env python3
"""Join the existing portrait probe to the owned guest's GUI birth and loading frame."""

import re
from pathlib import Path
import runpy


BASE = runpy.run_path(str(Path(__file__).with_name('portrait_phase_report.py')))
require, clock = BASE['require'], BASE['clock']
BIRTH_US = 10_000
SUBMITTED = re.compile(rb'aidoku: startup_library_submitted boottime_us=([1-9][0-9]{0,17}) '
                       rb'sequence=([1-9][0-9]{0,19}) marker=([1-9][0-9]{0,9}) '
                       rb'layout=(large|compact) library=nonempty grid=nonempty')
PHASES = (
    ('waiter_to_worker', 'waiter_birth', 'worker_birth'),
    ('worker_preparation', 'worker_birth', 'portrait_begin'),
    ('calibration_process_startup', 'portrait_begin', 'rust_entry'),
    ('calibration_and_publication', 'rust_entry', 'calibration_checked'),
    ('result_acceptance_and_reap', 'calibration_checked', 'portrait_ready'),
    ('before_display_takeover', 'portrait_ready', 'display_begin'),
    ('display_takeover', 'display_begin', 'display_ready'),
    ('launch_gui', 'display_ready', 'gui_birth'),
    ('gui_to_loading_send', 'gui_birth', 'loading_send'),
)
TOTALS = (
    ('worker_to_gui_birth', 'worker_birth', 'gui_birth'),
    ('portrait_transaction', 'portrait_begin', 'portrait_ready'),
    ('worker_to_loading_send', 'worker_birth', 'loading_send'),
    ('waiter_to_loading_send', 'waiter_birth', 'loading_send'),
    ('loading_send_to_library_send', 'loading_send', 'library_send'),
    ('waiter_to_library_send', 'waiter_birth', 'library_send'),
)


def positive(value, maximum=2**63 - 1):
    return type(value) is int and 0 < value <= maximum


def read_identity(reply):
    """Decode the live process, executable and log identity receipt."""
    row = re.fullmatch(rb'([1-9][0-9]{0,9}) ([1-9][0-9]{0,18}) ([1-9][0-9]{0,9}) ([1-9][0-9]{0,18}) '
                       rb'([1-9][0-9]{0,9}) ([1-9][0-9]{0,9}) ([1-9][0-9]{0,18}) '
                       rb'([0-9]{1,20}:[1-9][0-9]{0,19}:[1-9][0-9]{0,19}:[0-9]{1,20}:[0-9]{1,20}) '
                       rb'([0-9]{1,20}:[1-9][0-9]{0,19})\n', reply)
    require(row is not None, 'Invalid live waiter/worker/runner/GUI receipt')
    waiter, waiter_tick, worker, worker_tick, runner, gui, gui_tick = map(int, row.groups()[:7])
    require(len({waiter, worker, runner, gui}) == 4 and all(1 < p < 2**31 for p in (waiter, worker, runner, gui))
            and 0 < waiter_tick <= worker_tick <= gui_tick, 'Impossible live process identities or ordering')
    return {'waiter': waiter, 'worker': worker, 'runner': runner, 'gui': gui,
            'birth_ticks': [waiter_tick, worker_tick, gui_tick],
            'elf_stat': row[8].decode('ascii'), 'log_stat': row[9].decode('ascii')}


def summarize(raw, identity, trace, frame_checks, profile, tick_rate):
    require(type(tick_rate) is int and tick_rate == 100, 'Unqualified process-birth clock tick rate')
    require(profile in ('scribe', 'pw6') and trace['process_id'] == identity['gui']
            and trace['finished'] is True and trace['success'] is True and trace['dropped_events'] == 0,
            'GUI trace is not the owned closed launch')
    initial, fence, library = (frame_checks[k] for k in ('initial_frame', 'input_ready', 'library_frame'))
    ids = [(frame['frame_sequence'], frame['marker']) for frame in (initial, fence, library)]
    stamps = [frame['boottime_us'] for frame in (initial, fence, library)]
    require(all(positive(seq) and positive(marker, 2**32 - 1) for seq, marker in ids)
            and initial['full'] is True and ids[0] == ids[1] and ids[0][0] < ids[2][0] and ids[0][1] != ids[2][1],
            'The same initial full frame and input fence were not verified')
    require(all(positive(t) for t in stamps) and stamps[0] <= stamps[1] <= stamps[2], 'Invalid frame clocks')
    submits = [line for line in raw.split(b'\n') if line.startswith(b'aidoku: startup_library_submitted')]
    require(len(submits) == 1, 'Expected one first populated Library submission')
    m = SUBMITTED.fullmatch(submits[0])
    require(m is not None and m[4] == (b'large' if profile == 'scribe' else b'compact')
            and tuple(map(int, (m[2], m[3]))) == ids[2], 'Unbound or incorrect Library submission')
    library_send = int(m[1])
    # The checkpoint's trace is sampled after the typed log. It identifies
    # the frame; it is not interchangeable with the earlier SEND stamp.
    require(stamps[1] <= library_send <= stamps[2], 'Library SEND outside matching checkpoint bounds')

    spans = (*PHASES, *TOTALS)

    def constrain(times, where, base_ids, worker, mode, session, combined):
        require(mode == 'shell' and session == 'session_aq2' and combined and 'sensor_fixed' in times,
                'Guest did not use the fixed shell/AQ2 calibration path')
        reader, publisher, _ = base_ids['rust_entry']
        require(len({reader, publisher, *(identity[k] for k in ('waiter', 'worker', 'runner', 'gui'))}) == 6,
                'Publisher, supervisor and active GUI must be distinct processes')
        for key, tick in zip(('waiter_birth', 'worker_birth', 'gui_birth'), identity['birth_ticks'], strict=True):
            require(positive(tick, 10**14), 'Invalid birth tick')
            times[key] = [tick * BIRTH_US, (tick + 1) * BIRTH_US]
        for key, t in (('loading_send', stamps[0]), ('input_fence', stamps[1]), ('library_send', library_send)):
            times[key] = clock(str(t).encode('ascii'), False)
        chain = ('waiter_birth', 'worker_birth', 'worker_enter', 'portrait_begin', 'rust_entry',
                 'calibration_checked', 'portrait_ready', 'display_begin', 'display_ready',
                 'app_spawn_begin', 'gui_birth', 'loading_send', 'input_fence', 'library_send')
        # The runner has forked the GUI wrapper by spawn return. The child
        # can exec and draw before the runner records that return.
        return [*zip(chain, chain[1:]), ('gui_birth', 'app_spawn_returned')], spans

    sample = BASE['summarize'](raw, identity['worker'], constrain=constrain)
    bounds = sample['additional_phases_us']
    return {'adjacent_us': {key: bounds[key] for key, _, _ in PHASES},
            'envelopes_us': {key: bounds[key] for key, _, _ in TOTALS},
            'path': {'supervisor': sample['supervisor'], 'query_session': sample['query_session'],
                     'sensor_present': sample['sensor_present'], 'combined_capability': sample['combined_capability']}}


def compare(first, reopen):
    require(first['path'] == reopen['path'], 'Cannot compare changed calibration paths')
    require(all(first[k].keys() == reopen[k].keys() for k in ('adjacent_us', 'envelopes_us')),
            'Cannot compare different phase boundaries')
    return {group: {key: [a[0] - b[1], a[1] - b[0]]
                    for key, a in first[group].items() for b in (reopen[group][key],)}
            for group in ('adjacent_us', 'envelopes_us')}
