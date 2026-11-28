#!/usr/bin/env python3
"""Replay a fixed, closed firmware argv cohort; do not connect to any device."""

import argparse
import json
from pathlib import Path
import re
import runpy


AB = runpy.run_path(str(Path(__file__).with_name('portrait_argv_report.py')))
require, schedule = AB['require'], AB['SCHEDULE']
PROFILES = {'scribe': ('aidoku-scribe1-5201', [1860, 2480]), 'pw6': ('aidoku-pw6-5201', [1272, 1696])}
LAST_MARKS = ('permit_accepted', 'pre_wrapper_entry', 'pre_wrapper_exec', 'rust_entry',
              'argv_full', 'argv_fast', 'native_state_begin', 'calibration_checked',
              'publisher_finishing', 'publisher_wait_returned', 'done_rename_begin', 'done_accepted')


def refused_boundary(raw, stderr):
    require(b' portrait_ready ' not in raw and b' display_begin ' not in raw,
            'A calibration refusal unexpectedly crossed the display boundary')
    events = {line.split()[4].decode('ascii') for line in raw.split(b'\n')
              if line.startswith((b'aidoku: portrait-phase v1 ', b'aidoku: portrait-argv v1 ',
                                  b'aidoku: portrait-preread v1 ')) and len(line.split()) >= 5}
    return {
        'furthest_recorded_boundary': next((name for name in reversed(LAST_MARKS) if name in events), None),
        'rust_batch_flushed': bool(events & {'publisher_finishing', 'publisher_failed'}),
        'stderr': ('empty' if stderr == b'' else 'not_retained' if stderr is None else 'present'),
        'display_takeover_started': False,
        'refusal_trigger_identified': False,
    }


def qualify(work, profile, suffix):
    machine, size = PROFILES[profile]
    result_dir = work / f'firmware-{profile}-{suffix}'
    run_log = (work / 'logs' / f'firmware-{profile}-{suffix}.log').read_text().splitlines()
    require(run_log.count(f'{profile} guest native state restored and stopped') == 1
            and not any('Guest cleanup not verified' in row for row in run_log), 'Guest stop or idle inhibition restore not verified')
    reports = list(result_dir.glob('run-*/report.json'))
    require(len(reports) == 1, 'Expected one fixed cohort report per guest boot')
    report_path, = reports
    report = json.loads(report_path.read_bytes())
    require(report['profile'] == profile and report['native_size'] == size
            and report['environment']['machine'] == machine
            and re.match(r'^Kindle 5\.20\.1(?: |$)', report['environment']['firmware'])
            and report['binary'] == str(work / 'bin/aidoku'), 'Wrong guest, firmware or common ELF')
    require(report['guest_fixture_cleaned'] is True and report['guest_launcher_restored'] is True,
            'Guest fixture did not close and restore its launcher')
    require(report['passed'] == sum(case['passed'] for case in report['cases'])
            and report['failed'] == len(schedule) - report['passed']
            and len(report['cases']) <= len(schedule), 'Inconsistent visit roster')
    visits = []
    for i, arm in enumerate(schedule):
        if i >= len(report['cases']):
            visits.append({'arm': arm, 'passed': False, 'state': 'not_run'})
            continue
        label = f'startup-library-{i + 1:02d}-{arm}'
        case = report['cases'][i]
        require(case['name'] == label, 'The planned arm did not occupy its own slot')
        checks = case['checks']
        if not case['passed']:
            log = report_path.parent / f'{label}.log'
            raw = log.read_bytes() if log.is_file() else b''
            state = ('portrait_refused' if b'The native startup portrait calibration is unavailable.' in raw else
                     'visit_failed')
            failure = {'arm': arm, 'passed': False, 'state': state,
                       'launcher_lock_removed': checks.get('launcher_lock_removed') is True,
                       'desktop_restored': checks.get('desktop_restored') is True}
            if state == 'portrait_refused':
                stderr = report_path.parent / f'{label}.portrait.stderr'
                failure.update(refused_boundary(raw, stderr.read_bytes() if stderr.is_file() else None))
            visits.append(failure)
            continue
        require(case['error'] is None and all(checks.get(name) is True for name in (
            'launcher_lock_removed', 'desktop_restored', 'native_library_settings_round_trip')), 'Successful visit lacks its exit checks')
        initial, fence, library = (checks[key] for key in ('initial_frame', 'input_ready', 'library_frame'))
        require(len(checks['visible_books']) == 6 and initial['full'] is True
                and initial['marker'] == fence['marker'] > 0
                and initial['frame_sequence'] == fence['frame_sequence'] < library['frame_sequence'],
                'Library fixture or initial frame/input fence differs')
        with (report_path.parent / f'{label}.log').open('rb') as stream:
            raw = stream.read(AB['BASE']['MAX_LOG_BYTES'] + 1)
        starts = [match for line in raw.split(b'\n') if (match := AB['BASE']['START'].fullmatch(line))]
        require(len(starts) == 1, 'Missing or repeated closed worker')
        sample = AB['sample'](raw, int(starts[0][1]), arm)
        require(sample == checks['portrait_argv'], 'Parser checkout did not replay live-bound sample')
        visits.append(dict(sample, passed=True, state='valid', toolbar_snapshot_used=checks['toolbar_snapshot_used']))
    for path in (Path('/root/aidoku-emulator/run') / f'{machine}.pid',
                 Path('/root/aidoku-emulator/eink-emulator/machines') / machine / f'{machine}.qmp.sock'):
        require(not path.exists() and not path.is_symlink(), 'The named disposable guest still has control paths')
    return {'firmware': '5.20.1', 'geometry': size, 'visits': visits,
            'successful_visits': report['passed'], 'closed_native_state_and_fixture': True,
            'runner_reported_error': report['error'] is not None, **AB['paired'](visits)}


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('work', type=Path)
    ap.add_argument('suffix')
    args = ap.parse_args()
    try:
        require(re.fullmatch(r'[a-z0-9-]+', args.suffix) is not None, 'Invalid guest run suffix')
        work = args.work.resolve(strict=True)
        require(work.parent == Path('/root') and work.name.startswith('aidoku-portrait-phases-argv.')
                and not work.stat().st_mode & 0o077, 'Not a private argv experiment lab on test-env')
        print(json.dumps({p: qualify(work, p, args.suffix) for p in PROFILES}, indent=2))
    except (OSError, ValueError) as error:
        ap.error(str(error))
