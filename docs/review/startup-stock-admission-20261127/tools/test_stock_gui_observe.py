#!/usr/bin/env python3
"""Check the read-only continuation without loading credentials or contacting a device."""

import argparse
from pathlib import Path
import runpy
import shlex
import subprocess
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
OBS = runpy.run_path(str(HERE / 'observe_stock_gui.py'))
MOCKS = r'''
fail() { printf 'refused %s\n' "$1" >&2; exit 1; }
current_boot_is() { [ "$flavor" != bad_scope ]; }
state_owned() { [ -d "$state" ]; }
close_scope() { current_boot_is && [ -d "$state" ]; }
stage_owned() { :; }
line() { case "$1" in */native) [ "$2" = stamp ] ;; */program-mount-id) [ "$2" = 75 ] ;; *) :;; esac; }
absent() { [ ! -e "$1" ]; }
regular() { [ -f "$1" ]; }
unissued_owned_tap() { [ "$flavor" != input_started ]; }
case_path() { printf '%s/out\n' "$state"; }
read_program_mount() { case "$flavor" in occupied) printf '75\n';; unexpected_mount) return 1;; *) printf 'none\n';; esac; }
no_overlay() { :; }
number() { [ "$1" = 75 ]; }
native() { if [ "$flavor" = changed_native ]; then printf 'changed\n'; else printf 'stamp\n'; fi; }
stock_navigation_view() { if [ "$flavor" = changed_pointer ]; then printf 'library 34 56\n'; else printf 'library 3 5\n'; fi; }
stock_saved_navigation() { printf 'library 3 5\n'; }
lights() { [ "$1" = compare ]; }
entry_preserved() { :; }
reference() { :; }
original_stamp() { printf 'stamp\n'; }
identity() { printf 'stamp\n'; }
installed_program_matches() { :; }
'''
EXPECTED = {
    'exact': b'absent exact exact exact exact exact unrecorded',
    'changed_native': b'absent changed unchecked unchecked unchecked exact unrecorded',
    'occupied': b'owned exact exact exact exact unchecked unrecorded',
    'unexpected_mount': b'unknown exact exact exact exact unchecked unrecorded',
    'changed_pointer': b'absent exact changed exact exact exact unrecorded',
    'bad_scope': None,
    'input_started': None,
}


def check_model(flavor, want):
    with tempfile.TemporaryDirectory(prefix='aidoku-gui-observe-fixture-') as name:
        work = Path(name)
        (work / 'out').mkdir()
        (work / 'program-mount-id').write_text('75\n')
        (work / 'native').write_text('stamp\n')

        def snapshot():
            return {p.relative_to(work): (p.stat().st_ino, p.read_bytes() if p.is_file() else None)
                    for p in work.rglob('*')}

        before = snapshot()
        tag = f'set -efu\nstate={shlex.quote(name)}; label=fixture; action=readback; kind=measure; space=0; app=fixture_app; flavor={flavor}\n'
        result = subprocess.run(['sh', '-s'], input=(tag+MOCKS).encode() + (HERE / 'stock_gui_observe.sh').read_bytes(),
                                capture_output=True, timeout=5)
        assert snapshot() == before, 'The observation changed its modeled device files'
        if want is None:
            assert result.returncode == 1 and not result.stdout and result.stderr.startswith(b'refused observe_'), result
        else:
            assert (result.returncode, result.stdout, result.stderr) == (0, b'GUI_READBACK_OBS v1 '+want+b'\n', b''), result
            assert OBS['RECEIPT'].fullmatch(result.stdout), result


class Observation(unittest.TestCase):
    def test_detach_uses_only_original_one_mount_restorer(self):
        wire = OBS['source_for_observation'](TEMPLATE.read_bytes(), detach=True)
        subprocess.run(['sh', '-n'], input=wire, check=True)
        self.assertNotIn(b'\ncase "$action" in', wire)
        self.assertNotIn(b'\nrun_slot control-01\n', wire)
        self.assertNotIn(b'\nclose_owned() (\n', wire)
        self.assertEqual(wire.count(b'\nrestore_program || fail detach_original_program_unverified\n'), 1)

    def test_exact_owned_mount_can_detach_once_and_no_other_state_can(self):
        tail = (HERE / 'stock_gui_detach.sh').read_text()
        for fault in ('none', 'mount', 'changed', 'scope', 'pointer', 'target', 'input'):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as name:
                root = Path(name)
                script = f'set -efu\nstate={shlex.quote(name)}; item=$state; fault={fault}; label=x; expected_boot=boot; match=75\n' + r'''
mount_state=owned; native_state=exact; nav_state=exact; lights_state=exact; catalog_state=exact; original=unchecked; target=unrecorded
case "$fault" in mount) mount_state=unknown;; changed) native_state=changed;; target) touch "$item/unique-tile";; esac
fail() { printf 'refused %s\n' "$1" >&2; exit 1; }
number() { [ "$1" = 75 ]; }
line() { :; }
read_program_mount() { printf '75\n'; }
close_scope() { [ "$fault" != scope ]; }
stage_owned() { :; }
unissued_owned_tap() { [ "$fault" != input ]; }
absent() { [ ! -e "$1" ]; }
stock_original() { :; }
stock_navigation_exact() { [ "$fault" != pointer ]; }
entry_preserved() { :; }
lights() { [ "$1" = compare ]; }
put() { (set -C; printf '%s\n' "$2" >"$1"); }
restore_program() { printf 'one detach\n' >>"$state/detach-log"; }
close_original() { :; }
''' + tail
                def run():
                    return subprocess.run(['sh', '-s'], input=script.encode(), capture_output=True, timeout=5)
                expected = fault == 'none'
                result = run()
                self.assertEqual(result.returncode, 0 if expected else 1, result)
                self.assertEqual((root / 'detach-log').exists(), expected, result)
                if expected:
                    self.assertEqual(result.stdout, b'GUI_PREINPUT_DETACHED v1 x boot\n')
                    self.assertNotEqual(run().returncode, 0)
                    self.assertEqual((root / 'detach-log').read_bytes(), b'one detach\n')

    def test_cut_frozen_dispatcher_before_any_action(self):
        original = TEMPLATE.read_bytes()
        source = OBS['source_for_observation'](original)
        subprocess.run(['sh', '-n'], input=source, check=True)
        self.assertNotIn(b'\ncase "$action" in', source)
        self.assertNotIn(b'\nrun_slot control-01\n', source)
        self.assertNotIn(b'\nclose_owned() (\n', source)
        self.assertTrue(source.endswith((HERE / 'stock_gui_observe.sh').read_bytes()))
        with self.assertRaises(ValueError):
            OBS['source_for_observation'](original.replace(b'stock-admission-gui-v1;', b'old-operator;', 1))

    def test_observation_receipt_is_not_a_release_or_timing_record(self):
        valid = b'GUI_READBACK_OBS v1 ' + EXPECTED['exact'] + b'\n'
        self.assertIsNotNone(OBS['RECEIPT'].fullmatch(valid))
        for value in (valid + b'AB_RESTORED\n', valid[:-1], valid.replace(b'absent', b'restored'),
                      valid.replace(b'exact', b'foreign private text')):
            self.assertIsNone(OBS['RECEIPT'].fullmatch(value))


for kind, expected in EXPECTED.items():
    setattr(Observation, 'test_private_' + kind, lambda self, k=kind, e=expected: check_model(k, e))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('measure_template', type=Path)
    TEMPLATE = parser.parse_args().measure_template.resolve(strict=True)
    unittest.main(argv=[__name__], verbosity=2)
