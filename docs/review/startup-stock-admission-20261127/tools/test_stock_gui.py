#!/usr/bin/env python3
"""Exercise the new app-specific custody, wire join, and sealed payload off-device."""

import base64
import gzip
import io
import os
from pathlib import Path
import re
import runpy
import shlex
import shutil
import subprocess
import tarfile
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
STOCK = runpy.run_path(str(HERE / 'stock_gui_device.py'))
PREP = runpy.run_path(str(HERE / 'prepare_stock_generation.py'))
HOST = runpy.run_path(str(HERE / 'run_stock_generation.py'))
REPORT = runpy.run_path(str(HERE / 'stock_gui_report.py'))
FIXTURE = runpy.run_path(str(HERE / 'test_gui_phases.py'))
LABEL = '0123456789abcdef'


def shell_functions(source, names):
    return '\n'.join(re.search(rf'^{name}\(\) \(\n.*?^\)$', source, re.S | re.M)[0] for name in names.split())


def invoke_awk(log, pid=45):
    return subprocess.run(['awk', '-v', f'gui={pid}', STOCK['export_awk']()], input=log,
                          capture_output=True, timeout=3)


class Wire(unittest.TestCase):
    def test_device_reply_keeps_original_geometry_and_birth_gates(self):
        def field(kind, name, data):
            token = f'STOCK_FILE {kind} {name} '.encode('ascii')
            return token + b'BEGIN\n' + base64.encodebytes(gzip.compress(data)) + token + b'END\n'

        log = FIXTURE['fixture']()
        sample = re.search(rb'boottime_us=(\d+)', log)[1]
        shape = b'AFR2 1 1860 2480 0 0 0\n' + b'\xf1' * (1860 * 2480)
        observed = b'AFW2 1 1860 2480 0 0 0 0 0\ntrace\n'
        raw = (b'STOCK_SAMPLE control-01 1 50001 ' + sample + b' 3 10 nonempty nonempty\n'
               b'STOCK_BIRTH control-01 100 8 10\nSTOCK_GUI_BIND control-01 45\n'
               + invoke_awk(log).stdout + field('trace', 'control-01', observed)
               + field('library', 'control-01', shape) + b'STOCK_GUI_PROGRAM_RESTORED\n')
        rows, fields = HOST['frame_decode'](HERE, raw, 'measure')
        self.assertEqual(len(rows), 1)
        self.assertIn('gui_startup', rows[0])
        self.assertEqual(fields, {('trace', 'control-01'): observed, ('library', 'control-01'): shape})
        for bad in (raw.replace(b'STOCK_BIRTH control-01 100 8 10', b'STOCK_BIRTH control-01 100 9 2'),
                    raw + field('library', 'control-01', shape), raw.replace(b'control-01 45', b'control-01 37')):
            with self.assertRaises(ValueError):
                HOST['frame_decode'](HERE, bad, 'measure')

    def test_exact_export_rejects_mismatched_application_and_private_text(self):
        log = FIXTURE['fixture']()
        accepted = invoke_awk(log)
        self.assertEqual(accepted.returncode, 0, accepted)
        self.assertTrue(accepted.stdout.startswith(b'STOCK_GUI_PHASE v1 pid=45 mode=automatic '))
        self.assertNotIn(b'unrelated line', accepted.stdout)
        for bad in (log.replace(b'pid=45', b'pid=46'), log + log,
                    log.replace(b' mode=automatic', b' mode=private_value'),
                    log.replace(b'main=100000', b'main=100000PAYLOAD'), log.replace(b'gui-phase v1', b'gui-phase v5')):
            with self.subTest(bad=bad[-80:]):
                result = invoke_awk(bad)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, b'')

    def test_physical_join_uses_exact_frame_and_own_birth_tick(self):
        data = FIXTURE['fixture']()
        stamp = int(re.search(rb'boottime_us=(\d+)', data)[1])
        sample = dict(name='control-01', library='nonempty', grid='nonempty', library_send_us=stamp,
                      sequence=3, marker=10, gui_birth_tick=10, clock_ticks_per_second=100)
        prefix = (f'STOCK_SAMPLE control-01 1 50001 {stamp} 3 10 nonempty nonempty\n'
                  'STOCK_BIRTH control-01 100 8 10\nSTOCK_GUI_BIND control-01 45\n').encode()
        raw = prefix + invoke_awk(data).stdout + b'STOCK_GUI_PROGRAM_RESTORED\nAB_RESTORED measure example\n'
        decoded, = REPORT['attach_gui'](raw, [dict(sample)], lambda tick, rate: [100_000, 110_000])
        self.assertEqual(decoded['gui_startup']['birth_to_loading_send_bounds_us'], [0, 2627])
        for bad in (raw.replace(b'control-01 45', b'control-01 46'), raw + invoke_awk(data).stdout,
                    raw.replace(b'STOCK_GUI_PROGRAM_RESTORED', b'STOCK_PROGRAM_IDENTICAL'),
                    raw.replace(b' marker=10 ', b' marker=11 '), raw.replace(b'STOCK_GUI_BIND', b'OLD_BIND')):
            with self.subTest(bad=bad[:170]), self.assertRaises(ValueError):
                REPORT['attach_gui'](bad, [dict(sample)], lambda tick, rate: [100_000, 110_000])

    def test_locator_cannot_contain_gui_timing(self):
        self.assertEqual(REPORT['attach_gui'](b'AB_RESTORED locator example\n', [], None), [])
        for row in (b'STOCK_GUI_BIND control-01 45\n', b'LAUNCH_PHASE worker_enter 1.00\n', b'STOCK_BIRTH\n'):
            with self.subTest(row=row), self.assertRaises(ValueError):
                REPORT['attach_gui'](row, [], None)


class Plan(unittest.TestCase):
    def test_refused_target_cannot_bind_or_send_input(self):
        source = (HERE / 'measure-template.sh').read_text()
        guard = shell_functions(source, 'target_before_program')
        start = source.index('    target_before_program\n', source.index('run_slot() {'))
        end = source.index('    "$stage/input/framewatch"', start)
        launch = source[start:end]
        for mode, reason in [('success', None), ('native', 'target_native_owner'),
                             ('tab', 'target_stock_library'), ('artwork', 'target_artwork_or_receipt'),
                             ('unexpected', 'target_readback_unverified'), ('no-receipt', 'target_readback_unverified')]:
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as name:
                root = Path(name)
                (root / 'input').mkdir()
                (root / 'input/dispatch.sh').write_text('''#!/bin/sh
[ "$1" = target ] || exit 99
case "$2" in
 success) printf '%s\\n' "$3" >"$GUI_OUT/unique-tile"; printf 'unique_library_artwork\\n';;
 native) printf 'refused tile_native_owner\\n' >&2; exit 1;;
 tab) printf 'refused selected_library\\n' >&2; exit 1;;
 artwork) printf 'private unparsed detail\\nrefused verify_tile\\n' >&2; exit 1;;
 no-receipt) printf 'unique_library_artwork\\n';;
 *) printf 'private unparsed detail\\n' >&2; exit 1;;
esac
''')
                pre = f'set -efu\nout={shlex.quote(name)}; GUI_OUT=$out; export GUI_OUT; stage=$out; label={mode}; name=control-01\n' + r'''
no_overlay() { [ ! -e "$out/bound" ]; }
fail() { printf 'AB_REFUSED %s\n' "$1" >&2; exit 1; }
line() { [ -f "$1" ] && printf '%s\n' "$2" | cmp -s - "$1"; }
bind_program() { : >"$out/bound"; }
'''
                result = subprocess.run(['sh', '-s'], input=(pre+guard+'\n'+launch).encode(), capture_output=True, timeout=5)
                self.assertEqual((root / 'bound').exists(), reason is None)
                self.assertEqual((result.returncode, result.stdout, result.stderr),
                                 (0, b'', b'') if reason is None else (1, b'', f'AB_REFUSED {reason}\n'.encode()))

    def disposable_fixture(self):
        directory = tempfile.TemporaryDirectory(prefix='stock-gui-payload-')
        self.addCleanup(directory.cleanup)
        return Path(directory.name)

    def sealed_fixture(self):
        root = self.disposable_fixture()
        self.assertFalse((HERE / 'measure').exists())
        for name in ('measure-template.sh', STOCK['SELECTED']):
            shutil.copyfile(HERE / name, root / name)
        (root / STOCK['SELECTED']).chmod(0o700)
        # Synthetic codec fixture, never a live card locator or input guard.
        import struct
        (root / 'fresh-artwork.guard').write_bytes(struct.pack('<8s6I', b'AIDOTAP1', 42, 200, 60, 80, 2380, 90)
                                                    + b'\xf1' * (60 * 80 + 1860 * 90))
        PREP['stage'](root, 'measure', root / 'fresh-artwork.guard')
        return root

    def test_mutation_surface_and_unmodified_locator(self):
        text = (HERE / 'measure-template.sh').read_text()
        self.assertEqual(text.count('mount -o bind '), 1)
        self.assertEqual(text.count('&& umount '), 1)
        self.assertIn('mount -o bind "$stage/trace-program.elf" "$app"', text)
        self.assertIn('&& umount "$app"', text)
        self.assertEqual(text.count('input/dispatch.sh" tap '), 1)
        run = text[text.index('run_slot() {'):text.index('\nno_owned_mount()')]
        self.assertLess(run.index('target_before_program'), run.index('bind_program || fail program_bind'))
        self.assertLess(run.index('bind_program || fail program_bind'), run.index('"$stage/input/framewatch" watch'))
        self.assertLess(run.index('"$stage/input/framewatch" watch'), run.index('input/dispatch.sh" tap '))
        self.assertNotIn('\nbind_program || fail program_bind\nrun_slot', text)
        self.assertIn('stock_original && inspect_owned_tap || exit 1', text)
        self.assertIn('cmp -s "/proc/$waiter/root$home/launch.sh" "$stage/reference/aidoku/launch.sh"', text)
        self.assertIn('"$(inode "$log")" = "$(inode "/proc/$gui/fd/2")"', text)
        original = PREP['private_path']('stock_templates') / 'locator/device.sh'
        self.assertEqual((HERE / 'locator-template.sh').read_bytes(), PREP['make_v4_device'](original.read_bytes(), 'locator'))

    def test_no_real_guard_from_a_synthetic_or_foreign_receipt(self):
        with self.assertRaises((ValueError, FileNotFoundError)):
            PREP['seal'](HERE, Path('/tmp/attempt-0000000000000000'))
        with self.assertRaises((ValueError, FileNotFoundError)):
            HOST['verify_locator'](HERE)
        self.assertFalse((HERE / 'measure').exists())
        self.assertFalse((HERE / 'fresh-artwork.guard').exists())

    def test_complete_plan_and_selected_bytes_are_separate_from_official(self):
        root = self.sealed_fixture()
        script, path, space = HOST['check_plan'](root, 'measure')
        with path.open('rb') as wire:
            self.assertEqual(wire.read(len(script)), script)
            with tarfile.open(fileobj=wire, mode='r|gz') as archive:
                assets = {entry.name: archive.extractfile(entry).read() for entry in archive if entry.isreg()}
        self.assertEqual(assets[STOCK['SELECTED']], (root / STOCK['SELECTED']).read_bytes())
        self.assertNotEqual(assets[STOCK['SELECTED']], assets['reference/program.elf'])
        self.assertNotIn('trace-launch.sh', assets)
        self.assertGreater(space, 131072)
        self.assertNotIn(b'card-input', assets['input/navigation.sh'])
        self.assertIn(b'timeout -s KILL 13 9<&-', assets['input/navigation.sh'])
        dispatch = assets['input/dispatch.sh']
        self.assertIn(b'put "$out/unique-tile" "$name"', dispatch)
        self.assertIn(b'times=$(probe tap) || fail tap_not_confirmed', dispatch)

    def test_preflight_refuses_equal_size_changed_selected_binary(self):
        root = self.sealed_fixture()
        script, path, _ = HOST['check_plan'](root, 'measure')
        altered = root / 'altered.framed'
        with path.open('rb') as wire, altered.open('xb') as dst:
            self.assertEqual(wire.read(len(script)), script)
            dst.write(script)
            with tarfile.open(fileobj=wire, mode='r|gz') as old, tarfile.open(fileobj=dst, mode='w:gz') as new:
                for entry in old:
                    obj = old.extractfile(entry) if entry.isreg() else None
                    if entry.name == STOCK['SELECTED']:
                        buf = obj.read()
                        obj = io.BytesIO(buf[:-1] + bytes([buf[-1] ^ 1]))
                    new.addfile(entry, obj)
        altered.replace(path)
        with self.assertRaisesRegex(ValueError, 'changed_scoped_program'):
            HOST['check_plan'](root, 'measure')


@unittest.skipUnless(os.environ.get('AIDOKU_GUI_PRIVATE_NAMESPACE'), 'requires an isolated mount namespace')
class Mount(unittest.TestCase):
    def setUp(self):
        self.assertNotEqual(os.readlink('/proc/self/ns/mnt'), os.environ['AIDOKU_GUI_PRIVATE_NAMESPACE'])
        self.assertFalse(any(' shared:' in line.split(' - ')[0] for line in Path('/proc/self/mountinfo').read_text().splitlines()))
        self.directory = tempfile.TemporaryDirectory(prefix='stock-gui-mount-')
        self.addCleanup(self.directory.cleanup)
        self.root = root = Path(self.directory.name)
        self.app, self.launch, self.state = root/'home/app/aidoku', root/'home/launch.sh', root/'state'
        self.stage = root/f'.aidoku-native-{LABEL}'
        for d in (self.app.parent, self.state, self.stage/'reference/aidoku'):
            d.mkdir(parents=True)
        self.selected = self.stage / STOCK['SELECTED']
        self.app.write_bytes(b'original executable\n')
        self.selected.write_bytes(b'app-only trace\n')
        self.launch.write_bytes(b'unchanged native launcher\n')
        for p in (self.app, self.selected, self.launch):
            p.chmod(0o700)
        self.original = self.stage/'reference/program.elf'
        self.original.write_bytes(self.app.read_bytes())
        (self.state/'armed').write_text(LABEL+'\n')
        self.functions = shell_functions((HERE/'measure-template.sh').read_text(),
            'program_mount_id program_mount_only read_program_mount bind_program require_traced_program restore_program')
        self.setup = '\n'.join(f'{key}={shlex.quote(str(value))}' for key, value in
            dict(home=self.launch.parent, app=self.app, state=self.state, stage=self.stage, label=LABEL, root=root).items())
        self.setup += r'''
absent() { [ ! -e "$1" ] && [ ! -L "$1" ]; }
regular() { [ -f "$1" ] && [ ! -L "$1" ]; }
line() { regular "$1" && printf '%s\n' "$2" | cmp -s - "$1"; }
number() { case "$1" in ''|*[!0-9]*) return 1;; esac; }
identity() { stat -c '%d:%i:%u:%g:%a:%s:%y:%z' "$1"; }
put() { (set -C; printf '%s\n' "$2" >"$1"); }
state_owned() { [ -d "$state" ]; }
stage_owned() { [ -d "$stage" ]; }
same_boot() { [ ! -e "$root/changed-boot" ]; }
stock_original() { [ ! -e "$root/non-native" ]; }
inspect_owned_tap() { [ ! -e "$root/worker-live" ]; }
installed_program_matches() { cmp -s "$app" "$stage/reference/program.elf"; }
no_overlay() { ! grep -Fq " $app " /proc/self/mountinfo; }
'''
        self.addCleanup(self.unmount)

    def unmount(self):
        if f' {self.app} ' in Path('/proc/self/mountinfo').read_text():
            subprocess.run(['umount', str(self.app)], check=True, timeout=5)

    def call(self, operation, status=0):
        result = subprocess.run(['sh', '-c', self.setup+'\n'+self.functions+'\n'+operation],
                                capture_output=True, timeout=5)
        self.assertEqual(result.returncode, status, result)
        return result.stdout

    def test_one_owned_bind_preserves_launcher_and_restores_exact_inode(self):
        inode = self.app.stat().st_ino
        self.call('bind_program')
        self.assertEqual(self.app.read_bytes(), self.selected.read_bytes())
        self.assertEqual(self.launch.read_bytes(), b'unchanged native launcher\n')
        self.call('require_traced_program /proc/self/mountinfo')
        self.call('restore_program')
        self.assertEqual(self.app.stat().st_ino, inode)
        self.assertEqual(self.app.read_bytes(), self.original.read_bytes())
        self.call('restore_program')

    def test_selected_exec_has_target_identity_in_the_live_process(self):
        self.selected.write_bytes(Path('/bin/sleep').read_bytes())
        self.call('bind_program')
        with subprocess.Popen([self.app, '5']) as app:
            try:
                exe = Path(f'/proc/{app.pid}/exe')
                self.assertEqual(exe.readlink(), self.app)
                self.assertTrue(exe.samefile(self.selected))
                self.call(f'require_traced_program /proc/{app.pid}/mountinfo')
            finally:
                app.terminate()
                app.wait(timeout=3)
        self.call('restore_program')
        self.assertEqual(self.app.read_bytes(), self.original.read_bytes())

    def test_owned_bind_without_published_id_can_be_recovered_not_timed(self):
        self.call('bind_program && rm "$state/program-mount-id"')
        self.call('require_traced_program /proc/self/mountinfo', 1)
        self.call('restore_program')
        self.assertEqual(self.app.read_bytes(), self.original.read_bytes())

    def test_refuse_restore_while_bound_process_may_still_run(self):
        self.call('bind_program && touch "$root/worker-live"')
        self.call('restore_program', 1)
        self.assertEqual(self.app.read_bytes(), self.selected.read_bytes())
        self.call('rm "$root/worker-live" && restore_program')

    def test_foreign_mount_without_intent_is_never_detached(self):
        self.call('mount --bind "$stage/reference/program.elf" "$app"')
        self.call('restore_program', 1)
        self.call('bind_program', 1)
        self.assertIn(f' {self.app} ', Path('/proc/self/mountinfo').read_text())

    def test_changed_boot_mount_id_or_source_identity_is_not_owned(self):
        self.call('bind_program && touch "$root/changed-boot"')
        self.call('restore_program', 1)
        self.call('rm "$root/changed-boot"; cp "$state/program-mount-id" "$state/correct-id"; '
                  'printf "999999999\n" >"$state/program-mount-id"; restore_program', 1)
        self.call('cp "$state/correct-id" "$state/program-mount-id"; '
                  'printf "foreign bytes\n" >>"$stage/trace-program.elf"; restore_program', 1)
        self.assertIn(f' {self.app} ', Path('/proc/self/mountinfo').read_text())


if __name__ == '__main__':
    unittest.main(verbosity=2)
