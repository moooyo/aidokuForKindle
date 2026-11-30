#!/usr/bin/env python3
"""Measure the existing shell reader gate in an isolated Scribe firmware guest."""

import argparse
import json
from pathlib import Path
import re
import runpy
import subprocess
import zipfile


HERE = Path(__file__).resolve().parent
STOCK = runpy.run_path(str(HERE/'portrait_phase_report.py'))
SOURCES = runpy.run_path(str(HERE/'portrait_phase_sources.py'))
require, clock = STOCK['require'], STOCK['clock']
reversible, after, before = (SOURCES[k] for k in ('reversible', 'after', 'before'))
SOURCE = 'f3e5070577e74a29552f772491edac660ec62a53'
PREFIX = 'aidoku-portrait-permit-'
OPT_IN = 'portrait-permit-v1'
PARENT = ('reader_spawn_request', 'fork_returned', 'group_confirmed', 'rename_begin', 'publish_returned')
CHILD = ('shell_entered', 'permit_accepted')
ROW = re.compile(rb'aidoku: portrait-permit v1 (worker|reader) ([a-z_]+) ([0-9]{1,14}\.[0-9]{2}) '
                 rb'([1-9][0-9]{0,9}) 1 ([1-9][0-9]{0,9})')

PARENT_PROBE = r'''PORTRAIT_PERMIT_ENABLED=0
portrait_permit_stamp() {
    permit_stamp=
    { IFS=' ' read -r permit_stamp permit_idle </proc/uptime; } 2>/dev/null || permit_stamp=
}
portrait_permit_flush() {
    printf 'aidoku: portrait-permit v1 worker %s %s %s 1 %s\n' \
        reader_spawn_request "$permit_spawn" "$ROOT_PID" "$permit_reader" \
        fork_returned "$permit_fork" "$ROOT_PID" "$permit_reader" \
        group_confirmed "$permit_group" "$ROOT_PID" "$permit_reader" \
        rename_begin "$permit_rename" "$ROOT_PID" "$permit_reader" \
        publish_returned "$permit_returned" "$ROOT_PID" "$permit_reader" >&2 || :
}

'''

# Only the first default-shell calibration carries the internal variable and
# append descriptor. The child buffers its arrival stamp until the real gate
# succeeds; it sends no diagnostic data to the publisher or bounded stdout.
SHELL = (
    after('ROOT_PID=$$\n', 'unset AIDOKU_PORTRAIT_PERMIT_OWNER\n'),
    before('LAUNCHER_DIAG_ENABLED=0\nlauncher_diag_mark()', PARENT_PROBE),
    after('    if [ "${AIDOKU_LAUNCHER_DIAGNOSTICS:-}" = launcher-v1 ]; then LAUNCHER_DIAG_ENABLED=1; fi\n',
          f'''    if [ "${{AIDOKU_LAUNCHER_DIAGNOSTICS:-}}" = {OPT_IN} ] && [ -f "/proc/$ROOT_PID/fd/2" ]; then
        PORTRAIT_PERMIT_ENABLED=1; LAUNCHER_DIAG_ENABLED=1
    fi
'''),
    before('    if [ "$native_portrait_mode" = native ]; then\n', '    permit_active=0\n'),
    ('''    else
        start_legacy_native_read "$@"
    fi
    NATIVE_READ_PID=$!
    finish_native_read || return 1
''', '''    elif [ "$PORTRAIT_PERMIT_ENABLED" -eq 1 ] && [ "$native_portrait_mode" = shell ] &&
        [ "$APP_GENERATION" -eq 1 ] && [ "$NATIVE_READ_SEQUENCE" -eq 1 ]; then
        permit_active=1
        permit_group=; permit_rename=; permit_returned=
        export AIDOKU_PORTRAIT_PERMIT_OWNER=$ROOT_PID
        portrait_permit_stamp; permit_spawn=$permit_stamp
        start_legacy_native_read "$@" 5>&2
    else
        start_legacy_native_read "$@"
    fi
    NATIVE_READ_PID=$!
    if [ "$permit_active" -eq 1 ]; then
        portrait_permit_stamp; permit_fork=$permit_stamp; permit_reader=$NATIVE_READ_PID
        unset AIDOKU_PORTRAIT_PERMIT_OWNER
    fi
    finish_native_read || return 1
    if [ "$permit_active" -eq 1 ]; then portrait_permit_flush; fi
'''),
    after('        wrapper_pid=$$\n', '''        if [ -n "${AIDOKU_PORTRAIT_PERMIT_OWNER:-}" ]; then
            permit_entry=
            { IFS=" " read -r permit_entry permit_idle </proc/uptime; } 2>/dev/null || permit_entry=
        fi
'''),
    before('            IFS= read -r watchdog_stat </proc/self/stat || exit 1\n            watchdog_pid=',
           '            if [ -n "${AIDOKU_PORTRAIT_PERMIT_OWNER:-}" ]; then exec 5>&-; fi\n'),
    before('        # Capture one overflow byte beyond the record budget.', r'''        if [ -n "${AIDOKU_PORTRAIT_PERMIT_OWNER:-}" ]; then
            permit_accepted=
            { IFS=" " read -r permit_accepted permit_idle </proc/uptime; } 2>/dev/null || permit_accepted=
            { printf "aidoku: portrait-permit v1 reader %s %s %s %s %s\n" \
                shell_entered "$permit_entry" "$AIDOKU_PORTRAIT_PERMIT_OWNER" "$sequence" "$wrapper_pid" \
                permit_accepted "$permit_accepted" "$AIDOKU_PORTRAIT_PERMIT_OWNER" "$sequence" "$wrapper_pid" >&5; } 2>/dev/null || :
            exec 5>&-
            unset AIDOKU_PORTRAIT_PERMIT_OWNER
        fi
'''),
    after('            if [ "$native_read_released" -eq 0 ]; then\n',
          '                if [ "$permit_active" -eq 1 ]; then portrait_permit_stamp; permit_group=$permit_stamp; fi\n'),
    ('''                    mv -f "$LOCK_DIR/native-read-go.pending" "$LOCK_DIR/native-read-go"; }; then
''', '''                    {
                        if [ "$permit_active" -eq 1 ]; then portrait_permit_stamp; permit_rename=$permit_stamp; fi
                        mv -f "$LOCK_DIR/native-read-go.pending" "$LOCK_DIR/native-read-go"
                    }; }; then
'''),
    after('                native_read_released=1\n',
          '                if [ "$permit_active" -eq 1 ]; then portrait_permit_stamp; permit_returned=$permit_stamp; fi\n'),
)


def launcher(source):
    return reversible(source.decode('utf-8'), SHELL).encode('utf-8')


def summarize(raw, worker, *, other_owned_pids=()):
    """Use a same-boot log of a live-bound, independently closed worker."""
    require(isinstance(raw, bytes) and 0 < len(raw) <= STOCK['MAX_LOG_BYTES'] and raw.endswith(b'\n')
            and b'\0' not in raw and type(worker) is int and 1 < worker < 2**31, 'Invalid permit log envelope')
    rows = raw.split(b'\n')
    times, where, outer, tracks, readers = {}, {}, [], {'worker': [], 'reader': []}, set()
    start = end = supervisor = None
    for index, row in enumerate(rows):
        if row.startswith(b'aidoku: Launcher worker started'):
            require(start is None and row == f'aidoku: Launcher worker started (pid={worker}).'.encode(), 'Wrong or repeated worker start')
            start = index
            continue
        elif row.startswith(b'aidoku: Launcher worker exited'):
            require(end is None and row == STOCK['STOP'], 'Unsuccessful or repeated worker exit')
            end = index
            continue
        elif row.startswith(b'aidoku: Startup portrait supervisor:'):
            require(supervisor is None and row == b'aidoku: Startup portrait supervisor: shell.', 'Not the default shell reader')
            supervisor = index
            continue
        elif row.startswith(b'aidoku: launcher-diag'):
            match = STOCK['OUTER'].fullmatch(row)
            require(match is not None, 'Invalid outer launcher mark')
            name, stamp = match[1].decode('ascii'), match[2]
            outer.append(name)
        elif row.startswith(b'aidoku: portrait-permit'):
            match = ROW.fullmatch(row)
            require(match is not None and int(match[4]) == worker, 'Wrong permit record or worker')
            role, name, stamp = match[1].decode('ascii'), match[2].decode('ascii'), match[3]
            tracks[role].append(name)
            readers.add(int(match[5]))
        else:
            continue
        require(name not in times, 'Repeated permit or launcher mark')
        times[name], where[name] = clock(stamp, True), index
    require(tuple(outer) == STOCK['OUTER_ORDER'] and start is not None and end is not None and supervisor is not None,
            'Incomplete closed launcher visit')
    require(tuple(tracks['worker']) == PARENT and tuple(tracks['reader']) == CHILD and len(readers) == 1,
            'Incomplete, mixed or reordered permit tracks')
    reader, = readers
    require(1 < reader < 2**31 and reader not in (worker, *other_owned_pids), 'Wrong reader identity')
    require(where['worker_enter'] < start < where['observer_start'] < where['portrait_begin']
            < min(where[k] for k in (*PARENT, *CHILD)) <= max(where[k] for k in (*PARENT, *CHILD))
            < supervisor < where['portrait_ready'] < where['app_spawn_returned'] < end, 'Permit log escaped its transaction')

    # setsid is not observed directly. Parent has matched PID/birth and
    # PGID/SID, and the child has entered the shell executed after setsid.
    # Either witness can occur first. Visibility is also latent: the child
    # may read the atomically published record before mv returns to the parent.
    for key in ('group_formed', 'permission_visible'):
        times[key] = [times['reader_spawn_request'][0], times['portrait_ready'][1]]
    edges = [*zip(outer, outer[1:]), *zip(PARENT, PARENT[1:]), *zip(CHILD, CHILD[1:]),
             ('portrait_begin', 'reader_spawn_request'), ('reader_spawn_request', 'group_formed'),
             ('group_formed', 'group_confirmed'), ('group_formed', 'shell_entered'),
             ('rename_begin', 'permission_visible'), ('permission_visible', 'publish_returned'),
             ('permission_visible', 'permit_accepted'), ('permit_accepted', 'portrait_ready'),
             ('publish_returned', 'portrait_ready')]
    for _ in range(len(times)):
        for earlier, later in edges:
            a, b = times[earlier], times[later]
            b[0] = max(a[0], b[0])
            a[1] = min(a[1], b[1])
    require(all(lo < hi for lo, hi in times.values()), 'Impossible cross-process permit clocks')

    def span(first, last, *, signed=False):
        a, b = times[first], times[last]
        lo = b[0]-a[1]
        return [lo if signed else max(lo, 0), b[1]-a[0]]

    parts = (
        ('observer_start_to_portrait_begin', 'observer_start', 'portrait_begin'),
        ('remaining_observer_wait', 'observer_wait_begin', 'observer_ready'),
        ('portrait_begin_to_reader_spawn_request', 'portrait_begin', 'reader_spawn_request'),
        ('reader_spawn_request_to_fork_return', 'reader_spawn_request', 'fork_returned'),
        ('reader_spawn_request_to_reader_shell', 'reader_spawn_request', 'shell_entered'),
        ('reader_spawn_request_to_group_formation', 'reader_spawn_request', 'group_formed'),
        ('group_formation_to_parent_confirmation', 'group_formed', 'group_confirmed'),
        ('reader_spawn_request_to_parent_confirmation', 'reader_spawn_request', 'group_confirmed'),
        ('confirmation_to_rename_begin', 'group_confirmed', 'rename_begin'),
        ('permit_rename_call', 'rename_begin', 'publish_returned'),
        ('confirmation_to_visible_permit', 'group_confirmed', 'permission_visible'),
        ('visible_permit_to_reader_acceptance', 'permission_visible', 'permit_accepted'),
        ('confirmation_to_reader_acceptance', 'group_confirmed', 'permit_accepted'),
        ('reader_spawn_request_to_reader_acceptance', 'reader_spawn_request', 'permit_accepted'),
        ('reader_acceptance_to_portrait_ready', 'permit_accepted', 'portrait_ready'),
        ('entire_portrait', 'portrait_begin', 'portrait_ready'),
    )
    return {'shell_clock_bin_us': STOCK['SHELL_BIN_US'], 'supervisor': 'shell', 'phases_us': {
        name: span(a, b) for name, a, b in parts},
        'reader_acceptance_minus_parent_publish_return_us': span('publish_returned', 'permit_accepted', signed=True)}


def prepare(work, bundle):
    """Reuse the managed, interactive guest QA without a physical operator."""
    require(work.parent == Path('/root') and work.name.startswith(PREFIX) and not work.stat().st_mode & 0o077,
            'Use a new private permit lab on test-env')
    release = json.loads((bundle.parent/'development-verification.json').read_bytes())
    require(release['source'] == SOURCE and release['all_members_match_staging'] is True and release['zip_integrity'] is True,
            'Expected the verified f3e5070 release')
    qa = runpy.run_path(str(HERE/'prepare_first_library_draw_guest.py'))
    gui = qa['GUI']
    control = work/'source/packaging/kindle/launch.sh'
    with zipfile.ZipFile(bundle) as published:
        require(control.read_bytes() == published.read(qa['COARSE']['LAUNCHER']), 'Control launcher differs from the release')
        application = published.read('aidoku/app/aidoku')
        query = published.read('aidoku/app/aidoku-native-query')
    require(b'aidoku: startup_library_submitted boottime_us=' in application and
            b'aidoku: startup_draw_cpu sequence=' not in application, 'Wrong uninstrumented ARM application')
    base = qa['driver']((work/'support/guest-driver.py').read_text(encoding='utf-8'))
    # Use the same waiter, process/boot/log binding and QMP Settings round trip.
    # This visit has the normal release ELF, not the separate draw probe.
    driver = reversible(base, (
        ('        self.draw_lab = self.repository.parent\n',
         '        self.draw_lab = self.repository.parent\n        self.launcher = self.draw_lab / "diagnostic-launch.sh"\n'),
        ('AIDOKU_LAUNCHER_DIAGNOSTICS=launcher-v1', f'AIDOKU_LAUNCHER_DIAGNOSTICS={OPT_IN}'),
        ('''            analyzer = runpy.run_path(str(self.draw_lab / "first_library_draw_report.py"))
            bound = analyzer["summarize"](log_path.read_bytes(), owned["worker"])
            result.checks["first_library_draw"] = analyzer["check_guest_frame"](bound, trace, owned["gui"])
            result.checks["private_draw_identity"] = owned
''', '''            require(trace["process_id"] == owned["gui"], "Library trace is not from the owned GUI")
            analyzer = runpy.run_path(str(self.draw_lab / "portrait_permit_probe.py"))
            result.checks["portrait_permit"] = analyzer["summarize"](log_path.read_bytes(), owned["worker"],
                other_owned_pids=(owned["waiter"], owned["runner"], owned["gui"]))
            result.checks["private_permit_identity"] = owned
'''),
    ))
    compile(driver, '<isolated Scribe permit driver>', 'exec')
    runner = qa['scribe_runner']((work/'support/verify-firmware.sh').read_text(encoding='utf-8'), 'aidoku-portrait-permit')
    overlay = launcher(control.read_bytes())
    subprocess.run(['sh', '-n'], input=overlay, check=True, timeout=5)
    wrapper = gui['direct_helper_wrapper']((work/'source/packaging/tests/emulator-wrapper.sh').read_text(encoding='utf-8'))
    for path, body in ((work/'bin/aidoku', application), (work/'bin/aidoku-native-query', query),
                       (work/'diagnostic-launch.sh', overlay), (work/'draw-qa-wrapper.sh', wrapper.encode('utf-8')),
                       (work/'source/scripts/verify-launcher-only-qa.py', driver.encode('utf-8')),
                       (work/'verify-permit-firmware.sh', runner.encode('utf-8'))):
        gui['write'](path, body)
    for path in (work/'bin/aidoku', work/'bin/aidoku-native-query'):
        path.chmod(0o700)
    for name in ('portrait_permit_probe.py', 'portrait_phase_sources.py', 'portrait_phase_report.py', 'launcher_coarse_report.py'):
        gui['write'](work/name, (HERE/name).read_bytes())


if __name__ == '__main__':
    arguments = argparse.ArgumentParser(description=__doc__)
    arguments.add_argument('work', type=Path)
    arguments.add_argument('release', type=Path)
    args = arguments.parse_args()
    prepare(args.work.resolve(strict=True), args.release.resolve(strict=True))
