#!/usr/bin/env python3
"""Generate scratch-only overlays of the startup portrait publisher and supervisors."""

import argparse
from pathlib import Path


OPT_IN = 'portrait-phases-v1'
LAUNCHER = 'packaging/kindle/launch.sh'
SUPERVISOR = 'src/native_query/startup_portrait.c'
TRACE = 'src/portrait_phase_trace.rs'


def change(text, old, new):
    if text.count(old) != 1:
        raise ValueError(f'Unexpected source anchor: {old[:120]!r}')
    return text.replace(old, new, 1)


def after(anchor, extra):
    return anchor, anchor + extra


def before(anchor, extra):
    return anchor, extra + anchor


def reversible(text, patches):
    result = text
    for old, new in patches:
        result = change(result, old, new)
    restored = result
    for old, new in reversed(patches):
        restored = change(restored, new, old)
    if restored != text:
        raise ValueError('The overlay did not round-trip to the original source')
    return result


PARENT = r'''PORTRAIT_PHASES_ENABLED=0
portrait_worker_mark() {
    { IFS=' ' read -r portrait_phase_uptime portrait_phase_idle </proc/uptime; } 2>/dev/null || return 0
    printf 'aidoku: portrait-phase v1 worker %s %s %s %s %s %s\n' \
        "$1" "$portrait_phase_uptime" "$ROOT_PID" "$2" "$3" "$ROOT_PID" >&2 || :
}
portrait_reader_mark() {
    [ "$portrait_phase_active" -eq 1 ] || return 0
    portrait_reply_mark "$1"
}
portrait_reply_mark() {
    [ -n "$portrait_trace_reader" ] || return 0
    portrait_worker_mark "$1" "$portrait_trace_sequence" "$portrait_trace_reader"
}
'''

LEGACY = r'''        portrait_supervisor_mark() {
            [ "${AIDOKU_PORTRAIT_PHASES:-}" = portrait-phases-v1 ] || return 0
            { IFS=" " read -r phase_uptime phase_idle </proc/uptime; } 2>/dev/null || return 0
            { printf "aidoku: portrait-phase v1 supervisor %s %s %s %s %s %s\n" \
                "$1" "$phase_uptime" "$phase_owner" "$sequence" "$wrapper_pid" "$wrapper_pid" >&5; } 2>/dev/null || :
        }
'''

CALL = ('    native_read_command "$APP_DIR/aidoku" --kindle --device "$PROFILE" --capture-native-portrait'
        " $startup_capability_argument || fail 'The native startup portrait calibration is unavailable.'\n")
SHELL = (
    after('ROOT_PID=$$\n', 'unset AIDOKU_PORTRAIT_PHASES\n'),
    before('LAUNCHER_DIAG_ENABLED=0\nlauncher_diag_mark()', PARENT),
    after('    if [ "${AIDOKU_LAUNCHER_DIAGNOSTICS:-}" = launcher-v1 ]; then LAUNCHER_DIAG_ENABLED=1; fi\n',
          '    if [ "${AIDOKU_LAUNCHER_DIAGNOSTICS:-}" = portrait-phases-v1 ] && [ -f "/proc/$ROOT_PID/fd/2" ]; then\n'
          '        LAUNCHER_DIAG_ENABLED=1; PORTRAIT_PHASES_ENABLED=1\n    fi\n'),
    before('    if [ "$native_portrait_mode" = native ]; then\n',
           '    portrait_phase_active=0\n'
           '    if [ "${AIDOKU_PORTRAIT_PHASES:-}" = portrait-phases-v1 ] && [ -n "$native_portrait_mode" ]; then\n'
           '        portrait_phase_active=1\n'
           '        portrait_worker_mark "mode_$native_portrait_mode" "$NATIVE_READ_SEQUENCE" 0\n'
           '    else\n        unset AIDOKU_PORTRAIT_PHASES\n    fi\n'),
    after('    NATIVE_READ_PID=$!\n',
          '    if [ "$portrait_phase_active" -eq 1 ]; then\n'
          '        portrait_trace_reader=$NATIVE_READ_PID; portrait_trace_sequence=$NATIVE_READ_SEQUENCE\n'
          '        portrait_reader_mark reader_fork_returned\n    fi\n'),
    ('        command_record=$5\n        shift 5\n        wrapper_pid=$$\n',
     '        command_record=$5\n        phase_owner=$6\n        shift 6\n        wrapper_pid=$$\n' + LEGACY),
    before('        # Capture one overflow byte beyond the record budget.',
           '        portrait_supervisor_mark permit_accepted\n'),
    after('            if "$@"; then child_status=0; else child_status=$?; fi\n',
          '            portrait_supervisor_mark publisher_wait_returned\n'),
    ('        mv -f "$completed.pending" "$completed"\n',
     '        portrait_supervisor_mark done_rename_begin\n'
     '        mv -f "$completed.pending" "$completed"\n'
     '        if [ "$?" -eq 0 ]; then portrait_supervisor_mark done_rename_returned; fi\n'),
    ('"$LOCK_DIR/native-read-command" "$@" >"$LOCK_DIR/native-read-output"',
     '"$LOCK_DIR/native-read-command" "$ROOT_PID" "$@" >"$LOCK_DIR/native-read-output"'),
    after('            if [ "$native_read_released" -eq 0 ]; then\n',
          '                portrait_reader_mark permit_publish_begin\n'),
    after('                native_read_released=1\n',
          '                portrait_reader_mark permit_publish_returned\n'),
    after('                [ "$(cat "$LOCK_DIR/native-read-done" 2>/dev/null || :)" != "$NATIVE_READ_SEQUENCE:$NONCE:0" ] || native_read_status=0\n',
          '                if [ "$native_read_status" -eq 0 ]; then portrait_reader_mark done_accepted; fi\n'),
    before('    return "$native_read_status"\n', '    portrait_reader_mark reader_cleanup_returned\n'),
    (CALL, '    portrait_trace_reader=\'\'\n'
     '    if [ "$PORTRAIT_PHASES_ENABLED" -eq 1 ] && [ "$APP_GENERATION" -eq 1 ]; then\n'
     '        export AIDOKU_PORTRAIT_PHASES=portrait-phases-v1\n'
     + '    ' + CALL.replace(' || fail', ' 5>&2 || fail')
     + '        unset AIDOKU_PORTRAIT_PHASES\n'
     + '    else\n' + '    ' + CALL + '    fi\n'),
    ('        5055424c495348454420310a) COVER_SLEEP_SUPPORTED=1 ;;\n'
     '        5055424c495348454420300a) COVER_SLEEP_SUPPORTED=0 ;;\n'
     '        5055424c49534845440a)\n',
     '        5055424c495348454420310a) COVER_SLEEP_SUPPORTED=1; portrait_reply_mark reply_combined ;;\n'
     '        5055424c495348454420300a) COVER_SLEEP_SUPPORTED=0; portrait_reply_mark reply_combined ;;\n'
     '        5055424c49534845440a)\n            portrait_reply_mark reply_plain\n'),
)

C_TRACE = r'''
/* The private append log is separate from the bounded stdout reply. */
static const char *phase_sequence;
static long phase_worker;
static void phase_bind(long worker, const char *sequence) {
    const char *opt_in = getenv("AIDOKU_PORTRAIT_PHASES");
    struct stat status;
    int flags;
    if (opt_in && !strcmp(opt_in, "portrait-phases-v1") &&
        fstat(5, &status) == 0 && S_ISREG(status.st_mode) &&
        (flags = fcntl(5, F_GETFL)) >= 0 && (flags & O_APPEND)) {
        phase_sequence = sequence;
        phase_worker = worker;
    }
}
static void phase_mark(const char *name) {
    if (!phase_sequence) return;
    int saved = errno;
    struct timespec time;
    if (clock_gettime(CLOCK_BOOTTIME, &time) == 0) {
        unsigned long long us = (unsigned long long)time.tv_sec * 1000000 + time.tv_nsec / 1000;
        char row[128];
        int length = snprintf(row, sizeof(row), "aidoku: portrait-phase v1 supervisor %s %llu %ld %s %ld %ld\n",
                              name, us, phase_worker, phase_sequence, (long)group_id, (long)group_id);
        if (length > 0 && (size_t)length < sizeof(row)) (void)write(5, row, (size_t)length);
    }
    errno = saved;
}
'''

C = (
    after('static pid_t group_id;\n', C_TRACE),
    ('    return renameat(directory, "native-read-done.pending", directory, "native-read-done") == 0;\n',
     '    phase_mark("done_rename_begin");\n'
     '    if (renameat(directory, "native-read-done.pending", directory, "native-read-done") != 0) return false;\n'
     '    phase_mark("done_rename_returned");\n'
     '    return true;\n'),
    before('    *used = total;\n', '    phase_mark("publisher_wait_returned");\n'),
    after('    if (permission_state != MATCH || !current(dir, path, owner, nonce_record, permission)) stop_group(0);\n',
          '    phase_bind(parent_number, argv[2]);\n    phase_mark("permit_accepted");\n'),
)


def rmark(stage, indent=4):
    return ' ' * indent + f'crate::portrait_phase_trace::mark("{stage}");\n'


WRITER = (
    after('    observe_sleep: bool,\n    cancelled: impl Fn() -> bool,\n) -> Result<Option<bool>> {\n', rmark('capture_begin')),
    before('    let deadline = Instant::now() + TRANSACTION_TIMEOUT;\n    let mut queries = if observe_sleep {\n',
           '    crate::portrait_phase_trace::bind(lease.launcher.pid, lease.reader.pid, lease.sequence, writer.generation);\n'),
    before('    let mut queries = if observe_sleep {\n', rmark('session_open_begin')),
    before('    let sleep_supported = observe_sleep.then(|| {\n', '''    crate::portrait_phase_trace::mark(match queries.as_ref() {
        Some(session) if session.supports_sleep_modules() => "session_aq2",
        Some(_) => "session_aq1",
        None => "session_legacy",
    });
'''),
    after('        crate::reader_timing::mark("startup_sleep_capability_started");\n', rmark('sleep_begin', 8)),
    after('        crate::reader_timing::mark("startup_sleep_capability_finished");\n', rmark('sleep_end', 8)),
    before('    ensure_active_with(&mut queries, deadline, &cancelled)?;\n    let captured_mode', rmark('native_state_begin')),
    before('    let captured_mode = native_mode(&query_property(', rmark('power_before')),
    before('    let before = slint_backend_kindle::probe_native_framebuffer()?;\n    // Capability', rmark('mode_before')),
    before('    // Capability remains present while', rmark('fb_before')),
    before('    let direction = if automatic {\n',
           '    crate::portrait_phase_trace::mark(if automatic { "sensor_present" } else { "sensor_fixed" });\n'),
    before('    let after = slint_backend_kindle::probe_native_framebuffer()?;\n    ensure!(\n        before == after,\n        "The native framebuffer changed during startup calibration"', rmark('direction_before')),
    before('    if automatic {\n        let repeated = native_direction(', rmark('fb_after')),
    before('    let repeated_mode = native_mode(&query_property(', rmark('direction_after')),
    before('    ensure_active_with(&mut queries, deadline, &cancelled)?;\n    if let Some(session)', rmark('mode_after')),
    before('    if let Some(session) = queries.take() {\n        session.finish(deadline, &cancelled)?;\n    }\n    ensure!(\n        !cancelled() && Instant::now() < deadline,\n        "The native portrait transaction expired"', rmark('power_after')),
    before('    ensure!(\n        !cancelled() && Instant::now() < deadline,\n        "The native portrait transaction expired"\n    );\n    ensure!(\n        writer.lease()? == lease,\n        "Startup portrait ownership changed during native observation"', rmark('session_closed')),
    before('    writer.publish(STARTUP_RECORD, STARTUP_PENDING, &calibration, &lease)?;\n', rmark('calibration_publish_begin')),
    after('    writer.publish(STARTUP_RECORD, STARTUP_PENDING, &calibration, &lease)?;\n', rmark('calibration_checked')),
)

# The operation itself stays between the same precommit guards and the same
# postcommit checks. Only the startup target is timed, never resume permission.
PUBLISH = (
    before('                    // SAFETY: both leaf names and the pinned directory fd remain\n',
           '                    if target_name == STARTUP_RECORD {\n' + rmark('calibration_rename_begin', 24) + '                    }\n'),
    before('                }\n                #[cfg(not(target_os = "linux"))]\n                bail!("Exclusive private marker publication requires Linux renameat2");',
           '                    if target_name == STARTUP_RECORD {\n' + rmark('calibration_rename_returned', 24) + '                    }\n'),
)

OVERLAYS = {
    LAUNCHER: SHELL,
    SUPERVISOR: C,
    'scripts/build-startup-portrait.sh': (('"$dir/../src/native_query/startup_portrait.c" -o',
                                           '"$dir/../src/native_query/startup_portrait.c" -lrt -o'),),
    'src/lib.rs': (after('pub mod native_presentation;\n',
                         '#[cfg(all(feature = "kindle", target_os = "linux"))]\npub mod portrait_phase_trace;\n'),),
    'src/main.rs': (
        after('fn main() -> std::process::ExitCode {\n',
              '    #[cfg(all(feature = "kindle", target_os = "linux"))]\n    aidoku_kindle::portrait_phase_trace::entry();\n'),
        after('    let trace_result = aidoku_kindle::reader_timing::finish(result.is_ok());\n',
              '    #[cfg(all(feature = "kindle", target_os = "linux"))]\n'
              '    aidoku_kindle::portrait_phase_trace::flush(result.is_ok() && trace_result.is_ok());\n'),
    ),
    'src/native_presentation.rs': PUBLISH,
    'src/native_presentation/portrait_writer.rs': WRITER,
}


def render(source):
    if (source / TRACE).exists():
        raise ValueError('Use an unmodified source tree')
    records = {name: reversible((source / name).read_bytes().decode('utf-8'), patches).encode('utf-8')
               for name, patches in OVERLAYS.items()}
    records[TRACE] = Path(__file__).with_name('portrait_phase_trace.rs').read_bytes()
    return records


def write_overlay(source, output, records):
    if output.is_relative_to(source):
        raise ValueError('Use a separate, new overlay directory')
    output.mkdir(mode=0o700)
    for name, data in records.items():
        destination = output / name
        destination.parent.mkdir(parents=True, exist_ok=True)
        with destination.open('xb') as stream:
            stream.write(data)


def generate(source, output):
    write_overlay(source, output, render(source))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    generate(args.source.resolve(strict=True), args.output.resolve())
