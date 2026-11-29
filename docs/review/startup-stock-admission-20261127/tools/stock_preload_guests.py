#!/usr/bin/env python3
"""Exercise the exact combined probe through the managed entry in two firmware guests."""

import argparse
import json
from pathlib import Path
import re
import runpy
import zipfile


HERE = Path(__file__).resolve().parent
C = runpy.run_path(str(HERE / 'prepare_launcher_coarse_guest.py'))
Q = runpy.run_path(str(HERE / 'qualify_launcher_coarse.py'))
P = runpy.run_path(str(HERE / 'stock_preload_report.py'))
S = runpy.run_path(str(HERE / 'stock_preload_sources.py'))
reversible, write, require = C['reversible'], C['write'], P['require']
DRIVER = (
    ('                       "export AIDOKU_LAUNCHER_DIAGNOSTICS=portrait-phases-v1; "\n',
     '                       "unset AIDOKU_LAUNCHER_DIAGNOSTICS; "\n'),
    ('            analyzer = runpy.run_path(str(self.repository.parent / "launcher_coarse_report.py"))\n',
     '            analyzer = runpy.run_path(str(self.repository.parent / "stock_preload_report.py"))\n'),
    ('''            result.checks["launcher_coarse"] = analyzer["summarize"](
                log_path.read_bytes(), owned, trace, result.checks, self.arguments.profile, self.coarse_tick_rate,
            )
''', '''            first = result.checks["initial_frame"]
            result.checks["launcher_preload"] = analyzer["intervals"](
                log_path.read_bytes(), self.arguments.profile, waiter=owned["waiter"], worker=owned["worker"],
                gui=owned["gui"], birth_ticks=owned["birth_ticks"], rate=self.coarse_tick_rate,
                initial=(first["frame_sequence"], first["marker"]), projection=("nonempty", "nonempty"),
            )
            require(trace["process_id"] == owned["gui"], "Library and loaded diagnostic are not the same process")
'''),
)


def prepare(work, bundle):
    require(work.parent == Path('/root') and work.name.startswith('aidoku-gui-startup-preload-')
            and not work.stat().st_mode & 0o077, 'Use a new private preload firmware lab on test-env')
    with zipfile.ZipFile(bundle) as published:
        control = published.read(C['LAUNCHER'])
        require((work / 'source/packaging/kindle/launch.sh').read_bytes() == control
                and (work / 'diagnostic-launch.sh').read_bytes() == S['launcher'](control), 'Wrong exact launcher input')
        write(work / 'bin/aidoku-native-query', published.read(C['QUERY']))
    driver = reversible((work / 'guest-driver.py').read_text(encoding='utf-8'), C['DRIVER'])
    driver = reversible(driver, DRIVER)
    compile(driver, '<generated combined startup driver>', 'exec')
    runner = reversible((work / 'verify-firmware.sh').read_text(encoding='utf-8'), C['GUI']['RUNNER'])
    runner = reversible(runner, (('aidoku-gui-phases-$suffix', 'aidoku-preload-$suffix'),))
    wrapper = C['GUI']['direct_helper_wrapper']((work / 'source/packaging/tests/emulator-wrapper.sh').read_text())
    write(work / 'coarse-qa-wrapper.sh', wrapper.encode('utf-8'))
    write(work / 'verify-preload-firmware.sh', runner.encode('utf-8'))
    write(work / 'source/scripts/verify-launcher-only-qa.py', driver.encode('utf-8'))
    for leaf in ('stock_preload_report.py', 'launcher_coarse_report.py', 'portrait_phase_report.py', 'gui_phase_report.py'):
        write(work / leaf, (HERE / leaf).read_bytes())


def cohort(work, profile, suffix):
    machine, size = Q['PROFILES'][profile]
    log = (work / 'logs' / f'firmware-{profile}-{suffix}.log').read_text(encoding='utf-8').splitlines()
    require(log.count(f'{profile} guest native state restored and stopped') == 1
            and not any('Guest cleanup not verified' in row for row in log), 'Guest native state or stop not verified')
    path, = (work / f'firmware-{profile}-{suffix}').glob('run-*/report.json')
    report = json.loads(path.read_bytes())
    require(report['profile'] == profile and report['native_size'] == size
            and report['environment']['machine'] == machine and re.match(r'^Kindle 5\.20\.1(?: |$)', report['environment']['firmware'])
            and report['binary'] == str(work / 'bin/aidoku') and report['guest_launcher_restored'] is True
            and report['guest_fixture_cleaned'] is True and report['error'] is None, 'Wrong closed guest/firmware/program')
    cases = report['cases']
    require(len(cases) == len(C['ORDER']) == report['passed'] + report['failed']
            and report['passed'] == sum(case['passed'] is True for case in cases), 'Incomplete fixed slots')
    rows = []
    all_pids, elf = set(), None
    for slot, case in zip(C['ORDER'], cases, strict=True):
        name = f'startup-library-coarse-{slot}'
        checks = case['checks']
        require(case['name'] == name and checks.get('launcher_lock_removed') is True
                and checks.get('desktop_restored') is True, 'Wrong slot or unverified closeout')
        raw_path = path.parent / f'{name}.log'
        raw = raw_path.read_bytes() if raw_path.is_file() else b''
        row = {'slot': slot, 'passed': case['passed'] is True}
        if row['passed']:
            require(checks['same_staged_elf_and_fresh_processes'] is True and case['error'] is None
                    and checks['native_library_settings_round_trip'] is True and len(checks['visible_books']) == 6,
                    'Firmware Library or input checks incomplete')
            identity = checks['private_coarse_identity']
            pids = {identity[k] for k in ('waiter', 'worker', 'runner', 'gui')}
            require(not (all_pids & pids) and (elf is None or elf == identity['elf_stat']), 'Reused process or changed staged ELF')
            all_pids.update(pids)
            elf = identity['elf_stat']
            trace = json.loads((path.parent / f'{name}.trace.json').read_bytes())
            first = Q['checked_frames'](trace, checks)['initial_frame']
            require(trace['process_id'] == identity['gui'], 'Trace does not belong to the owned GUI')
            timing = P['intervals'](raw, profile, waiter=identity['waiter'], worker=identity['worker'], gui=identity['gui'],
                birth_ticks=identity['birth_ticks'], rate=100, initial=(first['frame_sequence'], first['marker']),
                projection=('nonempty', 'nonempty'))
            require(timing == checks['launcher_preload'], 'Joined probe did not replay')
            row['calibration'] = timing['calibration']
            row['same_frame_confirmed'] = True
        else:
            row['refusal'] = Q['visit_failure'](case['error'] or '', raw)
            if row['refusal'] == 'portrait_refused_before_gui':
                require(b' display_begin ' not in raw and b'aidoku: startup_library_submitted ' not in raw,
                        'Portrait refusal crossed the display boundary')
                row['publisher_checked_and_finishing_logged'] = all(
                    re.search(rb'^aidoku: stock-preload-publisher v1 ' + stage + rb' ', raw, re.M) is not None
                    for stage in (b'calibration_checked', b'publisher_finishing'))
                stderr = path.parent / f'{name}.portrait.stderr'
                row['publisher_stderr'] = ('not_retained' if not stderr.is_file() else
                                           'present' if stderr.stat().st_size else 'empty')
        rows.append(row)
    return {'profile': profile, 'firmware': '5.20.1', 'geometry': size, 'guest_stopped': True,
            'native_restore_and_fixture_cleanup': True, 'cohort': suffix, 'visits': rows}


def qualify(work, bundle, cohort_names):
    require(work.parent == Path('/root') and work.name.startswith('aidoku-gui-startup-preload-')
            and not work.stat().st_mode & 0o077, 'Use the private preload firmware lab on test-env')
    cohorts = [name.split(':', 1) for name in cohort_names]
    require(len(cohort_names) == len(set(cohort_names)) and all(len(entry) == 2 and entry[0] in Q['PROFILES']
            and re.fullmatch(r'[a-z0-9-]+', entry[1]) for entry in cohorts)
            and {entry[0] for entry in cohorts} == set(Q['PROFILES']), 'Provide distinct PROFILE:SUFFIX cohorts for both profiles')
    for profile in Q['PROFILES']:
        machine = Q['PROFILES'][profile][0]
        emulator = Path('/root/aidoku-emulator')
        for path in (emulator / f'run/{machine}.pid', emulator / f'eink-emulator/machines/{machine}/{machine}.qmp.sock'):
            require(not path.exists() and not path.is_symlink(), 'The named disposable guest still has control paths')
    with zipfile.ZipFile(bundle) as published:
        control = published.read(C['LAUNCHER'])
        require((work / 'source/packaging/kindle/launch.sh').read_bytes() == control
                and (work / 'diagnostic-launch.sh').read_bytes() == S['launcher'](control)
                and (work / 'bin/aidoku-native-query').read_bytes() == published.read(C['QUERY']), 'Wrong qualified launcher/query tuple')
    elf = (work / 'bin/aidoku').read_bytes()
    require(S['PUBLISHER'] in elf and S['GUI'] + b' pid=' in elf, 'Expected the combined diagnostic executable')
    rows = [cohort(work, profile, suffix) for profile, suffix in cohorts]
    return {'diagnostic': P['DIAGNOSTIC'], 'control_source': 'f3e5070', 'physical_access': False,
            'stock_card_emulated': False, 'published_query_unchanged': True, 'launcher_exact_reversible_overlay': True,
            'program_bytes': len(elf), 'profiles': rows}


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    sub = cli.add_subparsers(dest='action', required=True)
    for name in ('prepare', 'qualify'):
        cmd = sub.add_parser(name)
        cmd.add_argument('work', type=Path)
        cmd.add_argument('bundle', type=Path)
        if name == 'qualify':
            cmd.add_argument('cohorts', nargs='+', metavar='PROFILE:SUFFIX')
    args = cli.parse_args()
    work, bundle = (getattr(args, name).resolve(strict=True) for name in ('work', 'bundle'))
    if args.action == 'prepare':
        prepare(work, bundle)
    else:
        print(json.dumps(qualify(work, bundle, args.cohorts), indent=2))
