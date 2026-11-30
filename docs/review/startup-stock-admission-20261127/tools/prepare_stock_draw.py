#!/usr/bin/env python3
"""Qualify one Scribe ordinary-card draw visit using the existing app-only operator."""

import argparse
import json
import os
from pathlib import Path
import re
import runpy
import stat
import subprocess
import zipfile


HERE = Path(__file__).resolve().parent
G = runpy.run_path(str(HERE/'prepare_stock_gui.py'))
D = runpy.run_path(str(HERE/'stock_draw_report.py'))
GUARD = G['STOCK']
SOURCE = 'f3e5070577e74a29552f772491edac660ec62a53'
DIAGNOSTIC, OPERATOR, RESTORED = (D[k] for k in ('DIAGNOSTIC', 'OPERATOR', 'RESTORED'))
PREFIX = 'aidoku-stock-draw-'
SELECTED = G['SELECTED']
SUITES = {'recovery': 49, 'transport': 5, 'admission': 8, 'lock': 5, 'native': 3,
          'firmware-timeout': 2, 'draw-report': 6, 'draw-wire': 4, 'app-scope': 11}
private_path = runpy.run_path(str(HERE/'stock_private_inputs.py'))['private_path']
require, write, read_json = (G[k] for k in ('require', 'write', 'read_json'))


def change(text, *edits):
    for old, new in edits:
        require(old and text.count(old) == 1, f'Unexpected draw adapter anchor: {old.splitlines()[0]}')
        text = text.replace(old, new, 1)
    return text


def adapt_device(raw, kind):
    require(kind in ('locator', 'measure'), 'Invalid draw device mode')
    if kind == 'locator':
        return raw
    header = f'# AIDOKU_GENERATION_STOCK {kind}: {OPERATOR};'
    old_header = f'# AIDOKU_GENERATION_STOCK {kind}: {G["OPERATOR"]};'
    base = change(raw.decode('ascii'), (header, old_header)).encode('ascii')
    text = GUARD['adapt_v4'](base, kind).decode('ascii')
    start = text.index('    phase_row=$(printf', text.index('run_slot() {'))
    end = text.index('    emit_file trace ', start)
    program = D['export_awk']()
    require("'" not in program, 'Invalid draw AWK quoting')
    text = change(text,
        (old_header, header),
        (G['RESTORED'], RESTORED),
        (text[start:end], f'''    draw_rows=$(printf '%s\\n' "$delta" | awk -v worker="$worker" -v stamp="$1" -v sequence="$2" \\
        -v marker="$3" -v shelf="$4" -v grid="$5" '{program}') || fail draw_record_export
    printf 'STOCK_DRAW_BIND %s %s %s\\n' "$name" "$worker" "$gui"
    printf '%s\\n' "$draw_rows"
'''),
        ('        absent "$state/program-mount-id" || line "$state/program-mount-id" "$id" || exit 1',
         '''        # Only the just-completed mount call can discover the ID.
        if [ "${2:-}" = discover ]; then
            absent "$state/program-mount-id" || exit 1
        else
            line "$state/program-mount-id" "$id" || exit 1
        fi'''),
        ('    id=$(read_program_mount) && number "$id"', '    id=$(read_program_mount /proc/self/mountinfo discover) && number "$id"'),
        ('    state_owned && stage_owned && same_boot && line "$state/armed" "$label" && stock_original &&\n',
         '    close_scope && stage_owned && line "$state/armed" "$label" && stock_original && unissued_owned_tap &&\n'),
        ('[ "$(read_program_mount)" = none ] && stock_original && no_overlay &&',
         '[ "$(read_program_mount)" = none ] && close_scope && stock_original && unissued_owned_tap && no_overlay &&'),
        ('    stock_original && inspect_owned_tap || exit 1', '    close_scope && stock_original && inspect_owned_tap || exit 1'),
        ('        [ "$(read_program_mount)" = "$observed" ] && umount "$app" || exit 1',
         '        close_scope && inspect_owned_tap && [ "$(read_program_mount)" = "$observed" ] && umount "$app" || exit 1'),
        ('lock_line "$lock/runner-command" "$gui" && require_traced_program "/proc/$gui/mountinfo" || exit 1',
         '''lock_line "$lock/runner-command" "$gui" && require_traced_program "/proc/$gui/mountinfo" &&
        require_traced_program "/proc/$runner/mountinfo" && require_traced_program "/proc/$worker/mountinfo" || exit 1'''),
        ('        cmp -s "/proc/$waiter/root$home/launch.sh" "$stage/reference/aidoku/launch.sh" || exit 1',
         '''        cmp -s "/proc/$waiter/root$home/launch.sh" "$stage/reference/aidoku/launch.sh" &&
        cmp -s "/proc/$worker/root$home/launch.sh" "$stage/reference/aidoku/launch.sh" || exit 1'''),
        ('    stop_owned "$tuple" || fail ordinary_exit_ack',
         '    verify_visit_log "$out" && stop_owned "$tuple" || fail ordinary_exit_ack'))
    require(text.count('mount -o bind "$stage/trace-program.elf" "$app"') == text.count('mount -o bind ') == 1
            and text.count('&& umount "$app"') == 1 and text.count('input/dispatch.sh" tap ') == 1
            and text.count('/proc/self/mountinfo discover)') == 1 and 'trace-launch.sh' not in text,
            'Unexpected draw device mutation scope')
    encoded = text.encode('ascii')
    require(len(encoded) < 65536, 'Oversized draw device script')
    subprocess.run(['sh', '-n'], input=encoded, check=True)
    return encoded


def scope(text):
    return change(text,
        (f'DIAGNOSTIC = {G["DIAGNOSTIC"]!r}', f'DIAGNOSTIC = {DIAGNOSTIC!r}'),
        (f'OPERATOR = {G["OPERATOR"]!r}', f'OPERATOR = {OPERATOR!r}'),
        (f"HERE.name.startswith({G['PREFIX']!r})", f"HERE.name.startswith({PREFIX!r})"))


def prepare_source(body):
    return change(scope(G['prepare_source'](body)),
        ("runpy.run_path(str(HERE/'stock_gui_device.py'))['adapt_v4']", "runpy.run_path(str(HERE/'prepare_stock_draw.py'))['adapt_device']"),
        ("    runpy.run_path(str(HERE/'prepare_stock_gui.py'))['verify_guests'](root)\n", '')
    ).replace('prepare_stock_gui.py', 'prepare_stock_draw.py')


def runner_source(body):
    text = scope(G['runner_source'](body)).replace('prepare_stock_gui.py', 'prepare_stock_draw.py')
    return change(text,
        ('stock_gui_report.py', 'stock_draw_report.py'),
        (G['RESTORED'], RESTORED),
        ('gui_firmware_qualification_verified', 'draw_firmware_qualification_verified'),
        ("        require(args.max_visit_seconds >= minimum_visit_seconds(kind), 'invalid_visit_budget')\n",
         "        require(qualification.get('target_profile') == 'scribe', 'wrong_draw_target_profile')\n"
         "        draw = runpy.run_path(str(HERE/'prepare_stock_draw.py'))\n"
         "        draw['program_identity'](HERE/" + repr(SELECTED) + ", qualification['qualified_program_identity'])\n"
         "        require(args.max_visit_seconds >= minimum_visit_seconds(kind), 'invalid_visit_budget')\n"))


def app_scope_tests(body):
    # Keep the app-only packet, target, real-mount and executable checks. The
    # previous diagnostic's wire is covered by the new draw-specific suite.
    start = body.index('class Wire(unittest.TestCase):')
    end = body.index('class Plan(unittest.TestCase):', start)
    return change(body[:start]+body[end:],
        ('    def test_owned_bind_without_published_id_can_be_recovered_not_timed(self):',
         '    def test_bind_without_registered_id_is_not_owned_for_recovery(self):'),
        ('''        self.call('bind_program && rm "$state/program-mount-id"')
        self.call('require_traced_program /proc/self/mountinfo', 1)
        self.call('restore_program')
        self.assertEqual(self.app.read_bytes(), self.original.read_bytes())''',
         '''        self.call('bind_program && rm "$state/program-mount-id"')
        self.call('require_traced_program /proc/self/mountinfo', 1)
        self.call('restore_program', 1)
        self.assertTrue(self.app.samefile(self.selected))'''),
        ('same_boot() { [ ! -e "$root/changed-boot" ]; }',
         'same_boot() { [ ! -e "$root/changed-boot" ]; }\nclose_scope() { same_boot && state_owned; }\nunissued_owned_tap() { inspect_owned_tap; }'))


def workspace(path, prefix):
    require(path.parent == Path('/root') and path.name.startswith(prefix) and G['private_directory'](path),
            'Expected a private draw workspace on test-env')


def program_identity(path, expected=None):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.geteuid() and info.st_nlink == 1
            and stat.S_IMODE(info.st_mode) == 0o700 and 52 <= info.st_size < 55_000_000, 'Invalid private draw ELF')
    stamp = [info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns]
    require(expected is None or stamp == expected, 'Qualified draw ELF identity changed')
    return stamp


def elf_bytes(path):
    identity = program_identity(path)
    data = path.read_bytes()
    program_identity(path, identity)
    require(data[:7] == b'\x7fELF\x01\x01\x01' and data[18:20] == b'\x28\x00'
            and int.from_bytes(data[36:40], 'little') & 0x600 == 0x400
            and all(b'aidoku: '+tag in data for tag in (b'startup_library_submitted boottime_us=', b'startup_stage_diag main_us=',
                b'startup_transition sequence=', b'startup_draw_cpu sequence='))
            and not any(tag in data for tag in (b'aidoku: gui-phase v1', b'aidoku: stock-preload-')),
            'Expected the reviewed first Library draw ELF')
    return data


def program_data(root):
    return elf_bytes(root/SELECTED)


def release_bundle():
    path = private_path('development_release')
    proof = read_json(path/'development-verification.json')
    require(proof['source'] == SOURCE and proof['all_members_match_staging'] is True and proof['zip_integrity'] is True,
            'Wrong published first Library draw control')
    return path/'aidoku-kindle-development.zip'


def firmware_proof(lab, root):
    workspace(lab, 'aidoku-first-library-draw.')
    emulator = private_path('emulator')
    machine = 'aidoku-scribe1-5201'
    for path in (emulator/f'run/{machine}.pid', emulator/f'eink-emulator/machines/{machine}/{machine}.qmp.sock'):
        require(not os.path.lexists(path), 'Scribe guest still has a control path')
    log = (lab/'logs/firmware-scribe-stock-draw.log').read_text(encoding='utf-8').splitlines()
    require(log.count('scribe guest native state restored and stopped') == 1
            and not any('Guest cleanup not verified' in line for line in log), 'Scribe guest shutdown not verified')
    file, = (lab/'firmware-scribe-stock-draw').glob('run-*/report.json')
    proof = read_json(file)
    require(proof['profile'] == 'scribe' and proof['native_size'] == [1860, 2480]
            and proof['environment']['machine'] == machine and proof['environment']['firmware'].startswith('Kindle 5.20.1 ')
            and proof['binary'] == str(lab/'bin/aidoku') and proof['guest_launcher_unchanged'] is True
            and proof['guest_fixture_cleaned'] is True and proof['passed'] == 1 and proof['failed'] == 0
            and proof['error'] is None, 'Unclosed or incorrect Scribe firmware proof')
    case, = proof['cases']
    checks = case['checks']
    require(case['name'] == 'startup-library-with-helper' and case['passed'] is True and case['error'] is None
            and checks['native_library_settings_round_trip'] is True and checks['desktop_restored'] is True
            and checks['launcher_lock_removed'] is True and checks['visible_books'] == [], 'Missing Scribe Library or restoration checks')
    name = file.parent/case['name']
    owned = checks['private_draw_identity']
    trace = json.loads(name.with_suffix('.trace.json').read_bytes())
    sample = D['P']['summarize'](name.with_suffix('.log').read_bytes(), owned['worker'])
    require(D['P']['check_guest_frame'](sample, trace, owned['gui']) == checks['first_library_draw'],
            'Scribe guest frame accounting did not replay')
    with zipfile.ZipFile(release_bundle()) as bundle:
        require((lab/'source/packaging/kindle/launch.sh').read_bytes() == bundle.read('aidoku/launch.sh')
                and (lab/'bin/aidoku-native-query').read_bytes() == bundle.read('aidoku/app/aidoku-native-query'),
                'Guest launcher or query differs from published bytes')
    require(program_data(root) == elf_bytes(lab/'bin/aidoku'), 'Staged draw ELF differs from the verified guest executable')
    return checks['first_library_draw']


def generate(root, lab, observer):
    workspace(root, PREFIX)
    workspace(lab, 'aidoku-first-library-draw.')
    require(not any(root.iterdir()), 'Use a new empty stock draw workspace')
    prep = runpy.run_path(str(HERE/'prepare_stock_generation.py'))
    write(root/SELECTED, elf_bytes(lab/'bin/aidoku'), 0o700)
    adapters = {'prepare_stock_generation.py': prepare_source, 'run_stock_generation.py': runner_source,
                'test_stock_generation_recovery.py': G['recovery_source'], 'test_stock_gui.py': app_scope_tests}
    support = ('generation_probe.py', 'generation_phase_records.py', 'stock_private_inputs.py', 'stock_lock_fence.sh',
               'stock_operation.sh', 'stock_readback.sh', 'stock_navigation_recovery.sh', 'stock_tap_recovery.sh',
               'test_stock_admission.py', 'test_stock_generation_transport.py', 'test_stock_lock_fence.py',
               'test_stock_native_navigation.py', 'test_stock_timeout_abi.py', 'test_gui_phases.py', 'gui_phase_sources.py',
               'gui_phase_trace.rs', 'gui_phase_report.py', 'portrait_phase_sources.py', 'prepare_stock_gui.py',
               'stock_gui_device.py', 'stock_gui_report.py', 'first_library_draw_report.py', 'test_first_library_draw_report.py',
               'prepare_stock_draw.py', 'stock_draw_report.py', 'test_stock_draw.py')
    for name in (*support, *adapters):
        data = (HERE/name).read_bytes()
        if name in adapters:
            data = adapters[name](data.decode('utf-8')).encode('utf-8')
            compile(data, name, 'exec')
        write(root/name, data)
    require(observer.name == 'observer.py', 'Wrong framebuffer observer')
    write(root/'observer.py', prep['plain'](observer, 65536))
    (root/'logs').mkdir(mode=0o700)
    result = subprocess.run(['python3', '-IB', str(root/'prepare_stock_generation.py'), 'prepare'],
                            check=True, stdout=subprocess.PIPE, timeout=120)
    return json.loads(result.stdout)


def qualify(root, lab):
    workspace(root, PREFIX)
    prep = runpy.run_path(str(root/'prepare_stock_generation.py'))
    host = runpy.run_path(str(root/'run_stock_generation.py'))
    require(not any(root.glob('attempt-*')) and all(not os.path.lexists(root/name) for name in (
        'measure', 'fresh-artwork.guard', 'locator-qualified.json', 'locator-sent.json', 'measure-sent.json')),
        'Stock draw visit has already been used')
    selected = program_identity(root/SELECTED)
    firmware_proof(lab, root)
    program_identity(root/SELECTED, selected)
    for suite, count in SUITES.items():
        log = (root/'logs'/f'{suite}.log').read_text(encoding='utf-8')
        require(log.splitlines()[-1] == 'OK' and re.search(rf'^Ran {count} tests? in ', log, re.M), f'Incomplete qualification: {suite}')
    for kind, leaf in (('locator','locator/device.sh'), ('measure','measure-template.sh')):
        original = prep['plain'](private_path('stock_templates')/leaf, 65536)
        require(prep['make_device'](original, kind) == host['script_at'](root/f'{kind}-template.sh', kind), 'Changed device template')
    _, payload, space = host['check_plan'](root, 'locator')
    proof = host['load'](root/'logs/preflight.log')
    require(proof['source'] == SOURCE and proof['diagnostic'] == DIAGNOSTIC and proof['operator'] == OPERATOR
            and proof['kind'] == 'locator' and proof['host_preflight'] is True and proof['physical_access'] is False
            and proof['lease_acquired'] is False and proof['shared_operation_lock_module_available'] is True
            and proof['framed_bytes'] == payload.stat().st_size and proof['space_kib'] == space, 'Wrong draw locator preflight')
    result = dict.fromkeys(('both_integrated_device_variants_verified', 'linux_disconnection_fixtures_passed',
        'guarded_arm_home_to_library_recovery_verified', 'read_only_admission_fixtures_passed',
        'snapshot_and_prearm_refusal_details_verified', 'diagnostic_details_do_not_authorize_retry_or_release',
        'scribe_5195_direct_kill_verified', 'hard_timeout_closeout_fixture_passed', 'firmware_watchdog_journal_fd_scope_verified',
        'bounded_busy_finalization_fixture_passed', 'shared_operation_lock_scope_verified', 'app_only_mount_recovery_verified',
        'draw_firmware_qualification_verified'), True)
    result.update(source=SOURCE, operator=OPERATOR, diagnostic=DIAGNOSTIC, target_profile='scribe', physical_access=False,
                  targeted_checks=SUITES, locator_preflighted=True, real_measurement_sealed=False)
    host['save'](root/host['QUALIFICATION'], result | {'qualified_program_identity': selected})
    return result


if __name__ == '__main__':
    os.umask(0o077)
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(dest='action', required=True)
    create = commands.add_parser('generate')
    for key in ('root','lab','observer'):
        create.add_argument(key, type=Path)
    commands.add_parser('qualify').add_argument('lab', type=Path)
    args = cli.parse_args()
    result = (generate(*(getattr(args, key).resolve(strict=True) for key in ('root','lab','observer')))
              if args.action == 'generate' else qualify(HERE, args.lab.resolve(strict=True)))
    print(json.dumps(result, indent=2))
