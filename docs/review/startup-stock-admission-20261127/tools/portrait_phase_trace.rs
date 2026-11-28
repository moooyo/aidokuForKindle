//! Scratch-build instrumentation for the startup portrait publisher only.

use std::{cell::RefCell, io::Write, mem::MaybeUninit};

const LOG_FD: libc::c_int = 5;
const LIMIT: usize = 32;

type Stamp = (&'static str, u64);

struct Trace {
    worker: u32,
    reader: u32,
    sequence: u64,
    used: usize,
    stamps: [Stamp; LIMIT],
}

thread_local! {
    static TRACE: RefCell<Option<Trace>> = const { RefCell::new(None) };
}

pub fn entry() {
    if std::env::var_os("AIDOKU_PORTRAIT_PHASES").as_deref()
        != Some(std::ffi::OsStr::new("portrait-phases-v1"))
    {
        return;
    }
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: this obtains metadata only from the inherited descriptor. Do not
    // write to a pipe or let native query children inherit the diagnostic log.
    if unsafe {
        let flags = libc::fcntl(LOG_FD, libc::F_GETFL);
        flags < 0
            || flags & libc::O_APPEND == 0
            || libc::fstat(LOG_FD, stat.as_mut_ptr()) != 0
            || stat.assume_init().st_mode & libc::S_IFMT != libc::S_IFREG
            || libc::fcntl(LOG_FD, libc::F_SETFD, libc::FD_CLOEXEC) < 0
    } {
        return;
    }
    TRACE.with_borrow_mut(|trace| {
        *trace = Some(Trace {
            worker: 0,
            reader: 0,
            sequence: 0,
            used: 0,
            stamps: [("", 0); LIMIT],
        });
    });
    mark("rust_entry");
}

pub(crate) fn bind(worker: u32, reader: u32, sequence: u64, generation: u64) {
    TRACE.with_borrow_mut(|trace| {
        if let Some(trace) = trace.as_mut().filter(|_| generation == 1) {
            trace.worker = worker;
            trace.reader = reader;
            trace.sequence = sequence;
        }
    });
}

pub(crate) fn mark(stage: &'static str) {
    TRACE.with_borrow_mut(|slot| {
        let Some(trace) = slot else { return };
        let mut stamp = MaybeUninit::<libc::timespec>::uninit();
        // SAFETY: clock_gettime initializes this timespec on success.
        if trace.used == LIMIT
            || unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, stamp.as_mut_ptr()) } != 0
        {
            *slot = None;
            return;
        }
        let stamp = unsafe { stamp.assume_init() };
        trace.stamps[trace.used] = (stage, stamp.tv_sec as u64 * 1_000_000 + stamp.tv_nsec as u64 / 1000);
        trace.used += 1;
    });
}

pub fn flush(success: bool) {
    mark(if success { "publisher_finishing" } else { "publisher_failed" });
    let Some(trace) = TRACE.with_borrow_mut(Option::take).filter(|trace| trace.worker > 1) else {
        return;
    };
    let mut rows = Vec::with_capacity(trace.used * 112);
    for (stage, stamp) in &trace.stamps[..trace.used] {
        let _ = writeln!(rows, "aidoku: portrait-phase v1 publisher {stage} {stamp} {} {} {} {}",
            trace.worker, trace.sequence, trace.reader, std::process::id());
    }
    // SAFETY: the bounded bytes remain live for one best-effort append. Never
    // retry, flush, sync, or report a diagnostic failure through the protocol.
    unsafe { libc::write(LOG_FD, rows.as_ptr().cast(), rows.len()) };
}
