#!/usr/bin/env python3
"""Prepare only a no-input locator for the combined ordinary-card diagnostic."""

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
G = runpy.run_path(str(HERE / 'prepare_stock_gui.py'))
D = runpy.run_path(str(HERE / 'stock_preload_device.py'))
S = runpy.run_path(str(HERE / 'stock_preload_sources.py'))
private_path = runpy.run_path(str(HERE / 'stock_private_inputs.py'))['private_path']
require, write, private_directory, read_json = (G[k] for k in ('require', 'write', 'private_directory', 'read_json'))
reversible = D['reversible']
DIAGNOSTIC, OPERATOR, PREFIX, SELECTED, RESTORED = (D[k] for k in ('DIAGNOSTIC', 'OPERATOR', 'WORKSPACE', 'SELECTED', 'RESTORED'))
SUITES = {'recovery': 49, 'transport': 5, 'native': 3, 'firmware-timeout': 2, 'admission': 8, 'lock': 5,
          'preload': 10, 'paired-mounts': 9}


def executable_identity(root, *, expected=None):
    info = (root / SELECTED).lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == 0o700
            and info.st_nlink == 1, 'Expected one private staged executable')
    observed = [info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns]
    require(expected is None or expected == observed, 'Qualified diagnostic executable file changed')
    return observed


def qualified_inputs(root, work, guests, names):
    bundle = private_path('development_release') / 'aidoku-kindle-development.zip'
    proof = guests['qualify'](work, bundle, names)
    # The receipt is about these bytes, not just another binary of the same
    # size. Recheck while the retained built guest inputs are still available.
    require(program_data(root) == (work / 'bin/aidoku').read_bytes()
            and launcher_data(root) == (work / 'diagnostic-launch.sh').read_bytes()
            and proof == firmware_proof(root), 'Staged program did not match the replayed guest inputs')
    verify_guests(root)
    return proof


def program_data(root):
    path = root / SELECTED
    require(path.is_file() and not path.is_symlink() and path.resolve() == path
            and os.access(path, os.X_OK) and 52 <= path.stat().st_size < 55_000_000, 'Invalid combined executable')
    data = path.read_bytes()
    require(data[:7] == b'\x7fELF\x01\x01\x01' and data[18:20] == b'\x28\x00'
            and int.from_bytes(data[36:40], 'little') & 0x600 == 0x400
            and S['GUI'] + b' pid=' in data and S['PUBLISHER'] in data
            and b'aidoku: gui-phase v1 pid=' not in data and b'aidoku: gui-phase v2 pid=' not in data,
            'Expected the reviewed ARM hard-float combined diagnostic')
    return data


def launcher_data(root):
    path = root / 'diagnostic-launch.sh'
    require(path.is_file() and not path.is_symlink() and 0 < path.stat().st_size < 65536, 'Missing trace launcher')
    with zipfile.ZipFile(private_path('development_release') / 'aidoku-kindle-development.zip') as published:
        control = published.read('aidoku/launch.sh')
    data = path.read_bytes()
    require(data == S['launcher'](control), 'Not the exact published launcher with the reviewed trace')
    return data


def firmware_proof(root):
    proof = read_json(root / 'preload-firmware.json')
    require(proof['diagnostic'] == DIAGNOSTIC and proof['control_source'] == 'f3e5070'
            and proof['physical_access'] is False and proof['stock_card_emulated'] is False
            and proof['launcher_exact_reversible_overlay'] is True and proof['published_query_unchanged'] is True
            and proof.get('target_profile') == 'scribe' and proof['program_bytes'] == (root / SELECTED).stat().st_size
            and 1 <= len(proof['profiles']) <= 2 and all(p['profile'] == 'scribe' for p in proof['profiles'])
            and len({p['cohort'] for p in proof['profiles']}) == len(proof['profiles']),
            'Wrong Scribe firmware proof')
    return proof


def verify_guests(root):
    proof = firmware_proof(root)
    require(all(p['guest_stopped'] is True and p['native_restore_and_fixture_cleanup'] is True
                and p['firmware'] == '5.20.1' and p['geometry'] == [1860, 2480]
                and [r['slot'] for r in p['visits']] == ['first', 'reopen']
                for p in proof['profiles']), 'Invalid fixed-slot Scribe firmware custody')
    require(any(all(r['passed'] is True and r.get('same_frame_confirmed') is True for r in p['visits'])
                for p in proof['profiles']), 'Missing an intact two-start Scribe cohort')
    return proof


def generate_prepare(body):
    start = body.index("    lab = json.loads(plain(private_path('generation_lab')")
    end = body.index('    prepare_templates(root)\n', start)
    begin_templates = body.index("    tools = runpy.run_path(str(HERE/'generation_probe.py'))", body.index('def prepare_templates'))
    end_templates = body.index('\n\nif __name__', begin_templates)
    return reversible(body, (
        ("DIAGNOSTIC = 'launcher-generation-v1'", f'DIAGNOSTIC = {DIAGNOSTIC!r}'),
        ("OPERATOR = 'stock-admission-v4'", f'OPERATOR = {OPERATOR!r}'),
        ("HERE.name.startswith('aidoku-stock-generation-20261127.')", f'HERE.name.startswith({PREFIX!r})'),
        ('def make_device(original, kind):\n', '''def make_device(original, kind):
    from_probe = runpy.run_path(str(HERE / 'stock_preload_device.py'))
    return from_probe['adapt_v4'](make_v4_device(original, kind), kind)


def make_v4_device(original, kind):
'''),
        ("        inputs['trace-launch.sh'] = plain(root/'diagnostic-launch.sh', 65536)\n",
         "        probe = runpy.run_path(str(HERE / 'prepare_stock_preload.py'))\n"
         "        inputs['trace-launch.sh'] = probe['launcher_data'](root)\n"
         "        inputs['trace-program.elf'] = probe['program_data'](root)\n"
         "        require(inputs['trace-program.elf'] != inputs['reference/program.elf'], 'probe_matches_installed_program')\n"),
        (body[start:end], "    probe = runpy.run_path(str(HERE / 'prepare_stock_preload.py'))\n"
                          "    probe['launcher_data'](root)\n    probe['program_data'](root)\n"),
        (body[begin_templates:end_templates], '    # The trace launcher was built and checked before preparing the locator.\n'),
    ))


def generate_runner(body):
    start = body.index('    old = runpy.run_path(', body.index('def frame_decode'))
    end = body.index('\n\ndef pin(', start)
    return reversible(body, (
        ("DIAGNOSTIC = 'launcher-generation-v1'", f'DIAGNOSTIC = {DIAGNOSTIC!r}'),
        ("OPERATOR = 'stock-admission-v4'", f'OPERATOR = {OPERATOR!r}'),
        ("HERE.name.startswith('aidoku-stock-generation-20261127.')", f'HERE.name.startswith({PREFIX!r})'),
        ("'clock', 'trace-launch.sh', 'input/dispatch.sh'", "'clock', 'trace-launch.sh', 'trace-program.elf', 'input/dispatch.sh'"),
        ("                if member.name == 'trace-launch.sh':\n"
         "                    require(archive.extractfile(member).read() == plain(root/'diagnostic-launch.sh'), 'changed_scoped_launcher')\n",
         "                if member.name in ('trace-launch.sh', 'trace-program.elf'):\n"
         "                    probe = runpy.run_path(str(HERE / 'prepare_stock_preload.py'))\n"
         "                    expected = probe['launcher_data' if member.name == 'trace-launch.sh' else 'program_data'](root)\n"
         "                    require(archive.extractfile(member).read() == expected, 'changed_preload_programs')\n"),
        (body[start:end], "    return runpy.run_path(str(HERE / 'stock_preload_report.py'))['decode'](raw, kind)\n"),
        ("raw.splitlines().count(b'STOCK_PROGRAM_IDENTICAL') == 1", f'raw.splitlines().count({RESTORED!r}) == 1'),
        ("report['published_program_identical'] = True", "report['original_program_and_launcher_restored'] = True"),
        ("'temporary_launcher_mount_permitted': kind == 'measure'", "'temporary_app_and_launcher_mounts_permitted': kind == 'measure'"),
        ("'bounded_busy_finalization_fixture_passed', 'shared_operation_lock_scope_verified'))",
         "'bounded_busy_finalization_fixture_passed', 'shared_operation_lock_scope_verified',\n"
         "                    'paired_mount_qualification_verified', 'combined_firmware_qualification_verified'))"),
        ("        require(args.max_visit_seconds >= minimum_visit_seconds(kind), 'invalid_visit_budget')\n",
         "        require(qualification.get('target_profile') == 'scribe', 'wrong_physical_target_profile')\n"
         "        probe = runpy.run_path(str(HERE / 'prepare_stock_preload.py'))\n"
         "        probe['verify_guests'](HERE)\n"
         "        probe['executable_identity'](HERE, expected=qualification['qualified_executable_identity'])\n"
         "        require(args.max_visit_seconds >= minimum_visit_seconds(kind), 'invalid_visit_budget')\n"),
    ))


def recovery_fixture(body):
    return reversible(body, (
        ('bind_launcher() { : >"$model/bound_mount"; }', 'bind_preload() { : >"$model/bound_mount"; }'),
        ('    if [ -e "$model/before_tap" ]; then fail simulated_disconnect_before_tap; fi\n',
         '    bind_preload\n    if [ -e "$model/before_tap" ]; then fail simulated_disconnect_before_tap; fi\n'),
        ('printf \'trace fixture\\n\' >"$stage/trace-launch.sh"',
         'printf \'trace fixture\\n\' >"$stage/trace-launch.sh"; cp "$stage/trace-launch.sh" "$stage/trace-program.elf"'),
    ))


def generate(root, program, launcher, firmware):
    require(root.parent == Path('/root') and root.name.startswith(PREFIX) and private_directory(root),
            'Use a new private combined stock workspace on test-env')
    require(not any(root.iterdir()), 'Use an empty combined stock workspace')
    for path in (program, launcher, firmware):
        require(path.is_file() and not path.is_symlink() and path.resolve() == path, 'Use private plain input files')
    write(root / SELECTED, program.read_bytes(), 0o700)
    write(root / 'diagnostic-launch.sh', launcher.read_bytes())
    write(root / 'preload-firmware.json', firmware.read_bytes())
    program_data(root)
    launcher_data(root)
    firmware_proof(root)
    adapters = {'prepare_stock_generation.py': generate_prepare, 'run_stock_generation.py': generate_runner,
                'test_stock_generation_recovery.py': recovery_fixture}
    support = ('generation_probe.py', 'generation_phase_records.py', 'stock_private_inputs.py', 'stock_lock_fence.sh',
               'stock_operation.sh', 'stock_readback.sh', 'stock_navigation_recovery.sh', 'stock_tap_recovery.sh',
               'test_stock_admission.py', 'test_stock_generation_transport.py', 'test_stock_lock_fence.py',
               'test_stock_native_navigation.py', 'test_stock_timeout_abi.py', 'test_gui_phases.py', 'gui_phase_sources.py',
               'gui_phase_trace.rs', 'gui_phase_report.py', 'portrait_phase_sources.py', 'portrait_phase_trace.rs',
               'portrait_phase_report.py', 'launcher_coarse_report.py', 'prepare_stock_gui.py', 'stock_gui_device.py',
               'stock_gui_report.py', 'prepare_stock_preload.py', 'stock_preload_sources.py', 'stock_preload_device.py',
               'stock_preload_report.py', 'stock_preload_mounts.sh', 'test_stock_preload.py', 'test_stock_preload_mounts.py')
    for name in (*support, *adapters):
        data = (HERE / name).read_bytes()
        if name in adapters:
            data = adapters[name](data.decode('utf-8')).encode('utf-8')
            compile(data, name, 'exec')
        write(root / name, data)
    (root / 'logs').mkdir(mode=0o700)
    proc = subprocess.run(['python3', '-IB', str(root / 'prepare_stock_generation.py'), 'prepare'],
                          check=True, capture_output=True, timeout=120)
    return json.loads(proc.stdout)


def qualify(root, work, guests, names):
    require(root == HERE and root.parent == Path('/root') and root.name.startswith(PREFIX) and private_directory(root),
            'Qualify only the generated private combined operator')
    prep = runpy.run_path(str(root / 'prepare_stock_generation.py'))
    host = runpy.run_path(str(root / 'run_stock_generation.py'))
    selected = executable_identity(root)
    qualified_inputs(root, work, guests, names)
    executable_identity(root, expected=selected)
    require(not any(root.glob('attempt-*')) and all(os.path.lexists(root / name) is False for name in
                ('measure', 'fresh-artwork.guard', 'locator-qualified.json', 'locator-sent.json', 'measure-sent.json')),
            'Expected a fresh workspace with no live measurement packet')
    for suite, count in SUITES.items():
        log = (root / 'logs' / f'{suite}.log').read_text(encoding='utf-8')
        require(log.splitlines()[-1] == 'OK' and re.search(rf'^Ran {count} tests? in ', log, re.M), f'Incomplete qualification: {suite}')
    for kind, leaf in (('locator', 'locator/device.sh'), ('measure', 'measure-template.sh')):
        base = prep['plain'](private_path('stock_templates') / leaf, 65536)
        require(prep['make_device'](base, kind) == (root / f'{kind}-template.sh').read_bytes(), 'Changed device template')
    _, payload, space = host['check_plan'](root, 'locator')
    preflight = read_json(root / 'logs/preflight.log')
    require(preflight['host_preflight'] is True and preflight['physical_access'] is False and preflight['lease_acquired'] is False
            and preflight['shared_operation_lock_module_available'] is True and preflight['kind'] == 'locator'
            and preflight['source'] == prep['SOURCE'] and preflight['diagnostic'] == DIAGNOSTIC and preflight['operator'] == OPERATOR
            and preflight['framed_bytes'] == payload.stat().st_size and preflight['space_kib'] == space, 'Wrong locator preflight')
    result = {key: True for key in ('both_integrated_device_variants_verified', 'linux_disconnection_fixtures_passed',
              'guarded_arm_home_to_library_recovery_verified', 'read_only_admission_fixtures_passed',
              'snapshot_and_prearm_refusal_details_verified', 'diagnostic_details_do_not_authorize_retry_or_release',
              'scribe_5195_direct_kill_verified', 'hard_timeout_closeout_fixture_passed', 'firmware_watchdog_journal_fd_scope_verified',
              'bounded_busy_finalization_fixture_passed', 'shared_operation_lock_scope_verified',
              'paired_mount_qualification_verified', 'combined_firmware_qualification_verified')}
    result.update(source=prep['SOURCE'], diagnostic=DIAGNOSTIC, operator=OPERATOR, target_profile='scribe',
                  physical_access=False, targeted_checks=SUITES, locator_preflighted=True, real_measurement_sealed=False)
    host['save'](root / host['QUALIFICATION'], result | {'qualified_executable_identity': selected})
    return result


if __name__ == '__main__':
    os.umask(0o077)
    cli = argparse.ArgumentParser(description=__doc__)
    sub = cli.add_subparsers(dest='action', required=True)
    create = sub.add_parser('generate')
    for name in ('root', 'program', 'launcher', 'firmware'):
        create.add_argument(name, type=Path)
    confirm = sub.add_parser('qualify')
    confirm.add_argument('work', type=Path)
    confirm.add_argument('cohorts', nargs='+', metavar='PROFILE:SUFFIX')
    args = cli.parse_args()
    if args.action == 'generate':
        result = generate(*(getattr(args, name).resolve(strict=True) for name in ('root', 'program', 'launcher', 'firmware')))
    else:
        work = args.work.resolve(strict=True)
        require(work.parent == Path('/root') and work.name.startswith('aidoku-gui-startup-preload-')
                and private_directory(work), 'Wrong private firmware workspace')
        guests = runpy.run_path(str(work / 'tooling/stock_preload_guests.py'))
        result = qualify(HERE, work, guests, args.cohorts)
    print(json.dumps(result, indent=2))
