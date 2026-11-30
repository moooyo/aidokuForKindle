#!/usr/bin/env python3
"""Build and qualify a scratch-only first-Library scheduler probe on Scribe."""

import argparse
import json
from pathlib import Path
import runpy
import subprocess
import zipfile


HERE = Path(__file__).resolve().parent
DRAW = runpy.run_path(str(HERE/'first_library_draw_report.py'))
require = DRAW['require']
SOURCE = 'f3e5070577e74a29552f772491edac660ec62a53'
PREFIX = 'aidoku-first-draw-wait.'
OPT_IN = 'draw-wait-v1'
FIELDS = ('outer_ns', 'ready_ns', 'sleep_ns', 'io_ns')
MAX_NS = 120_000_000_000


def intervals(wall_ns, outer_ns, ready_ns, sleep_ns, io_ns, *, resolution_ns=0):
    require(0 < wall_ns <= outer_ns <= MAX_NS and 0 <= io_ns <= sleep_ns
            and 0 <= ready_ns <= outer_ns-sleep_ns, 'inconsistent_draw_scheduler_counters')
    edge = outer_ns-wall_ns
    require(edge <= min(20_000_000, wall_ns//5), 'unusable_draw_scheduler_edges')

    def bounds(value):
        return [max(0, value-edge), min(value, wall_ns+resolution_ns)]

    sleep, io = bounds(sleep_ns), bounds(io_ns)
    # The kernel prints the fields separately, so only subtract in-window bounds.
    other = [max(0, sleep[0]-io[1]), sleep[1]-io[0]]
    return {'envelope_over_draw_ns': edge,
            'scheduler_deltas_ns': dict(zip(FIELDS[1:], (ready_ns, sleep_ns, io_ns), strict=True)),
            'render_intervals_ns': {'runnable_queue': bounds(ready_ns), 'not_runnable': sleep,
                                    'kernel_io_wait': io, 'other_not_runnable': other}}


def controls(raw):
    require(len(raw) < 512 and raw.endswith(b'\n'), 'invalid_draw_scheduler_controls')
    rows = raw.split(b'\n')[:-1]
    require(len(rows) == 2, 'missing_draw_scheduler_controls')
    results = {}
    for name, row in zip(('sleep', 'contended'), rows, strict=True):
        label, *values = row.split(b' ')
        require(label == name.encode() and len(values) == 5, 'invalid_draw_scheduler_control')
        values = [DRAW['unsigned'](v, MAX_NS) for v in values]
        wall, *sample = values
        require(235_000_000 <= wall <= 1_000_000_000, 'invalid_draw_scheduler_control_wall')
        results[name] = intervals(wall, *sample) | {'wall_ns': wall}
    s = results['sleep']['render_intervals_ns']
    c = results['contended']['render_intervals_ns']
    require(s['not_runnable'][0] >= 180_000_000 and s['kernel_io_wait'][1] <= 5_000_000
            and c['runnable_queue'][0] >= 40_000_000 and c['not_runnable'][1] <= 5_000_000,
            'draw_scheduler_controls_did_not_discriminate_sleep_and_queue')
    return results


def summarize(raw, worker, bound):
    # The caller runs the unmodified same-frame and ownership gates first.
    require(0 < len(raw) <= 1_048_576 and raw.endswith(b'\n'), 'invalid_draw_scheduler_log')
    lines = raw.split(b'\n')[:-1]
    original, _ = DRAW['record'](lines, 'startup_draw_cpu', (*DRAW['FRAME'], 'wall_us', 'thread_us',
                                                          *DRAW['COUNTERS'], 'width', 'height', 'format'))
    mark, row = DRAW['record'](lines, 'startup_draw_wait v1', (*DRAW['FRAME'], *FIELDS))
    hits = [i for i, line in enumerate(lines) if line.startswith(b'aidoku: startup_draw_wait')]
    require(hits == [mark] and mark == original+1, 'mixed_or_reordered_draw_scheduler_record')
    require(DRAW['frame_identity'](row, 'submitted_us') == tuple(bound['private_frame']),
            'wrong_draw_scheduler_frame')
    start = f'aidoku: Launcher worker started (pid={worker}).'.encode()
    require(lines.index(start) < mark < lines.index(b'aidoku: Launcher worker exited with status 0.'),
            'draw_scheduler_record_outside_worker')
    base = bound['timing']
    wall_ns = base['same_frame_cost_us']['render_us']*1000
    wait = intervals(wall_ns, *(DRAW['unsigned'](row[k], MAX_NS) for k in FIELDS), resolution_ns=999)
    cpu = base['draw_thread_cpu_us']
    require(cpu is not None, 'missing_draw_scheduler_thread_clock')
    nominal_residual = wall_ns-cpu*1000-sum(wait['scheduler_deltas_ns'][key] for key in ('ready_ns', 'sleep_ns'))
    require(nominal_residual >= -wait['envelope_over_draw_ns']-2_000_000, 'unreconciled_draw_scheduler_intervals')
    return wait | {'render_us': wall_ns//1000, 'thread_cpu_us': cpu,
                   'wall_minus_thread_cpu_us': wall_ns//1000-cpu,
                   'wall_minus_cpu_and_scheduler_deltas_ns': nominal_residual}


def workspace(work):
    require(work.parent == Path('/root') and work.name.startswith(PREFIX)
            and not work.stat().st_mode & 0o077, 'Use a fresh private Scribe draw-wait lab on test-env')


def prepare_source(work):
    workspace(work)
    helpers = runpy.run_path(str(HERE/'portrait_phase_sources.py'))
    after, before, reversible = (helpers[k] for k in ('after', 'before', 'reversible'))
    source = work/'source'
    backend = source/'vendor/slint-backend-kindle/src'
    paths = (backend/'lib.rs', backend/'draw_diagnostics.rs', source/'src/reader_timing.rs')
    patches = (
        (after('pub mod draw_diagnostics;\n', '#[cfg(feature = "startup-draw-diagnostics")]\nmod draw_wait_probe;\n'),),
        (after('use std::{cell::Cell, mem::MaybeUninit, time::Duration};\n',
               'use crate::draw_wait_probe::Snapshot;\npub use crate::draw_wait_probe::WaitSample;\n'),
         after('    pub counters: Option<ThreadCounters>,\n', '    pub waits: Option<WaitSample>,\n'),
         after('    static WINDOW: Cell<Window> = const { Cell::new(Window::Closed) };\n',
               '    static WAIT_ACCOUNTING: Cell<bool> = const { Cell::new(false) };\n'),
         after('pub fn permit_managed_start() {\n', f'    WAIT_ACCOUNTING.set(std::env::var("AIDOKU_DRAW_WAIT").as_deref() == Ok("{OPT_IN}"));\n'),
         after('pub(crate) struct Before {\n', '    waits: Option<Snapshot>,\n'),
         before('        let thread = thread_time();\n', '        let waits = if WAIT_ACCOUNTING.get() { Snapshot::read() } else { None };\n'),
         ('        Some(Before { counters, thread })\n', '        Some(Before { counters, thread, waits })\n'),
         after('            counters: counters.zip(self.counters).and_then(|(end, start)| end.since(start)),\n',
               '            waits: self.waits.and_then(Snapshot::finish),\n')),
        (('    writeln!(output, " width={} height={} format={}", draw.width, draw.height, if draw.gray { "gray8" } else { "rgb8" })\n',
          '''    writeln!(output, " width={} height={} format={}", draw.width, draw.height, if draw.gray { "gray8" } else { "rgb8" })?;
    if let Some(wait) = draw.waits {
        writeln!(output, "aidoku: startup_draw_wait v1 sequence={} marker={marker} submitted_us={submitted} outer_ns={} ready_ns={} sleep_ns={} io_ns={}",
                 frame.sequence, wait.outer_ns, wait.ready_ns, wait.sleep_ns, wait.io_ns)?;
    }
    Ok(())
'''),
         ('draw: Some(DrawAccounting { thread: Some(Duration::ZERO), counters: None, width:',
          'draw: Some(DrawAccounting { thread: Some(Duration::ZERO), counters: None, waits: None, width:')),
    )
    destinations = (backend/'draw_wait_probe.rs', source/'src/bin/draw_wait_control.rs')
    require(not any(p.exists() or p.is_symlink() for p in destinations), 'scratch probe already prepared')
    updated = [reversible(p.read_text(encoding='utf-8'), diff) for p, diff in zip(paths, patches, strict=True)]
    for p, data in zip(paths, updated, strict=True):
        p.write_text(data, encoding='utf-8')
    for p in destinations:
        with p.open('xb') as copy:
            copy.write((HERE/p.name).read_bytes())


def prepare_guest(work, bundle):
    workspace(work)
    qa = runpy.run_path(str(HERE/'prepare_first_library_draw_guest.py'))
    reversible, write = (qa[k] for k in ('reversible', 'write'))
    source = work/'source'
    release = json.loads((bundle.parent/'development-verification.json').read_bytes())
    require(release['source'] == SOURCE and release['zip_integrity'] is True and release['all_members_match_staging'] is True,
            'Expected the verified f3e5070 release')
    with zipfile.ZipFile(bundle) as published:
        require((source/'packaging/kindle/launch.sh').read_bytes() == published.read(qa['COARSE']['LAUNCHER']),
                'Control launcher differs from the release')
        query = published.read(qa['COARSE']['QUERY'])
    require(b'aidoku: startup_draw_wait v1 sequence=' in (work/'bin/aidoku').read_bytes()
            and (work/'bin/draw-wait-control').is_file(), 'Scratch ARM programs are not staged')
    base = qa['driver']((work/'support/guest-driver.py').read_text(encoding='utf-8'))
    driver = reversible(base, (
        ('AIDOKU_LAUNCHER_DIAGNOSTICS=launcher-v1; "', f'AIDOKU_LAUNCHER_DIAGNOSTICS=launcher-v1 AIDOKU_DRAW_WAIT={OPT_IN}; "'),
        ('(self.arguments.native_query, "app/aidoku-native-query")]',
         '(self.arguments.native_query, "app/aidoku-native-query"), (self.draw_lab / "bin/draw-wait-control", "draw-wait-control")]'),
        ('            self.results.append(self.run_startup_case(True))\n', '''            import runpy
            wait = runpy.run_path(str(self.draw_lab / "tooling/draw_wait_study.py"))
            calibration = wait["controls"](self.guest(f"exec {root}/draw-wait-control", timeout=20))
            self.results.append(self.run_startup_case(True))
            self.results[-1].checks["draw_wait_controls"] = calibration
'''),
        ('            result.checks["private_draw_identity"] = owned\n', '''            wait = runpy.run_path(str(self.draw_lab / "tooling/draw_wait_study.py"))
            result.checks["draw_wait"] = wait["summarize"](log_path.read_bytes(), owned["worker"], bound)
            result.checks["private_draw_identity"] = owned
'''),
    ))
    runner = qa['scribe_runner']((work/'support/verify-firmware.sh').read_text(encoding='utf-8'), 'aidoku-draw-wait')
    runner = reversible(runner, (
        ('previous=\nfinish_guest()', 'previous=\nprevious_schedstats=\nfinish_guest()'),
        ('    if [ -n "$previous" ]; then\n', '''    schedstats_restored=0
    if [ -n "$previous_schedstats" ]; then
        timeout 15 "$root/$guest" "printf '%s\\\\n' $previous_schedstats >/proc/sys/kernel/sched_schedstats &&
            test \\"\\$(cat /proc/sys/kernel/sched_schedstats)\\" = $previous_schedstats" &&
            printf '%s\\n' "Guest scheduler-statistics setting restored ($previous_schedstats)" || schedstats_restored=1
    fi
    if [ -n "$previous" ]; then
'''),
        ('''            printf '%s\\n' "$profile guest native state restored and stopped"
            return 0
''', '''            printf '%s\\n' "$profile guest native state restored and stopped"
            return "$schedstats_restored"
'''),
        ('status=0\npython3 -I -B scripts/verify-launcher-only-qa.py', '''previous_schedstats=$(timeout 12 "$root/$guest" 'cat /proc/sys/kernel/sched_schedstats')
case "$previous_schedstats" in 0|1) ;; *) previous_schedstats=; exit 1 ;; esac
if [ "$previous_schedstats" -eq 0 ]; then
    timeout 15 "$root/$guest" 'printf "1\\n" >/proc/sys/kernel/sched_schedstats && test "$(cat /proc/sys/kernel/sched_schedstats)" = 1'
fi
status=0
python3 -I -B scripts/verify-launcher-only-qa.py'''),
    ))
    compile(driver, '<isolated Scribe draw-wait driver>', 'exec')
    subprocess.run(['sh', '-n'], input=runner.encode(), check=True, timeout=5)
    wrapper = qa['GUI']['direct_helper_wrapper']((source/'packaging/tests/emulator-wrapper.sh').read_text())
    for name, data in (('source/scripts/verify-launcher-only-qa.py', driver.encode()),
                       ('verify-draw-wait-firmware.sh', runner.encode()), ('draw-qa-wrapper.sh', wrapper.encode()),
                       ('bin/aidoku-native-query', query)):
        write(work/name, data)
    (work/'bin/aidoku-native-query').chmod(0o700)
    for name in ('first_library_draw_report.py', 'launcher_coarse_report.py', 'portrait_phase_report.py'):
        write(work/name, (HERE/name).read_bytes())


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('source', 'guest'))
    parser.add_argument('work', type=Path)
    parser.add_argument('release', type=Path, nargs='?')
    args = parser.parse_args()
    work = args.work.resolve(strict=True)
    if (args.release is None) != (args.mode == 'source'):
        parser.error('Only guest mode needs the verified release ZIP')
    if args.mode == 'source':
        prepare_source(work)
    else:
        prepare_guest(work, args.release.resolve(strict=True))
