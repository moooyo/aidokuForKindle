#!/usr/bin/env python3
"""Split one qualified managed portrait visit without counting the QA wrapper as Rust startup."""

import argparse
import json
from pathlib import Path
import re
import runpy


BASE = runpy.run_path(str(Path(__file__).with_name('portrait_phase_report.py')))
require, clock = BASE['require'], BASE['clock']
PREFIX = b'aidoku: portrait-preread'
ROW = re.compile(rb'aidoku: portrait-preread v1 (supervisor|wrapper|publisher|query) (pre_[a-z_]{1,32}) '
                 rb'([0-9]{1,18}(?:\.[0-9]{2})?)((?: [1-9][0-9]{0,9}){1,5})')
SUPERVISOR = ('pre_launch_request',)
WRAPPER = ('pre_wrapper_entry', 'pre_wrapper_exec')
PUBLISHER = ('pre_keeper_checked', 'pre_arguments_parsed', 'pre_run_begin', 'pre_signals_installed',
             'pre_directory_opened', 'pre_lease_checked', 'pre_query_resolved', 'pre_query_spawn_begin',
             'pre_query_spawn_returned', 'pre_query_wait_begin', 'pre_query_hello_validated')
QUERY = ('pre_query_main', 'pre_query_load_begin', 'pre_query_load_returned', 'pre_query_handle_begin',
         'pre_query_handle_returned', 'pre_query_hello_begin', 'pre_query_hello_returned')
RUST_CHAIN = ('rust_entry', *PUBLISHER[:4], 'capture_begin', *PUBLISHER[4:6], 'session_open_begin',
              *PUBLISHER[6:], 'session_aq2', 'sleep_begin', 'sleep_end', 'native_state_begin')


def extend(raw, times, where, base_ids, worker_pid, mode, session, combined):
    require(session == 'session_aq2' and combined,
            'Pre-read trace requires a successful combined AQ2 visit; keep fallback separate')
    expected = dict(supervisor=SUPERVISOR, wrapper=WRAPPER, publisher=PUBLISHER, query=QUERY)
    tracks = {role: [] for role in expected}
    identity = {}
    for i, line in enumerate(raw.split(b'\n')):
        if not line.startswith(PREFIX):
            continue
        m = ROW.fullmatch(line)
        require(m is not None, 'Malformed pre-read timing row')
        role, name = (part.decode('ascii') for part in m.groups()[:2])
        require(name in expected[role] and name not in times, 'Unexpected or repeated pre-read timing row')
        shell = role == 'wrapper' or (role == 'supervisor' and mode == 'shell')
        times[name] = clock(m[3], shell)
        where[name] = i
        identity[name] = tuple(map(int, m[4].split()))
        tracks[role].append(name)
    require(all(tuple(tracks[k]) == markers for k, markers in expected.items()),
            'Incomplete or reordered pre-read stream')
    reader, publisher, _ = base_ids['rust_entry']
    child = identity[PUBLISHER[0]][-1]
    require(1 < child < 2**31 and child not in (worker_pid, reader, publisher)
            and identity[SUPERVISOR[0]] == (worker_pid, 1, reader, reader)
            and all(identity[k] == (publisher,) for k in WRAPPER)
            and all(identity[k] == (worker_pid, 1, reader, publisher, child) for k in PUBLISHER)
            and all(identity[k] == (publisher, child) for k in QUERY), 'Wrapper, Rust or AQ2 identity mismatch')
    launch = ('portrait_begin', 'permit_accepted', *SUPERVISOR, *WRAPPER)
    emission = (*launch, *QUERY, *RUST_CHAIN, 'portrait_ready')
    require(all(where[a] < where[b] for a, b in zip(emission, emission[1:])),
            'Pre-read rows not bracketed by the owned wrapper and the flushed publisher')

    # The AQ2 process can enter main before Command::spawn returns. The parent
    # can also validate hello before the worker records its write return. Each
    # process has an ordered clock, but neither pair of events has a fixed order.
    edges = [*zip(RUST_CHAIN, RUST_CHAIN[1:]), *zip(QUERY, QUERY[1:]),
             *zip(launch, launch[1:]), (WRAPPER[-1], RUST_CHAIN[0]),
             ('pre_query_spawn_begin', 'pre_query_main'), ('native_state_begin', 'portrait_ready'),
             ('pre_query_hello_begin', 'hello_visible'), ('hello_visible', 'pre_query_hello_returned'),
             ('hello_visible', 'pre_query_hello_validated'), ('pre_query_hello_returned', 'session_closed')]
    times['hello_visible'] = [times['pre_query_hello_begin'][0], times['pre_query_hello_returned'][1]]
    return edges, (
        ('permit_to_launch_request', 'permit_accepted', 'pre_launch_request'),
        ('launch_request_to_wrapper_entry', 'pre_launch_request', 'pre_wrapper_entry'),
        ('qa_wrapper_body', 'pre_wrapper_entry', 'pre_wrapper_exec'),
        ('wrapper_exec_request_to_rust_main', 'pre_wrapper_exec', 'rust_entry'),
        ('rust_entry_and_keeper_check', 'rust_entry', 'pre_keeper_checked'),
        ('parse_arguments', 'pre_keeper_checked', 'pre_arguments_parsed'),
        ('argument_dispatch_and_trace_setup', 'pre_arguments_parsed', 'pre_run_begin'),
        ('install_shutdown_signals', 'pre_run_begin', 'pre_signals_installed'),
        ('dispatch_to_capture', 'pre_signals_installed', 'capture_begin'),
        ('open_private_directory', 'capture_begin', 'pre_directory_opened'),
        ('validate_initial_lease', 'pre_directory_opened', 'pre_lease_checked'),
        ('check_startup_records', 'pre_lease_checked', 'session_open_begin'),
        ('resolve_query_helper', 'session_open_begin', 'pre_query_resolved'),
        ('resolve_to_query_spawn', 'pre_query_resolved', 'pre_query_spawn_begin'),
        ('query_spawn_call', 'pre_query_spawn_begin', 'pre_query_spawn_returned'),
        ('query_pipe_setup', 'pre_query_spawn_returned', 'pre_query_wait_begin'),
        ('wait_for_valid_hello', 'pre_query_wait_begin', 'pre_query_hello_validated'),
        ('query_spawn_request_to_c_main', 'pre_query_spawn_begin', 'pre_query_main'),
        ('query_c_main_to_load', 'pre_query_main', 'pre_query_load_begin'),
        ('query_load_and_resolve_lipc', 'pre_query_load_begin', 'pre_query_load_returned'),
        ('query_open_lipc_handle', 'pre_query_handle_begin', 'pre_query_handle_returned'),
        ('query_hello_write_call', 'pre_query_hello_begin', 'pre_query_hello_returned'),
        ('query_hello_visible_to_validated', 'hello_visible', 'pre_query_hello_validated'),
    )


def summarize(raw, worker_pid):
    report = BASE['summarize'](raw, worker_pid, constrain=lambda *args: extend(raw, *args))
    report['pre_read'] = {'scope': 'one instrumented QA wrapper and AQ2 session; overlapping spans, not CPU time',
                          'parts_us': report.pop('additional_phases_us')}
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('log', type=Path)
    parser.add_argument('--worker', required=True, type=int, help='Worker PID from the live isolated visit')
    args = parser.parse_args()
    try:
        with args.log.open('rb') as stream:
            print(json.dumps(summarize(stream.read(BASE['MAX_LOG_BYTES'] + 1), args.worker), indent=2))
    except (OSError, ValueError) as error:
        parser.error(str(error))
