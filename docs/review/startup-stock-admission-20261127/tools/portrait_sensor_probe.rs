//! Standalone scratch probe. No display, power, or input-event operation runs here.

mod input_discovery;
mod portrait_pose;
#[cfg(test)]
mod sensor_fixture;

use std::{cell::RefCell, fs::File, io, mem::MaybeUninit, ops::Deref, time::Instant};

// The generator copies this exact enum from the backend, without the renderer.
/* ORIENTATION */

#[derive(Clone, Copy)]
pub(crate) enum Step {
    Metadata,
    MetadataRecheck,
    CandidateOpen,
    CandidateIdentity,
    CandidateInspect,
    CandidateDrop,
    FallbackScan,
    FallbackOpen,
    FallbackMissing,
    FallbackOpenError,
    FallbackInspect,
    FallbackDrop,
    ReadPose,
    SelectedDrop,
}
use Step::*;

const STEPS: &[(Step, &str)] = &[
    (Metadata, "metadata"), (MetadataRecheck, "metadata_recheck"),
    (CandidateOpen, "candidate_open"), (CandidateIdentity, "candidate_identity"),
    (CandidateInspect, "candidate_inspect"),
    (CandidateDrop, "candidate_drop"), (FallbackScan, "fallback_scan"),
    (FallbackOpen, "fallback_open"), (FallbackMissing, "fallback_missing"),
    (FallbackOpenError, "fallback_open_error"), (FallbackInspect, "fallback_inspect"),
    (FallbackDrop, "fallback_drop"), (ReadPose, "read_pose"), (SelectedDrop, "selected_drop"),
];

#[derive(Clone, Copy, Default)]
struct Span {
    count: u32,
    total_ns: u64,
    max_ns: u64,
}

struct Trace {
    spans: [Span; STEPS.len()],
    route: &'static str,
}

thread_local! {
    static TRACE: RefCell<Option<Trace>> = const { RefCell::new(None) };
}

fn begin(timed: bool) {
    TRACE.with_borrow_mut(|state| {
        *state = timed.then(|| Trace { spans: [Span::default(); STEPS.len()], route: "none" });
    });
}

fn finish() -> Option<Trace> {
    TRACE.with_borrow_mut(Option::take)
}

pub(crate) fn route(route: &'static str) {
    TRACE.with_borrow_mut(|slot| {
        if let Some(trace) = slot {
            trace.route = route;
        }
    });
}

fn tick() -> Option<Instant> {
    TRACE.with_borrow(|slot| slot.as_ref().map(|_| Instant::now()))
}

fn record(step: Step, before: Option<Instant>) {
    if let Some(before) = before {
        let ns = before.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
        TRACE.with_borrow_mut(|slot| {
            if let Some(trace) = slot {
                let span = &mut trace.spans[step as usize];
                span.count += 1;
                span.total_ns = span.total_ns.saturating_add(ns);
                span.max_ns = span.max_ns.max(ns);
            }
        });
    }
}

pub(crate) fn measure<T>(step: Step, f: impl FnOnce() -> T) -> T {
    let before = tick();
    let value = f();
    record(step, before);
    value
}

// A scope includes all iterations and their original drop order, also on error.
pub(crate) struct Scan(Option<Instant>);
impl Scan {
    pub(crate) fn start() -> Self { Self(tick()) }
}
impl Drop for Scan {
    fn drop(&mut self) { record(FallbackScan, self.0); }
}

pub(crate) fn fallback_open(f: impl FnOnce() -> io::Result<File>) -> io::Result<File> {
    let before = tick();
    let result = f();
    let step = match &result {
        Ok(_) => FallbackOpen,
        Err(error) if error.kind() == io::ErrorKind::NotFound => FallbackMissing,
        Err(_) => FallbackOpenError,
    };
    record(step, before);
    result
}

/// Time Rust's ordinary File drop. No raw fd transfer, extra close, or retry.
pub(crate) struct EventFd(Option<File>, Step);
impl EventFd {
    pub(crate) fn new(file: File, step: Step) -> Self { Self(Some(file), step) }
    pub(crate) fn selected(&mut self) { self.1 = SelectedDrop; }
    pub(crate) fn into_file(mut self) -> File { self.0.take().expect("live file") }
}
impl Deref for EventFd {
    type Target = File;
    fn deref(&self) -> &File { self.0.as_ref().expect("live file") }
}
impl Drop for EventFd {
    fn drop(&mut self) {
        if let Some(file) = self.0.take() {
            measure(self.1, || drop(file));
        }
    }
}

fn cpu_ns() -> Option<u64> {
    let mut time = MaybeUninit::<libc::timespec>::uninit();
    // SAFETY: this is a writable timespec; success initializes it.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, time.as_mut_ptr()) } != 0 {
        return None;
    }
    let time = unsafe { time.assume_init() };
    Some(time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64)
}

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    let mode = mode.as_deref().and_then(std::ffi::OsStr::to_str);
    if !matches!(mode, Some("timed" | "plain")) || args.next().is_some() {
        return std::process::ExitCode::from(64);
    }
    let mode = mode.unwrap();
    begin(mode == "timed");
    let cpu_before = cpu_ns();
    let before = Instant::now();
    let result = portrait_pose::observe_native_portrait_sensor();
    let wall = before.elapsed().as_nanos();
    let cpu = cpu_before.zip(cpu_ns()).and_then(|(a, b)| b.checked_sub(a));
    let result = match result {
        Ok(None) => "absent",
        Ok(Some(sensor)) => match sensor.pose {
            Some(NativePortraitOrientation::Up) => "up",
            Some(NativePortraitOrientation::Down) => "down",
            None => "non_pose",
        },
        Err(_) => "error",
    };
    let trace = finish();
    let route = trace.as_ref().map_or("none", |trace| trace.route);
    let cpu = cpu.map_or_else(|| "-".into(), |ns| ns.to_string());
    println!("sensor-probe-v1 {mode} {result} {route} {wall} {cpu}");
    if let Some(trace) = trace {
        for (step, key) in STEPS {
            let span = trace.spans[*step as usize];
            println!("sensor-span-v1 {key} {} {} {}", span.count, span.total_ns, span.max_ns);
        }
    }
    std::process::ExitCode::SUCCESS
}
