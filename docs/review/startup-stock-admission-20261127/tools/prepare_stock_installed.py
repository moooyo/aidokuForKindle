#!/usr/bin/env python3
"""Prepare the existing Scribe operator to observe an unmodified installed release."""

import argparse
import json
import os
from pathlib import Path
import re
import runpy
import subprocess


HERE = Path(__file__).resolve().parent
DIAGNOSTIC = 'installed-card-v1'
OPERATOR = 'stock-admission-installed-v1'
PREFIX = 'aidoku-stock-installed-card-'
SUITES = {'recovery': 49, 'transport': 5, 'admission': 8, 'lock': 5, 'native': 3,
          'firmware-timeout': 2, 'installed': 8}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def change(text, *edits):
    for old, new in edits:
        require(text.count(old) == 1, f'unexpected_installed_adapter_anchor: {old.splitlines()[0]}')
        text = text.replace(old, new, 1)
    return text


def scope(text):
    return change(text,
        ("DIAGNOSTIC = 'launcher-generation-v1'", f'DIAGNOSTIC = {DIAGNOSTIC!r}'),
        ("OPERATOR = 'stock-admission-v4'", f'OPERATOR = {OPERATOR!r}'),
        ("HERE.name.startswith('aidoku-stock-generation-20261127.')", f'HERE.name.startswith({PREFIX!r})'))


def adapt_device(raw, kind):
    text = raw.decode('ascii')
    if kind == 'measure':
        a = text.index('# Include only in the private, owned single-file diagnostic transaction.')
        b = text.index('register_snapshot() (\n', a)
        text = text[:a] + text[b:]
        a = text.index('    phase_rows=$(printf', text.index('run_slot() {\n'))
        b = text.index('    emit_file trace ', a)
        text = text[:a] + text[b:]
        text = change(text,
            (' sqlite3 mount umount timeout', ' sqlite3 timeout'),
            ('wait_stock && restore_launcher && lights restore && no_overlay', 'wait_stock && no_overlay && lights restore'),
            ('    restore_launcher || fail launcher_restore\n', ''),
            ('regular "$stage/trace-launch.sh" && chmod 755 "$stage/trace-launch.sh" || fail launcher_stage\n', ''),
            ('bind_launcher || fail launcher_bind\n', ''),
            ('lock_line "$lock/runner-command" "$gui" && require_traced_launcher "/proc/$gui/mountinfo" || exit 1',
             '''lock_line "$lock/runner-command" "$gui" && no_overlay "/proc/$gui/mountinfo" &&
        no_overlay "/proc/$runner/mountinfo" && no_overlay "/proc/$worker/mountinfo" || exit 1'''),
            ('require_traced_launcher "/proc/$waiter/mountinfo" || exit 1',
             '''no_overlay "/proc/$waiter/mountinfo" &&
        [ "$(inode "/proc/$waiter/root$home/launch.sh")" = "$(inode "$home/launch.sh")" ] &&
        [ "$(inode "/proc/$worker/root$home/launch.sh")" = "$(inode "$home/launch.sh")" ] || exit 1'''),
            ('    worker=$3 gui_birth=$2 worker_birth=$4\n', '    worker=$3 gui_birth=$2 worker_birth=$4 waiter_birth=$7\n'),
            ('        printf \'%s\\n\' "$delta" | grep -Fxq \'aidoku: native window ready; profile=scribe, logical=930x1240, scale=2\' || fail native_window',
             '        verify_visit_log "$out" &&\n'
             '        printf \'%s\\n\' "$delta" | grep -Fxq \'aidoku: native window ready; profile=scribe, logical=930x1240, scale=2\' || fail native_window'),
            ('    stop_owned "$tuple" || fail ordinary_exit_ack',
             '    [ "$(owned_app 2>/dev/null)" = "$tuple" ] && stop_owned "$tuple" || fail ordinary_exit_ack'),
            ('if (bad || starts!=1 || submissions!=1 || ends!=1 || notifies!=1 || !(start<submit && submit<notify && notify<end)) exit 1\n'
             '          print s, q, m, shelf, grid',
             '''if (bad || starts!=1 || submissions>1 || ends!=1 || notifies!=1 || !(start<notify && notify<end)) exit 1
          if (!submissions) { print "not_logged"; exit }
          if (!(start<submit && submit<notify)) exit 1
          print s, q, m, shelf, grid'''),
            ('    [ "$#" = 5 ] && [ "$1" -ge "$high" ] && [ "$(($1-low))" -le 30000000 ] || fail sample_clock',
             '''    if [ "$result" != not_logged ]; then
        [ "$#" = 5 ] && [ "$1" -ge "$high" ] && [ "$(($1-low))" -le 30000000 ] || fail sample_clock
    fi'''),
            ('''    printf 'STOCK_SAMPLE %s %s %s %s %s %s %s %s\\n' "$name" "$low" "$high" "$1" "$2" "$3" "$4" "$5"
    printf 'STOCK_BIRTH %s %s %s %s\\n' "$name" "$birth_hz" "$worker_birth" "$gui_birth"
''', '''    printf 'STOCK_INSTALLED %s %s %s %s %s %s %s\\n' "$name" "$low" "$high" "$birth_hz" "$waiter_birth" "$worker_birth" "$gui_birth"
    printf 'STOCK_INSTALLED_SUBMIT %s %s\\n' "$name" "$result"
'''))
    require(re.search(r'\b(?:mount|umount)\s+-|\b(?:bind|restore)_launcher\b|trace-launch\.sh', text) is None
            and text.count('input/dispatch.sh" tap ') == (kind == 'measure'), 'unexpected_installed_device_scope')
    output = text.encode('ascii')
    subprocess.run(['sh', '-n'], input=output, check=True)
    return output


def prepare_source(body):
    a = body.index("    lab = json.loads(plain(private_path('generation_lab')")
    b = body.index('    prepare_templates(root)\n', a)
    c = body.index("    tools = runpy.run_path(str(HERE/'generation_probe.py'))", body.index('def prepare_templates'))
    d = body.index('\n\nif __name__', c)
    return change(scope(body),
        ('def make_device(original, kind):\n', '''def make_device(original, kind):
    return runpy.run_path(str(HERE/'prepare_stock_installed.py'))['adapt_device'](make_v4_device(original, kind), kind)


def make_v4_device(original, kind):
'''),
        ("        inputs['trace-launch.sh'] = plain(root/'diagnostic-launch.sh', 65536)\n", ''),
        (body[a:b], ''),
        (body[c:d], ''))


def runner_source(body):
    a = body.index('    old = runpy.run_path(', body.index('def frame_decode'))
    b = body.index('\n\ndef pin(', a)
    return change(scope(body),
        ("MEASURE_TOOLS = ('mount', 'umount', 'timeout')", "MEASURE_TOOLS = ('timeout',)"),
        (", 'trace-launch.sh',", ','),
        ("                if member.name == 'trace-launch.sh':\n"
         "                    require(archive.extractfile(member).read() == plain(root/'diagnostic-launch.sh'), 'changed_scoped_launcher')\n",
         "                if member.name == 'reference/program.elf':\n"
         "                    import zipfile\n"
         "                    with zipfile.ZipFile(private_path('development_release')/'aidoku-kindle-development.zip') as bundle:\n"
         "                        require(archive.extractfile(member).read() == bundle.read('aidoku/app/aidoku'), 'changed_published_reference')\n"),
        (body[a:b], "    return runpy.run_path(str(HERE/'stock_installed_report.py'))['decode'](raw, kind)\n"),
        ("'temporary_launcher_mount_permitted': kind == 'measure'", "'temporary_mount_permitted': False"),
        ("'bounded_busy_finalization_fixture_passed', 'shared_operation_lock_scope_verified'))",
         "'bounded_busy_finalization_fixture_passed', 'shared_operation_lock_scope_verified',\n"
         "                    'installed_only_scope_verified'))"))


def recovery_source(body):
    a = body.index('bind_launcher() { : >"$model/bound_mount"; }')
    b = body.index('visit_process_finished() {', a)
    return change(body,
        (body[a:b], ''),
        (' sqlite3 mount umount timeout', ' sqlite3 timeout'),
        ('''if [ "$kind" = measure ]; then printf 'trace fixture\\n' >"$stage/trace-launch.sh"; fi''', ''),
        ('test_opening_fixture_has_scope_checked_before_unmount', 'test_opening_fixture_has_scope_checked_before_evidence'),
        ("'finish_one_owned_tap || fail click_completion_unverified\\n    restore_launcher'", "'finish_one_owned_tap || fail click_completion_unverified\\n    result='"),
        ('test_no_tap_can_restore_and_unmount_without_a_second_stimulus', 'test_no_tap_can_restore_without_a_stimulus'),
        ("self.assertTrue((d.root/'bound_mount').exists())", "self.assertFalse((d.root/'bound_mount').exists())"),
        ("self.assertEqual((d.root/'bound_mount').exists(), fault != 'valid')", "self.assertFalse((d.root/'bound_mount').exists())"),
        ('test_home_restore_is_one_tab_pair_then_one_pointer_motion_after_unmount', 'test_home_restore_is_one_tab_pair_then_one_pointer_motion'),
        ("['unmounted', 'nav-library', 'restore-pointer']", "['nav-library', 'restore-pointer']"))


def workspace(root):
    require(root.parent == Path('/root') and root.name.startswith(PREFIX) and root.resolve(strict=True) == root
            and root.is_dir() and root.stat().st_uid == os.geteuid() and not root.stat().st_mode & 0o077,
            'invalid_private_installed_workspace')


def generate(root, observer):
    workspace(root)
    require(not any(root.iterdir()), 'expected_empty_installed_workspace')
    prep = runpy.run_path(str(HERE/'prepare_stock_generation.py'))
    write = prep['write']
    adapters = {'prepare_stock_generation.py': prepare_source, 'run_stock_generation.py': runner_source,
                'test_stock_generation_recovery.py': recovery_source}
    support = ('generation_probe.py', 'generation_phase_records.py', 'stock_private_inputs.py', 'stock_lock_fence.sh',
               'stock_operation.sh', 'stock_readback.sh', 'stock_navigation_recovery.sh', 'stock_tap_recovery.sh',
               'test_stock_admission.py', 'test_stock_generation_transport.py', 'test_stock_lock_fence.py',
               'test_stock_native_navigation.py', 'test_stock_timeout_abi.py', 'test_stock_installed.py',
               'prepare_stock_installed.py', 'stock_installed_report.py')
    for name in (*support, *adapters):
        data = (HERE/name).read_bytes()
        if name in adapters:
            data = adapters[name](data.decode('utf-8')).encode('utf-8')
            compile(data, name, 'exec')
        write(root/name, data)
    require(observer.name == 'observer.py', 'wrong_framebuffer_observer')
    write(root/'observer.py', prep['plain'](observer, 65536))
    (root/'logs').mkdir(mode=0o700)
    proc = subprocess.run(['python3', '-IB', str(root/'prepare_stock_generation.py'), 'prepare'],
                          check=True, stdout=subprocess.PIPE, timeout=120)
    return json.loads(proc.stdout)


def qualify(root):
    workspace(root)
    prep = runpy.run_path(str(root/'prepare_stock_generation.py'))
    host = runpy.run_path(str(root/'run_stock_generation.py'))
    require(not any(root.glob('attempt-*')) and all(not os.path.lexists(root/name) for name in (
        'measure', 'fresh-artwork.guard', 'locator-qualified.json', 'locator-sent.json', 'measure-sent.json')),
        'expected_unconsumed_installed_workspace')
    for suite, count in SUITES.items():
        log = (root/'logs'/f'{suite}.log').read_text(encoding='utf-8')
        require(log.splitlines()[-1] == 'OK' and re.search(rf'^Ran {count} tests? in ', log, re.M), f'incomplete_{suite}_checks')
    for kind, leaf in (('locator', 'locator/device.sh'), ('measure', 'measure-template.sh')):
        original = prep['plain'](prep['private_path']('stock_templates')/leaf, 65536)
        require(prep['make_device'](original, kind) == host['script_at'](root/f'{kind}-template.sh', kind),
                'installed_template_changed_after_checks')
    _, payload, space = host['check_plan'](root, 'locator')
    preflight = host['load'](root/'logs/preflight.log')
    require(preflight['host_preflight'] is True and preflight['physical_access'] is False and preflight['lease_acquired'] is False
            and preflight['shared_operation_lock_module_available'] is True and preflight['kind'] == 'locator'
            and preflight['source'] == prep['SOURCE'] and preflight['diagnostic'] == DIAGNOSTIC and preflight['operator'] == OPERATOR
            and preflight['framed_bytes'] == payload.stat().st_size and preflight['space_kib'] == space, 'wrong_installed_preflight')
    proof = dict.fromkeys(('both_integrated_device_variants_verified', 'linux_disconnection_fixtures_passed',
        'guarded_arm_home_to_library_recovery_verified', 'read_only_admission_fixtures_passed',
        'snapshot_and_prearm_refusal_details_verified', 'diagnostic_details_do_not_authorize_retry_or_release',
        'scribe_5195_direct_kill_verified', 'hard_timeout_closeout_fixture_passed', 'firmware_watchdog_journal_fd_scope_verified',
        'bounded_busy_finalization_fixture_passed', 'shared_operation_lock_scope_verified', 'installed_only_scope_verified'), True)
    proof.update(source=prep['SOURCE'], diagnostic=DIAGNOSTIC, operator=OPERATOR, physical_access=False, target_profile='scribe',
                 targeted_checks=SUITES, locator_preflighted=True, real_measurement_sealed=False)
    host['save'](root/host['QUALIFICATION'], proof)
    return proof


if __name__ == '__main__':
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='action', required=True)
    make = sub.add_parser('generate')
    make.add_argument('workspace', type=Path)
    make.add_argument('observer', type=Path)
    sub.add_parser('qualify')
    args = parser.parse_args()
    result = generate(args.workspace.resolve(strict=True), args.observer.resolve(strict=True)) if args.action == 'generate' else qualify(HERE)
    print(json.dumps(result, indent=2))
