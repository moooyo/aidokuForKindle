//! Executable architecture and device-policy contract tests.
//!
//! Encodes device profile geometry/lighting, unavailable hardware controls,
//! identity collision safety, imaging/cache budgets, and Kindle FUSE SQLite safety.

use aidoku_kindle::{
    cache::{CacheConfig, CacheManager},
    domain::compound_id,
    imaging::{MAX_DECODE_BYTES, MAX_PAGE_BYTES, MAX_PAGE_PIXELS},
    store::Store,
};
use kindle_hw::{
    device_policy::DevicePolicyCapabilities,
    profile::DeviceProfile,
    sqlite_pragma::{JournalMode, SqliteOpenPolicy, SynchronousMode},
};
use std::path::Path;
use tempfile::TempDir;

#[test]
fn device_profiles_enforce_geometry_2x_scale_and_lighting_capabilities() {
    let cases = [
        (DeviceProfile::Paperwhite5, (618, 824), (1236, 1648), false, true, true),
        (DeviceProfile::Paperwhite6, (636, 848), (1272, 1696), false, true, true),
        (DeviceProfile::Scribe, (930, 1240), (1860, 2480), true, true, true),
        (DeviceProfile::Scribe2, (930, 1240), (1860, 2480), true, true, true),
        (DeviceProfile::Scribe3, (990, 1320), (1980, 2640), true, true, true),
        (
            DeviceProfile::Scribe3NoFrontlight,
            (990, 1320),
            (1980, 2640),
            true,
            false,
            false,
        ),
    ];

    for (profile, portrait, native_fb, is_scribe, has_frontlight, has_warmth) in cases {
        assert_eq!(profile.logical_size(false), portrait, "{profile:?} portrait");
        assert_eq!(
            profile.logical_size(true),
            (portrait.1, portrait.0),
            "{profile:?} landscape"
        );
        assert_eq!(
            profile.native_framebuffer_size(),
            native_fb,
            "{profile:?} native framebuffer size"
        );
        assert_eq!(profile.scale_factor(), 2.0, "{profile:?} 2x scale");
        assert_eq!(profile.is_scribe(), is_scribe, "{profile:?} is_scribe");
        assert_eq!(
            profile.has_frontlight(),
            has_frontlight,
            "{profile:?} has_frontlight"
        );
        assert_eq!(profile.has_warmth(), has_warmth, "{profile:?} has_warmth");
    }
}

#[test]
fn compound_id_length_prefix_prevents_delimiter_collisions() {
    let a = compound_id("src:a", "b");
    let b = compound_id("src", "a:b");
    assert_ne!(a, b);

    let same_title_provider_1 = compound_id("mangadex", "12345");
    let same_title_provider_2 = compound_id("komga", "12345");
    assert_ne!(same_title_provider_1, same_title_provider_2);
}

#[test]
fn imaging_and_cache_safety_budgets_match_contract() {
    assert_eq!(MAX_PAGE_BYTES, 32 * 1024 * 1024);
    assert_eq!(MAX_PAGE_PIXELS, 16 * 1024 * 1024);
    assert_eq!(MAX_DECODE_BYTES, 96 * 1024 * 1024);

    let cache_cfg = CacheConfig::default();
    assert_eq!(cache_cfg.max_unpinned_bytes, 256 * 1024 * 1024);
    assert_eq!(cache_cfg.min_free_bytes, 64 * 1024 * 1024);
}

#[test]
fn device_policy_capabilities_keep_unavailable_hardware_controls_disabled() {
    let caps = DevicePolicyCapabilities::default();
    assert!(!caps.stylus, "stylus must remain disabled by default");
    assert!(
        !caps.screensaver,
        "custom screensaver must remain disabled by default"
    );
}

#[test]
fn store_and_cache_open_without_wal_sidecars_for_kindle_fuse() {
    let fuse_policy = SqliteOpenPolicy::for_path(Path::new("/mnt/us/aidoku/data/aidoku.sqlite"))
        .with_mmap_size(0)
        .with_recursive_triggers(true);
    assert_eq!(fuse_policy.journal_mode, JournalMode::Delete);
    assert_eq!(fuse_policy.synchronous, SynchronousMode::Full);
    assert_eq!(fuse_policy.mmap_size, Some(0));

    let dir = TempDir::new().expect("create tempdir");
    let db_path = dir.path().join("aidoku.sqlite");
    let _store = Store::open(&db_path).expect("open store");
    let _memory_store = Store::open(":memory:").expect("open in-memory store");
    let _cache = CacheManager::open(dir.path()).expect("open cache");

    assert!(!dir.path().join("cache/shared-v1/index.sqlite-wal").exists());
    assert!(!dir.path().join("cache/shared-v1/index.sqlite-shm").exists());
}
