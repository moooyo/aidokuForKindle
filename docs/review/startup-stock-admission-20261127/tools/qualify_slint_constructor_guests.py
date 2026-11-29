#!/usr/bin/env python3
"""Summarize only closed fixed-slot constructor cohorts; omit private identities."""

import argparse
import json
from pathlib import Path
import re
import runpy


HERE = Path(__file__).resolve().parent
ORDER = runpy.run_path(str(HERE / 'prepare_slint_constructor_guest.py'))['ORDER']
GEOMETRY = {'scribe': [1860, 2480], 'pw6': [1272, 1696]}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def cohort(work, profile, tag, elf):
    name = f'{profile}-{tag}'
    report_file, = (work / f'firmware-{name}').glob('run-*/report.json')
    report = json.loads(report_file.read_bytes())
    out = (work / 'logs' / f'firmware-{name}.log').read_text(encoding='utf-8').splitlines()
    require(report['profile'] == profile and report['native_size'] == GEOMETRY[profile]
            and report['guest_fixture_cleaned'] and report['guest_launcher_restored'] and report['error'] is None
            and Path(report['binary']) == elf and '5.20.1' in report['environment']['firmware']
            and out.count(f'{profile} guest native state restored and stopped') == 1,
            f'Guest cohort did not pass restoration, executable, firmware and stop checks: {name}')
    cases = report['cases']
    require(len(cases) == len(ORDER) == report['passed'] + report['failed'], 'Missing fixed constructor slots')
    visits, timing = [], {}
    for i, (case, mode) in enumerate(zip(cases, ORDER, strict=True), 1):
        scope = case['checks']
        require(case['name'] == f'startup-library-ctor-{i:02}-{mode}' and scope['launcher_lock_removed']
                and scope['desktop_restored'], f'Bad slot identity or restoration in {name}')
        visit = {'slot': i, 'mode': mode, 'passed': case['passed']}
        if case['passed']:
            probe = scope['gui_phases']
            detail = probe['slint_constructor']
            require(case['error'] is None and scope['native_library_settings_round_trip'] is True
                    and probe['library_projection'] == 'nonempty' and probe['checked_initial_full_and_fence'] is True
                    and detail['mode'] == mode, 'Missing the bound Library, settings/input fence, or mode result')
            base = probe['software_interval_us']
            visit.update(calibration_mode=probe['calibration_mode'], window_wall_us=base['construct_app_window'],
                         window_thread_cpu_us=base['construct_app_window_thread_cpu'],
                         rust_main_to_loading_send_us=base['main_to_loading_send'])
            if mode == 'detail':
                visit['subdivision'] = {k: v for k, v in detail.items() if k != 'mode'}
            timing[i] = visit
        else:
            error = case['error'] or ''
            log = report_file.parent / (case['name'] + '.log')
            detail = log.read_text(encoding='utf-8', errors='replace') if log.is_file() else ''
            if 'The native startup portrait calibration is unavailable.' in detail and 'before the populated Library' in error:
                reason = 'portrait_calibration_refused_before_gui'
            elif error == 'Shutdown not complete':
                reason = 'app_shutdown_contract_refused'
            else:
                reason = 'rejected_by_guest_checks'
            visit['reason'] = reason
        visits.append(visit)
    require(len(timing) == report['passed'], 'Wrong valid slot count')
    pairs = []
    for a, b in ((1, 2), (3, 4)):
        if a not in timing or b not in timing:
            continue
        outer, full = (timing[a], timing[b]) if ORDER[a-1] == 'outer' else (timing[b], timing[a])
        if outer['calibration_mode'] == full['calibration_mode']:
            pairs.append({'slots': [a,b], 'detail_minus_outer_window_wall_us': full['window_wall_us']-outer['window_wall_us'],
                          'detail_minus_outer_window_thread_cpu_us': full['window_thread_cpu_us']-outer['window_thread_cpu_us']})
    return {'profile': profile, 'firmware': '5.20.1', 'geometry': GEOMETRY[profile], 'tag': tag, 'guest_stopped': True,
            'fixture_and_native_state_restored': True, 'visits': visits, 'valid_pairs': pairs}


def summarize(work, reference, cohorts):
    require(len(set(cohorts)) == len(cohorts) and {profile for profile, _ in cohorts} == set(GEOMETRY)
            and all(re.fullmatch(r'[a-z0-9-]+', tag) for _, tag in cohorts), 'Invalid or missing cohort tag')
    elf = work / 'bin/aidoku'
    data = elf.read_bytes()
    require(b'aidoku: gui-constructor v1 mode=' in data and b'aidoku: gui-phase v2 pid=' in data
            and b'aidoku: gui-phase v1 pid=' not in data, 'Not the guest-only constructor executable')
    require((reference/'launch.sh').read_bytes() == (work/'source/packaging/kindle/launch.sh').read_bytes()
            == (work/'diagnostic-launch.sh').read_bytes() and
            (reference/'app/aidoku-native-query').read_bytes() == (work/'bin/aidoku-native-query').read_bytes(),
            'Launcher or query helper differs from the published control')
    return {'diagnostic': 'slint-constructor-phases-v1', 'slint_version': '1.17.1', 'host': 'test-env',
            'physical_access': False, 'optical_result': False, 'ordinary_card_emulated': False,
            'design': 'Same staged ELF, same guest boot per profile, fresh process and equivalent six-book fixture per slot; outer/detail/detail/outer',
            'exact_published_launcher_and_query': True, 'cargo_jobs': 6, 'program_bytes': len(data),
            'cohorts': [cohort(work, profile, tag, elf) for profile, tag in cohorts]}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('work', type=Path)
    parser.add_argument('reference', type=Path)
    parser.add_argument('cohorts', nargs='+', metavar='PROFILE:TAG')
    args = parser.parse_args()
    cohorts = []
    for spec in args.cohorts:
        profile, sep, tag = spec.partition(':')
        if not sep or profile not in GEOMETRY or not re.fullmatch(r'[a-z0-9-]+', tag):
            parser.error('Expected scribe:TAG or pw6:TAG')
        cohorts.append((profile, tag))
    print(json.dumps(summarize(args.work.resolve(strict=True), args.reference.resolve(strict=True), cohorts), indent=2))
