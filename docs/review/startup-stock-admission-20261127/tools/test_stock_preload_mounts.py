#!/usr/bin/env python3
"""Exercise the two-file custody transaction with real isolated Linux binds."""

import os
from pathlib import Path
import shlex
import subprocess
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
LABEL = '0123456789abcdef'


class PairedMount(unittest.TestCase):
    def setUp(self):
        parent = os.environ.get('AIDOKU_PRELOAD_HOST_MOUNT_NS')
        self.assertTrue(parent, 'Run only in an explicitly isolated mount namespace on test-env')
        self.assertNotEqual(os.readlink('/proc/self/ns/mnt'), parent)
        self.assertFalse(any(' shared:' in line.split(' - ', 1)[0] for line in Path('/proc/self/mountinfo').read_text().splitlines()))
        temporary = tempfile.TemporaryDirectory(prefix='preload-binds-')
        self.addCleanup(temporary.cleanup)
        self.root = root = Path(temporary.name)
        self.home = home = root / 'media/aidoku'
        self.stage = stage = root / f'media/.aidoku-native-{LABEL}'
        self.state = state = root / 'state'
        self.app, self.launcher = home / 'app/aidoku', home / 'launch.sh'
        self.extra = home / 'app/unrelated'
        for path in (self.app.parent, stage / 'reference/aidoku', state):
            path.mkdir(parents=True)
        self.selected_app, self.selected_launcher = stage / 'trace-program.elf', stage / 'trace-launch.sh'
        self.control_app, self.control_launcher = stage / 'reference/program.elf', stage / 'reference/aidoku/launch.sh'
        for p, data in ((self.app, b'original program\n'), (self.launcher, b'original launcher\n'),
                        (self.control_app, b'original program\n'), (self.control_launcher, b'original launcher\n'),
                        (self.selected_app, Path('/bin/sleep').read_bytes()), (self.selected_launcher, b'probe launcher\n'),
                        (self.extra, b'unrelated file\n')):
            p.write_bytes(data)
            p.chmod(0o700)
        (state / 'armed').write_text(LABEL + '\n')
        self.originals = (self.app.stat().st_ino, self.launcher.stat().st_ino)
        self.addCleanup(self.unmount)
        setup = '\n'.join(f'{k}={shlex.quote(str(v))}' for k, v in
                          dict(root=root, home=home, app=self.app, stage=stage, state=state, label=LABEL).items())
        # Substitute only the protected fixture path in the otherwise exact
        # filter. Never create or mount the physical /mnt/us tree.
        guard = (HERE / 'stock_preload_mounts.sh').read_text(encoding='ascii')
        self.assertEqual(guard.count(r'^\/mnt\/us\/'), 1)
        guard = guard.replace(r'^\/mnt\/us\/', '^' + str(root / 'media').replace('/', r'\/') + r'\/')
        self.script = 'set -efu\nexport LC_ALL=C\n' + setup + '\n' + r'''
absent() { [ ! -e "$1" ] && [ ! -L "$1" ]; }
regular() { [ -f "$1" ] && [ ! -L "$1" ] && [ "$(readlink -f "$1")" = "$1" ]; }
line() { regular "$1" && printf '%s\n' "$2" | cmp -s - "$1"; }
number() { case "$1" in ''|*[!0-9]*) return 1;; esac; }
identity() { stat -c '%d:%i:%u:%g:%a:%s:%y:%z' "$1"; }
put() { (set -C; printf '%s\n' "$2" >"$1"); }
state_owned() { [ -d "$state" ]; }
stage_owned() { [ -d "$stage" ]; }
same_boot() { absent "$root/wrong-boot"; }
close_scope() { same_boot && state_owned; }
stock_original() { absent "$root/not-stock"; }
inspect_owned_tap() { absent "$root/unverified-input"; }
unissued_owned_tap() { absent "$root/tap-intent"; }
installed_program_matches() { cmp -s "$app" "$stage/reference/program.elf"; }
no_overlay() { awk -v prefix="$home/" -v tag=".aidoku-native-$label" '
    index($5,prefix)==1 || index($4,tag) || index($5,tag) {bad=1} END{exit bad}' /proc/self/mountinfo; }
mount() {
    command mount "$@" || return
    if [ -e "$root/drop-after-app" ] && [ "$4" = "$app" ]; then return 91; fi
    if [ -e "$root/drop-after-launcher" ] && [ "$4" = "$home/launch.sh" ]; then return 91; fi
}
umount() {
    command umount "$@" || return
    if [ -e "$root/drop-after-unmount" ] && [ "$1" = "$home/launch.sh" ]; then return 92; fi
}
''' + guard

    def call(self, operation, status=0):
        result = subprocess.run(['sh', '-c', self.script + '\n' + operation], capture_output=True, timeout=8)
        self.assertEqual(result.returncode, status, result)
        return result.stdout

    def mount_count(self, path):
        return sum(line.split()[4] == str(path) for line in Path('/proc/self/mountinfo').read_text().splitlines())

    def unmount(self):
        for path in (self.extra, self.launcher, self.app):
            while self.mount_count(path):
                subprocess.run(['umount', str(path)], check=True, timeout=5)

    def exact_originals(self):
        self.assertEqual((self.app.stat().st_ino, self.launcher.stat().st_ino), self.originals)
        self.assertEqual(self.app.read_bytes(), self.control_app.read_bytes())
        self.assertEqual(self.launcher.read_bytes(), self.control_launcher.read_bytes())
        self.assertEqual(self.mount_count(self.app) + self.mount_count(self.launcher), 0)

    def test_only_two_named_binds_and_live_gui_identity_then_exact_originals(self):
        self.call('bind_preload && require_traced_launcher /proc/self/mountinfo')
        self.assertTrue(self.app.samefile(self.selected_app) and self.launcher.samefile(self.selected_launcher))
        with subprocess.Popen([self.app, '5']) as child:
            try:
                exe = Path(f'/proc/{child.pid}/exe')
                self.assertEqual(exe.readlink(), self.app)
                self.assertTrue(exe.samefile(self.selected_app))
                self.call(f'require_traced_launcher /proc/{child.pid}/mountinfo')
            finally:
                child.terminate()
                child.wait(timeout=3)
        self.call('restore_launcher && restore_launcher')
        self.exact_originals()

    def test_first_mount_without_id_is_not_owned_for_recovery(self):
        (self.root / 'drop-after-app').touch()
        self.call('bind_preload', 1)
        self.assertTrue(self.app.samefile(self.selected_app))
        self.assertEqual(self.launcher.stat().st_ino, self.originals[1])
        self.assertFalse((self.state / 'preload-app-id').exists())
        self.call('require_traced_launcher /proc/self/mountinfo', 1)
        self.call('restore_launcher', 1)
        self.assertEqual((self.mount_count(self.app), self.mount_count(self.launcher)), (1, 0))

    def test_second_mount_without_id_blocks_any_detachment(self):
        (self.root / 'drop-after-launcher').touch()
        self.call('bind_preload', 1)
        self.assertTrue(self.app.samefile(self.selected_app) and self.launcher.samefile(self.selected_launcher))
        self.assertTrue((self.state / 'preload-app-id').is_file())
        self.assertFalse((self.state / 'preload-launcher-id').exists())
        self.call('require_traced_launcher /proc/self/mountinfo', 1)
        self.call('restore_launcher', 1)
        self.assertEqual((self.mount_count(self.app), self.mount_count(self.launcher)), (1, 1))

    def test_same_source_launcher_never_attempted_is_not_adopted(self):
        # Fail before the launcher syscall, after the app ID was committed.
        self.script = self.script.replace('    command mount "$@" || return\n',
            '    [ "$4" != "$home/launch.sh" ] || return 91\n    command mount "$@" || return\n')
        self.call('bind_preload', 1)
        self.assertTrue((self.state / 'preload-app-id').is_file())
        self.assertEqual(self.mount_count(self.launcher), 0)
        subprocess.run(['mount', '-o', 'bind', str(self.selected_launcher), str(self.launcher)], check=True, timeout=5)
        self.call('restore_launcher', 1)
        self.assertEqual((self.mount_count(self.app), self.mount_count(self.launcher)), (1, 1))
        subprocess.run(['umount', str(self.launcher)], check=True, timeout=5)
        self.call('restore_launcher')
        self.exact_originals()

    def test_interrupted_reverse_restore_recognizes_remaining_app(self):
        self.call('bind_preload')
        marker = self.root / 'drop-after-unmount'
        marker.touch()
        self.call('restore_launcher', 1)
        self.assertEqual(self.launcher.stat().st_ino, self.originals[1])
        self.assertTrue(self.app.samefile(self.selected_app))
        marker.unlink()
        self.call('restore_launcher')
        self.exact_originals()

    def test_unrelated_protected_mount_refuses_before_mutating_own_pair(self):
        self.call('bind_preload')
        subprocess.run(['mount', '-o', 'bind', str(self.control_app), str(self.extra)], check=True, timeout=5)
        self.call('require_traced_launcher /proc/self/mountinfo', 1)
        self.call('restore_launcher', 1)
        self.assertEqual([self.mount_count(p) for p in (self.app, self.launcher, self.extra)], [1, 1, 1])
        subprocess.run(['umount', str(self.extra)], check=True, timeout=5)
        self.call('restore_launcher')
        self.exact_originals()

    def test_even_a_same_byte_foreign_overmount_is_not_detached(self):
        self.call('bind_preload')
        duplicate = self.root / 'same-bytes'
        duplicate.write_bytes(self.selected_app.read_bytes())
        subprocess.run(['mount', '-o', 'bind', str(duplicate), str(self.app)], check=True, timeout=5)
        self.call('restore_launcher', 1)
        self.assertEqual((self.mount_count(self.app), self.mount_count(self.launcher)), (2, 1))
        subprocess.run(['umount', str(self.app)], check=True, timeout=5)
        self.call('restore_launcher')
        self.exact_originals()

    def test_changed_source_or_recorded_mount_id_preserves_both(self):
        self.call('bind_preload')
        loc = self.state / 'preload-app-id'
        saved = loc.read_bytes()
        loc.write_text('999999999\n')
        self.call('restore_launcher', 1)
        loc.write_bytes(saved)
        with self.selected_launcher.open('ab') as stream:
            stream.write(b'changed source\n')
        self.call('restore_launcher', 1)
        self.assertEqual([self.mount_count(p) for p in (self.app, self.launcher)], [1, 1])

    def test_ambiguous_stimulus_or_changed_boot_cannot_detach(self):
        self.call('bind_preload')
        for leaf in ('wrong-boot', 'unverified-input', 'not-stock'):
            with self.subTest(leaf=leaf):
                path = self.root / leaf
                path.touch()
                self.call('restore_launcher', 1)
                self.assertEqual([self.mount_count(p) for p in (self.app, self.launcher)], [1, 1])
                path.unlink()
        self.call('restore_launcher')
        self.exact_originals()


if __name__ == '__main__':
    unittest.main(verbosity=2)
