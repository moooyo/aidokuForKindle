#!/usr/bin/env python3
"""Generate a scratch-only GUI startup trace with byte-reversible anchors."""

import argparse
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parent
BASE = runpy.run_path(str(HERE / 'portrait_phase_sources.py'))
before, after = BASE['before'], BASE['after']
LAYER = 'vendor/slint-backend-kindle/src/'
TRACE = LAYER + 'gui_phase_trace.rs'
GUARD = '#[cfg(all(feature = "kindle", target_os = "linux"))]'


def call(indent, name, statement='mark', guard=True):
    prefix = f'{indent}{GUARD}\n' if guard else ''
    value = f'crate::gui_phase_trace::Stage::{name}' if statement == 'mark' else name
    return f'{prefix}{indent}crate::gui_phase_trace::{statement}({value});\n'


def barrier(indent, name, *, guard=True):
    return call(indent, name, guard=guard)


CHANGES = {
    'src/lib.rs': (after('pub mod gestures;\n', f'{GUARD}\npub use slint_backend_kindle::gui_phase_trace;\n'),),
    'src/main.rs': (
        after('mod sleep_cover_runtime;\n', f'{GUARD}\nuse aidoku_kindle::gui_phase_trace;\n'),
        after('fn main() -> std::process::ExitCode {\n', call('    ', '', 'entry')),
        before('    let actions = load_actions(arguments.actions.as_deref())?;\n', f'''    {GUARD}
    if arguments.kindle && !arguments.demo && !arguments.resume && arguments.screen == "library"
        && !arguments.startup_serial_preparation
    {{
        crate::gui_phase_trace::arm();
    }}
'''),
        before('    let platform = Rc::new(Platform::new(arguments.device, arguments.kindle)?);\n', barrier('    ', 'PlatformBegin')),
        after('    aidoku_kindle::reader_timing::mark("platform_initialized");\n', barrier('    ', 'PlatformReady')),
        after('    platform.install_backend(Fonts::bootstrap_bytes())?;\n', barrier('    ', 'BackendReady')),
        after('    aidoku_kindle::reader_timing::mark("startup_window_constructed");\n', barrier('    ', 'WindowConstructed')),
        after('    Fonts::register_bootstrap(&ui)?;\n', barrier('    ', 'BootstrapFontRegistered')),
        after('    platform.configure_window(ui.window(), arguments.landscape)?;\n', barrier('    ', 'WindowConfigured')),
        after('    bootstrap_presentation::configure_startup(&ui, &data_dir, arguments.demo)?;\n', barrier('    ', 'LoadingSceneConfigured')),
        after('    ui.show().context("Show the application window")?;\n', barrier('    ', 'WindowShown')),
        before('    let event_loop_result = slint::run_event_loop();\n', barrier('    ', 'EventLoopCall')),
    ),
    'src/bootstrap_presentation.rs': (
        after('    let style = startup_style(data_dir, demo);\n', barrier('    ', 'StartupPreferencesRead')),
    ),
    'src/platform.rs': (
        after('                    .context("Require the protected pre-takeover portrait calibration")?;\n', barrier('                ', 'ContextLoaded', guard=False)),
        after('                    .context("Match the startup portrait calibration before native I/O")?;\n',
              barrier('                ', 'CalibrationObserved', guard=False)
              + '''                if let Some(record) = observed.as_ref() {
                    crate::gui_phase_trace::calibration(record.automatic);
                }
'''),
        before('                let device_policies = device_policy::DevicePolicyWorker::start()?;\n', barrier('                ', 'BackendBound', guard=False)),
        after('                let device_policies = device_policy::DevicePolicyWorker::start()?;\n',
              barrier('                ', 'DevicePolicyStarted', guard=False)),
    ),
    'src/native_presentation.rs': (
        before('        let framebuffer = slint_backend_kindle::probe_native_framebuffer()\n',
               '        if epoch.is_none() {\n' + barrier('            ', 'ProofBeforeProbe', guard=False) + '        }\n'),
        before('        // Recognized non-pose samples retain automatic observation.',
               '        if epoch.is_none() {\n' + barrier('            ', 'FramebufferChecked', guard=False) + '        }\n'),
        before('        self.ensure_startup_current()?;\n        if let Some(value) = epoch {\n',
               '        if epoch.is_none() {\n' + barrier('            ', 'HoldingChecked', guard=False) + '        }\n'),
    ),
    'src/bootstrap_metrics.rs': (
        after('        if frame.initial && frame.full && frame.submitted {\n', f'''            {GUARD}
            if frame.input_blocked && library_log_pending.get() && let Some(marker) = frame.marker {{
                crate::gui_phase_trace::loading(frame.sequence, marker);
            }}
'''),
        after('        if frame.initial && !frame.submitted && !frame.input_blocked {\n', f'''            {GUARD}
            if frame.full && library_log_pending.get() && let Some(marker) = frame.marker {{
                crate::gui_phase_trace::fence(frame.sequence, marker);
            }}
'''),
    ),
    'src/reader_timing.rs': (
        after('    if write_startup_library_submitted(&mut stderr, timestamp, frame, projection).is_err() {\n        return;\n    }\n',
              f'''    {GUARD}
    if let Some(marker) = frame.marker {{
        let _ = crate::gui_phase_trace::at_library(&mut stderr, timestamp, frame.sequence, marker);
    }}
'''),
    ),
    LAYER + 'lib.rs': (
        before('/// Set up the Kindle backend and use `font_data` as the default font.\n', 'pub mod gui_phase_trace;\n\n'),
        after('        .map_err(|e| slint::PlatformError::Other(format!("failed to stage default font: {e}")))?;\n',
              barrier('    ', 'DefaultFontStaged', guard=False)),
        after('    slint::platform::set_platform(Box::new(platform))\n        .map_err(|e| slint::PlatformError::Other(format!("{e}")))?;\n',
              barrier('    ', 'SlintInstalled', guard=False)),
    ),
    LAYER + 'platform.rs': (
        after('        let mut portrait = LivePortrait::new(binding, revision);\n', barrier('        ', 'OwnershipAccepted', guard=False)),
        after('            .map_err(|error| PlatformError::Other(format!("failed to open /dev/fb0: {error}")))?;\n',
              barrier('        ', 'FramebufferOpened', guard=False)),
        after('                PlatformError::Other(format!("failed to open touch input: {error}"))\n            })?;\n',
              barrier('        ', 'TouchOpened', guard=False)),
        before('        let initial_mode = self.output_mode();\n', barrier('        ', 'InputBoundaryOpened', guard=False)),
        after('        let wakealarm = find_wakealarm().ok();\n        let mut last_interaction = Instant::now();\n',
              barrier('        ', 'EventLoopPrepared', guard=False)),
    ),
}


WINDOW_MARKS = (
    before('    bootstrap_lifecycle::install_signal_wakeup(platform.signal_wakeup_fd())?;\n', barrier('    ', 'WindowInitBegin')),
    after('    bootstrap_lifecycle::install_signal_wakeup(platform.signal_wakeup_fd())?;\n', barrier('    ', 'WakeupConnected')),
    after('    let ui = AppWindow::new().context("Create the application window")?;\n', barrier('    ', 'AppWindowCreated')),
    after('        .set_optimized_library_projection(startup_options.first_layout_optimized);\n', barrier('    ', 'ProjectionConfigured')),
)


def make_window_trace(trace):
    return BASE['reversible'](trace, (
        before('    WindowConstructed => "window_constructed",\n', '''    WindowInitBegin => "window_init_begin",
    WakeupConnected => "wakeup_connected",
    AppWindowCreated => "app_window_created",
    ProjectionConfigured => "projection_configured",
'''),
        after('static AUTOMATIC: OnceLock<bool> = OnceLock::new();\n', '''static WINDOW_CPU_BEGIN: OnceLock<Option<u64>> = OnceLock::new();
static WINDOW_CPU_END: OnceLock<Option<u64>> = OnceLock::new();
'''),
        after('fn now() -> u64 {\n', '''    clock_us(libc::CLOCK_BOOTTIME)
}

fn clock_us(clock: libc::clockid_t) -> u64 {
'''),
        ('libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut time)', 'libc::clock_gettime(clock, &mut time)'),
        ('''        let _ = STAMPS[stage as usize].compare_exchange(0, now(), Relaxed, Relaxed);
''', '''        // Include both CPU reads inside the outer BOOTTIME bracket. A CPU
        // counter failure makes this diagnostic incomplete, not the app.
        if matches!(stage, Stage::AppWindowCreated) {
            WINDOW_CPU_END.get_or_init(window_cpu_us);
        }
        let _ = STAMPS[stage as usize].compare_exchange(0, now(), Relaxed, Relaxed);
        if matches!(stage, Stage::WakeupConnected) {
            WINDOW_CPU_BEGIN.get_or_init(window_cpu_us);
        }
'''),
        before('pub fn calibration(automatic: bool) {\n', '''fn window_cpu_us() -> Option<u64> {
    let micros = clock_us(libc::CLOCK_THREAD_CPUTIME_ID);
    (micros > 0).then_some(micros)
}

'''),
        before('    let mut line = Vec::with_capacity(1_024);\n', '''    let Some(window_cpu_us) = WINDOW_CPU_END.get().copied().flatten()
        .zip(WINDOW_CPU_BEGIN.get().copied().flatten())
        .and_then(|(end, begin)| end.checked_sub(begin)) else { return Ok(()) };
'''),
        ('gui-phase v1 pid=', 'gui-phase v2 pid='),
        before("    line.push(b'\\n');\n", '''    write!(line, " app_window_cpu_us={window_cpu_us}")?;
'''),
    ))


def generate(source, output, *, window_detail=False):
    if (source / TRACE).exists():
        raise ValueError('Use the unmodified source tree')
    changes = CHANGES | {'src/main.rs': CHANGES['src/main.rs'] + WINDOW_MARKS} if window_detail else CHANGES
    records = {name: BASE['reversible']((source / name).read_bytes().decode('utf-8'), patches).encode('utf-8')
               for name, patches in changes.items()}
    trace = (HERE / 'gui_phase_trace.rs').read_bytes()
    records[TRACE] = make_window_trace(trace.decode('utf-8')).encode('utf-8') if window_detail else trace
    BASE['write_overlay'](source, output, records)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--window-detail', action='store_true', help='Scratch guest probe with additional window wall and CPU stamps')
    args = parser.parse_args()
    generate(args.source.resolve(strict=True), args.output.resolve(), window_detail=args.window_detail)
