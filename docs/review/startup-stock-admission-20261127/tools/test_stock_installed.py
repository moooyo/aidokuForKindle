#!/usr/bin/env python3
"""Exercise the unmounted plan and software observations on test-env only."""

import base64
import gzip
from pathlib import Path
import runpy
import struct
import subprocess
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
FIX = runpy.run_path(str(HERE/'test_stock_generation_recovery.py'))
PREP, RUN = FIX['PREPARE'], FIX['RUN']
REPORT = runpy.run_path(str(HERE/'stock_installed_report.py'))
OBS = REPORT['OBS']


def encoded(leaf, slot, body):
    return (f'STOCK_FILE {leaf} {slot} BEGIN\n'.encode() + base64.encodebytes(gzip.compress(body))
            + f'STOCK_FILE {leaf} {slot} END\n'.encode())


class InstalledChecks(unittest.TestCase):
    def setUp(self):
        self.measure = (HERE/'measure-template.sh').read_text(encoding='ascii')
        self.frame = b'AFR2 1 1872 4960 0 12400000 12401000\n' + b'\xff' * OBS['FRAME_BYTES']
        self.reply = (b'STOCK_INSTALLED control-01 1000000 1050000 100 118 140 210\n'
                      b'STOCK_INSTALLED_SUBMIT control-01 2500000 7 11 empty empty\n'
                      + encoded('trace', 'control-01', b'AFW2 1 1872 4960 100000 12040000 100 2 158\n')
                      + encoded('library', 'control-01', self.frame)
                      + b'STOCK_PROGRAM_IDENTICAL\nAB_RESTORED measure 0123456789abcdef\n')

    def test_device_scripts_have_no_install_overlay_or_alternate_entry(self):
        for kind in ('locator', 'measure'):
            with self.subTest(kind=kind):
                script = (HERE/f'{kind}-template.sh').read_text(encoding='ascii')
                for token in ('mount -o', '&& umount ', 'trace-launch.sh', 'trace-program.elf', '--performance-trace',
                              'touchScreenSaverTimeout', 'navigation.sh" library ', 'navigation.sh" restore '):
                    self.assertNotIn(token, script)
                self.assertEqual(script.count('input/dispatch.sh" tap '), int(kind == 'measure'))
                self.assertNotIn(' sqlite3 mount', script)
        slot = self.measure[self.measure.index('run_slot() {'):self.measure.index('\nno_owned_mount()')]
        markers = ('dispatch.sh" target', 'put "$state/tap-intent"', 'dispatch.sh" tap', 'wait "$watcher" || watch_ok=no',
                   'remember_visit "$out"', 'capture "$out/library.frame"', 'stop_owned "$tuple"',
                   'finish_one_owned_tap', 'read_sample "$worker"', 'STOCK_INSTALLED')
        positions = [slot.index(text) for text in markers]
        self.assertEqual(positions, sorted(positions))
        for who in ('waiter', 'worker', 'runner', 'gui'):
            self.assertIn(f'no_overlay "/proc/${who}/mountinfo"', self.measure)

    def log(self, *lines):
        scope = self.measure[self.measure.index('read_sample() {'):self.measure.index('emit_file() {')]
        return subprocess.run(['sh', '-ec', scope+'\nread_sample 42'], input=b'\n'.join(lines)+b'\n',
                              capture_output=True, timeout=5)

    def test_release_log_accepts_optional_send_but_needs_normal_catalog_and_exit(self):
        start = b'aidoku: Launcher worker started (pid=42).'
        submit = b'aidoku: startup_library_submitted boottime_us=2500000 sequence=7 marker=11 layout=large library=empty grid=empty'
        notify, end = b'aidoku: Catalog notification completed.', b'aidoku: Launcher worker exited with status 0.'
        for body, expected in (([], b'not_logged\n'), ([submit], b'2500000 7 11 empty empty\n')):
            run = self.log(start, *body, notify, end)
            self.assertEqual((run.returncode, run.stdout, run.stderr), (0, expected, b''))
        for lines in ((start, submit, end), (start, notify, submit, end), (start, submit, submit, notify, end),
                      (start, b'aidoku: startup_library_submitted bad_value', notify, end),
                      (start.replace(b'42', b'43'), notify, end), (start, notify, end.replace(b'0.', b'1.')),
                      (start, b'aidoku: Catalog notification unavailable', notify, end)):
            with self.subTest(lines=lines):
                self.assertNotEqual(self.log(*lines).returncode, 0)

    def test_decoder_binds_one_optional_send_to_the_captured_visit(self):
        for present in (True, False):
            raw = self.reply if present else self.reply.replace(b'2500000 7 11 empty empty', b'not_logged')
            rows, fields = REPORT['decode'](raw, 'measure')
            self.assertEqual(set(fields), {('trace', 'control-01'), ('library', 'control-01')})
            self.assertEqual(fields['library', 'control-01'], self.frame)
            row, = rows
            self.assertEqual(row['waiter_birth_tick'], 118)
            self.assertEqual(row['submission']['boottime_us'] if present else row['submission'], 2500000 if present else None)

    def test_decoder_rejects_reordered_unbound_or_malformed_rows_and_images(self):
        for raw in (self.reply[:-1], self.reply.replace(b'100 118 140 210', b'100 118 210 140'),
                    self.reply.replace(b'2500000 7 11', b'1100000 7 11'), self.reply.replace(b'empty empty', b'empty nonempty'),
                    self.reply.replace(b'STOCK_PROGRAM_IDENTICAL\n', b''),
                    self.reply.replace(b' 1050000 ', b' 1049999 '),
                    self.reply.replace(b'BEGIN\n', b'BEGIN\n*\n', 1), self.reply+b'LAUNCH_PHASE invented\n'):
            with self.subTest(prefix=raw[:90]):
                with self.assertRaises(ValueError):
                    REPORT['decode'](raw, 'measure')

    def test_locator_only_accepts_the_unarmed_frame_and_restored_receipt(self):
        raw = encoded('stock', 'locator', self.frame) + b'AB_RESTORED locator 0123456789abcdef\n'
        self.assertEqual(REPORT['decode'](raw, 'locator'), ([], {('stock', 'locator'): self.frame}))
        with self.assertRaises(ValueError):
            REPORT['decode'](b'STOCK_INSTALLED unknown\n'+raw, 'locator')

    def test_pixel_endpoint_requires_contrast_post_release_miss_and_dwell(self):
        boxes = [(40, 100, 320, 160), (600, 2290, 320, 160)]
        points = [i for box in boxes for i in OBS['indexes'](box, True)[:5]]
        stable = bytearray(b'\xff' * OBS['FRAME_BYTES'])
        for i in points:
            row, col = divmod(i, len(OBS['XS']))
            stable[OBS['YS'][row]*OBS['WIDTH']+OBS['XS'][col]] = 0
        hit, miss = OBS['sample'](stable), b'\xff' * OBS['POINTS']
        low, high = 1_000_000, 1_052_000
        scans = [(t, t+1000, hit if t >= 1_200_000 else miss) for t in range(900_000, 1_500_001, 75_000)]
        match = REPORT['checked_pixels']
        self.assertEqual(match(scans, stable, boxes, 180, low, high), [72_999, 201_001])
        for bad, reason in ((scans[:6], 'target_not_stable'), (scans[:2]+scans[4:], 'no_post_trigger_mismatch'),
                            ([(a,b,hit if a == 1_050_000 else p) for a,b,p in scans], 'early_target_match')):
            with self.assertRaisesRegex(ValueError, reason):
                match(bad, stable, boxes, 180, low, high)
        with self.assertRaisesRegex(ValueError, 'featureless_library_region'):
            match(scans, bytearray(b'\xff' * OBS['FRAME_BYTES']), boxes, 180, low, high)

    def test_trial_packet_uses_read_only_release_reference_and_has_no_live_seal(self):
        with tempfile.TemporaryDirectory(prefix='installed-packet-fixture-') as name:
            root = Path(name)
            (root/'measure-template.sh').write_text(self.measure)
            guard = struct.pack('<8s6I', b'AIDOTAP1', 150, 200, 48, 50, 2380, 90) + bytes(48*50 + 1860*90)
            (root/'fresh-artwork.guard').write_bytes(guard)
            PREP['stage'](root, 'measure', root/'fresh-artwork.guard')
            RUN['check_plan'](root, 'measure')
            roster = RUN['load'](root/'measure/roster.json')
            self.assertIn('reference/program.elf', roster)
            self.assertFalse(any(name.startswith(('bin/', 'trace-', 'diagnostic-')) for name in roster))
            self.assertFalse((root/'locator-qualified.json').exists())

    def test_foreign_overlay_after_tap_cannot_be_removed_or_claimed_restored(self):
        with tempfile.TemporaryDirectory(prefix='installed-foreign-fixture-') as name:
            root = Path(name)
            d = FIX['DeviceModel'](root, 'measure')
            (root/'skip_run_close').touch()
            d.expect('reserve', 'RESERVED')
            self.assertEqual(d.call('run').returncode, 9)
            foreign = root/'foreign_mount'
            foreign.write_text('leave this intact\n')
            d.expect('readback', 'READBACK_PENDING')
            self.assertNotEqual(d.call('close').returncode, 0)
            self.assertNotEqual(d.call('finalize').returncode, 0)
            self.assertFalse((d.state/'closed').exists())
            self.assertEqual(foreign.read_text(), 'leave this intact\n')
            self.assertEqual((root/'clicks').read_text(), 'one click\n')
            self.assertEqual(d.inputs(), [])


if __name__ == '__main__':
    unittest.main(verbosity=2)
