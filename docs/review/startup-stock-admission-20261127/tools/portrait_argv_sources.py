#!/usr/bin/env python3
"""Generate one non-installable binary with an opt-in portrait argv A/B switch."""

import argparse
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parent
BASE = runpy.run_path(str(HERE / 'portrait_phase_sources.py'))
WRAPPER = 'packaging/tests/emulator-wrapper.sh'
WRAPPER_MARKS = runpy.run_path(str(HERE / 'portrait_preread_sources.py'))['EXTENSION'][WRAPPER]
before, after, rmark = (BASE[name] for name in ('before', 'after', 'rmark'))
FAST = 'src/portrait_argv_fast.rs'
SWITCH = '''    let process_entry = Instant::now();
    #[cfg(all(feature = "kindle", target_os = "linux"))]
    let arguments = {
        let fast = std::env::var_os("AIDOKU_PORTRAIT_PHASES").as_deref()
            == Some(std::ffi::OsStr::new("portrait-phases-v1"))
            && std::env::var_os("AIDOKU_PORTRAIT_ARGV").as_deref()
                == Some(std::ffi::OsStr::new("fast"));
        aidoku_kindle::portrait_phase_trace::checkpoint("argv_begin");
        let (arguments, route) = portrait_argv_fast::select(
            fast, || std::env::args_os().skip(1), Arguments::parse, std::convert::identity,
        );
        aidoku_kindle::portrait_phase_trace::checkpoint(route);
        arguments
    };
    #[cfg(not(all(feature = "kindle", target_os = "linux")))]
    let arguments = Arguments::parse();
'''
CHANGES = (
    after('mod sleep_cover_runtime;\n',
          '#[cfg(all(feature = "kindle", target_os = "linux"))]\nmod portrait_argv_fast;\n'),
    ('#[derive(Debug, Parser)]', '#[derive(Debug, Parser)]\n#[cfg_attr(test, derive(PartialEq, Eq))]'),
    ('    let process_entry = Instant::now();\n    let arguments = Arguments::parse();\n', SWITCH),
)
TRACE_LOG = '''        let kind = if stage.starts_with("argv_") { "portrait-argv" } else { "portrait-phase" };
        let _ = writeln!(rows, "aidoku: {kind} v1 publisher {stage} {stamp} {} {} {} {}",
            trace.worker, trace.sequence, trace.reader, std::process::id());'''
TRACE = (
    before('pub(crate) fn mark(stage:', "pub fn checkpoint(stage: &'static str) {\n    mark(stage);\n}\n\n"),
    ('''        let _ = writeln!(rows, "aidoku: portrait-phase v1 publisher {stage} {stamp} {} {} {} {}",
            trace.worker, trace.sequence, trace.reader, std::process::id());''', TRACE_LOG),
)
REPLIES = (
    ('        5055424c495348454420310a) COVER_SLEEP_SUPPORTED=1; portrait_reply_mark reply_combined ;;\n'
     '        5055424c495348454420300a) COVER_SLEEP_SUPPORTED=0; portrait_reply_mark reply_combined ;;\n',
     '        5055424c495348454420310a) COVER_SLEEP_SUPPORTED=1; portrait_reply_mark reply_combined; argv_reply_audit supported ;;\n'
     '        5055424c495348454420300a) COVER_SLEEP_SUPPORTED=0; portrait_reply_mark reply_combined; argv_reply_audit unsupported ;;\n'),
    before('portrait_reply_mark() {\n', '''argv_reply_audit() {
    [ -n "$portrait_trace_reader" ] || return 0
    printf 'aidoku: portrait-argv-reply v1 %s\\n' "$1" >&2 || :
}
'''),
)
WRITER = (
    after(rmark('calibration_checked'), '''    crate::portrait_phase_trace::mark(match sleep_supported {
        Some(true) => "argv_reply_supported",
        Some(false) => "argv_reply_unsupported",
        None => "argv_reply_plain",
    });
'''),
)


def generate(source, output):
    records = BASE['render'](source)
    for name, changes in (('src/main.rs', CHANGES), (BASE['TRACE'], TRACE), (BASE['LAUNCHER'], REPLIES),
                          ('src/native_presentation/portrait_writer.rs', WRITER)):
        records[name] = BASE['reversible'](records[name].decode('utf-8'), changes).encode('utf-8')
    records[WRAPPER] = BASE['reversible']((source / WRAPPER).read_bytes().decode('utf-8'), WRAPPER_MARKS).encode('utf-8')
    records[FAST] = (HERE / 'portrait_argv_fast.rs').read_bytes()
    BASE['write_overlay'](source, output, records)


def host_fixture(source, output):
    # Use the actual Clap annotations and profile IDs, without building Slint on
    # the host just to compare argv. The ARM build compiles the full integration.
    main = (source / 'src/main.rs').read_text()
    platform = (source / 'src/platform.rs').read_text()
    start = '#[derive(Debug, Parser)]'
    end = '#[derive(Debug, Deserialize)]'
    if main.count(start) != 1 or main.count(end) != 1:
        raise ValueError('Unexpected CLI argument definition')
    args = main[main.index(start):main.index(end)]
    profile_start = platform.rfind('#[derive(', 0, platform.index('pub enum DeviceProfile {'))
    profile_end = platform.index('    pub const fn name(self)', profile_start)
    profiles = platform[profile_start:profile_end].replace(', Serialize, Deserialize', '') + '}\n'
    args = BASE['reversible'](args, (CHANGES[1],))
    cargo = (source / 'Cargo.toml').read_text()
    clamp, = (line for line in cargo.splitlines() if line.startswith('clap = '))
    output.mkdir(mode=0o700)
    (output / 'src').mkdir()
    (output / 'Cargo.toml').write_text('[package]\nname = "portrait-argv-fixture"\nversion = "0.0.0"\nedition = "2024"\n\n[dependencies]\n' + clamp + '\n')
    (output / 'Cargo.lock').write_bytes((source / 'Cargo.lock').read_bytes())
    integration = '''
mod portrait_argv_fast;

fn main() {
    let fast = std::env::var_os("AIDOKU_TEST_FAST").is_some();
    let (args, route) = portrait_argv_fast::select(
        fast, || std::env::args_os().skip(1), Arguments::parse, std::convert::identity,
    );
    eprintln!("{route}");
    println!("{args:?}");
}
'''
    (output / 'src/main.rs').write_text('use clap::{Parser, ValueEnum};\nuse std::path::PathBuf;\n'
                                        + profiles + args + integration)
    (output / 'src/portrait_argv_fast.rs').write_bytes((HERE / 'portrait_argv_fast.rs').read_bytes())


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('source', type=Path)
    ap.add_argument('output', type=Path)
    ap.add_argument('--host-fixture', action='store_true')
    args = ap.parse_args()
    (host_fixture if args.host_fixture else generate)(args.source.resolve(strict=True), args.output.resolve())
