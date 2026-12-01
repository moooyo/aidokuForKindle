#!/usr/bin/env python3
"""Build and qualify a scratch-only first-Library scheduler probe on Scribe."""

import argparse
import json
import os
from pathlib import Path
import re
import runpy
import secrets
import stat
import subprocess
from tempfile import NamedTemporaryFile
import zipfile


HERE = Path(__file__).resolve().parent
DRAW = runpy.run_path(str(HERE/'first_library_draw_report.py'))
require = DRAW['require']
SOURCE = 'f3e5070577e74a29552f772491edac660ec62a53'
PREFIX = 'aidoku-first-draw-wait.'
OPT_IN = 'draw-wait-v3'
WIRE = 'startup_draw_wait v3'
BUILD_ID_RE = re.compile(rb'dw3-[0-9a-f]{16}')
BUILD_ANCHOR = 'pub const BUILD_ID: &str = "aidoku-draw-wait-unprepared";'
FIELDS = ('outer_ns', 'ready_ns', 'sleep_ns', 'io_ns')
MAX_NS = 120_000_000_000
BUNDLE = 'aidoku-kindle-development.zip'
LAUNCHER = 'aidoku/launch.sh'
QUERY = 'aidoku/app/aidoku-native-query'
CONTROL_NAME = 'aidoku-draw-ctl'  # Fits the kernel's 15-byte comm limit.
CONTROL_COMMAND = f'exec timeout -s KILL 8 {{root}}/{CONTROL_NAME}'


def build_token(raw, expected=None):
    require(BUILD_ID_RE.fullmatch(raw) is not None, 'invalid_draw_scheduler_build_id')
    token = raw.decode('ascii')
    if expected is not None:
        require(token == expected, 'mismatched_draw_scheduler_build_id')
    return token


def intervals(wall_ns, outer_ns, ready_ns, sleep_ns, io_ns, *, resolution_ns=0):
    require(0 < wall_ns <= outer_ns <= MAX_NS and 0 <= io_ns <= sleep_ns
            and 0 <= ready_ns <= outer_ns-sleep_ns, 'inconsistent_draw_scheduler_counters')
    edge = outer_ns-wall_ns
    require(edge <= min(20_000_000, wall_ns//5), 'unusable_draw_scheduler_edges')

    def bounds(value):
        return [max(0, value-edge), min(value, wall_ns+resolution_ns)]

    sleep, io = bounds(sleep_ns), bounds(io_ns)
    # The kernel prints the fields separately, so only subtract in-window estimates.
    other = [max(0, sleep[0]-io[1]), sleep[1]-io[0]]
    return {'envelope_over_draw_ns': edge,
            'scheduler_deltas_ns': dict(zip(FIELDS[1:], (ready_ns, sleep_ns, io_ns), strict=True)),
            # The edge allowance is not a calibration of rq_clock against MONOTONIC.
            'render_estimates_ns': {'runnable_queue': bounds(ready_ns), 'cfs_accounted_sleep': sleep,
                                    'kernel_io_wait': io, 'cfs_accounted_non_io_sleep': other}}


def controls(raw, *, expected_build=None):
    require(len(raw) < 512 and raw.endswith(b'\n'), 'invalid_draw_scheduler_controls')
    rows = raw.split(b'\n')[:-1]
    require(len(rows) == 3, 'missing_draw_scheduler_controls')
    header = rows[0].split(b' ')
    require(len(header) == 2 and header[0] == b'build', 'missing_draw_scheduler_control_build_id')
    build_id = build_token(header[1], expected_build)
    results = {}
    for name, row in zip(('sleep', 'contended'), rows[1:], strict=True):
        label, *values = row.split(b' ')
        require(label == name.encode() and len(values) == 5, 'invalid_draw_scheduler_control')
        values = [DRAW['unsigned'](v, MAX_NS) for v in values]
        wall, *sample = values
        require(235_000_000 <= wall <= 1_000_000_000, 'invalid_draw_scheduler_control_wall')
        results[name] = intervals(wall, *sample) | {'wall_ns': wall}
    s = results['sleep']['render_estimates_ns']
    c = results['contended']['render_estimates_ns']
    require(s['cfs_accounted_sleep'][0] >= 180_000_000 and s['kernel_io_wait'][1] <= 5_000_000
            and c['runnable_queue'][0] >= 40_000_000 and c['cfs_accounted_sleep'][1] <= 5_000_000,
            'draw_scheduler_controls_did_not_discriminate_sleep_and_queue')
    return results | {'build_id': build_id}


def summarize(raw, worker, bound, *, expected_build=None):
    # The caller runs the unmodified same-frame and ownership gates first.
    require(0 < len(raw) <= 1_048_576 and raw.endswith(b'\n'), 'invalid_draw_scheduler_log')
    lines = raw.split(b'\n')[:-1]
    original, _ = DRAW['record'](lines, 'startup_draw_cpu', (*DRAW['FRAME'], 'wall_us', 'thread_us',
                                                          *DRAW['COUNTERS'], 'width', 'height', 'format'))
    mark, row = DRAW['record'](lines, WIRE, ('build', *DRAW['FRAME'], *FIELDS))
    hits = [i for i, line in enumerate(lines) if line.startswith(b'aidoku: startup_draw_wait')]
    require(hits == [mark] and mark == original+1, 'mixed_or_reordered_draw_scheduler_record')
    build_id = build_token(row['build'], expected_build)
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
    return wait | {'build_id': build_id, 'render_us': wall_ns//1000, 'thread_cpu_us': cpu,
                   'wall_minus_thread_cpu_us': wall_ns//1000-cpu,
                   'wall_minus_cpu_and_scheduler_deltas_ns': nominal_residual}


def workspace(work):
    info = work.lstat()
    require(work.is_absolute() and work.resolve(strict=True) == work and work.parent == Path('/root')
            and work.name.startswith(PREFIX) and stat.S_ISDIR(info.st_mode)
            and info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == 0o700,
            'Use a fresh private Scribe draw-wait lab on test-env')


def mountinfo_rows(raw):
    # Split only on LF so a literal CR inside a mount path cannot truncate a row.
    return [row for row in raw.split(b'\n') if row]


def mounts_under(work, rows):
    root = os.fsencode(work)
    escaped = {b'\\040': b' ', b'\\011': b'\t', b'\\012': b'\n', b'\\134': b'\\'}

    def decode(path):
        # Decode a procfs mountinfo field without re-decoding a literal backslash.
        return re.sub(rb'\\[0-7]{3}', lambda m: escaped.get(m[0], m[0]), path)

    return any(target == root or target.startswith(root+b'/')
               for target in (decode(row.split(b' ')[4]) for row in rows))


def require_unmounted_workspace(work):
    require(not mounts_under(work, mountinfo_rows(Path('/proc/self/mountinfo').read_bytes())),
            'mount_in_scratch_workspace')


def scratch_path(work, path, *, new=False):
    relative = path.relative_to(work)
    require(relative.parts and '..' not in relative.parts, 'not_a_scratch_path')
    current = work
    for part in relative.parts[:-1]:
        current /= part
        info = current.lstat()
        require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.geteuid()
                and not info.st_mode & 0o022 and not os.path.ismount(current),
                f'unsafe_scratch_parent: {current.name}')
    if new:
        require(not path.exists() and not path.is_symlink(), f'scratch_output_exists: {path.name}')
    else:
        info = path.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_uid == os.geteuid(),
                f'unsafe_scratch_file: {path.name}')
    return path


def replace_source(path, text):
    # Replace the directory entry; never truncate a possibly shared inode.
    pending = NamedTemporaryFile(mode='w', encoding='utf-8', dir=path.parent, delete=False)
    tmp = Path(pending.name)
    try:
        with pending:
            pending.write(text)
        tmp.replace(path)
    finally:
        tmp.unlink(missing_ok=True)


def release_query(bundle, control):
    require(bundle.name == BUNDLE and bundle.is_file() and not bundle.is_symlink(), 'wrong_release_bundle')
    release = json.loads((bundle.parent/'development-verification.json').read_bytes())
    require(release['source'] == SOURCE and release['zip_integrity'] is True
            and release['all_members_match_staging'] is True and release['query_arm_hard_float'] is True,
            'Expected the verified f3e5070 release')
    with zipfile.ZipFile(bundle) as published:
        entries = published.infolist()
        require(len(entries) == release['members'] == 44 and len({p.filename for p in entries}) == len(entries),
                'wrong_release_bundle_roster')
        members = {}
        for name in (LAUNCHER, QUERY):
            entry = published.getinfo(name)
            require(entry.external_attr >> 16 == stat.S_IFREG | 0o755 and 0 < entry.file_size <= 65536,
                    f'wrong_release_member_type: {name}')
            staged = bundle.parent/'kindle'/name
            require(staged.is_file() and not staged.is_symlink() and staged.stat().st_size == entry.file_size,
                    f'wrong_staged_member: {name}')
            members[name] = published.read(entry)
            require(members[name] == staged.read_bytes(), f'release_member_differs_from_staging: {name}')
    query = members[QUERY]
    require(members[LAUNCHER] == control, 'Control launcher differs from the release')
    require(query.startswith(b'\x7fELF\x01\x01') and query[18:20] == b'\x28\x00'
            and b'/lib/ld-linux-armhf.so.3\0' in query, 'wrong_release_query_abi')
    return query


def prepare_source(work, *, build_id=None):
    workspace(work)
    require_unmounted_workspace(work)
    build_id = build_id or f'dw3-{secrets.token_hex(8)}'
    build_token(build_id.encode('ascii'))
    helpers = runpy.run_path(str(HERE/'portrait_phase_sources.py'))
    after, before, reversible = (helpers[k] for k in ('after', 'before', 'reversible'))
    source = work/'source'
    backend = source/'vendor/slint-backend-kindle/src'
    paths = (backend/'lib.rs', backend/'draw_diagnostics.rs', source/'src/reader_timing.rs')
    patches = (
        (after('pub mod draw_diagnostics;\n', '#[cfg(feature = "startup-draw-diagnostics")]\nmod draw_wait_probe;\n'),),
        (after('use std::{cell::Cell, mem::MaybeUninit, time::Duration};\n',
               'use crate::draw_wait_probe::Snapshot;\npub use crate::draw_wait_probe::{BUILD_ID as WAIT_BUILD_ID, WaitSample};\n'),
         after('    pub counters: Option<ThreadCounters>,\n', '    pub waits: Option<WaitSample>,\n'),
         after('    static WINDOW: Cell<Window> = const { Cell::new(Window::Closed) };\n',
               '    static WAIT_ACCOUNTING: Cell<bool> = const { Cell::new(false) };\n'),
         after('pub fn permit_managed_start() {\n', f'    WAIT_ACCOUNTING.set(std::env::var("AIDOKU_DRAW_WAIT").as_deref() == Ok("{OPT_IN}"));\n'),
         after('pub(crate) struct Before {\n', '    waits: Option<Snapshot>,\n'),
         before('        let counters = ThreadCounters::read();\n        let thread = thread_time();\n',
                '        let waits = if WAIT_ACCOUNTING.get() { Snapshot::read() } else { None };\n'),
         ('        Some(Before { counters, thread })\n', '        Some(Before { counters, thread, waits })\n'),
         after('            counters: counters.zip(self.counters).and_then(|(end, start)| end.since(start)),\n',
               '            waits: self.waits.and_then(Snapshot::finish),\n')),
        (('    writeln!(output, " width={} height={} format={}", draw.width, draw.height, if draw.gray { "gray8" } else { "rgb8" })\n',
          '''    writeln!(output, " width={} height={} format={}", draw.width, draw.height, if draw.gray { "gray8" } else { "rgb8" })?;
    if let Some(wait) = draw.waits {
        writeln!(output, "aidoku: startup_draw_wait v3 build={} sequence={} marker={marker} submitted_us={submitted} outer_ns={} ready_ns={} sleep_ns={} io_ns={}",
                 slint_backend_kindle::draw_diagnostics::WAIT_BUILD_ID, frame.sequence, wait.outer_ns, wait.ready_ns, wait.sleep_ns, wait.io_ns)?;
    }
    Ok(())
'''),
         ('draw: Some(DrawAccounting { thread: Some(Duration::ZERO), counters: None, width:',
          'draw: Some(DrawAccounting { thread: Some(Duration::ZERO), counters: None, waits: None, width:')),
    )
    destinations = (backend/'draw_wait_probe.rs', source/'src/bin/draw_wait_control.rs')
    metadata = work/'draw-wait-build.json'
    for p in paths:
        scratch_path(work, p)
    for p in (*destinations, metadata):
        scratch_path(work, p, new=True)
    updated = [reversible(p.read_text(encoding='utf-8'), diff) for p, diff in zip(paths, patches, strict=True)]
    probe_text = reversible((HERE/'draw_wait_probe.rs').read_text(encoding='utf-8'),
                            ((BUILD_ANCHOR, f'pub const BUILD_ID: &str = "{build_id}";'),))
    additions = (probe_text.encode('utf-8'), (HERE/'draw_wait_control.rs').read_bytes())
    for p, data in zip(paths, updated, strict=True):
        replace_source(p, data)
    for p, data in zip(destinations, additions, strict=True):
        with p.open('xb') as copy:
            copy.write(data)
    with metadata.open('xb') as out:
        out.write((json.dumps({'build_id': build_id, 'opt_in': OPT_IN}, sort_keys=True)+'\n').encode('ascii'))
    return build_id


# /proc processes can exit during the scan. Ignore an unreadable comm only
# when its process directory has disappeared; other failures do not prove idle.
GUEST_IDLE = f'''test ! -e /tmp/aidoku-launcher.lock && test ! -L /tmp/aidoku-launcher.lock || exit 1
for p in /proc/[0-9]*; do
    if IFS= read -r comm 2>/dev/null <"$p/comm"; then
        [ "$comm" != {CONTROL_NAME} ] || exit 1
    else
        [ ! -e "$p" ] || exit 1
    fi
done
'''
GUEST_READY = 'test "$(cat /proc/sys/kernel/sched_schedstats)" = 1'
BOOT_ID = 'cat /proc/sys/kernel/random/boot_id'
BOOT_FORMAT = r'[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}'


def guest_driver(base, reversible, build_id):
    build_token(build_id.encode('ascii'))
    ready = 'set -eu\n' + GUEST_IDLE + GUEST_READY + ' || exit 1\n' + BOOT_ID
    control = f'''            wait = runpy.run_path(str(self.draw_lab / "draw_wait_runtime.py"))
            require(self.guest({ready!r}).decode("ascii").strip() == self.draw_wait_boot, "Guest changed before control")
            calibration = wait["controls"](self.guest(f"{CONTROL_COMMAND}", timeout=20), expected_build={build_id!r})
            require(self.guest({ready!r}).decode("ascii").strip() == self.draw_wait_boot, "Guest changed after control")
            self.results.append(self.run_startup_case(True))
            self.results[-1].checks["draw_wait_controls"] = calibration
'''
    cleanup = f'''                self.guest({GUEST_IDLE!r} + f"rm -rf {{root}} && test ! -e {{root}}")
'''
    return reversible(base, (
        ('    def guest(self, command: str, *, payload: bytes | None = None, timeout: float = 15) -> bytes:\n        process = subprocess.run(\n',
         '''    def guest(self, command: str, *, payload: bytes | None = None, timeout: float = 15) -> bytes:
        guard = getattr(self, "draw_wait_boot_guard", "")
        if guard:
            command = guard + command
        process = subprocess.run(
'''),
        ('    def run_startup_library(self) -> int:\n        self.inspect_guest()\n',
         f'''    def run_startup_library(self) -> int:
        import os, runpy
        self.draw_wait_boot = os.environ.get("AIDOKU_DRAW_WAIT_BOOT")
        require(re.fullmatch({BOOT_FORMAT!r}, self.draw_wait_boot or "") is not None, "Missing runner boot binding")
        self.draw_wait_boot_guard = 'test "$(cat /proc/sys/kernel/random/boot_id)" = ' + shlex.quote(self.draw_wait_boot) + ' || exit 1\\n'
        self.inspect_guest()
        require(self.guest({BOOT_ID!r}).decode("ascii").strip() == self.draw_wait_boot, "Guest changed before staging")
'''),
        ('            command = ("unset AIDOKU_LOCK_DIR AIDOKU_FRAMEBUFFER',
         '            command = (self.draw_wait_boot_guard + "unset AIDOKU_LOCK_DIR AIDOKU_FRAMEBUFFER'),
        ('AIDOKU_LAUNCHER_DIAGNOSTICS=launcher-v1; "', f'AIDOKU_LAUNCHER_DIAGNOSTICS=launcher-v1 AIDOKU_DRAW_WAIT={OPT_IN}; "'),
        ('(self.arguments.native_query, "app/aidoku-native-query")]',
         f'(self.arguments.native_query, "app/aidoku-native-query"), (self.draw_lab / "bin/draw-wait-control", "{CONTROL_NAME}")]'),
        ('            self.results.append(self.run_startup_case(True))\n', control),
        ('            boot = self.guest("cat /proc/sys/kernel/random/boot_id").decode("ascii").strip()\n',
         '            boot = self.guest("cat /proc/sys/kernel/random/boot_id").decode("ascii").strip()\n'
         '            require(boot == self.draw_wait_boot, "Guest changed before the Library case")\n'),
        ('                self.guest(f"test ! -e /tmp/aidoku-launcher.lock && rm -rf {root} && test ! -e {root}")\n', cleanup),
        ('            self.retrieve(device_log, log_path)\n',
         '            self.retrieve(device_log, log_path)\n            guest_log_retrieved = True\n'),
        ('                with log_path.open("ab") as diag:\n                    try:\n                        diag.write(self.guest(f"cat {shlex.quote(device_log)}"))\n                    except Exception:\n                        pass\n',
         '                if not guest_log_retrieved:\n                    try:\n                        self.retrieve(device_log, log_path.with_suffix(".guest-failure.log"))\n                    except Exception:\n                        pass\n'),
        ('        process: subprocess.Popen[bytes] | None = None\n        paths = {label:',
         '        process: subprocess.Popen[bytes] | None = None\n        guest_log_retrieved = False\n        paths = {label:'),
        ('            result.checks["private_draw_identity"] = owned\n', f'''            wait = runpy.run_path(str(self.draw_lab / "draw_wait_runtime.py"))
            result.checks["draw_wait"] = wait["summarize"](log_path.read_bytes(), owned["worker"], bound, expected_build={build_id!r})
            result.checks["private_draw_identity"] = owned
'''),
        ('"scope": "Actual release ELF and Library waiter in full-system QEMU; no stock card tap or physical timing."',
         '"scope": "Scratch scheduler diagnostic and Library waiter in full-system QEMU; no stock card tap or physical timing."'),
    ))


def guest_runner(base, reversible):
    restore = r'''    restored=1
    if [ -n "$guest_boot" ] && [ "$(timeout 12 "$root/$guest" 'BOOT_ID' 2>/dev/null)" != "$guest_boot" ]; then
        printf '%s\n' "Guest boot changed; refusing to restore settings from the old boot: $machine" >&2
        restored=0
    elif ! timeout 15 "$root/$guest" "$guest_boot_guard"'GUEST_IDLE'; then
        printf '%s\n' "Guest is not quiescent; native closeout not verified: $machine" >&2
        restored=0
    else
        if [ -n "$previous" ] &&
            ! timeout 15 "$root/$guest" "$guest_boot_guard"'GUEST_IDLE'"lipc-set-prop -i com.lab126.powerd preventScreenSaver $previous && test \"\$(lipc-get-prop -i com.lab126.powerd preventScreenSaver)\" = $previous"; then
            printf '%s\n' "Guest idle-policy restoration not verified: $machine" >&2
            restored=0
        fi
        if [ -n "$previous_schedstats" ]; then
            if timeout 15 "$root/$guest" "$guest_boot_guard"'GUEST_IDLE'"test \"\$(cat /proc/sys/kernel/sched_schedstats)\" = $previous_schedstats ||
                { printf '%s\\n' $previous_schedstats >/proc/sys/kernel/sched_schedstats &&
                  test \"\$(cat /proc/sys/kernel/sched_schedstats)\" = $previous_schedstats; }"; then
                printf '%s\n' "Guest scheduler-statistics setting restored ($previous_schedstats)"
            else
                printf '%s\n' "Guest scheduler-statistics restoration not verified: $machine" >&2
                restored=0
            fi
        fi
    fi
    if ! timeout 15 "$root/$guest" sync; then
        printf '%s\n' "Guest sync not verified: $machine" >&2
        restored=0
    fi
'''.replace('GUEST_IDLE', GUEST_IDLE).replace('BOOT_ID', BOOT_ID)
    enable = r'''previous_schedstats=$(timeout 12 "$root/$guest" "$guest_boot_guard"'cat /proc/sys/kernel/sched_schedstats')
case "$previous_schedstats" in 0|1) ;; *) previous_schedstats=; exit 1 ;; esac
if [ "$previous_schedstats" -eq 0 ]; then
    timeout 15 "$root/$guest" "$guest_boot_guard"'GUEST_IDLEprintf "1\n" >/proc/sys/kernel/sched_schedstats &&
GUEST_READY'
fi
status=0
python3 -I -B scripts/verify-launcher-only-qa.py'''.replace('GUEST_IDLE', GUEST_IDLE).replace('GUEST_READY', GUEST_READY)
    return reversible(base, (
        ('previous=\nfinish_guest()', 'previous=\nprevious_schedstats=\nguest_boot=\nguest_boot_guard=\nfinish_guest()'),
        ('''previous=$(timeout 12 "$root/$guest" 'lipc-get-prop -i com.lab126.powerd preventScreenSaver')''',
         r'''guest_boot=$(timeout 12 "$root/$guest" 'BOOT_ID')
if [ "${#guest_boot}" -ne 36 ] || ! printf '%s\n' "$guest_boot" | grep -Eq '^BOOT_FORMAT$'; then
    guest_boot=
    printf '%s\n' "Guest boot identity unavailable: $machine" >&2
    exit 1
fi
AIDOKU_DRAW_WAIT_BOOT=$guest_boot
export AIDOKU_DRAW_WAIT_BOOT
guest_boot_guard="test \"\$(BOOT_ID)\" = $guest_boot || exit 1
"
previous=$(timeout 12 "$root/$guest" "$guest_boot_guard"'lipc-get-prop -i com.lab126.powerd preventScreenSaver')'''
         .replace('BOOT_ID', BOOT_ID).replace('BOOT_FORMAT', BOOT_FORMAT)),
        ('''timeout 15 "$root/$guest" 'test ! -e /tmp/aidoku-launcher.lock && lipc-set-prop -i com.lab126.powerd preventScreenSaver 1 && test "$(lipc-get-prop -i com.lab126.powerd preventScreenSaver)" = 1'\n''',
         '''timeout 15 "$root/$guest" "$guest_boot_guard"'GUEST_IDLElipc-set-prop -i com.lab126.powerd preventScreenSaver 1 && test "$(lipc-get-prop -i com.lab126.powerd preventScreenSaver)" = 1'\n'''
         .replace('GUEST_IDLE', GUEST_IDLE)),
        (r'''    if [ -n "$previous" ]; then
        timeout 15 "$root/$guest" "test ! -e /tmp/aidoku-launcher.lock && lipc-set-prop -i com.lab126.powerd preventScreenSaver $previous && test \"\$(lipc-get-prop -i com.lab126.powerd preventScreenSaver)\" = $previous && sync" || return 1
    else
        timeout 15 "$root/$guest" 'test ! -e /tmp/aidoku-launcher.lock && sync' || return 1
    fi
''', restore),
        ('''            printf '%s\\n' "$profile guest native state restored and stopped"
            return 0
''', '''            if [ "$restored" != 1 ]; then
                printf '%s\\n' "$profile guest stopped without verified native restoration" >&2
                return 1
            fi
            printf '%s\\n' "$profile guest native state restored and stopped"
            return 0
'''),
        ("trap 'finish_guest || printf", "trap 'finish_guest || { printf"),
        ('''"Guest cleanup not verified: $machine" >&2' EXIT''', '''"Guest cleanup not verified: $machine" >&2; exit 1; }' EXIT'''),
        ('status=0\npython3 -I -B scripts/verify-launcher-only-qa.py', enable),
    ))


def verify_build_pair(work, build_id):
    token = build_token(build_id.encode('ascii')).encode('ascii')
    app = scratch_path(work, work/'bin/aidoku').read_bytes()
    control = scratch_path(work, work/'bin/draw-wait-control').read_bytes()
    for data in (app, control):
        require(data.startswith(b'\x7fELF\x01\x01') and data[18:20] == b'\x28\x00', 'wrong_scratch_arm_elf')
    require(b'aidoku: startup_draw_wait v3 build=' in app and token in app and token in control,
            'mismatched_scratch_app_and_control_build')


def prepare_guest(work, bundle):
    workspace(work)
    require_unmounted_workspace(work)
    qa = runpy.run_path(str(HERE/'prepare_first_library_draw_guest.py'))
    reversible = qa['reversible']
    release = release_query(bundle, scratch_path(work, work/'source/packaging/kindle/launch.sh').read_bytes())
    meta = json.loads(scratch_path(work, work/'draw-wait-build.json').read_bytes())
    require(meta.get('opt_in') == OPT_IN and isinstance(meta.get('build_id'), str), 'missing_scratch_build_metadata')
    build_id = build_token(meta['build_id'].encode('ascii'))
    verify_build_pair(work, build_id)
    base = qa['driver'](scratch_path(work, work/'support/guest-driver.py').read_text(encoding='utf-8'))
    driver = guest_driver(base, reversible, build_id)
    base_runner = qa['scribe_runner'](scratch_path(work, work/'support/verify-firmware.sh').read_text(encoding='utf-8'), 'aidoku-draw-wait')
    runner = guest_runner(base_runner, reversible)
    compile(driver, '<isolated Scribe draw-wait driver>', 'exec')
    subprocess.run(['sh', '-n'], input=runner.encode(), check=True, timeout=5)
    wrapper = qa['GUI']['direct_helper_wrapper'](scratch_path(work, work/'source/packaging/tests/emulator-wrapper.sh').read_text())
    files = {'source/scripts/verify-launcher-only-qa.py': driver.encode(), 'verify-draw-wait-firmware.sh': runner.encode(),
             'draw-qa-wrapper.sh': wrapper.encode(), 'bin/aidoku-native-query': release,
             'draw_wait_runtime.py': Path(__file__).read_bytes()}
    for leaf in ('first_library_draw_report.py', 'launcher_coarse_report.py', 'portrait_phase_report.py'):
        files[leaf] = (HERE/leaf).read_bytes()
    for leaf in files:
        scratch_path(work, work/leaf, new=True)
    for leaf, content in files.items():
        qa['write'](work/leaf, content)
    (work/'bin/aidoku-native-query').chmod(0o700)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('source', 'guest'))
    parser.add_argument('work', type=Path)
    parser.add_argument('release', type=Path, nargs='?')
    args = parser.parse_args()
    if (args.release is None) != (args.mode == 'source'):
        parser.error('Only guest mode needs the verified release ZIP')
    if args.mode == 'source':
        prepare_source(args.work.absolute())
    else:
        prepare_guest(args.work.absolute(), args.release.absolute())
