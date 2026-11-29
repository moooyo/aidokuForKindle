#!/usr/bin/env python3
"""Join allow-listed launcher and GUI marks from one closed ordinary-card visit."""

import argparse
import json
from pathlib import Path
import re
import runpy


HERE = Path(__file__).resolve().parent
GUI = runpy.run_path(str(HERE / 'gui_phase_report.py'))
P = runpy.run_path(str(HERE / 'portrait_phase_report.py'))
COARSE = runpy.run_path(str(HERE / 'launcher_coarse_report.py'))
require, clock = P['require'], P['clock']
DIAGNOSTIC = 'stock-preload-v1'
OPERATOR = 'stock-admission-preload-v1'
RESTORED = b'STOCK_PRELOAD_RESTORED'
GP = b'aidoku: stock-preload-gui v1'
PP = b'aidoku: stock-preload-publisher v1 '
LOG = b'STOCK_PRELOAD_LOG '
BIND = b'STOCK_PRELOAD_BIND '
ID = rb'([1-9][0-9]{0,9})'
READER = re.compile(rb'aidoku: stock-preload-reader v1 ' + ID + rb' 1 ' + ID)
PUBLISHER = re.compile(PP + rb'([a-z_0-9]+) ([1-9][0-9]{0,17}) ' + ID + rb' 1 ' + ID + rb' ' + ID)
BINDING = re.compile(BIND + rb'control-01 ' + ID + rb' ([1-9][0-9]{0,14}) ' + ID + rb' ' + ID)
NOTIFY = b'aidoku: Catalog notification completed.'


def intervals(raw, profile, *, waiter, worker, gui, birth_ticks, rate, release=None,
              initial=None, projection=None, submitted_frame=None):
    require(raw.endswith(b'\n') and 0 < len(raw) <= P['MAX_LOG_BYTES'] and b'\0' not in raw,
            'Invalid preload log envelope')
    require(type(rate) is int and rate == 100 and len(birth_ticks) == 3
            and all(type(t) is int and 0 < t < 10**15 for t in birth_ticks), 'Unqualified process-birth clock')
    require(len({waiter, worker, gui}) == 3 and all(type(p) is int and 1 < p < 2**31 for p in (waiter, worker, gui)),
            'Invalid waiter, worker or GUI identity')
    times = {key: [tick * 10_000, (tick + 1) * 10_000]
             for key, tick in zip(('waiter_birth', 'worker_birth', 'gui_birth'), birth_ticks, strict=True)}
    lines = raw.split(b'\n')
    where, outer, publisher = {}, [], []
    reader = pub_process = supervisor = None

    def mark(name, idx, time=None):
        require(name not in where, 'Repeated preload record')
        where[name] = idx
        if time is not None:
            times[name] = time

    for i, line in enumerate(lines):
        if line.startswith(b'aidoku: launcher-diag'):
            m = P['OUTER'].fullmatch(line)
            require(m is not None, 'Malformed outer launcher record')
            name = m[1].decode('ascii')
            mark(name, i, clock(m[2], True))
            outer.append(name)
        elif line.startswith(b'aidoku: Launcher worker started'):
            require(line == f'aidoku: Launcher worker started (pid={worker}).'.encode(), 'Wrong launcher worker')
            mark('worker_start', i)
        elif line.startswith(b'aidoku: Launcher worker exited'):
            require(line == P['STOP'], 'Unsuccessful launcher worker exit')
            mark('worker_exit', i)
        elif line.startswith(b'aidoku: Startup portrait supervisor:'):
            m = P['MODE'].fullmatch(line)
            require(m is not None, 'Unrecognized portrait supervisor')
            supervisor = m[1].decode('ascii')
            mark('supervisor', i)
        elif line.startswith(b'aidoku: stock-preload-reader'):
            m = READER.fullmatch(line)
            require(m is not None and int(m[1]) == worker, 'Wrong portrait reader owner or generation')
            reader = int(m[2])
            mark('reader', i)
        elif line.startswith(b'aidoku: stock-preload-publisher'):
            m = PUBLISHER.fullmatch(line)
            require(m is not None and int(m[3]) == worker and int(m[4]) == reader,
                    'Publisher is not bound to the launcher reader')
            process = int(m[5])
            require(pub_process is None or pub_process == process, 'Mixed portrait publishers')
            pub_process = process
            name = m[1].decode('ascii')
            mark(name, i, clock(m[2], False))
            publisher.append(name)
        elif line.startswith(GUI['LIBRARY']):
            mark('library_send', i)
        elif line.startswith(b'aidoku: stock-preload-gui'):
            require(line.startswith(GP + b' '), 'Wrong preload GUI wire version')
            mark('gui', i)
        elif line == NOTIFY:
            mark('notified', i)
        elif line.startswith(b'aidoku: gui-phase'):
            raise ValueError('Previous GUI wire is not a combined probe')

    require(tuple(outer) == P['OUTER_ORDER'], 'Incomplete or reordered outer launcher marks')
    require(len(publisher) == 5 and publisher[0] == 'rust_entry'
            and publisher[1] in ('session_aq2', 'session_aq1', 'session_legacy')
            and publisher[2] in ('sensor_present', 'sensor_fixed')
            and publisher[3:] == ['calibration_checked', 'publisher_finishing'], 'Incomplete publication marks')
    require(all(p is not None and 1 < p < 2**31 for p in (reader, pub_process))
            and len({waiter, worker, gui, reader, pub_process}) == 5, 'Portrait processes are not distinct')
    sequence = ('worker_enter', 'worker_start', 'observer_start', 'portrait_begin', 'reader',
                *publisher, 'supervisor', 'portrait_ready', 'app_spawn_begin', 'library_send', 'gui',
                *(('notified',) if release is not None else ()), 'worker_exit')
    require(all(key in where for key in sequence) and all(where[a] < where[b] for a, b in zip(sequence, sequence[1:])),
            'Marks escaped their owned launcher and GUI visit')
    require(where['app_spawn_returned'] < where['worker_exit'], 'Spawn return follows worker exit')
    receipt = lines[where['library_send']]
    gui_line = lines[where['gui']].replace(GP, b'aidoku: gui-phase v1', 1)
    require(where['gui'] == where['library_send'] + 1, 'GUI marks are not adjacent to the accepted Library frame')
    gui_report = GUI['summarize'](receipt + b'\n' + gui_line + b'\n', gui, profile,
                                  initial=initial, expected_projection=projection)
    values = GUI['read_record'](gui_line, GUI['PHASE'] + b' v1', GUI['PHASE_FIELDS'])
    send = int(values['submitted_us'])
    if submitted_frame is not None:
        require((send, int(values['sequence']), int(values['marker'])) == submitted_frame,
                'Wrong accepted Library frame in the paired receipt')
    automatic = publisher[2] == 'sensor_present'
    require(gui_report['calibration_mode'] == ('automatic' if automatic else 'fixed'), 'Publisher and GUI disagree on portrait mode')
    for key, stamp in (('gui_main', int(values['main'])), ('loading_send', int(values['loading_us'])),
                       ('input_fence', int(values['fence_us'])), ('library_send', send)):
        times[key] = [stamp, stamp + 1]

    # The publisher flushes after taking its stamps. Timestamp order is based
    # on actual process dependencies, not parent/child log arrival order.
    chain = ('waiter_birth', 'worker_birth', *outer[:5], *publisher, *outer[5:9],
             'gui_birth', 'gui_main', 'loading_send', 'input_fence', 'library_send')
    edges = (*zip(chain, chain[1:]), ('gui_birth', 'app_spawn_returned'))
    for _ in range(len(times)):
        for a, b in edges:
            times[b][0] = max(times[b][0], times[a][0])
            times[a][1] = min(times[a][1], times[b][1])
    require(all(lo < hi for lo, hi in times.values()), 'Impossible preload clock order')

    def span(a, b):
        return [max(0, times[b][0] - times[a][1]), times[b][1] - times[a][0]]

    result = {
        'calibration': {'supervisor': supervisor, 'query_session': publisher[1].removeprefix('session_'), 'automatic': automatic},
        'library_projection': gui_report['library_projection'],
        'adjacent_us': {name: span(a, b) for name, a, b in COARSE['PHASES']},
        'envelopes_us': {name: span(a, b) for name, a, b in COARSE['TOTALS']},
        'birth_to_gui_main_us': span('gui_birth', 'gui_main'),
        'gui_main_to_loading_send_us': span('gui_main', 'loading_send'),
        'loading_send_to_same_marker_fence_us': span('loading_send', 'input_fence'),
    }
    if release is not None:
        lo, hi = release
        require(type(lo) is int and type(hi) is int and 0 < lo < hi <= send <= lo + 30_000_000
                and 50_000 <= hi - lo <= 100_000 and lo < times['waiter_birth'][1], 'Stale or invalid card bracket')
        result['release_bracket_width_us'] = hi - lo
        # Do not impose release before waiter birth: the input bracket is not
        # native delivery or dispatch evidence. Keep any signed overlap.
        for key in ('waiter_birth', 'worker_birth', 'gui_birth', 'loading_send', 'library_send'):
            result['envelopes_us']['release_bracket_to_' + key] = [times[key][0] - hi, times[key][1] - lo]
    return result


def attach(raw, rows):
    require(raw.endswith(b'\n') and len(raw) <= 7 * 1024**2, 'Invalid preload wire envelope')
    lines = [line for line in raw.split(b'\n') if line.startswith(
        (b'STOCK_SAMPLE', b'STOCK_BIRTH', b'STOCK_PRELOAD', b'STOCK_GUI', b'LAUNCH_', b'GENERATION_', b'STOCK_PROGRAM'))]
    if not rows:
        require(not lines, 'Timing without a bound stock sample')
        return rows
    require(len(rows) == 1 and len(lines) == 26 and lines[-1] == RESTORED
            and lines[0].startswith(b'STOCK_SAMPLE ') and lines[1].startswith(b'STOCK_BIRTH ')
            and all(line.startswith(LOG) for line in lines[3:-1]), 'Missing or mixed stock preload records')
    m = BINDING.fullmatch(lines[2])
    require(m is not None, 'Invalid stock waiter/worker/GUI binding')
    waiter, waiter_tick, worker, gui = map(int, m.groups())
    row = rows[0]
    require(row['name'] == 'control-01', 'Wrong stock visit slot')
    row['launcher_preload'] = intervals(b'\n'.join(line[len(LOG):] for line in lines[3:-1]) + b'\n', 'scribe',
        waiter=waiter, worker=worker, gui=gui, birth_ticks=(waiter_tick, row['worker_birth_tick'], row['gui_birth_tick']),
        rate=row['clock_ticks_per_second'], release=(row['release_before_us'], row['release_after_us']),
        projection=(row['library'], row['grid']), submitted_frame=(row['library_send_us'], row['sequence'], row['marker']))
    return rows


def decode(raw, kind):
    inherited = runpy.run_path(str(HERE / 'stock_gui_report.py'))
    rows, fields = inherited['stock_evidence'](raw, kind)
    return attach(raw, rows), fields


def closed_summary(attempt, *, software_only=False):
    inherited = runpy.run_path(str(HERE / 'stock_gui_report.py'))
    require(attempt.parent == HERE and re.fullmatch(r'attempt-[0-9a-f]{16}', attempt.name), 'Foreign stock attempt')
    result = json.loads((attempt / 'result.json').read_bytes())
    release = json.loads((attempt / 'released.json').read_bytes())
    require(result['source'] == 'f3e5070577e74a29552f772491edac660ec62a53'
            and result['operator'] == OPERATOR and result['diagnostic'] == DIAGNOSTIC and result['mode'] == 'measure'
            and result['complete'] is True and result['sample_count'] == 1 and result['run_status'] == 0
            and result['original_program_and_launcher_restored'] is True and result['recovery_required'] is False
            and result['closeout'] == 'restored' and result['release'] == release and release['state'] == 'released'
            and all(release[k] is True for k in ('owner_and_token_checked', 'native_restored_and_connections_closed',
                                                'lease_directory_absent_after_release')), 'Stock visit was not independently returned')
    row, = json.loads((attempt / 'clock-records.json').read_bytes())
    stages = runpy.run_path(str(inherited['PRIVATE']('stock_templates') / 'stage_evidence.py'))
    old = runpy.run_path(str(stages['PREVIOUS'] / 'analyze-first-screen.py'))
    observer = runpy.run_path(str(old['OBSERVER']))
    shape, _ = observer['frame'](attempt / 'control-01.frame')
    samples, stats = observer['trace'](attempt / 'control-01.trace', shape)
    low, high, send = (row[k] for k in ('release_before_us', 'release_after_us', 'library_send_us'))
    require(samples[1][1] < low <= high < send < samples[-1][0], 'Framewatch does not cover this visit')
    loading = old['loading_marks'](samples, low, high, send, old['SOURCE'] / 'assets/startup', observer['XS'], observer['YS'])
    require(software_only or loading is not None, 'no_unique_loading_framebuffer_match')
    return {'source': result['source'], 'operator': OPERATOR, 'independently_returned': True,
            'ordinary_card': True, 'optical_result': False, 'native_dispatch_attributed': False,
            'launcher_preload': row['launcher_preload'], 'observer': stats,
            'loading_framebuffer_qualification_error': None if loading else 'no_unique_loading_framebuffer_match'}


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('attempt', type=Path)
    cli.add_argument('--software-only', action='store_true', help='Keep separate loading-pixel refusal; report joined software times only')
    args = cli.parse_args()
    print(json.dumps(closed_summary(args.attempt.resolve(strict=True), software_only=args.software_only), indent=2))
