#!/usr/bin/env python3
"""Check that missing, spilled, foreign, or truncated I/O evidence cannot pass."""

from pathlib import Path
import unittest
from unittest.mock import patch

from draw_wait_io_report import summarize
from run_draw_wait_io_control import one_run


OUTPUT = (b'aidoku-iowait-fuse-v1 42\n'
          b'sleep 241000000 242000000 0 240000000 0\n'
          b'fuse 251000000 253000000 2000000 241000000 240000000\n'
          b'verified-bytes 4096\n')
HEADER = b'# tracer: nop\n# entries-in-buffer/entries-written: 8/8   #P:2\n'
ROWS = (
    b'aidoku-iowait-42 [000] ...1 21.000000: : aidoku-iowait sleep begin',
    b'aidoku-iowait-42 [000] ...1 21.240000: : aidoku-iowait sleep end',
    b'aidoku-iowait-42 [000] ...1 21.250000: : aidoku-iowait fuse begin',
    b'aidoku-iowait-45 [001] ...1 21.252000: : aidoku-iowait fuse request',
    b'aidoku-iowait-45 [001] ...1 21.492000: : aidoku-iowait fuse reply',
    b'helper-45 [001] d.h. 21.492010: sched_stat_iowait: comm=aidoku-iowait pid=42 delay=240000000 [ns]',
    b'helper-45 [001] d.h. 21.492020: sched_blocked_reason: pid=42 iowait=1 caller=0x0',
    b'aidoku-iowait-42 [000] ...1 21.500000: : aidoku-iowait fuse end',
)
TRACE = HEADER+b'\n'.join(ROWS)+b'\n'


class IoControl(unittest.TestCase):
    def test_requires_matching_scheduler_delta_and_thread_event(self):
        report = summarize(OUTPUT, TRACE)
        fuse = report['controls']['fuse']
        self.assertEqual(report['fuse_request_to_reply_trace_us'], 240_000)
        self.assertEqual(fuse['io_trace_ns'], 240_000_000)
        self.assertEqual(fuse['io_flagged_blocks'], 1)
        self.assertEqual(fuse['render_estimates_ns']['kernel_io_wait'], [238_000_000, 240_000_000])

    def test_refuses_constant_zero_or_wrong_delta(self):
        for replacement in (b'0', b'50000000', b'240000001'):
            bad = OUTPUT.replace(b'241000000 240000000', b'241000000 '+replacement)
            with self.subTest(replacement=replacement), self.assertRaisesRegex(ValueError, 'positive_control_not_corroborated'):
                summarize(bad, TRACE)

    def test_refuses_foreign_thread_and_outside_window(self):
        for bad in (TRACE.replace(b'pid=42', b'pid=43', 1), TRACE.replace(b'iowait-42', b'iowait-43', 1),
                    TRACE.replace(b'iowait-45', b'iowait-46', 1), TRACE.replace(b'21.492010', b'21.490000'),
                    HEADER+b'\n'.join((*ROWS[:5], ROWS[7], *ROWS[5:7]))+b'\n'):
            with self.assertRaises(ValueError):
                summarize(OUTPUT, bad)

    def test_refuses_trace_loss_and_short_payload(self):
        for bad in (TRACE.replace(b'8/8', b'8/9'), TRACE[:-1], TRACE.replace(ROWS[6]+b'\n', b''),
                    TRACE.replace(b'iowait=1', b'iowait=0'), TRACE+b'LOST EVENTS\n'):
            with self.assertRaises(ValueError):
                summarize(OUTPUT, bad)
        with self.assertRaises(ValueError):
            summarize(OUTPUT.replace(b'4096', b'512'), TRACE)

    def test_preserves_twenty_ms_edge_limit(self):
        with self.assertRaisesRegex(ValueError, 'unusable_draw_scheduler_edges'):
            summarize(OUTPUT.replace(b'253000000', b'275000000'), TRACE)

    def test_requires_a_delayed_reply_from_the_same_server(self):
        bad = TRACE.replace(b'21.252000', b'21.490000')
        with self.assertRaisesRegex(ValueError, 'missing_controlled_fuse_reply_delay'):
            summarize(OUTPUT, bad)


class RunnerAdmission(unittest.TestCase):
    def test_refuses_a_used_workspace_before_launch(self):
        work = Path('/root/aidoku-io-wait.fixture1')
        with (patch.object(Path, 'is_dir', return_value=True), patch.object(Path, 'resolve', return_value=work),
              patch.object(Path, 'stat', return_value=type('Stat', (), {'st_mode': 0o700})()),
              patch.object(Path, 'exists', lambda p: p.name == 'sched_stat_iowait.format'),
              patch.object(Path, 'is_symlink', return_value=False),
              patch('run_draw_wait_io_control.qemu_command') as launch):
            with self.assertRaisesRegex(ValueError, 'io_control_workspace_already_used'):
                one_run(work)
            launch.assert_not_called()


if __name__ == '__main__':
    unittest.main(verbosity=2)
