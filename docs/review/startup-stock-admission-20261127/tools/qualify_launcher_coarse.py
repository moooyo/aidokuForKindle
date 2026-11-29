#!/usr/bin/env python3
"""Export only relative timings from closed, fixed-slot firmware reopen pairs."""

import argparse
import json
from pathlib import Path
import re
import runpy
import zipfile


HERE = Path(__file__).resolve().parent
P = runpy.run_path(str(HERE / 'launcher_coarse_report.py'))
PREP = runpy.run_path(str(HERE / 'prepare_launcher_coarse_guest.py'))
require = P['require']
ORDER = PREP['ORDER']
PROFILES = {'scribe': ('aidoku-scribe1-5201', [1860, 2480]), 'pw6': ('aidoku-pw6-5201', [1272, 1696])}
FRAME_EVENTS = {
    'startup_initial_frame_submitted': 'initial_frame',
    'startup_initial_input_ready': 'input_ready',
    'startup_library_frame_submitted': 'library_frame',
}


def checked_frames(trace, checks):
    events = [event for event in trace['events'] if event['name'] in FRAME_EVENTS]
    require(tuple(event['name'] for event in events) == tuple(FRAME_EVENTS), 'Missing or repeated source frame event')
    frames = {FRAME_EVENTS[event['name']]: event for event in events}
    require(all(event == checks[name] for name, event in frames.items()), 'Saved frame differs from the original GUI trace')
    return frames


def visit_failure(error, log):
    if (b'The native startup portrait calibration is unavailable.' in log
            and 'before the populated Library' in error):
        return 'portrait_refused_before_gui'
    if error == 'Shutdown not complete':
        return 'shutdown_not_complete'
    return 'guest_visit_rejected'


def qualify(work, profile, suffix):
    machine, size = PROFILES[profile]
    lines = (work / 'logs' / f'firmware-{profile}-{suffix}.log').read_text(encoding='utf-8').splitlines()
    require(lines.count(f'{profile} guest native state restored and stopped') == 1
            and not any('Guest cleanup not verified' in line for line in lines), 'Guest stop or idle restore not verified')
    root = Path('/root/aidoku-emulator')
    for path in (root / f'run/{machine}.pid', root / f'eink-emulator/machines/{machine}/{machine}.qmp.sock'):
        require(not path.exists() and not path.is_symlink(), 'The named disposable guest still has control paths')
    file, = (work / f'firmware-{profile}-{suffix}').glob('run-*/report.json')
    report = json.loads(file.read_bytes())
    require(report['profile'] == profile and report['native_size'] == size
            and report['environment']['machine'] == machine
            and re.match(r'^Kindle 5\.20\.1(?: |$)', report['environment']['firmware'])
            and report['binary'] == str(work / 'bin/aidoku'), 'Wrong guest/firmware/program')
    require(report['guest_fixture_cleaned'] is True and report['guest_launcher_restored'] is True
            and report['error'] is None, 'The fixture or pair identity did not close')
    cases = report['cases']
    require(len(cases) == len(ORDER) == report['passed'] + report['failed']
            and report['passed'] == sum(case['passed'] is True for case in cases), 'Incomplete fixed pair')
    visits, previous_pids = [], set()
    elf_stat = None
    for mode, case in zip(ORDER, cases, strict=True):
        name = f'startup-library-coarse-{mode}'
        require(case['name'] == name, 'Slot order changed')
        checks = case['checks']
        require(checks.get('launcher_lock_removed') is True and checks.get('desktop_restored') is True,
                'Visit did not restore the guest desktop')
        visit = {'mode': mode, 'passed': case['passed'] is True}
        if visit['passed']:
            require(case['error'] is None and checks['same_staged_elf_and_fresh_processes'] is True
                    and checks['native_library_settings_round_trip'] is True and len(checks['visible_books']) == 6,
                    'Qualified visit lacks the same-file Library and input checks')
            identity = checks['private_coarse_identity']
            pids = {identity[k] for k in ('waiter', 'worker', 'runner', 'gui')}
            require(not (previous_pids & pids) and (elf_stat is None or elf_stat == identity['elf_stat']),
                    'Private visits do not bind fresh processes and one staged file')
            previous_pids.update(pids)
            elf_stat = identity['elf_stat']
            trace = json.loads((file.parent / f'{name}.trace.json').read_bytes())
            raw = (file.parent / f'{name}.log').read_bytes()
            measured = P['summarize'](raw, identity, trace, checked_frames(trace, checks), profile, 100)
            require(measured == checks['launcher_coarse'], 'Live-bound visit did not replay')
            visit['timing'] = measured
        else:
            log = file.parent / f'{name}.log'
            visit['refusal'] = visit_failure(case['error'] or '', log.read_bytes() if log.is_file() else b'')
        visits.append(visit)
    delta = P['compare'](*(visit['timing'] for visit in visits)) if all(v['passed'] for v in visits) else None
    return {'profile': profile, 'firmware': '5.20.1', 'geometry': size, 'guest_stopped': True,
            'native_state_restored_and_fixture_removed': True, 'visits': visits, 'first_minus_reopen_us': delta}


def summarize(work, bundle, suffix):
    require(work.parent == Path('/root') and work.name.startswith('aidoku-launcher-coarse-')
            and not work.stat().st_mode & 0o077 and re.fullmatch(r'[a-z0-9-]+', suffix), 'Not a private coarse probe lab')
    launcher = (work / 'source/packaging/kindle/launch.sh').read_bytes()
    with zipfile.ZipFile(bundle) as published:
        require(launcher == published.read(PREP['LAUNCHER'])
                and (work / 'bin/aidoku-native-query').read_bytes() == published.read(PREP['QUERY']),
                'Control launcher or query helper differs from the published bundle')
    expected = PREP['reversible'](launcher.decode('utf-8'), PREP['PORTRAIT']['SHELL']).encode('utf-8')
    require((work / 'diagnostic-launch.sh').read_bytes() == expected, 'Unexpected launcher behavior change')
    elf = (work / 'bin/aidoku').read_bytes()
    require(elf[:6] == b'\x7fELF\x01\x01' and len(elf) >= 20 and int.from_bytes(elf[18:20], 'little') == 40
            and b'aidoku: portrait-phase v1 publisher ' in elf, 'Expected the isolated ARM diagnostic ELF')
    cohorts = [qualify(work, profile, suffix) for profile in PROFILES]
    return {'diagnostic': 'launcher-coarse-reopen-v1', 'host': 'test-env', 'cargo_jobs': 6,
            'scope': 'Managed Library waiter to loading and Library SEND in isolated guests',
            'physical_access': False, 'optical_result': False, 'stock_card_emulated': False,
            'same_staged_file_fresh_processes_per_pair': True, 'cache_residency_controlled': False,
            'published_query_helper_unchanged': True, 'production_sources_changed': False,
            'cohorts': cohorts}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('work', type=Path)
    parser.add_argument('bundle', type=Path)
    parser.add_argument('suffix')
    args = parser.parse_args()
    print(json.dumps(summarize(args.work.resolve(strict=True), args.bundle.resolve(strict=True), args.suffix), indent=2))
