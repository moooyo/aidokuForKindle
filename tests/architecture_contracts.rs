//! Executable architecture and device-policy contract tests.
//!
//! Encodes device profile geometry/lighting, unavailable hardware controls,
//! identity collision safety, imaging/cache budgets, and Kindle FUSE SQLite safety.

use aidoku_kindle::{
    cache::{CacheConfig, CacheManager},
    domain::compound_id,
    imaging::{MAX_DECODE_BYTES, MAX_PAGE_BYTES, MAX_PAGE_PIXELS},
    platform::{DeviceProfile, Platform},
    store::Store,
};
use tempfile::TempDir;

#[test]
fn device_profiles_enforce_geometry_2x_scale_and_lighting_capabilities() {
    let cases = [
        (DeviceProfile::Pw5, (618, 824), false, true, true),
        (DeviceProfile::Pw6, (632, 840), false, true, true),
        (DeviceProfile::Scribe, (930, 1240), true, true, true),
        (DeviceProfile::Scribe2, (930, 1240), true, true, true),
        (DeviceProfile::Scribe3, (990, 1320), true, true, true),
        (
            DeviceProfile::Scribe3NoFrontlight,
            (990, 1320),
            true,
            false,
            false,
        ),
    ];

    for (profile, portrait, is_scribe, has_frontlight, has_warmth) in cases {
        assert_eq!(profile.logical_size(false), portrait, "{profile:?} portrait");
        assert_eq!(
            profile.logical_size(true),
            (portrait.1, portrait.0),
            "{profile:?} landscape"
        );
        assert_eq!(
            profile.native_size(),
            (portrait.0 * 2, portrait.1 * 2),
            "{profile:?} native 2x scale"
        );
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
    for profile in [
        DeviceProfile::Pw5,
        DeviceProfile::Pw6,
        DeviceProfile::Scribe,
        DeviceProfile::Scribe2,
        DeviceProfile::Scribe3,
        DeviceProfile::Scribe3NoFrontlight,
    ] {
        let platform = Platform::new(profile, false).expect("construct desktop platform");
        let caps = platform.device_policy_capabilities();
        assert!(!caps.stylus, "{profile:?} stylus must remain disabled");
        assert!(
            !caps.screensaver,
            "{profile:?} custom screensaver must remain disabled"
        );
    }
}

#[test]
fn store_and_cache_open_without_wal_sidecars_for_kindle_fuse() {
    let dir = TempDir::new().expect("create tempdir");
    let db_path = dir.path().join("aidoku.sqlite");
    let _store = Store::open(&db_path).expect("open store");
    let _memory_store = Store::open(":memory:").expect("open in-memory store");
    let _cache = CacheManager::open(dir.path()).expect("open cache");

    // Kindle /mnt/us FUSE must not rely on WAL/SHM sidecar files.
    assert!(!dir.path().join("aidoku.sqlite-wal").exists());
    assert!(!dir.path().join("aidoku.sqlite-shm").exists());
    assert!(!dir.path().join("cache/shared-v1/index.sqlite-wal").exists());
    assert!(!dir.path().join("cache/shared-v1/index.sqlite-shm").exists());
}
