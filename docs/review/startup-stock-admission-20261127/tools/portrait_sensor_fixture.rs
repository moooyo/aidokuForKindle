//! Synthetic evdev ABI, confined to a disposable Linux mount namespace.

use super::*;
use std::{
    cell::Cell,
    ffi::CString,
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

// Real private char nodes supply distinct identities. Only the evdev ioctl
// responses are modeled. Unknown descriptors take the real syscall path.
const NODES: [(u32, u32); 4] = [(1, 3), (1, 5), (1, 7), (1, 8)];
const BMA: &str = "bma4xy_feature";
const KX: &str = "Kindle KX132 accelerometer";
const OTHER: &str = "fixture-button";

pub(crate) mod reopen;
#[path = "sensor_fixture/portrait_pose_skip.rs"]
mod portrait_pose_skip;

#[derive(Clone, Copy)]
struct Model {
    name: &'static str,
    pose: i32,
    pose_error: bool,
    digitizer: bool,
    stale: bool,
    probe_error: bool,
}

const BUTTON: Model = Model { name: OTHER, pose: 0, pose_error: false, digitizer: false, stale: false, probe_error: false };
const SENSOR: Model = Model { name: BMA, pose: 15, ..BUTTON };
const SECOND: Model = Model { name: KX, pose: 15, ..BUTTON };

thread_local! {
    static MODELS: Cell<[Option<Model>; NODES.len()]> = const { Cell::new([None; NODES.len()]) };
    static POSE_CALLS: Cell<u32> = const { Cell::new(0) };
    static EXPECT_RETIRED: Cell<bool> = const { Cell::new(false) };
    static ROSTER_PATH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

pub(crate) unsafe fn fixture_ioctl(fd: libc::c_int, request: libc::c_ulong, output: *mut libc::c_void) -> libc::c_int {
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } == 0 {
        let identity = unsafe { stat.assume_init() }.st_rdev;
        let index = NODES.iter().position(|&(a, b)| libc::makedev(a, b) == identity);
        if let Some(model) = index.and_then(|i| MODELS.get()[i]) {
            let length = ((request >> 16) & 0x3fff) as usize;
            let opcode = request & 0xff;
            if (request >> 30, (request >> 8) & 0xff) == (2, b'E' as libc::c_ulong) {
                let buffer = unsafe { std::slice::from_raw_parts_mut(output.cast::<u8>(), length) };
                buffer.fill(0);
                match opcode {
                    0x20 if length == size_of::<libc::c_ulong>() => {
                        if model.probe_error { return errno(libc::EIO); }
                        if model.name == OTHER && EXPECT_RETIRED.replace(false) {
                            let (a, b) = NODES[1];
                            assert!(!open_device_numbers().contains(&libc::makedev(a, b)),
                                    "The tentative sensor must be retired before fallback inspection");
                        }
                        set_bit(buffer, if model.name == OTHER { 1 } else { 3 });
                        if model.digitizer { set_bit(buffer, 1); }
                    }
                    0x23 if length == 8 => set_bit(buffer, 24),
                    0x21 if length == 96 && model.digitizer => set_bit(buffer, 0x14a),
                    0x06 if length == 128 => {
                        buffer[..model.name.len()].copy_from_slice(model.name.as_bytes());
                        if model.stale {
                            ROSTER_PATH.with_borrow_mut(|path| {
                                if let Some(path) = path.take() {
                                    fs::write(path, b"changed-button\n").unwrap();
                                }
                            });
                        }
                    }
                    0x58 if length == 24 => {
                        POSE_CALLS.set(POSE_CALLS.get() + 1);
                        if model.pose_error { return errno(libc::EIO); }
                        buffer[..4].copy_from_slice(&model.pose.to_ne_bytes());
                    }
                    _ => return errno(libc::ENOTTY),
                }
                return 0;
            }
        }
    }
    unsafe { libc::ioctl(fd, request as _, output) }
}

fn errno(code: libc::c_int) -> libc::c_int {
    unsafe { *libc::__errno_location() = code; }
    -1
}

fn set_bit(buffer: &mut [u8], bit: usize) {
    let width = size_of::<libc::c_ulong>();
    let offset = bit / (8 * width) * width;
    let mut word = [0; size_of::<libc::c_ulong>()];
    word.copy_from_slice(&buffer[offset..offset + width]);
    let word = libc::c_ulong::from_ne_bytes(word) | 1 << (bit % (8 * width));
    buffer[offset..offset + width].copy_from_slice(&word.to_ne_bytes());
}

fn mount_id() -> PathBuf { fs::read_link("/proc/self/ns/mnt").unwrap() }

struct Mount(CString);
impl Mount {
    fn bind(from: &Path, to: &Path) -> Self {
        let from = CString::new(from.as_os_str().as_bytes()).unwrap();
        let to = CString::new(to.as_os_str().as_bytes()).unwrap();
        let rc = unsafe { libc::mount(from.as_ptr(), to.as_ptr(), std::ptr::null(), libc::MS_BIND, std::ptr::null()) };
        assert_eq!(rc, 0, "private bind: {}", io::Error::last_os_error());
        Self(to)
    }
}
impl Drop for Mount {
    fn drop(&mut self) {
        let rc = unsafe { libc::umount2(self.0.as_ptr(), 0) };
        assert_eq!(rc, 0, "private unmount: {}", io::Error::last_os_error());
    }
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let expected = std::env::var_os("AIDOKU_SENSOR_PRIVATE_MOUNT_NS").expect("Run the dedicated private namespace fixture");
        assert_ne!(mount_id().as_os_str(), expected);
        let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap();
        assert!(mounts.lines().all(|line| !line.split(" - ").next().unwrap().split_whitespace().any(|field| field.starts_with("shared:"))),
                "Fixture mount propagation is not private");
        let root = std::env::temp_dir().join(format!("aidoku-sensor-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("input")).unwrap();
        fs::create_dir(root.join("sysfs")).unwrap();
        Self(root)
    }

    fn node_path(&self, index: usize) -> PathBuf {
        self.0.join("input").join(format!("event{index}"))
    }

    fn make_node(path: &Path, device: usize, model: Model) {
        let name_c = CString::new(path.as_os_str().as_bytes()).unwrap();
        let (major, minor) = NODES[device];
        assert_eq!(unsafe { libc::mknod(name_c.as_ptr(), libc::S_IFCHR | 0o600, libc::makedev(major, minor)) }, 0,
                   "create fixture node: {}", io::Error::last_os_error());
        Self::set_model(device, model);
    }

    fn set_model(device: usize, model: Model) {
        let mut models = MODELS.get();
        models[device] = Some(model);
        MODELS.set(models);
    }

    fn node(&self, index: usize, model: Model, name: &str, number: Option<&str>) {
        Self::make_node(&self.node_path(index), index, model);
        let (major, minor) = NODES[index];
        let sys = self.0.join("sysfs").join(format!("event{index}"));
        fs::create_dir_all(sys.join("device")).unwrap();
        fs::write(sys.join("device/name"), format!("{name}\n")).unwrap();
        if let Some(number) = number {
            fs::write(sys.join("dev"), if number == "valid" { format!("{major}:{minor}\n") } else { number.into() }).unwrap();
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        MODELS.set([None; NODES.len()]);
        reopen::reset();
        EXPECT_RETIRED.set(false);
        ROSTER_PATH.with_borrow_mut(|path| { path.take(); });
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn open_device_numbers() -> Vec<libc::dev_t> {
    fs::read_dir("/proc/self/fd").unwrap().filter_map(Result::ok)
        .filter_map(|entry| fs::metadata(entry.path()).ok())
        .map(|metadata| metadata.rdev()).collect()
}

fn open_fixture_fds() -> usize {
    open_device_numbers().into_iter()
        .filter(|device| NODES.iter().any(|&(a, b)| *device == libc::makedev(a, b))).count()
}

fn observe<T>(fixture: &Fixture, apply: impl FnOnce() -> T) -> (T, Trace) {
    let _events = Mount::bind(&fixture.0.join("input"), Path::new("/dev/input"));
    let _sysfs = Mount::bind(&fixture.0.join("sysfs"), Path::new("/sys/class/input"));
    let open_before = open_fixture_fds();
    POSE_CALLS.set(0);
    begin(true);
    let result = apply();
    let trace = finish().unwrap();
    assert_eq!(open_fixture_fds(), open_before, "descriptor survived observation return");
    (result, trace)
}

fn exercise(fixture: &Fixture, check: impl FnOnce(Result<Option<portrait_pose::NativePortraitSensorObservation>, io::Error>, Trace)) {
    let (result, trace) = observe(fixture, portrait_pose::observe_native_portrait_sensor);
    check(result, trace);
}

fn count(trace: &Trace, step: Step) -> u32 { trace.spans[step as usize].count }

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_sensor_present_does_two_snapshots_and_closes_before_returning() {
    let f = Fixture::new();
    f.node(0, BUTTON, OTHER, Some("valid"));
    f.node(1, SENSOR, BMA, Some("valid"));
    exercise(&f, |result, trace| {
        assert_eq!(result.unwrap().unwrap().pose, Some(NativePortraitOrientation::Up));
        assert_eq!(trace.route, "metadata_selected");
        for step in [Metadata, MetadataRecheck, CandidateOpen, CandidateIdentity, CandidateInspect, ReadPose, SelectedDrop] {
            assert_eq!(count(&trace, step), 1);
        }
        assert_eq!(count(&trace, FallbackScan) + count(&trace, CandidateDrop), 0);
    });
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_no_candidate_still_checks_the_authoritative_roster() {
    let f = Fixture::new();
    f.node(0, BUTTON, OTHER, Some("valid"));
    f.node(1, BUTTON, OTHER, Some("valid"));
    exercise(&f, |result, trace| {
        assert!(result.unwrap().is_none());
        assert_eq!(trace.route, "fallback_no_candidate");
        assert_eq!(count(&trace, MetadataRecheck) + count(&trace, ReadPose) + count(&trace, SelectedDrop), 0);
        assert_eq!(count(&trace, FallbackScan), 1);
        assert_eq!(count(&trace, FallbackOpen), 2);
        assert_eq!(count(&trace, FallbackMissing), 30);
        assert_eq!(count(&trace, FallbackInspect), 2);
        assert_eq!(count(&trace, FallbackDrop), 2);
    });
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_valid_but_empty_hint_cannot_hide_a_sensor() {
    let f = Fixture::new();
    f.node(1, SENSOR, OTHER, Some("valid"));
    exercise(&f, |result, trace| {
        assert!(result.unwrap().is_some());
        assert_eq!(trace.route, "fallback_no_candidate");
        assert_eq!(count(&trace, FallbackInspect), 1);
        assert_eq!(count(&trace, SelectedDrop), 1);
    });
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_missing_or_bad_metadata_keeps_a_sensor_and_its_nonpose_sample() {
    for number in [None, Some("malformed\n"), Some("1:99\n")] {
        let f = Fixture::new();
        f.node(0, BUTTON, OTHER, number);
        f.node(1, Model { pose: 0, ..SENSOR }, BMA, Some("valid"));
        exercise(&f, |result, trace| {
            assert_eq!(result.unwrap().unwrap().pose, None);
            assert_eq!(trace.route, "fallback_metadata");
            assert_eq!(count(&trace, FallbackInspect), 2);
            assert_eq!(count(&trace, FallbackDrop) + count(&trace, SelectedDrop), 2);
        });
    }
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_roster_recheck_failure_retires_tentative_fd_before_fallback() {
    let f = Fixture::new();
    f.node(0, BUTTON, OTHER, Some("valid"));
    f.node(1, Model { stale: true, ..SENSOR }, BMA, Some("valid"));
    ROSTER_PATH.with_borrow_mut(|path| *path = Some(f.0.join("sysfs/event0/device/name")));
    EXPECT_RETIRED.set(true);
    exercise(&f, |result, trace| {
        assert!(result.unwrap().is_some());
        assert!(!EXPECT_RETIRED.get(), "fallback did not inspect the first descriptor");
        assert_eq!(trace.route, "fallback_roster_changed");
        assert_eq!(count(&trace, MetadataRecheck), 1);
        assert_eq!(count(&trace, CandidateDrop), 1);
        assert_eq!(count(&trace, FallbackOpen), 2);
        assert_eq!(count(&trace, SelectedDrop), 1);
    });
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_both_routes_reject_two_sensors_without_sampling_or_leaking() {
    for number in [Some("valid"), None] {
        let f = Fixture::new();
        f.node(0, SENSOR, BMA, number);
        f.node(1, SECOND, KX, Some("valid"));
        exercise(&f, |result, trace| {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
            assert_eq!(POSE_CALLS.get(), 0);
            assert_eq!(count(&trace, CandidateDrop) + count(&trace, FallbackDrop), 2);
        });
    }
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_owned_pose_or_probe_error_is_not_an_absent_sensor() {
    for (model, pose_calls, expected_drop) in [(Model { pose_error: true, ..SENSOR }, 1, SelectedDrop),
                                                (Model { probe_error: true, ..SENSOR }, 0, FallbackDrop)] {
        let f = Fixture::new();
        f.node(1, model, BMA, Some("valid"));
        exercise(&f, |result, trace| {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), io::Error::from_raw_os_error(libc::EIO).kind());
            if pose_calls == 0 {
                assert!(error.to_string().contains("inspect native portrait sensor"));
            } else {
                assert_eq!(error.raw_os_error(), Some(libc::EIO));
            }
            assert_eq!(POSE_CALLS.get(), pose_calls);
            assert_eq!(count(&trace, expected_drop), 1);
        });
    }
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_matching_name_does_not_replace_digitizer_validation() {
    let f = Fixture::new();
    f.node(1, Model { digitizer: true, ..SENSOR }, BMA, Some("valid"));
    exercise(&f, |result, trace| {
        assert!(result.unwrap().is_none());
        assert_eq!(trace.route, "fallback_inspect");
        assert_eq!(count(&trace, CandidateDrop) + count(&trace, FallbackDrop), 2);
        assert_eq!(POSE_CALLS.get(), 0);
    });
}
