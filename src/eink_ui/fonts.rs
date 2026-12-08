//! Shared E-ink font loader delegating to `kindle_eink_ui::SharedFontBundle`
//! (single `MAP_SHARED` + `MADV_RANDOM` mapping, zero per-boot OTF repacking,
//! and shared `kindle_eink_ui::compute_font_fingerprint` `KGLC` warm-cache
//! validation).

use std::fs;
use std::path::{Path, PathBuf};

use kindle_eink_ui::{FontRegistry, SharedFontBundle};
use kindle_fonts::shared_store::{DEFAULT_SHARED_ROOT, FONTS_SUBDIR};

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

    let canonical_root = PathBuf::from(DEFAULT_SHARED_ROOT);
    let fallback_root = data_dir.join("shared-fonts");
    let search_dirs = [
        canonical_root.join(FONTS_SUBDIR),
        fallback_root.join(FONTS_SUBDIR),
        data_dir.join("fonts"),
    ];

    let existing_sans = env_sans.or_else(|| {
        find_preferred_font(
            &search_dirs,
            &["NotoSansSC-Regular", "NotoSansSC", "StartupSansSC"],
        )
    });
    let existing_serif = env_serif.or_else(|| {
        find_preferred_font(&search_dirs, &["NotoSerifSC-Regular", "NotoSerifSC"])
    });

    let (bundle, sans_reused) = if existing_sans.is_some() {
        let store_root = existing_sans
            .as_deref()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| canonical_root.clone());
        (
            SharedFontBundle::from_paths(data_dir, store_root, existing_sans, existing_serif),
            true,
        )
    } else {
        // First boot only: `SharedFontBundle::load_from_shared_store` checks
        // read-only first and only repacks `SEED_STARTUP_SANS_OTF` if absent.
        let bundle = SharedFontBundle::load_from_shared_store(
            data_dir,
            "StartupSansSC",
            "NotoSerifSC",
            Some(SEED_STARTUP_SANS_OTF),
            None,
        );
        let reused = false;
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

fn find_preferred_font(dirs: &[PathBuf], prefixes: &[&str]) -> Option<PathBuf> {
    for prefix in prefixes {
        for dir in dirs {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            let mut matches: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|name| {
                                name.starts_with(prefix)
                                    && (name.ends_with(".otf") || name.ends_with(".ttf"))
                            })
                })
                .collect();
            matches.sort();
            if let Some(best) = matches.pop() {
                return Some(best);
            }
        }
    }
    None
}
