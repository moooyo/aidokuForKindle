//! Deterministic device changes at the shortlist/fallback boundary, not a timing probe.

use super::*;

const SLOT: usize = 1;
const NEW_DEVICE: usize = 3;
const NONSENSOR: Model = Model { digitizer: true, ..SENSOR };

type Action = Box<dyn FnOnce()>;
thread_local! {
    static BEFORE_OPEN: RefCell<Option<Action>> = const { RefCell::new(None) };
    static AFTER_RETIRE: RefCell<Option<Action>> = const { RefCell::new(None) };
    static SKIP_SLOT: Cell<bool> = const { Cell::new(false) };
}

fn invoke(hook: &'static std::thread::LocalKey<RefCell<Option<Action>>>) {
    if let Some(action) = hook.with_borrow_mut(Option::take) {
        action();
    }
}

pub(crate) fn before_candidate_open() { invoke(&BEFORE_OPEN); }
pub(crate) fn before_fallback() { invoke(&AFTER_RETIRE); }

pub(crate) fn skip_fixture_slot(index: usize) -> bool {
    SKIP_SLOT.get() && index == SLOT
}

pub(super) fn reset() {
    BEFORE_OPEN.with_borrow_mut(|hook| { hook.take(); });
    AFTER_RETIRE.with_borrow_mut(|hook| { hook.take(); });
    SKIP_SLOT.set(false);
}

#[derive(Debug, Eq, PartialEq)]
enum Outcome {
    Absent,
    Pose(Option<NativePortraitOrientation>),
    Error(io::ErrorKind, Option<i32>),
}
use Outcome::*;

fn outcome<T>(result: io::Result<Option<T>>, pose: impl FnOnce(T) -> Option<NativePortraitOrientation>) -> Outcome {
    match result {
        Ok(None) => Absent,
        Ok(Some(sensor)) => Pose(pose(sensor)),
        Err(error) => Error(error.kind(), error.raw_os_error()),
    }
}

#[derive(Clone, Copy)]
enum Change {
    None,
    Removed,
    Reappeared,
    Replaced,
    SameIdentity,
    Symlink,
    IoctlError,
    TurnedIneligible,
}

fn stage(change: Change, initial: Model, extra_sensor: bool, skip: bool) -> (Outcome, Trace, u32) {
    let fixture = Fixture::new();
    fixture.node(SLOT, initial, BMA, Some("valid"));
    if extra_sensor {
        // Force complete fallback to consider another real sensor even though
        // the cached name does not shortlist it.
        fixture.node(2, SECOND, OTHER, Some("valid"));
    }
    let path = fixture.node_path(SLOT);
    let original = fs::symlink_metadata(&path).unwrap();
    if matches!(change, Change::Reappeared) {
        let path = path.clone();
        BEFORE_OPEN.with_borrow_mut(|hook| *hook = Some(Box::new(move || fs::remove_file(path).unwrap())));
    }
    let root = fixture.0.clone();
    AFTER_RETIRE.with_borrow_mut(|hook| *hook = Some(Box::new(move || {
        assert!(!open_device_numbers().contains(&original.rdev()), "hinted descriptor not retired");
        match change {
            Change::None => {},
            Change::Removed => fs::remove_file(path).unwrap(),
            Change::Reappeared => {
                assert!(!path.exists());
                Fixture::make_node(&path, NEW_DEVICE, SENSOR);
            },
            Change::Replaced => {
                // Rename retains the old inode so it cannot be recycled. The
                // cached sysfs hint remains unchanged until fallback finishes.
                fs::rename(&path, root.join("retired")).unwrap();
                Fixture::make_node(&path, NEW_DEVICE, SENSOR);
                let after = fs::symlink_metadata(path).unwrap();
                assert_ne!(original.ino(), after.ino());
                assert_ne!(original.rdev(), after.rdev());
            },
            Change::SameIdentity => {
                Fixture::set_model(SLOT, SENSOR);
                let after = fs::symlink_metadata(path).unwrap();
                assert_eq!((original.dev(), original.ino(), original.rdev()), (after.dev(), after.ino(), after.rdev()));
            },
            Change::Symlink => {
                fs::remove_file(&path).unwrap();
                std::os::unix::fs::symlink("/dev/null", path).unwrap();
            },
            Change::IoctlError => Fixture::set_model(SLOT, Model { probe_error: true, ..SENSOR }),
            Change::TurnedIneligible => Fixture::set_model(SLOT, NONSENSOR),
        }
    })));
    SKIP_SLOT.set(skip);
    let (result, trace) = observe(&fixture, || {
        if skip {
            outcome(portrait_pose_skip::observe_native_portrait_sensor(), |s| s.pose)
        } else {
            outcome(portrait_pose::observe_native_portrait_sensor(), |s| s.pose)
        }
    });
    assert!(AFTER_RETIRE.with_borrow(Option::is_none), "did not exercise fallback boundary");
    assert_eq!(count(&trace, FallbackScan), 1);
    assert_eq!(count(&trace, CandidateDrop), u32::from(!matches!(change, Change::Reappeared)));
    (result, trace, POSE_CALLS.get())
}

fn up() -> Outcome { Pose(Some(NativePortraitOrientation::Up)) }

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_unchanged_nonsensor_still_gets_one_authoritative_open() {
    let (normal, trace, poses) = stage(Change::None, NONSENSOR, false, false);
    assert_eq!((normal, trace.route, poses), (Absent, "fallback_inspect", 0));
    assert_eq!(count(&trace, FallbackOpen), 1);
    assert_eq!(count(&trace, FallbackDrop), 1);
    assert_eq!(stage(Change::None, NONSENSOR, false, true).0, Absent);
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_replacement_sensor_must_be_discovered_after_retirement() {
    let (normal, trace, poses) = stage(Change::Replaced, NONSENSOR, false, false);
    assert_eq!((normal, poses), (up(), 1));
    assert_eq!(count(&trace, FallbackOpen), 1);
    assert_eq!(count(&trace, SelectedDrop), 1);
    assert_eq!(stage(Change::Replaced, NONSENSOR, false, true).0, Absent);
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_missing_at_shortlist_open_can_reappear_before_fallback() {
    let (normal, trace, poses) = stage(Change::Reappeared, NONSENSOR, false, false);
    assert_eq!((normal, trace.route, poses), (up(), "fallback_open_check", 1));
    assert_eq!(count(&trace, CandidateOpen), 1);
    assert_eq!(count(&trace, CandidateIdentity), 0);
    assert_eq!(count(&trace, FallbackOpen), 1);
    assert_eq!(stage(Change::Reappeared, NONSENSOR, false, true).0, Absent);
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_same_node_identity_does_not_make_an_ioctl_result_immutable() {
    // Synthetic response change, not an assertion that the stock driver
    // changes capabilities on a registered device.
    let (normal, trace, _) = stage(Change::SameIdentity, NONSENSOR, false, false);
    assert_eq!(normal, up());
    assert_eq!(count(&trace, SelectedDrop), 1);
    assert_eq!(stage(Change::SameIdentity, NONSENSOR, false, true).0, Absent);
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_disappeared_node_is_a_miss_not_a_stale_sensor() {
    let (normal, trace, poses) = stage(Change::Removed, NONSENSOR, false, false);
    assert_eq!((normal, poses), (Absent, 0));
    assert_eq!(count(&trace, FallbackMissing), 32);
    assert_eq!(count(&trace, FallbackOpen), 0);
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_replacement_cannot_silence_a_second_eligible_sensor() {
    let (normal, trace, poses) = stage(Change::Replaced, NONSENSOR, true, false);
    assert_eq!((normal, poses), (Error(io::ErrorKind::InvalidData, None), 0));
    assert_eq!(count(&trace, FallbackOpen), 2);
    assert_eq!(count(&trace, FallbackDrop), 2);
    assert_eq!(stage(Change::Replaced, NONSENSOR, true, true).0, up());
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_followup_open_error_is_not_absence() {
    let (normal, trace, poses) = stage(Change::Symlink, NONSENSOR, false, false);
    assert_eq!((normal, poses), (Error(io::Error::from_raw_os_error(libc::ELOOP).kind(), Some(libc::ELOOP)), 0));
    assert_eq!(count(&trace, FallbackOpenError), 1);
    assert_eq!(stage(Change::Symlink, NONSENSOR, false, true).0, Absent);
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_followup_ioctl_error_is_not_absence() {
    let (normal, trace, poses) = stage(Change::IoctlError, NONSENSOR, false, false);
    assert_eq!((normal, poses), (Error(io::Error::from_raw_os_error(libc::EIO).kind(), None), 0));
    assert_eq!(count(&trace, FallbackInspect), 1);
    assert_eq!(count(&trace, FallbackDrop), 1);
    assert_eq!(stage(Change::IoctlError, NONSENSOR, false, true).0, Absent);
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_initial_ioctl_error_may_recover_or_persist() {
    let error = Model { probe_error: true, ..SENSOR };
    let (recovered, trace, _) = stage(Change::SameIdentity, error, false, false);
    assert_eq!((recovered, trace.route), (up(), "fallback_inspect"));
    let (persistent, trace, poses) = stage(Change::None, error, false, false);
    assert_eq!(persistent, Error(io::Error::from_raw_os_error(libc::EIO).kind(), None));
    assert_eq!(count(&trace, FallbackDrop), 1);
    assert_eq!(poses, 0);
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_name_disagreement_requires_fresh_observation() {
    let (normal, trace, poses) = stage(Change::TurnedIneligible, SECOND, false, false);
    assert_eq!((normal, trace.route, poses), (Absent, "fallback_name_changed", 0));
    assert_eq!(count(&trace, FallbackInspect), 1);
}

#[test]
#[ignore = "requires dedicated private mounts"]
fn private_candidate_open_rejects_replaced_inode_even_with_same_device_number() {
    let fixture = Fixture::new();
    fixture.node(SLOT, SENSOR, BMA, Some("valid"));
    let root = fixture.0.clone();
    BEFORE_OPEN.with_borrow_mut(|hook| *hook = Some(Box::new(move || {
        let path = root.join("input/event1");
        let old = fs::symlink_metadata(&path).unwrap();
        fs::rename(&path, root.join("retired")).unwrap();
        let c = CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mknod(c.as_ptr(), libc::S_IFCHR | 0o600, old.rdev()) }, 0);
        let new = fs::symlink_metadata(path).unwrap();
        assert_eq!((old.dev(), old.rdev()), (new.dev(), new.rdev()));
        assert_ne!(old.ino(), new.ino());
    })));
    let (result, trace) = observe(&fixture, portrait_pose::observe_native_portrait_sensor);
    assert_eq!(outcome(result, |s| s.pose), up());
    assert_eq!(trace.route, "fallback_open_check");
    assert_eq!(count(&trace, CandidateIdentity), 1);
    assert_eq!(count(&trace, CandidateInspect), 0);
    assert_eq!(count(&trace, CandidateDrop), 1);
    assert_eq!(count(&trace, FallbackOpen), 1);
    assert_eq!(count(&trace, SelectedDrop), 1);
}
