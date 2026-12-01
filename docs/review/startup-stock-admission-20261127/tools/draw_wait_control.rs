//! Validate the draw sampler on real sleeping and competing threads in the guest.

#[path = "../../vendor/slint-backend-kindle/src/draw_wait_probe.rs"]
mod draw_wait_probe;

use draw_wait_probe::Snapshot;
use std::{
    mem::{size_of, zeroed},
    sync::{Arc, Barrier, atomic::{AtomicBool, Ordering}},
    thread,
    time::{Duration, Instant},
};

fn arm_lifetime_limit() {
    // The guest's timeout wraps this executable, not a shell. Also give the
    // control itself a default-action alarm in case the transport disappears.
    // SAFETY: SIGALRM uses a standard disposition; there is no Rust handler.
    unsafe {
        assert_ne!(libc::signal(libc::SIGALRM, libc::SIG_DFL), libc::SIG_ERR);
        let mut alarms: libc::sigset_t = zeroed();
        assert_eq!(libc::sigemptyset(&mut alarms), 0);
        assert_eq!(libc::sigaddset(&mut alarms, libc::SIGALRM), 0);
        assert_eq!(libc::pthread_sigmask(libc::SIG_UNBLOCK, &alarms, std::ptr::null_mut()), 0);
        libc::alarm(5);
    }
}

fn pin_to_one_allowed_cpu() {
    // SAFETY: the affinity syscalls are passed local cpu_set_t values of the matching size.
    unsafe {
        let mut allowed: libc::cpu_set_t = zeroed();
        let size = size_of::<libc::cpu_set_t>();
        assert_eq!(libc::sched_getaffinity(0, size, &mut allowed), 0);
        let cpu = (0..libc::CPU_SETSIZE as usize)
            .find(|&cpu| libc::CPU_ISSET(cpu, &allowed)).expect("No allowed guest CPU");
        let mut pinned: libc::cpu_set_t = zeroed();
        libc::CPU_SET(cpu, &mut pinned);
        assert_eq!(libc::sched_setaffinity(0, size, &pinned), 0);
    }
}

fn measure(label: &str, run: impl FnOnce()) {
    let before = Snapshot::read().expect("CFS counters unavailable at control start");
    let started = Instant::now();
    run();
    let wall_ns = started.elapsed().as_nanos();
    let sample = before.finish().expect("CFS counters unavailable at control end");
    println!("{label} {wall_ns} {} {} {} {}", sample.outer_ns,
             sample.ready_ns, sample.sleep_ns, sample.io_ns);
}

fn main() {
    arm_lifetime_limit();
    pin_to_one_allowed_cpu();
    println!("build {}", draw_wait_probe::BUILD_ID);
    measure("sleep", || thread::sleep(Duration::from_millis(240)));

    let ready = Arc::new(Barrier::new(2));
    let done = Arc::new(AtomicBool::new(false));
    let worker = thread::spawn({
        let ready = ready.clone();
        let done = done.clone();
        move || {
            ready.wait();
            // Inherits the measured thread's affinity and never does I/O.
            while !done.load(Ordering::Acquire) {
                std::hint::spin_loop();
            }
        }
    });
    ready.wait();
    measure("contended", || {
        let until = Instant::now() + Duration::from_millis(240);
        while Instant::now() < until {
            std::hint::spin_loop();
        }
    });
    done.store(true, Ordering::Release);
    worker.join().expect("Competing control thread failed");
}
