#!/usr/bin/env python3
"""Exercise the guarded on-device exporter and host receipt join, off-device."""

import base64
import gzip
from pathlib import Path
import runpy
import subprocess
import unittest


HERE = Path(__file__).resolve().parent
P = runpy.run_path(str(HERE/'stock_draw_report.py'))
FIXTURE = runpy.run_path(str(HERE/'test_first_library_draw_report.py'))
RESTORED = P['RESTORED'].encode('ascii')


def awk(log):
    variables = dict(worker=42, stamp=1900000, sequence=4, marker=7, shelf='empty', grid='empty')
    flags = [part for k,v in variables.items() for part in ('-v', f'{k}={v}')]
    return subprocess.run(['awk', *flags, P['export_awk']()], input=log, capture_output=True, timeout=5)


def framed(leaf, slot, data):
    tag = f'STOCK_FILE {leaf} {slot} '.encode('ascii')
    return tag+b'BEGIN\n'+base64.encodebytes(gzip.compress(data))+tag+b'END\n'


def receipt(log):
    return (b'STOCK_SAMPLE control-01 850000 901000 1900000 4 7 empty empty\n'
            b'STOCK_BIRTH control-01 100 90 98\nSTOCK_DRAW_BIND control-01 42 45\n'
            + awk(log).stdout + RESTORED + b'\nAB_RESTORED measure 0123456789abcdef\n')


class StockDraw(unittest.TestCase):
    def test_only_canonical_records_can_leave_the_launcher_log(self):
        log = FIXTURE['log']()
        accepted = awk(log)
        self.assertEqual(accepted.returncode, 0, accepted)
        self.assertEqual(len(accepted.stdout.splitlines()), 6)
        self.assertNotIn(b'private fixture', accepted.stdout)
        for bad in (log+log, log.replace(b'worker started (pid=42)', b'worker started (pid=43)'),
                    log.replace(b'grid=empty', b'grid=nonempty'), log.replace(b'thread_us=97000', b'thread_us=secret'),
                    log.replace(b'width=1860', b'width=1272'), log.replace(b'fence_us=1450000', b'fence_us=none'),
                    log.replace(b'write_us=9200', b'write_us=9200 private=value')):
            rejected = awk(bad)
            self.assertNotEqual(rejected.returncode, 0)
            self.assertEqual(rejected.stdout, b'')

    def test_bound_draw_and_picture_use_the_original_stock_frame_and_birth_guards(self):
        frame = b'AFR2 1 1860 2480 0 2000000 2000001\n' + b'\xff'*(1860*2480)
        trace = b'AFW2 1 1860 2480 1 2 0 2 158\ntrace'
        raw = receipt(FIXTURE['log']()).replace(RESTORED, framed('trace','control-01',trace)
                                                + framed('library','control-01',frame) + RESTORED)
        rows, fields = P['decode'](raw, 'measure')
        row, = rows
        self.assertEqual(fields, {('trace','control-01'): trace, ('library','control-01'): frame})
        self.assertEqual(row['first_library_draw']['scene_requested_to_library_send_us'], 380000)
        self.assertEqual(row['first_library_draw']['gui_birth_to_library_send_us'], [909999, 920001])
        self.assertEqual(row['first_library_draw']['release_to_library_send_us'], [998999, 1050001])
        for bad in (raw.replace(b'STOCK_BIRTH control-01 100 90 98', b'STOCK_BIRTH control-01 100 90 101'),
                    raw.replace(b'STOCK_DRAW_BIND control-01 42 45', b'STOCK_DRAW_BIND control-01 41 45'),
                    raw.replace(b'STOCK_DRAW_BIND control-01 42 45', b'STOCK_DRAW_BIND control-01 42 42'),
                    raw.replace(b'1900000 4 7 empty empty', b'1900000 4 8 empty empty'),
                    raw.replace(b'wall_us=330000', b'wall_us=330001'), raw.replace(RESTORED,b'STOCK_GUI_PROGRAM_RESTORED'),
                    raw+framed('library','control-01',frame)):
            with self.assertRaises(ValueError):
                P['decode'](bad, 'measure')

    def test_no_input_locator_has_no_draw_wire(self):
        good = b'AB_RESTORED locator 0123456789abcdef\n'
        self.assertEqual(P['attach'](good, [], 'locator'), [])
        for bad in (b'STOCK_DRAW_BIND control-01 42 45\n', b'STOCK_DRAW_LOG data\n', b'STOCK_GUI_PHASE v1\n'):
            with self.assertRaises(ValueError):
                P['attach'](bad+good, [], 'locator')

    def test_generated_device_binds_only_the_confirmed_app_and_exports_after_exit(self):
        script = (HERE/'measure-template.sh').read_text(encoding='ascii')
        slot = script[script.index('run_slot() {'):script.index('\nno_owned_mount()')]
        markers = ('target_before_program', 'bind_program || fail program_bind', 'put "$state/tap-intent"',
                   'dispatch.sh" tap', 'remember_visit "$out"', 'capture "$out/library.frame"',
                   'stop_owned "$tuple"', 'finish_one_owned_tap', 'restore_program', 'draw_rows=')
        positions = [slot.index(text) for text in markers]
        self.assertEqual(positions, sorted(positions))
        for role in ('waiter', 'worker', 'runner', 'gui'):
            self.assertIn(f'require_traced_program "/proc/${role}/mountinfo"', script)
        self.assertNotIn('--performance-trace', script)
        self.assertNotIn('trace-launch.sh', script)
        self.assertEqual(script.count('mount -o bind '), 1)


if __name__ == '__main__':
    unittest.main(verbosity=2)
