#!/usr/bin/env python3
"""Keep only anonymized phase intervals from restored, stopped firmware visits."""

import argparse
import json
from pathlib import Path
import re


DIAGNOSTIC = 'gui-phases-v1'
WINDOW_DIAGNOSTIC = 'gui-window-phases-v2'
PROFILES = {'scribe': [1860, 2480], 'pw6': [1272, 1696]}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def summarize(work, suffixes, reference, pw6_work=None, *, window_detail=False):
    require(len(suffixes) == 4 and len(set(suffixes[:2])) == len(set(suffixes[2:])) == 2
            and all(re.fullmatch(r'[a-z0-9-]+', tag) for tag in suffixes),
            'Provide two distinct accepted visit labels per profile')
    launch = (reference / 'launch.sh').read_bytes()
    query = (reference / 'app/aidoku-native-query').read_bytes()
    executable = (work / 'bin/aidoku').read_bytes()
    current_version, other_version = (b'v2', b'v1') if window_detail else (b'v1', b'v2')
    require(b'aidoku: gui-phase ' + current_version + b' pid=' in executable
            and b'aidoku: gui-phase ' + other_version + b' pid=' not in executable,
            'Guest executable does not match the requested trace format')
    labs = {'scribe': work, 'pw6': pw6_work or work}
    profiles = []
    for i, (profile, geometry) in enumerate(PROFILES.items()):
        lab = labs[profile]
        require(launch == (lab / 'source/packaging/kindle/launch.sh').read_bytes()
                == (lab / 'diagnostic-launch.sh').read_bytes()
                and query == (lab / 'bin/aidoku-native-query').read_bytes()
                and executable == (lab / 'bin/aidoku').read_bytes(), 'Guest program, launcher, or query differs')
        for visit in (1, 2):
            name = f'{profile}-{suffixes[i * 2 + visit - 1]}'
            report_path, = (lab / f'firmware-{name}').glob('run-*/report.json')
            report = json.loads(report_path.read_bytes())
            log_lines = (lab / 'logs' / f'firmware-{name}.log').read_text().splitlines()
            require(log_lines.count(f'{profile} guest native state restored and stopped') == 1,
                    f'No checked guest termination: {name}')
            require(report['profile'] == profile and report['native_size'] == geometry and report['passed'] == 1
                    and report['failed'] == 0 and report['error'] is None
                    and report['guest_fixture_cleaned'] is True and report['guest_launcher_restored'] is True
                    and Path(report['binary']) == lab / 'bin/aidoku'
                    and '5.20.1' in report['environment']['firmware'], f'Unqualified firmware visit: {name}')
            case, = report['cases']
            check = case['checks']
            require(case['passed'] and check['native_library_settings_round_trip'] is True and check['desktop_restored'] is True
                    and check['gui_phases']['checked_initial_full_and_fence'] is True
                    and check['gui_phases']['library_projection'] == 'nonempty', f'Missing same-frame/round-trip evidence: {name}')
            if window_detail:
                elapsed = check['gui_phases']['software_interval_us']
                parts = ('backend_ready_to_window_init', 'connect_signal_wakeup', 'construct_app_window',
                         'configure_initial_projection', 'projection_to_window_mark')
                require(sum(elapsed[name] for name in parts) == elapsed['backend_ready_to_window_constructed']
                        and 0 <= elapsed['construct_app_window_thread_cpu'] <= elapsed['construct_app_window'],
                        f'Window subdivision is missing or inconsistent: {name}')
            profiles.append({'profile': profile, 'visit': visit, 'geometry': geometry, 'firmware': '5.20.1',
                'guest_stopped': True, 'native_restore': True, 'fixture_cleaned': True,
                'settings_roundtrip': True, 'same_frame_confirmed': True, 'phases': check['gui_phases']})
    return {'diagnostic': WINDOW_DIAGNOSTIC if window_detail else DIAGNOSTIC,
            'control_source': 'f3e5070', 'physical_access': False,
            'ordinary_card_emulated': False, 'exact_published_launcher_and_query': True,
            'program_bytes': (work / 'bin/aidoku').stat().st_size, 'profiles': profiles}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('work', type=Path)
    parser.add_argument('published_aidoku', type=Path, help='The verified development bundle staging tree for the installed control')
    parser.add_argument('suffixes', nargs=4, help='Scribe 1, Scribe 2, PW6 1, PW6 2')
    parser.add_argument('--pw6-work', type=Path, help='Separate private lab for PW6, with the same diagnostic program bytes')
    parser.add_argument('--window-detail', action='store_true', help='Summarize the guest-only v2 window diagnostic')
    args = parser.parse_args()
    print(json.dumps(summarize(args.work.resolve(strict=True), args.suffixes,
                               args.published_aidoku.resolve(strict=True),
                               args.pw6_work.resolve(strict=True) if args.pw6_work else None,
                               window_detail=args.window_detail), indent=2))
