#!/usr/bin/env python3
"""Exercise the scheduler accounting, controls and same-frame join."""

import json
import os
from pathlib import Path
import runpy
import stat
import subprocess
import tempfile
import unittest
import zipfile


HERE = Path(__file__).resolve().parent
P = runpy.run_path(str(HERE/'draw_wait_study.py'))
BASE = runpy.run_path(str(HERE/'test_first_library_draw_report.py'))
worker = BASE['WORKER']
exit_row = b'aidoku: Launcher worker exited with status 0.'
BUILD = 'dw3-0123456789abcdef'
OTHER_BUILD = 'dw3-fedcba9876543210'
wait_row = (f'aidoku: startup_draw_wait v3 build={BUILD} sequence=4 marker=7 submitted_us=1900000 '
            'outer_ns=331000000 ready_ns=45000000 sleep_ns=180000000 io_ns=175000000\n').encode('ascii')
build_row = f'build {BUILD}\n'.encode('ascii')
sleep = b'sleep 240100000 241000000 100000 240000000 0\n'
busy = b'contended 240100000 241000000 110000000 0 0\n'


def summarize(log, *, expected_build=BUILD):
    return P['summarize'](log, worker, P['DRAW']['summarize'](log, worker), expected_build=expected_build)


class DrawWait(unittest.TestCase):
    def test_bounds_and_io_is_included_in_sleep_not_added_again(self):
        log = BASE['log']().replace(exit_row, wait_row+exit_row)
        result = summarize(log)
        self.assertEqual(result['envelope_over_draw_ns'], 1_000_000)
        self.assertEqual(result['render_estimates_ns'], {'runnable_queue': [44_000_000, 45_000_000],
                                                        'cfs_accounted_sleep': [179_000_000, 180_000_000],
                                                        'kernel_io_wait': [174_000_000, 175_000_000],
                                                        'cfs_accounted_non_io_sleep': [4_000_000, 6_000_000]})
        self.assertEqual(result['wall_minus_thread_cpu_us'], 233_000)
        self.assertEqual(result['wall_minus_cpu_and_scheduler_deltas_ns'], 8_000_000)

    def test_refuse_missing_mixed_or_reordered_rows(self):
        baseline = BASE['log']()
        for row in (b'', wait_row+wait_row, wait_row.replace(b'v3', b'v2'),
                    wait_row.replace(BUILD.encode(), OTHER_BUILD.encode()),
                    wait_row.replace(BUILD.encode(), b'not-a-build'),
                    wait_row.replace(b'sequence=4', b'sequence=5'), wait_row.replace(b'marker=7', b'marker=8'),
                    wait_row.replace(b'submitted_us=1900000', b'submitted_us=1900001'),
                    wait_row.replace(b'io_ns=175000000', b'io_ns=none')):
            with self.subTest(row=row), self.assertRaises(ValueError):
                summarize(baseline.replace(exit_row, row+exit_row))
        with self.assertRaisesRegex(ValueError, 'mixed_or_reordered'):
            summarize(baseline+wait_row)

    def test_refuse_impossible_accounting_or_large_probe_edge(self):
        for source, target in ((b'io_ns=175000000', b'io_ns=180000001'), (b'outer_ns=331000000', b'outer_ns=329999999'),
                               (b'outer_ns=331000000', b'outer_ns=355000000'), (b'ready_ns=45000000', b'ready_ns=160000000'),
                               (b'ready_ns=45000000', b'ready_ns=100000000')):
            with self.subTest(target=target), self.assertRaises(ValueError):
                summarize(BASE['log']().replace(exit_row, wait_row.replace(source, target)+exit_row))
        with self.assertRaisesRegex(ValueError, 'missing_draw_scheduler_thread_clock'):
            summarize(BASE['log']().replace(b'thread_us=97000', b'thread_us=none').replace(exit_row, wait_row+exit_row))

    def test_controls_require_both_expected_effects_not_all_zeroes(self):
        result = P['controls'](build_row+sleep+busy, expected_build=BUILD)
        self.assertEqual(result['build_id'], BUILD)
        self.assertEqual(result['sleep']['render_estimates_ns']['kernel_io_wait'], [0, 0])
        self.assertEqual(result['contended']['render_estimates_ns']['cfs_accounted_sleep'], [0, 0])
        for bad in (sleep+busy, f'build {OTHER_BUILD}\n'.encode()+sleep+busy, build_row+sleep,
                    build_row+busy+sleep, build_row+sleep+busy.replace(b'110000000', b'0'),
                    build_row+sleep.replace(b'240000000', b'0')+busy, build_row+sleep+busy+b'\n'):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                P['controls'](bad, expected_build=BUILD)


class ScratchAndRelease(unittest.TestCase):
    def test_refuse_redirected_parents_and_shared_files(self):
        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            work = base/'work'
            work.mkdir()
            outside = base/'other'
            outside.mkdir()
            foreign = outside/'input'
            foreign.write_text('leave me alone')
            (work/'symlink').symlink_to(outside, target_is_directory=True)
            (work/'file-link').symlink_to(foreign)
            os.link(foreign, work/'hard-link')
            for path, new in ((work/'symlink/input', False), (work/'symlink/new', True),
                              (work/'file-link', False), (work/'hard-link', False)):
                with self.subTest(path=path.name), self.assertRaisesRegex(ValueError, 'unsafe_scratch'):
                    P['scratch_path'](work, path, new=new)
            self.assertEqual(foreign.read_text(), 'leave me alone')

    def test_atomic_source_replacement_does_not_modify_another_link(self):
        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            source, shared = base/'scratch', base/'origin'
            shared.write_text('original')
            os.link(shared, source)
            P['replace_source'](source, 'diagnostic')
            self.assertEqual(source.read_text(), 'diagnostic')
            self.assertEqual(shared.read_text(), 'original')

    def test_same_device_bind_mount_targets_are_refused(self):
        row = b'37 30 0:23 /some/dir %s rw - ext4 /dev/example rw'
        self.assertTrue(P['mounts_under'](Path('/root/aidoku'), [row % b'/root/aidoku/source']))
        self.assertTrue(P['mounts_under'](Path('/root/aidoku'), [row % b'/root/aidoku']))
        self.assertTrue(P['mounts_under'](Path('/root/a b'), [row % rb'/root/a\040b/source']))
        self.assertFalse(P['mounts_under'](Path('/root/aidoku'), [row % b'/root/aidoku-other/source']))
        cr_raw = (row % b'/root/aidoku/a\rb') + b'\n' + (row % b'/other') + b'\n'
        self.assertTrue(P['mounts_under'](Path('/root/aidoku'), P['mountinfo_rows'](cr_raw)))

    def test_mismatched_app_and_control_build_refused(self):
        elf = b'\x7fELF\x01\x01' + b'\0'*12 + b'\x28\x00'
        with tempfile.TemporaryDirectory() as root:
            work = Path(root)
            (work/'bin').mkdir(mode=0o700)
            app = work/'bin/aidoku'
            ctl = work/'bin/draw-wait-control'
            app.write_bytes(elf + b'aidoku: startup_draw_wait v3 build=' + BUILD.encode())
            ctl.write_bytes(elf + BUILD.encode())
            P['verify_build_pair'](work, BUILD)
            ctl.write_bytes(elf + OTHER_BUILD.encode())
            with self.assertRaisesRegex(ValueError, 'mismatched_scratch_app_and_control_build'):
                P['verify_build_pair'](work, BUILD)
            ctl.write_bytes(b'#!/bin/sh\n' + BUILD.encode())
            with self.assertRaisesRegex(ValueError, 'wrong_scratch_arm_elf'):
                P['verify_build_pair'](work, BUILD)

    def test_authentic_launch_script_does_not_authorize_another_query(self):
        control = b'#!/bin/sh\n'
        query = b'\x7fELF\x01\x01' + b'\0'*12 + b'\x28\x00' + b'/lib/ld-linux-armhf.so.3\0'
        with tempfile.TemporaryDirectory() as root:
            release = Path(root)
            bundle = release/P['BUNDLE']
            members = {P['LAUNCHER']: control, P['QUERY']: query}
            for name, body in members.items():
                file = release/'kindle'/name
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_bytes(body)
            (release/'development-verification.json').write_text(json.dumps({
                'source': P['SOURCE'], 'zip_integrity': True, 'all_members_match_staging': True,
                'members': 44, 'query_arm_hard_float': True,
            }))

            def pack(body, *, wrong_roster=False):
                with zipfile.ZipFile(bundle, 'w') as archive:
                    for name, data in ({**members, P['QUERY']: body}).items():
                        entry = zipfile.ZipInfo(name)
                        entry.external_attr = (stat.S_IFREG | 0o755) << 16
                        archive.writestr(entry, data)
                    for i in range(42):
                        archive.writestr(f'extra/{i}', b'')
                    if wrong_roster:
                        archive.writestr('extra', b'')

            pack(query)
            self.assertEqual(P['release_query'](bundle, control), query)
            pack(query[:-1]+b'!')
            with self.assertRaisesRegex(ValueError, 'release_member_differs_from_staging'):
                P['release_query'](bundle, control)
            pack(query, wrong_roster=True)
            with self.assertRaisesRegex(ValueError, 'wrong_release_bundle_roster'):
                P['release_query'](bundle, control)


# Small exact-anchor fixture for exercising the generated closeout with no VM.
RUNNER_BASE = r'''set -eu
root=fixture
machine=stub-scribe
profile=scribe
started=123
pidfile=owned.pid
qmp=owned.qmp
guest=ssh
previous=
finish_guest() {
    trap - EXIT HUP INT TERM
    if [ -n "$previous" ]; then
        timeout 15 "$root/$guest" "test ! -e /tmp/aidoku-launcher.lock && lipc-set-prop -i com.lab126.powerd preventScreenSaver $previous && test \"\$(lipc-get-prop -i com.lab126.powerd preventScreenSaver)\" = $previous && sync" || return 1
    else
        timeout 15 "$root/$guest" 'test ! -e /tmp/aidoku-launcher.lock && sync' || return 1
    fi
    mock_quit
    for check in 1; do
        if ! kill -0 "$started" 2>/dev/null && [ ! -S "$qmp" ] && [ ! -e "$pidfile" ]; then
            printf '%s\n' "$profile guest native state restored and stopped"
            return 0
        fi
    done
    return 1
}
trap 'finish_guest || printf "%s\n" "Guest cleanup not verified: $machine" >&2' EXIT
trap 'exit 1' HUP INT TERM
previous=$(timeout 12 "$root/$guest" 'lipc-get-prop -i com.lab126.powerd preventScreenSaver')
timeout 15 "$root/$guest" 'test ! -e /tmp/aidoku-launcher.lock && lipc-set-prop -i com.lab126.powerd preventScreenSaver 1 && test "$(lipc-get-prop -i com.lab126.powerd preventScreenSaver)" = 1'
status=0
python3 -I -B scripts/verify-launcher-only-qa.py || status=1
finish_guest || exit 1
exit "$status"
'''

MOCKS = r'''timeout() {
    case "$3" in
        'cat /proc/sys/kernel/random/boot_id')
            printf '%s\n' "${BOOT_REPLY:-8e387f9b-6433-4f4e-9af7-3979d821c105}" ;;
        *'preventScreenSaver'*)
            printf '%s\n' 'idle write and readback'
            [ "${FAIL_IDLE:-0}" = 0 ] ;;
        *'sched_schedstats'*)
            printf '%s\n' 'scheduler write and readback'
            [ "${FAIL_SCHED:-0}" = 0 ] ;;
        *'test ! -e /tmp/aidoku-launcher.lock'*)
            printf '%s\n' 'quiet check'
            [ "$1" = 15 ] && [ "${FAIL_QUIET:-0}" = 0 ] ;;
        sync) printf '%s\n' 'sync' ;;
        *) return 99 ;;
    esac
}
mock_quit() { printf '%s\n' 'owned guest quit'; }
kill() { return 1; }
'''


class GuestCloseout(unittest.TestCase):
    def test_guest_script_stops_before_writes_when_idle_check_fails(self):
        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            lock = base/'launcher.lock'
            proc = base/'proc'
            proc.mkdir()
            process = proc/'42'
            process.mkdir()
            comm = process/'comm'
            command = P['GUEST_IDLE'].replace('/tmp/aidoku-launcher.lock', str(lock)).replace('/proc/', str(proc)+'/')
            guarded = 'set -eu\n'+command+'printf "%s\\n" mutation\n'

            def run():
                return subprocess.run(['sh'], input=guarded, text=True, capture_output=True, timeout=3)

            comm.write_text('other\n')
            self.assertEqual(run().stdout, 'mutation\n')
            for write_bad, restore in ((lock.touch, lock.unlink),
                                       (lambda: lock.symlink_to(base/'absent'), lock.unlink),
                                       (lambda: comm.write_text(P['CONTROL_NAME']+'\n'), lambda: comm.write_text('other\n')),
                                       (comm.unlink, lambda: comm.write_text('other\n'))):
                write_bad()
                failed = run()
                self.assertEqual(failed.returncode, 1, failed.stdout)
                self.assertEqual(failed.stdout, '')
                restore()

    def closeout(self, **switches):
        reversible = runpy.run_path(str(HERE/'portrait_phase_sources.py'))['reversible']
        generated = P['guest_runner'](RUNNER_BASE, reversible)
        built = generated[:generated.index('guest_boot=$(timeout 12 ')]
        script = MOCKS + built + ('guest_boot=8e387f9b-6433-4f4e-9af7-3979d821c105\n'
                                  'previous=1\nprevious_schedstats=0\nfinish_guest || exit 1\n')
        return subprocess.run(['sh'], input=script, text=True, capture_output=True, timeout=3,
                              env=os.environ | switches)

    def test_quiescence_and_readbacks_precede_the_success_marker(self):
        result = self.closeout()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), ['quiet check', 'idle write and readback',
                         'scheduler write and readback', 'Guest scheduler-statistics setting restored (0)',
                         'sync', 'owned guest quit', 'scribe guest native state restored and stopped'])

    def test_failed_scheduler_or_idle_restore_still_stops_but_never_qualifies(self):
        for switch, message in (('FAIL_SCHED', 'scheduler-statistics restoration not verified'),
                                ('FAIL_IDLE', 'idle-policy restoration not verified')):
            with self.subTest(switch=switch):
                result = self.closeout(**{switch: '1'})
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertIn('owned guest quit', result.stdout)
                self.assertNotIn('native state restored and stopped', result.stdout)
                self.assertIn(message, result.stderr)
                self.assertIn('stopped without verified native restoration', result.stderr)

    def test_live_launcher_or_control_refuses_setting_writes(self):
        result = self.closeout(FAIL_QUIET='1')
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn('not quiescent', result.stderr)
        self.assertEqual(result.stdout.splitlines(), ['quiet check', 'sync', 'owned guest quit'])

    def test_guest_reboot_does_not_apply_old_settings(self):
        result = self.closeout(BOOT_REPLY='11111111-2222-3333-4444-555555555555')
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn('Guest boot changed', result.stderr)
        self.assertEqual(result.stdout.splitlines(), ['sync', 'owned guest quit'])

    def test_boot_switch_between_inspect_and_upload_refuses_writes(self):
        with tempfile.TemporaryDirectory() as root:
            base = Path(root)
            boot_file = base/'boot_id'
            boot_a = '8e387f9b-6433-4f4e-9af7-3979d821c105'
            boot_b = '11111111-2222-3333-4444-555555555555'
            boot_file.write_text(boot_a + '\n')
            fake_ssh = base/'fake-ssh'
            fake_ssh.write_text('#!/bin/sh\ncmd=$(printf "%s" "$1" | sed "s#/proc/sys/kernel/random/boot_id#'
                                + str(boot_file) + '#g")\nexec sh -c "$cmd"\n')
            fake_ssh.chmod(0o700)
            target_dir = base/'staged'
            target_file = base/'payload.bin'
            guard = f'test "$(cat /proc/sys/kernel/random/boot_id)" = {boot_a} || exit 1\n'

            def run_guest(command, *, payload=None):
                return subprocess.run([str(fake_ssh), guard + command], input=payload,
                                      capture_output=True, timeout=3)

            # Inspection and upload succeed on the original boot.
            self.assertEqual(run_guest('printf ok').stdout, b'ok')
            self.assertEqual(run_guest(f'cat >{target_file}', payload=b'abc').returncode, 0)
            self.assertEqual(target_file.read_bytes(), b'abc')

            # After a guest reboot, neither mkdir nor put mutates the new boot.
            boot_file.write_text(boot_b + '\n')
            mk = run_guest(f'mkdir {target_dir}')
            self.assertEqual(mk.returncode, 1)
            self.assertFalse(target_dir.exists())
            put = run_guest(f'cat >{target_file}', payload=b'NEW')
            self.assertEqual(put.returncode, 1)
            self.assertEqual(target_file.read_bytes(), b'abc')


if __name__ == '__main__':
    unittest.main(verbosity=2)
