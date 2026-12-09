//! Shared E-ink font loader delegating to `kindle_eink_ui::SharedFontBundle`
//! (single `MAP_SHARED` + `MADV_RANDOM` mapping, zero per-boot OTF repacking,
//! and shared `kindle_eink_ui::compute_font_fingerprint` `KGLC` warm-cache
//! validation).

use std::fs;
use std::path::{Path, PathBuf};

use kindle_eink_ui::{FontRegistry, SharedFontBundle};
use kindle_fonts::shared_store::{
    DEFAULT_SHARED_ROOT, FONTS_SUBDIR, MIN_FULL_CJK_FONT_BYTES, STARTUP_SUBSET_SANS_STEM,
    SharedAssetStore,
};

/// Minimal embedded CJK startup font seed (22 KiB) used only on first boot if
/// no NotoSansSC or StartupSansSC font is already present in the shared store.
static SEED_STARTUP_SANS_OTF: &[u8] =
    include_bytes!("../../third_party/kindle-dev-kit/assets/fonts/StartupSansSC.otf");

/// Diagnostic record describing how fonts were resolved at startup.
#[derive(Clone, Debug)]
pub struct FontLoadInfo {
    pub store_root: PathBuf,
    pub sans_path: Option<PathBuf>,
    pub serif_path: Option<PathBuf>,
    pub font_fingerprint: u64,
    pub sans_reused: bool,
    pub mmap_bytes: usize,
}

/// Initialize a [`FontRegistry`] via [`SharedFontBundle`] with single-mmap
/// `MADV_RANDOM` backing and zero disk writes on normal boots.
pub fn load_shared_fonts(data_dir: &Path) -> (FontRegistry, FontLoadInfo) {
    let env_sans = std::env::var_os("AIDOKU_FONT_SANS")
        .map(PathBuf::from)
        .filter(|p| p.is_file());
    let env_serif = std::env::var_os("AIDOKU_FONT_SERIF")
        .map(PathBuf::from)
        .filter(|p| p.is_file());

    let (bundle, sans_reused) = if env_sans.is_some() || env_serif.is_some() {
        let fallback_bundle = SharedFontBundle::load_from_shared_store_with_startup_fallback(
            data_dir,
            "NotoSansSC-Regular",
            "NotoSerifSC-Regular",
            Some(SEED_STARTUP_SANS_OTF),
        );
        let sans_path = env_sans.or(fallback_bundle.sans_path);
        let serif_path = env_serif.or(fallback_bundle.serif_path);
        let store_root = sans_path
            .as_deref()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_SHARED_ROOT));
        (
            SharedFontBundle::from_paths(data_dir, store_root, sans_path, serif_path),
            true,
        )
    } else {
        let primary = SharedAssetStore::default();
        let fallback = SharedAssetStore::with_min_free_bytes(data_dir.join("shared-fonts"), 0);
        let pre_existing_sans = primary
            .find_existing_with_min_bytes(
                FONTS_SUBDIR,
                "NotoSansSC-Regular",
                "otf",
                MIN_FULL_CJK_FONT_BYTES,
            )
            .ok()
            .flatten()
            .or_else(|| {
                fallback
                    .find_existing_with_min_bytes(
                        FONTS_SUBDIR,
                        "NotoSansSC-Regular",
                        "otf",
                        MIN_FULL_CJK_FONT_BYTES,
                    )
                    .ok()
                    .flatten()
            })
            .or_else(|| {
                fallback
                    .find_existing(FONTS_SUBDIR, STARTUP_SUBSET_SANS_STEM, "otf")
                    .ok()
                    .flatten()
            });

        let bundle = SharedFontBundle::load_from_shared_store_with_startup_fallback(
            data_dir,
            "NotoSansSC-Regular",
            "NotoSerifSC-Regular",
            Some(SEED_STARTUP_SANS_OTF),
        );
        let reused = pre_existing_sans.is_some() && bundle.sans_path == pre_existing_sans;
        (bundle, reused)
    };

    let mmap_bytes = bundle
        .sans_path
        .as_deref()
        .and_then(|p| fs::metadata(p).ok())
        .map_or(0usize, |m| m.len() as usize);

    let registry = bundle.build_registry(None);
    let info = FontLoadInfo {
        store_root: bundle.store_root,
        sans_path: bundle.sans_path,
        serif_path: bundle.serif_path,
        font_fingerprint: bundle.font_fingerprint,
        sans_reused,
        mmap_bytes,
    };

    (registry, info)
}
