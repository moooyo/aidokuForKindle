#!/usr/bin/env python3
"""Generate and qualify a fresh app-only stock operator from the archived v4 source."""

import argparse
import json
import os
from pathlib import Path
import re
import runpy
import stat
import subprocess


HERE = Path(__file__).resolve().parent
STOCK = runpy.run_path(str(HERE / 'stock_gui_device.py'))
change = STOCK['reversible']
DIAGNOSTIC, OPERATOR, PREFIX, SELECTED, RESTORED = (STOCK[key] for key in
    ('DIAGNOSTIC', 'OPERATOR', 'WORKSPACE', 'SELECTED', 'RESTORED'))
SUITES = {'recovery': 49, 'transport': 5, 'native': 3, 'firmware-timeout': 3,
          'admission': 8, 'lock': 5, 'gui-phases': 9, 'gui-stock': 15}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def private_directory(path):
    info = path.stat()
    return path.resolve(strict=True) == path and stat.S_ISDIR(info.st_mode) and info.st_uid == os.geteuid() and not info.st_mode & 0o077


def write(path, data, mode=0o600):
    fd = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, mode)
    with os.fdopen(fd, 'wb') as out:
        out.write(data if isinstance(data, bytes) else data.encode('utf-8'))
        out.flush()
        os.fsync(out.fileno())


def read_json(path):
    require(path.is_file() and not path.is_symlink() and 0 < path.stat().st_size <= 65536, 'Invalid qualification receipt')
    return json.loads(path.read_bytes())


def verify_guests(root):
    proof = read_json(root / 'gui-firmware-qualified.json')
    require(proof['diagnostic'] == DIAGNOSTIC and proof['control_source'] == 'f3e5070'
            and proof['physical_access'] is False and proof['ordinary_card_emulated'] is False
            and proof['exact_published_launcher_and_query'] is True
            and proof['program_bytes'] == (root / SELECTED).stat().st_size
            and {(row['profile'], row['visit']) for row in proof['profiles']}
                == {(p, i) for p in ('scribe', 'pw6') for i in (1, 2)}
            and len(proof['profiles']) == 4
            and all(row['guest_stopped'] and row['native_restore'] and row['fixture_cleaned']
                    and row['settings_roundtrip'] and row['same_frame_confirmed'] for row in proof['profiles']),
            'Missing repeatable qualification on both firmware profiles')
    return proof


def program_data(root):
    path = root / SELECTED
    require(path.is_file() and not path.is_symlink() and path.resolve() == path
            and os.access(path, os.X_OK) and 52 <= path.stat().st_size < 55_000_000, 'Invalid executable diagnostic input')
    data = path.read_bytes()
    require(data[:7] == b'\x7fELF\x01\x01\x01' and data[18:20] == b'\x28\x00'
            and int.from_bytes(data[36:40], 'little') & 0x600 == 0x400
            and b'aidoku: gui-phase v1 pid=' in data, 'Expected the reviewed ARM hard-float GUI diagnostic')
    return data


def prepare_source(body):
    old_lab = ("    lab = json.loads(plain(private_path('generation_lab')/'firmware-qualified.json', 65536))\n"
               "    require(lab['source'] == SOURCE and lab['diagnostic'] == DIAGNOSTIC and lab['physical_access'] is False\n"
               "            and {row['profile'] for row in lab['profiles'] if row['guest_stopped'] and row['exact_launcher_restoration_and_fixture_cleanup']}\n"
               "            == {'scribe', 'pw6'}, 'missing_double_firmware_qualification')\n")
    first = body.index("    tools = runpy.run_path(str(HERE/'generation_probe.py'))", body.index('def prepare_templates'))
    last = body.index('\n\nif __name__', first)
    return change(body, (
        ("DIAGNOSTIC = 'launcher-generation-v1'", f'DIAGNOSTIC = {DIAGNOSTIC!r}'),
        ("OPERATOR = 'stock-admission-v4'", f'OPERATOR = {OPERATOR!r}'),
        ("HERE.name.startswith('aidoku-stock-generation-20261127.')", f'HERE.name.startswith({PREFIX!r})'),
        ('def make_device(original, kind):\n', '''def make_device(original, kind):
    base = make_v4_device(original, kind)
    return runpy.run_path(str(HERE/'stock_gui_device.py'))['adapt_v4'](base, kind)


def make_v4_device(original, kind):
'''),
        ("        inputs['trace-launch.sh'] = plain(root/'diagnostic-launch.sh', 65536)",
         f"        inputs[{SELECTED!r}] = runpy.run_path(str(HERE/'prepare_stock_gui.py'))['program_data'](root)\n"
         "        require(inputs['reference/program.elf'] != inputs['trace-program.elf'], 'diagnostic_matches_installed_program')"),
        (old_lab, "    runpy.run_path(str(HERE/'prepare_stock_gui.py'))['verify_guests'](root)\n"),
        (body[first:last], '    runpy.run_path(str(HERE/\'prepare_stock_gui.py\'))[\'program_data\'](root)\n'),
    ))


def runner_source(body):
    start = body.index('    old = runpy.run_path(', body.index('def frame_decode'))
    end = body.index('\n\ndef pin(', start)
    return change(body, (
        ("DIAGNOSTIC = 'launcher-generation-v1'", f'DIAGNOSTIC = {DIAGNOSTIC!r}'),
        ("OPERATOR = 'stock-admission-v4'", f'OPERATOR = {OPERATOR!r}'),
        ("HERE.name.startswith('aidoku-stock-generation-20261127.')", f'HERE.name.startswith({PREFIX!r})'),
        ("'clock', 'trace-launch.sh', 'input/dispatch.sh'", f"'clock', {SELECTED!r}, 'input/dispatch.sh'"),
        ("                if member.name == 'trace-launch.sh':\n"
         "                    require(archive.extractfile(member).read() == plain(root/'diagnostic-launch.sh'), 'changed_scoped_launcher')\n",
         f"                if member.name == {SELECTED!r}:\n"
         "                    expected = runpy.run_path(str(HERE/'prepare_stock_gui.py'))['program_data'](root)\n"
         "                    require(archive.extractfile(member).read() == expected, 'changed_scoped_program')\n"),
        (body[start:end], "    return runpy.run_path(str(HERE/'stock_gui_report.py'))['decode'](raw, kind)\n"),
        ("raw.splitlines().count(b'STOCK_PROGRAM_IDENTICAL') == 1", f"raw.splitlines().count({RESTORED.encode('ascii')!r}) == 1"),
        ("report['published_program_identical'] = True", "report['official_program_restored'] = True"),
        ("'temporary_launcher_mount_permitted': kind == 'measure'", "'temporary_program_mount_permitted': kind == 'measure'"),
        ("'bounded_busy_finalization_fixture_passed', 'shared_operation_lock_scope_verified'))",
         "'bounded_busy_finalization_fixture_passed', 'shared_operation_lock_scope_verified',\n"
         "                    'app_only_mount_recovery_verified', 'gui_firmware_qualification_verified'))"),
    ))


def recovery_source(body):
    return change(body, (
        ('bind_launcher() { : >"$model/bound_mount"; }', 'bind_program() { : >"$model/bound_mount"; }'),
        ('restore_launcher() {', 'restore_program() {'),
        ('click_completion_unverified\\n    restore_launcher', 'click_completion_unverified\\n    restore_program'),
        ('    if [ -e "$model/before_tap" ]; then fail simulated_disconnect_before_tap; fi\n',
         '    bind_program\n    if [ -e "$model/before_tap" ]; then fail simulated_disconnect_before_tap; fi\n'),
        ('printf \'trace fixture\\n\' >"$stage/trace-launch.sh"', f'printf \'trace fixture\\n\' >"$stage/{SELECTED}"'),
    ))


def generate(root, program, firmware):
    require(root.parent == Path('/root') and root.name.startswith(PREFIX) and private_directory(root),
            'Use a fresh private stock GUI workspace on test-env')
    for path in (program, firmware):
        require(path.is_file() and not path.is_symlink() and path.resolve() == path, 'Use private plain input files')
    write(root / SELECTED, program.read_bytes(), 0o700)
    write(root / 'gui-firmware-qualified.json', firmware.read_bytes())
    verify_guests(root)
    program_data(root)
    adapters = {'prepare_stock_generation.py': prepare_source, 'run_stock_generation.py': runner_source,
                'test_stock_generation_recovery.py': recovery_source}
    support = ('generation_probe.py', 'generation_phase_records.py', 'stock_private_inputs.py', 'stock_lock_fence.sh',
               'stock_operation.sh', 'stock_readback.sh', 'stock_navigation_recovery.sh', 'stock_tap_recovery.sh',
               'test_stock_admission.py', 'test_stock_generation_transport.py', 'test_stock_lock_fence.py',
               'test_stock_native_navigation.py', 'test_stock_timeout_abi.py', 'test_gui_phases.py', 'gui_phase_sources.py',
               'gui_phase_trace.rs', 'gui_phase_report.py', 'portrait_phase_sources.py', 'prepare_stock_gui.py',
               'stock_gui_device.py', 'stock_gui_report.py', 'test_stock_gui.py')
    for name in (*support, *adapters):
        data = (HERE / name).read_bytes()
        if name in adapters:
            data = adapters[name](data.decode('utf-8')).encode('utf-8')
            compile(data, name, 'exec')
        write(root / name, data)
    (root / 'logs').mkdir(mode=0o700)
    proc = subprocess.run(['python3', '-IB', str(root / 'prepare_stock_generation.py'), 'prepare'], check=True, capture_output=True)
    return json.loads(proc.stdout)


def qualify(root):
    require(root == HERE and root.parent == Path('/root') and root.name.startswith(PREFIX) and private_directory(root),
            'Qualify only the generated private operator')
    prep = runpy.run_path(str(root / 'prepare_stock_generation.py'))
    host = runpy.run_path(str(root / 'run_stock_generation.py'))
    require(not any(root.glob('attempt-*')) and all(not (root / p).exists() for p in
                ('measure', 'fresh-artwork.guard', 'locator-qualified.json', 'locator-sent.json', 'measure-sent.json')),
            'Live plan was already consumed')
    for suite, count in SUITES.items():
        output = (root / 'logs' / f'{suite}.log').read_text()
        require(output.splitlines()[-1] == 'OK' and re.search(rf'^Ran {count} tests? in ', output, re.M),
                f'Incomplete qualification: {suite}')
    verify_guests(root)
    program_data(root)
    for kind, leaf in (('locator', 'locator/device.sh'), ('measure', 'measure-template.sh')):
        base = prep['plain'](prep['private_path']('stock_templates') / leaf, 65536)
        require(prep['make_device'](base, kind) == (root / f'{kind}-template.sh').read_bytes(), 'Changed device templates')
    _, payload, space = host['check_plan'](root, 'locator')
    preflight = read_json(root / 'logs/preflight.log')
    require(preflight['host_preflight'] and preflight['physical_access'] is False and preflight['lease_acquired'] is False
            and preflight['shared_operation_lock_module_available'] and preflight['kind'] == 'locator'
            and preflight['source'] == prep['SOURCE'] and preflight['diagnostic'] == DIAGNOSTIC and preflight['operator'] == OPERATOR
            and preflight['framed_bytes'] == payload.stat().st_size and preflight['space_kib'] == space, 'Wrong locator preflight')
    result = {key: True for key in ('both_integrated_device_variants_verified', 'linux_disconnection_fixtures_passed',
              'guarded_arm_home_to_library_recovery_verified', 'read_only_admission_fixtures_passed',
              'snapshot_and_prearm_refusal_details_verified', 'diagnostic_details_do_not_authorize_retry_or_release',
              'scribe_5195_direct_kill_verified', 'hard_timeout_closeout_fixture_passed', 'firmware_watchdog_journal_fd_scope_verified',
              'bounded_busy_finalization_fixture_passed', 'shared_operation_lock_scope_verified',
              'app_only_mount_recovery_verified', 'gui_firmware_qualification_verified')}
    result.update(source=prep['SOURCE'], diagnostic=DIAGNOSTIC, operator=OPERATOR, physical_access=False,
                  targeted_checks=SUITES, locator_preflighted=True, real_measurement_sealed=False)
    host['save'](root / host['QUALIFICATION'], result)
    return result


if __name__ == '__main__':
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest='action', required=True)
    create = actions.add_parser('generate')
    for name in ('root', 'program', 'firmware'):
        create.add_argument(name, type=Path)
    actions.add_parser('qualify')
    args = parser.parse_args()
    data = generate(args.root, args.program, args.firmware) if args.action == 'generate' else qualify(HERE)
    print(json.dumps(data, indent=2))
