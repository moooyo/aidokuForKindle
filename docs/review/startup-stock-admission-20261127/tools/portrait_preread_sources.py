#!/usr/bin/env python3
"""Extend the scratch portrait overlay through the first native state read."""

import argparse
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parent
BASE = runpy.run_path(str(HERE / 'portrait_phase_sources.py'))
before, after, rmark = (BASE[name] for name in ('before', 'after', 'rmark'))

WRAPPER = r'''# This wrapper exists only in isolated firmware QA, never on a real startup.
portrait_wrapper_mark() {
    [ "${AIDOKU_PORTRAIT_PHASES:-}" = portrait-phases-v1 ] || return 0
    case " $* " in *' --capture-native-portrait '*) ;; *) return 0 ;; esac
    { IFS=' ' read -r preread_time preread_idle </proc/uptime; } 2>/dev/null || return 0
    { printf 'aidoku: portrait-preread v1 wrapper %s %s %s\n' "$1" "$preread_time" "$$" >&5; } 2>/dev/null || :
}
portrait_wrapper_mark pre_wrapper_entry "$@"
'''

EXTENSION = {
    BASE['LAUNCHER']: (
        ('            { printf "aidoku: portrait-phase v1 supervisor %s %s %s %s %s %s\\n" \\\n                "$1"',
         '            case "$1" in pre_*) phase_kind=portrait-preread ;; *) phase_kind=portrait-phase ;; esac\n'
         '            { printf "aidoku: %s v1 supervisor %s %s %s %s %s %s\\n" \\\n                "$phase_kind" "$1"'),
        before('            if "$@"; then child_status=0; else child_status=$?; fi\n',
               '            portrait_supervisor_mark pre_launch_request\n'),
    ),
    BASE['SUPERVISOR']: (
        ('        int length = snprintf(row, sizeof(row), "aidoku: portrait-phase v1 supervisor %s %llu %ld %s %ld %ld\\n",\n'
         '                              name, us,',
         '        const char *kind = !strncmp(name, "pre_", 4) ? "portrait-preread" : "portrait-phase";\n'
         '        int length = snprintf(row, sizeof(row), "aidoku: %s v1 supervisor %s %llu %ld %s %ld %ld\\n",\n'
         '                              kind, name, us,'),
        before('    pid_t child = fork();\n', '    phase_mark("pre_launch_request");\n'),
    ),
    'packaging/tests/emulator-wrapper.sh': (
        after('set -eu\n\n', WRAPPER),
        ('''    *' --capture-native-portrait '*) exec "$NATIVE" "$@" 2>"$LOG_DIR/native-portrait.stderr" ;;''',
         '''    *' --capture-native-portrait '*)
        portrait_wrapper_mark pre_wrapper_exec "$@"
        exec "$NATIVE" "$@" 2>"$LOG_DIR/native-portrait.stderr" ;;'''),
    ),
    'src/main.rs': (
        before('    let process_entry = Instant::now();\n    let arguments',
               '    aidoku_kindle::portrait_phase_trace::checkpoint("pre_keeper_checked");\n'),
        after('    let arguments = Arguments::parse();\n',
              '    aidoku_kindle::portrait_phase_trace::checkpoint("pre_arguments_parsed");\n'),
        after('fn run(arguments: Arguments) -> Result<()> {\n',
              '    aidoku_kindle::portrait_phase_trace::checkpoint("pre_run_begin");\n'),
        after('    install_shutdown_signals()?;\n',
              '    aidoku_kindle::portrait_phase_trace::checkpoint("pre_signals_installed");\n'),
    ),
    'src/native_presentation/portrait_writer.rs': (
        after(rmark('capture_begin') + '    let writer = Writer::from_environment()?;\n', rmark('pre_directory_opened')),
        after(rmark('pre_directory_opened') + '    let lease = writer.lease()?;\n', rmark('pre_lease_checked')),
    ),
    'src/native_query.rs': (
        before('        Self::open_startup_at(&helper, deadline, cancelled).ok()\n', rmark('pre_query_resolved', 8)),
        before('        let mut child = Command::new(helper)\n', '''        if startup {
            crate::portrait_phase_trace::mark("pre_query_spawn_begin");
        }
'''),
        after('            .context("Start the native query helper")?;\n', '''        if startup {
            crate::portrait_phase_trace::mark("pre_query_spawn_returned");
            crate::portrait_phase_trace::bind_query(child.id());
        }
'''),
        before('        read_exact(&mut session.output, fd, &mut hello, deadline, cancelled)?;\n', '''        if startup {
            crate::portrait_phase_trace::mark("pre_query_wait_begin");
        }
'''),
        before('        crate::reader_timing::mark("native_query_session_ready");\n', '''        if startup {
            crate::portrait_phase_trace::mark("pre_query_hello_validated");
        }
'''),
    ),
    BASE['TRACE']: (
        ('const LIMIT: usize = 32;', 'const LIMIT: usize = 48;'),
        before('    used: usize,\n', '    query: u32,\n'),
        after('            sequence: 0,\n', '            query: 0,\n'),
        before('pub(crate) fn mark(stage:', '''pub fn checkpoint(stage: &'static str) {
    mark(stage);
}

pub(crate) fn bind_query(pid: u32) {
    TRACE.with_borrow_mut(|trace| {
        if let Some(trace) = trace.as_mut() {
            trace.query = pid;
        }
    });
}

'''),
        ('''        let _ = writeln!(rows, "aidoku: portrait-phase v1 publisher {stage} {stamp} {} {} {} {}",
            trace.worker, trace.sequence, trace.reader, std::process::id());''',
         '''        if stage.starts_with("pre_") {
            let _ = writeln!(rows, "aidoku: portrait-preread v1 publisher {stage} {stamp} {} {} {} {} {}",
                trace.worker, trace.sequence, trace.reader, std::process::id(), trace.query);
        } else {
            let _ = writeln!(rows, "aidoku: portrait-phase v1 publisher {stage} {stamp} {} {} {} {}",
                trace.worker, trace.sequence, trace.reader, std::process::id());
        }'''),
    ),
    'src/native_query/worker.c': (
        after('#include <unistd.h>\n', '#include "portrait_preread_query.h"\n'),
        after('    int startup = argc == 2 && strcmp(argv[1], "--startup-session") == 0;\n', '''    const char *opt_in = getenv("AIDOKU_PORTRAIT_PHASES");
    struct preread_trace trace = {.enabled = startup && opt_in && !strcmp(opt_in, "portrait-phases-v1")};
    preread_mark(&trace, "pre_query_main");
'''),
        before('    void *library = load_api(&api);\n', '    preread_mark(&trace, "pre_query_load_begin");\n'),
        after('    void *library = load_api(&api);\n    if (library == NULL) return 69;\n',
              '    preread_mark(&trace, "pre_query_load_returned");\n'),
        before('    LipcHandle *handle = api.open();\n', '    preread_mark(&trace, "pre_query_handle_begin");\n'),
        before('    if (lighting) {\n        int status = 0;\n', '    preread_mark(&trace, "pre_query_handle_returned");\n'),
        before('    if (write_all(startup ? "AQ2\\n" : "AQ1\\n", 4) != 0) result = 74;\n',
               '    preread_mark(&trace, "pre_query_hello_begin");\n'),
        after('    if (write_all(startup ? "AQ2\\n" : "AQ1\\n", 4) != 0) result = 74;\n',
              '    preread_mark(&trace, "pre_query_hello_returned");\n'),
        before('    return result == 0 ? 0 : 74;\n', '    if (result == 0) preread_flush(&trace, parent);\n'),
    ),
    'scripts/build-native-query.sh': (('    -ldl -o "$NATIVE_QUERY_OUTPUT"', '    -ldl -lrt -o "$NATIVE_QUERY_OUTPUT"'),),
}

# main and native_query are also built by Linux/desktop tests. Compile out
# references to the Kindle-only scratch module in those configurations.
GUARDED = {'src/main.rs', 'src/native_query.rs'}


def generate(source, output):
    records = BASE['render'](source)
    for name, changes in EXTENSION.items():
        data = records[name] if name in records else (source / name).read_bytes()
        if name in GUARDED:
            changes = tuple((old, guard(new)) for old, new in changes)
        records[name] = BASE['reversible'](data.decode('utf-8'), changes).encode('utf-8')
    records['src/native_query/portrait_preread_query.h'] = (HERE / 'portrait_preread_query.h').read_bytes()
    BASE['write_overlay'](source, output, records)


def guard(text):
    # Guard the statement/block, not the underlying production call.
    lines = text.splitlines(keepends=True)
    for i, line in enumerate(lines):
        if ('aidoku_kindle::portrait_phase_trace::checkpoint' in line or line == '        if startup {\n'):
            indent = line[:len(line) - len(line.lstrip())]
            lines[i] = indent + '#[cfg(all(feature = "kindle", target_os = "linux"))]\n' + line
        elif line == rmark('pre_query_resolved', 8):
            lines[i] = '        #[cfg(all(feature = "kindle", target_os = "linux"))]\n' + line
    return ''.join(lines)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    generate(args.source.resolve(strict=True), args.output.resolve())
