#!/usr/bin/env python3
"""Exercise the extra pre-read clocks and the unchanged native query wire protocol."""

import argparse
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
PROBE = runpy.run_path(str(HERE / 'portrait_preread_sources.py'))
REPORT = runpy.run_path(str(HERE / 'portrait_preread_report.py'))
BASE_FIXTURE = runpy.run_path(str(HERE / 'test_portrait_phases.py'))
summarize = REPORT['summarize']


def added(role, name, stamp, ids):
    return f'aidoku: portrait-preread v1 {role} {name} {stamp} {ids}\n'.encode('ascii')


def log(mode='shell', session='aq2'):
    rows = BASE_FIXTURE['log'](mode=mode, session=session).splitlines(keepends=True)
    stamps = dict(zip(REPORT['PUBLISHER'], (1_030_100, 1_030_300, 1_030_500, 1_030_700,
                                           1_032_000, 1_032_200, 1_033_600, 1_033_800,
                                           1_034_950, 1_034_980, 1_035_080), strict=True))
    clocks = (1_033_900, 1_034_000, 1_034_400, 1_034_500, 1_034_820, 1_035_010, 1_035_100)
    data = []
    chain = iter(REPORT['RUST_CHAIN'])
    name = next(chain)
    for row in rows:
        if b' publisher rust_entry ' in row:
            data.extend(added('query', stage, us, '45 46') for stage, us in zip(REPORT['QUERY'], clocks, strict=True))
        if b' v1 publisher ' in row:
            stage = row.split()[4].decode('ascii')
            while name in stamps and stage != name:
                data.append(added('publisher', name, stamps[name], '42 1 44 45 46'))
                name = next(chain, None)
            if stage == name:
                name = next(chain, None)
        data.append(row)
        if b' supervisor permit_accepted ' in row:
            data.append(added('supervisor', 'pre_launch_request', '1.02' if mode == 'shell' else 1_022_500, '42 1 44 44'))
            data.append(added('wrapper', 'pre_wrapper_entry', '1.02', '45'))
            data.append(added('wrapper', 'pre_wrapper_exec', '1.03', '45'))
    return b''.join(data)


class Timeline(unittest.TestCase):
    def test_child_can_run_before_spawn_returns_and_parent_validate_before_write_returns(self):
        p = summarize(log(), 42)['pre_read']['parts_us']
        self.assertEqual(p['query_spawn_request_to_c_main'], [99, 101])
        self.assertEqual(p['query_spawn_call'], [1149, 1151])
        self.assertEqual(p['query_hello_visible_to_validated'], [0, 71])
        self.assertEqual(p['query_load_and_resolve_lipc'], [399, 401])
        self.assertEqual(p['query_open_lipc_handle'], [319, 321])
        self.assertEqual(p['query_hello_write_call'], [89, 91])
        self.assertEqual(p['qa_wrapper_body'], [0, 10_004])

    def test_native_clock_keeps_wrapper_and_elf_start_separate(self):
        report = summarize(log('native'), 42)
        self.assertEqual(report['supervisor'], 'native')
        parts = report['pre_read']['parts_us']
        self.assertEqual(parts['permit_to_launch_request'], [464, 466])
        self.assertEqual(parts['wrapper_exec_request_to_rust_main'], [0, 4])
        self.assertEqual(parts['parse_arguments'], [199, 201])
        self.assertEqual(parts['validate_initial_lease'], [199, 201])

    def test_bad_scope_clock_or_identity_are_rejected(self):
        raw = log()
        for case, before, after in (
                ('wrong wrapper PID', b'pre_wrapper_exec 1.03 45', b'pre_wrapper_exec 1.03 44'),
                ('wrong AQ2 PID', b'pre_query_main 1033900 45 46', b'pre_query_main 1033900 45 47'),
                ('wrong reader sequence', b'pre_keeper_checked 1030100 42 1', b'pre_keeper_checked 1030100 42 2'),
                ('cross-stream impossible order', b'pre_wrapper_entry 1.02', b'pre_wrapper_entry 1.01'),
                ('wrong clock', b'pre_query_load_begin 1034000', b'pre_query_load_begin 1.03'),
                ('hello not sent before validation', b'pre_query_hello_begin 1035010', b'pre_query_hello_begin 1035090'),
                ('lease completed before opening', b'pre_lease_checked 1032200', b'pre_lease_checked 1031999'),
        ):
            with self.subTest(case=case):
                self.assertEqual(raw.count(before), 1)
                with self.assertRaises(ValueError):
                    summarize(raw.replace(before, after), 42)

    def test_missing_duplicate_reordered_and_fallback_are_not_pre_read_samples(self):
        raw = log()
        row = next(item for item in raw.splitlines(keepends=True) if b'pre_query_main ' in item)
        for sample in (BASE_FIXTURE['log'](), raw.replace(row, b''), raw.replace(row, row + row),
                       raw.replace(row, b'') + row, log(session='aq1')):
            with self.assertRaises(ValueError):
                summarize(sample, 42)


def host_suite(source, work):
    overlay = work / 'overlay'
    PROBE['generate'](source, overlay)
    for path in ('packaging/kindle/launch.sh', 'packaging/tests/emulator-wrapper.sh'):
        subprocess.run(['sh', '-n', str(overlay / path)], check=True, timeout=5)
    fixture_path = source / 'packaging/tests/native_query_worker_test.py'
    fixture = runpy.run_path(str(fixture_path))
    # The original contract suite compiles its own worker, now from the overlay.
    parent = fixture['WorkerTests']
    parent.setUpClass.__func__.__globals__['SOURCE'] = overlay / 'src/native_query/worker.c'

    class TraceContract(parent):
        def test_query_trace_leaves_stdout_unchanged(self):
            baseline, _, base_events = self.run_worker(b'\x09\x01', arguments=('--startup-session',))
            observed, text, trace_events = self.with_trace(b'\x09\x01', '--startup-session')
            self.assertEqual((observed.returncode, observed.stdout, observed.stderr),
                             (baseline.returncode, baseline.stdout, baseline.stderr))
            self.assertEqual(base_events, trace_events)
            rows = [REPORT['ROW'].fullmatch(row) for row in text.splitlines()]
            self.assertTrue(all(rows))
            self.assertEqual(tuple(row[2].decode('ascii') for row in rows), REPORT['QUERY'])
            self.assertTrue(all(int(a[3]) <= int(b[3]) for a, b in zip(rows, rows[1:])))
            ids = {tuple(map(int, row[4].split())) for row in rows}
            self.assertEqual(len(ids), 1)
            (publisher, query), = ids
            self.assertEqual(publisher, os.getpid())
            self.assertNotEqual(query, publisher)

        def test_aq1_and_failed_aq2_emit_no_pre_read_rows(self):
            for opcode, command, status in ((1, '--session', 0), (0, '--startup-session', 74)):
                result, text, _ = self.with_trace(bytes([opcode]), command)
                self.assertEqual(result.returncode, status)
                self.assertEqual(text, b'')

        def with_trace(self, requests, command):
            log = self.root / 'fixture-calls.log'
            log.write_text('')
            trace = self.root / 'pre-read.log'
            trace.write_bytes(b'')
            fd = os.open(trace, os.O_APPEND | os.O_WRONLY | os.O_CLOEXEC)
            if fd != 5:
                # Preserve FD 5 if the invoking test runner had another use for it.
                try:
                    inheritance = os.get_inheritable(5)
                    saved = os.dup(5)
                except OSError:
                    saved = None
                os.dup2(fd, 5, inheritable=False)
                os.close(fd)
            else:
                saved = None
            try:
                env = dict(os.environ, QUERY_STUB_LOG=str(log), AIDOKU_PORTRAIT_PHASES='portrait-phases-v1')
                result = subprocess.run([str(self.worker), command], env=env, input=requests, capture_output=True, timeout=7)
            finally:
                if saved is not None:
                    os.dup2(saved, 5, inheritable=inheritance)
                    os.close(saved)
                else:
                    os.close(5)
            return result, trace.read_bytes(), log.read_text().splitlines()

    cases = unittest.TestSuite(unittest.defaultTestLoader.loadTestsFromTestCase(cls) for cls in (Timeline, TraceContract))
    return unittest.TextTestRunner(verbosity=2).run(cases).wasSuccessful()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path, help='Unmodified exported source')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='aidoku-preread-host-') as tmp:
        raise SystemExit(0 if host_suite(args.source.resolve(strict=True), Path(tmp)) else 1)
