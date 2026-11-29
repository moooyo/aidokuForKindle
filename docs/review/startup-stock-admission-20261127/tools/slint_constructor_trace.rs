//! Guest-only timings for the generated AppWindow constructor.

use std::{io::{self, Write}, sync::{OnceLock, atomic::{AtomicBool, Ordering::Relaxed}}};

#[derive(Clone, Copy)]
pub enum Stage {
    Begin,
    BackendEnsured,
    RootAllocated,
    GlobalsAllocated,
    GlobalsInitialized,
    ItemsRegistered,
    RootBindingsInitialized,
    InnerReturned,
    AdapterAcquired,
    UserInitialized,
    AdapterReacquired,
    TreeInstantiated,
    AdapterBegin,
    AdapterEnd,
}

const FIELDS: [&str; 14] = [
    "begin", "backend_ensured", "root_allocated", "globals_allocated", "globals_initialized",
    "items_registered", "root_bindings_initialized", "inner_returned", "adapter_acquired",
    "user_initialized", "adapter_reacquired", "tree_instantiated", "adapter_begin", "adapter_end",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode { Outer, Detail }

#[derive(Clone, Copy)]
struct Stamp { wall_before: u64, cpu: u64, wall_after: u64 }

static MODE: OnceLock<Mode> = OnceLock::new();
static INSIDE: AtomicBool = AtomicBool::new(false);
static REPEATED: AtomicBool = AtomicBool::new(false);
static STAMPS: [OnceLock<Stamp>; FIELDS.len()] = [const { OnceLock::new() }; FIELDS.len()];

pub(super) fn configure() {
    let mode = match std::env::var_os("AIDOKU_CTOR_TRACE").as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("outer") => Mode::Outer,
        Some("detail") => Mode::Detail,
        _ => return,
    };
    let _ = MODE.set(mode);
}

#[inline(never)]
pub fn stamp(stage: Stage) {
    if MODE.get() != Some(&Mode::Detail) { return; }
    if matches!(stage, Stage::Begin) { INSIDE.store(true, Relaxed); }
    if !INSIDE.load(Relaxed) { return; }
    let wall_before = super::now();
    let cpu = super::clock_us(libc::CLOCK_THREAD_CPUTIME_ID);
    let wall_after = super::now();
    if STAMPS[stage as usize].set(Stamp { wall_before, cpu, wall_after }).is_err() {
        REPEATED.store(true, Relaxed);
    }
    if matches!(stage, Stage::TreeInstantiated) { INSIDE.store(false, Relaxed); }
}

pub(super) fn append(output: &mut Vec<u8>, submitted: u64, sequence: u64, marker: u32) -> io::Result<()> {
    let Some(mode) = MODE.get() else { return Ok(()) };
    let stamps = STAMPS.each_ref().map(OnceLock::get);
    if *mode == Mode::Detail && (REPEATED.load(Relaxed) || INSIDE.load(Relaxed)
        || stamps.iter().any(|stamp| stamp.is_none_or(|s| s.wall_before == 0 || s.cpu == 0 || s.wall_after == 0)))
    {
        return Ok(());
    }
    let mode_label = if *mode == Mode::Detail { "detail" } else { "outer" };
    write!(output, "aidoku: gui-constructor v1 mode={mode_label} pid={} sequence={sequence} marker={marker} submitted_us={submitted}", std::process::id())?;
    if *mode == Mode::Detail {
        for (field, stamp) in FIELDS.iter().zip(stamps) {
            let stamp = stamp.expect("checked constructor stamps");
            write!(output, " {field}={},{},{}", stamp.wall_before, stamp.cpu, stamp.wall_after)?;
        }
    }
    output.push(b'\n');
    Ok(())
}
