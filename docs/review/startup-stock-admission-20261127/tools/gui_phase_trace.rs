//! Scratch-only, one-process trace. No output before the first Library SEND.

use std::{
    io::{self, Write},
    sync::{OnceLock, atomic::{AtomicU64, Ordering::Relaxed}},
};

macro_rules! stages {
    ($($stage:ident => $field:literal),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub enum Stage { $($stage),+ }
        const FIELDS: &[&str] = &[$($field),+];
    };
}

stages! {
    Main => "main",
    GuiAdmission => "gui_admission",
    PlatformBegin => "platform_begin",
    PlatformReady => "platform_ready",
    ContextLoaded => "context_loaded",
    ProofBeforeProbe => "proof_before_probe",
    FramebufferChecked => "framebuffer_checked",
    HoldingChecked => "holding_checked",
    CalibrationObserved => "calibration_observed",
    DefaultFontStaged => "default_font_staged",
    SlintInstalled => "slint_installed",
    BackendBound => "backend_bound",
    DevicePolicyStarted => "device_policy_started",
    BackendReady => "backend_ready",
    WindowConstructed => "window_constructed",
    BootstrapFontRegistered => "bootstrap_font_registered",
    WindowConfigured => "window_configured",
    StartupPreferencesRead => "startup_preferences_read",
    LoadingSceneConfigured => "loading_scene_configured",
    WindowShown => "window_shown",
    EventLoopCall => "event_loop_call",
    OwnershipAccepted => "ownership_accepted",
    FramebufferOpened => "framebuffer_opened",
    TouchOpened => "touch_opened",
    InputBoundaryOpened => "input_boundary_opened",
    EventLoopPrepared => "event_loop_prepared",
}

static STAMPS: [AtomicU64; FIELDS.len()] = [const { AtomicU64::new(0) }; FIELDS.len()];
static ACTIVE: OnceLock<()> = OnceLock::new();
static AUTOMATIC: OnceLock<bool> = OnceLock::new();

#[derive(Clone, Copy, PartialEq, Eq)]
struct Frame { sequence: u64, marker: u32 }
static LOADING: OnceLock<(Frame, u64)> = OnceLock::new();
static FENCE: OnceLock<u64> = OnceLock::new();

fn now() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut time) } != 0 {
        return 0;
    }
    u64::try_from(time.tv_sec).ok()
        .and_then(|seconds| seconds.checked_mul(1_000_000))
        .and_then(|seconds| seconds.checked_add(u64::try_from(time.tv_nsec).ok()? / 1_000))
        .unwrap_or(0)
}

// Capture entry before parsing. The short-lived helper never arms or emits.
pub fn entry() { STAMPS[Stage::Main as usize].store(now(), Relaxed); }

pub fn arm() {
    if std::env::var_os("AIDOKU_MANAGED_LIBRARY").as_deref() == Some("1".as_ref())
        && std::env::var_os("AIDOKU_LAUNCH_GENERATION").as_deref() == Some("1".as_ref())
        && ACTIVE.set(()).is_ok()
    {
        mark(Stage::GuiAdmission);
    }
}

pub fn mark(stage: Stage) {
    if ACTIVE.get().is_some() {
        let _ = STAMPS[stage as usize].compare_exchange(0, now(), Relaxed, Relaxed);
    }
}

pub fn calibration(automatic: bool) {
    if ACTIVE.get().is_some() {
        let _ = AUTOMATIC.set(automatic);
    }
}

pub fn loading(sequence: u64, marker: u32) {
    if ACTIVE.get().is_some() && sequence > 0 && marker > 0 {
        LOADING.get_or_init(|| (Frame { sequence, marker }, now()));
    }
}

pub fn fence(sequence: u64, marker: u32) {
    if LOADING.get().is_some_and(|(frame, _)| *frame == (Frame { sequence, marker })) {
        FENCE.get_or_init(now);
    }
}

pub fn at_library(output: &mut impl Write, submitted: u64, sequence: u64, marker: u32) -> io::Result<()> {
    let (Some(automatic), Some((loading, loading_us)), Some(&fence_us)) =
        (AUTOMATIC.get(), LOADING.get(), FENCE.get()) else { return Ok(()) };
    let stamps = STAMPS.each_ref().map(|slot| slot.load(Relaxed));
    if stamps.contains(&0) || *loading_us == 0 || fence_us == 0 || marker == 0 {
        return Ok(());
    }
    let mut line = Vec::with_capacity(1_024);
    write!(line, "aidoku: gui-phase v1 pid={} mode={} sequence={sequence} marker={marker} submitted_us={submitted} loading_sequence={} loading_marker={} loading_us={loading_us} fence_us={fence_us}",
        std::process::id(), if *automatic { "automatic" } else { "fixed" }, loading.sequence, loading.marker)?;
    for (field, stamp) in FIELDS.iter().zip(stamps) {
        write!(line, " {field}={stamp}")?;
    }
    line.push(b'\n');
    output.write_all(&line)
}
