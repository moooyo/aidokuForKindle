//! Validate the unmodified draw sampler on a page waiting for a real FUSE reply.

mod draw_wait_probe;

use draw_wait_probe::Snapshot;
use std::{
    env, ffi::CString, fs::{File, OpenOptions}, io::{self, Read, Write}, mem::zeroed,
    os::{fd::AsRawFd, unix::{ffi::OsStrExt, fs::{FileExt, OpenOptionsExt}}},
    path::Path, sync::{Arc, atomic::{AtomicBool, Ordering}}, thread, time::{Duration, Instant},
};

const PAGE: usize = 4096;
const DELAY: Duration = Duration::from_millis(240);
const HEADER: usize = 40;
const FUSE_ROOT: u64 = 1;
const FUSE_FILE: u64 = 2;

fn arm_deadline() {
    // SAFETY: restore the standard alarm disposition and unblock that signal
    // before setting a process lifetime limit. There is no Rust signal handler.
    unsafe {
        assert_ne!(libc::signal(libc::SIGALRM, libc::SIG_DFL), libc::SIG_ERR);
        let mut alarms: libc::sigset_t = zeroed();
        assert_eq!(libc::sigemptyset(&mut alarms), 0);
        assert_eq!(libc::sigaddset(&mut alarms, libc::SIGALRM), 0);
        assert_eq!(libc::pthread_sigmask(libc::SIG_UNBLOCK, &alarms, std::ptr::null_mut()), 0);
        libc::alarm(8);
    }
}

fn check(ok: bool, message: &'static str) -> io::Result<()> {
    if ok { Ok(()) } else { Err(io::Error::other(message)) }
}

fn reply(fuse: &mut File, unique: u64, status: i32, body: &[u8]) -> io::Result<()> {
    // VFS FUSE ABI: one write containing one complete reply, including header.
    let mut packet = Vec::with_capacity(16 + body.len());
    packet.extend_from_slice(&((16 + body.len()) as u32).to_ne_bytes());
    packet.extend_from_slice(&status.to_ne_bytes());
    packet.extend_from_slice(&unique.to_ne_bytes());
    packet.extend_from_slice(body);
    check(fuse.write(&packet)? == packet.len(), "Short FUSE reply")
}

fn read32(buf: &[u8], offset: usize) -> u32 {
    u32::from_ne_bytes(buf[offset..offset+4].try_into().unwrap())
}

fn read64(buf: &[u8], offset: usize) -> u64 {
    u64::from_ne_bytes(buf[offset..offset+8].try_into().unwrap())
}

fn attr(node: u64) -> [u8; 88] {
    // fuse_attr, native endian: inode, size, blocks, timestamps, mode/link
    // count, IDs and block size. The test only exposes a root and one page.
    let mut row = [0; 88];
    row[..8].copy_from_slice(&node.to_ne_bytes());
    let (mode, links) = if node == FUSE_ROOT { (libc::S_IFDIR | 0o500, 2u32) } else {
        row[8..16].copy_from_slice(&(PAGE as u64).to_ne_bytes());
        row[16..24].copy_from_slice(&8u64.to_ne_bytes());
        (libc::S_IFREG | 0o400, 1u32)
    };
    row[60..64].copy_from_slice(&(mode as u32).to_ne_bytes());
    row[64..68].copy_from_slice(&links.to_ne_bytes());
    row[80..84].copy_from_slice(&(PAGE as u32).to_ne_bytes());
    row
}

fn mark(trace: &mut File, label: &str) -> io::Result<()> {
    let line = format!("aidoku-iowait {label}\n");
    check(trace.write(line.as_bytes())? == line.len(), "Short trace marker")
}

fn serve(mut fuse: File, mut marker: File, armed: Arc<AtomicBool>) -> io::Result<()> {
    let mut buf = [0; 8192];
    let mut initialized = false;
    let mut served = false;
    loop {
        let count = match fuse.read(&mut buf) {
            Err(err) if err.raw_os_error() == Some(libc::ENODEV) => return check(served, "Test filesystem disconnected before the page reply"),
            value => value?,
        };
        check(count >= HEADER && read32(&buf, 0) as usize == count, "Malformed FUSE request")?;
        let (opcode, unique, node) = (read32(&buf, 4), read64(&buf, 8), read64(&buf, 16));
        let body = &buf[HEADER..count];
        match opcode {
            26 if !initialized => { // FUSE_INIT
                check(body.len() == 16 && read32(body, 0) == 7 && (23..=31).contains(&read32(body, 4))
                      && read32(body, 12) & 1 == 1, "FUSE asynchronous read ABI unavailable")?;
                let mut init = [0; 64];
                init[..8].copy_from_slice(&body[..8]);
                init[8..12].copy_from_slice(&(PAGE as u32).to_ne_bytes());
                init[12..16].copy_from_slice(&1u32.to_ne_bytes()); // FUSE_ASYNC_READ
                init[16..18].copy_from_slice(&12u16.to_ne_bytes());
                init[18..20].copy_from_slice(&9u16.to_ne_bytes());
                init[20..24].copy_from_slice(&4096u32.to_ne_bytes());
                init[24..28].copy_from_slice(&1u32.to_ne_bytes());
                reply(&mut fuse, unique, 0, &init)?;
                initialized = true;
            }
            1 if node == FUSE_ROOT && body == b"page\0" => { // FUSE_LOOKUP
                let mut entry = [0; 128];
                entry[..8].copy_from_slice(&FUSE_FILE.to_ne_bytes());
                entry[8..16].copy_from_slice(&1u64.to_ne_bytes());
                entry[16..24].copy_from_slice(&10u64.to_ne_bytes());
                entry[24..32].copy_from_slice(&10u64.to_ne_bytes());
                entry[40..].copy_from_slice(&attr(FUSE_FILE));
                reply(&mut fuse, unique, 0, &entry)?;
            }
            3 if node == FUSE_ROOT || node == FUSE_FILE => { // FUSE_GETATTR
                let mut attributes = [0; 104];
                attributes[..8].copy_from_slice(&10u64.to_ne_bytes());
                attributes[16..].copy_from_slice(&attr(node));
                reply(&mut fuse, unique, 0, &attributes)?;
            }
            14 if node == FUSE_FILE => { // FUSE_OPEN, leave normal page caching enabled.
                let mut open = [0; 16];
                open[..8].copy_from_slice(&1u64.to_ne_bytes());
                open[8..12].copy_from_slice(&2u32.to_ne_bytes()); // FOPEN_KEEP_CACHE
                reply(&mut fuse, unique, 0, &open)?;
            }
            15 if node == FUSE_FILE && !served => { // FUSE_READ
                check(body.len() >= 24 && read64(body, 0) == 1 && read64(body, 8) == 0
                      && read32(body, 16) as usize == PAGE, "Unexpected test page request")?;
                mark(&mut marker, "fuse request")?;
                let until = Instant::now()+Duration::from_secs(1);
                while !armed.load(Ordering::Acquire) && Instant::now() < until {
                    thread::sleep(Duration::from_millis(2));
                }
                if !armed.load(Ordering::Acquire) {
                    reply(&mut fuse, unique, -libc::EIO, &[])?;
                    return Err(io::Error::other("Prefetch did not return before the held reply"));
                }
                thread::sleep(DELAY);
                mark(&mut marker, "fuse reply")?;
                reply(&mut fuse, unique, 0, &[0xA7; PAGE])?;
                served = true;
            }
            18 if node == FUSE_FILE => reply(&mut fuse, unique, 0, &[])?, // FUSE_RELEASE
            38 => reply(&mut fuse, unique, 0, &[])?, // FUSE_DESTROY
            2 | 42 => (), // Forget requests have no response.
            _ => reply(&mut fuse, unique, -libc::ENOSYS, &[])?,
        }
    }
}

fn mount_fixture(fuse_fd: i32, mountpoint: &Path) -> io::Result<()> {
    let target = CString::new(mountpoint.as_os_str().as_bytes())?;
    let options = CString::new(format!("fd={fuse_fd},rootmode=40000,user_id=0,group_id=0"))?;
    // SAFETY: these are live NUL-terminated strings. Only the private mount is
    // touched, and the calling runner provides the isolated mountpoint.
    let ret = unsafe { libc::mount(c"aidoku-io-control".as_ptr(), target.as_ptr(), c"fuse".as_ptr(),
                                    libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC, options.as_ptr().cast()) };
    if ret != 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn trace_write(trace: &Path, path: &str, data: &str) -> io::Result<()> {
    OpenOptions::new().write(true).open(trace.join(path))?.write_all(data.as_bytes())
}

fn measure(label: &str, marker: &mut File, work: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let before = Snapshot::read().ok_or_else(|| io::Error::other("CFS start snapshot unavailable"))?;
    let start = Instant::now();
    mark(marker, &format!("{label} begin"))?;
    work()?;
    mark(marker, &format!("{label} end"))?;
    let wall = start.elapsed().as_nanos();
    let sample = before.finish().ok_or_else(|| io::Error::other("CFS end snapshot unavailable"))?;
    println!("{label} {wall} {} {} {} {}", sample.outer_ns, sample.ready_ns, sample.sleep_ns, sample.io_ns);
    Ok(())
}

fn main() -> io::Result<()> {
    arm_deadline();
    let args: Vec<_> = env::args_os().skip(1).collect();
    check(args.len() == 3, "Expected the private trace instance, FUSE device, and mountpoint")?;
    // SAFETY: sysconf takes a selector and has no pointer arguments.
    check(unsafe { libc::sysconf(libc::_SC_PAGESIZE) } == PAGE as _, "Wrong guest page size")?;
    let trace = Path::new(&args[0]);
    let mountpoint = Path::new(&args[2]);
    trace_write(trace, "tracing_on", "0\n")?;
    trace_write(trace, "trace_clock", "global\n")?;
    let pid = std::process::id(); // The consumer is the process's main thread.
    for event in ["sched_stat_iowait", "sched_blocked_reason"] {
        let event = format!("events/sched/{event}");
        trace_write(trace, &format!("{event}/filter"), &format!("pid == {pid}\n"))?;
        trace_write(trace, &format!("{event}/enable"), "1\n")?;
    }
    let mut marker = OpenOptions::new().write(true).open(trace.join("trace_marker"))?;
    let server_marker = marker.try_clone()?;
    let fuse = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(&args[1])?;
    let server_fuse = fuse.try_clone()?;
    let armed = Arc::new(AtomicBool::new(false));
    let server_armed = armed.clone();
    // Mount before starting the FUSE loop so read(/dev/fuse) cannot race mount().
    mount_fixture(fuse.as_raw_fd(), mountpoint)?;
    drop(fuse);
    let server = thread::spawn(move || serve(server_fuse, server_marker, server_armed));
    let file = File::open(mountpoint.join("page"))?;
    println!("aidoku-iowait-fuse-v1 {pid}");
    trace_write(trace, "tracing_on", "1\n")?;
    measure("sleep", &mut marker, || { thread::sleep(DELAY); Ok(()) })?;
    let mut page = [0; PAGE];
    measure("fuse", &mut marker, || {
        // Force one background page read, then demand the same locked page.
        // SAFETY: a live file descriptor is supplied to posix_fadvise.
        let rc = unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, PAGE as _, libc::POSIX_FADV_WILLNEED) };
        if rc != 0 { return Err(io::Error::from_raw_os_error(rc)); }
        armed.store(true, Ordering::Release);
        check(file.read_at(&mut page, 0)? == PAGE && page == [0xA7; PAGE], "Wrong test page bytes")
    })?;
    trace_write(trace, "tracing_on", "0\n")?;
    drop(file);
    let target = CString::new(mountpoint.as_os_str().as_bytes())?;
    // SAFETY: the target is NUL-terminated and is the mount created above.
    if unsafe { libc::umount2(target.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    server.join().map_err(|_| io::Error::other("FUSE server panicked"))??;
    println!("verified-bytes {PAGE}");
    Ok(())
}
