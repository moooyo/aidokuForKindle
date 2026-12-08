//! Shared E-ink font loader using `kindle_fonts::SharedAssetStore`
//! (`/var/local/kindle-shared`, fallback `<data_dir>/shared-fonts`),
//! `MmapSharedAsset` (`MADV_RANDOM`), and `kindle_eink_ui::FontRegistry`
//! (`SkrifaFace`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kindle_eink_ui::{FontRegistry, SkrifaFace};
use kindle_fonts::shared_store::{
    DEFAULT_SHARED_ROOT, FONTS_SUBDIR, MmapSharedAsset, SharedAssetStore,
};

/// Minimal embedded CJK startup font seed (22 KiB) so `aidoku-eink` stays
/// compact while still providing real outline glyphs even when no external
/// Noto CJK font is pre-installed in `/var/local/kindle-shared/fonts`.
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

fn compute_font_fingerprint(sans: Option<&Path>, serif: Option<&Path>) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for opt in [sans, serif] {
        match opt {
            Some(p) => {
                feed(p.to_string_lossy().as_bytes());
                let len = fs::metadata(p).map_or(0u64, |m| m.len());
                feed(&len.to_le_bytes());
            }
            None => feed(&[0u8]),
        }
    }
    h
}

/// Initialize a [`FontRegistry`] backed by [`SharedAssetStore`] and `MADV_RANDOM`
/// `MAP_SHARED` memory mappings.
///
/// Resolution order:
/// 1. Explicit `AIDOKU_FONT_SANS` / `AIDOKU_FONT_SERIF` overrides if readable.
/// 2. Existing shared Noto/CJK fonts in `/var/local/kindle-shared/fonts` (or
///    `<data_dir>/shared-fonts/fonts` when `/var/local/kindle-shared` is not
///    writable).
/// 3. Seed `StartupSansSC.otf` into the active [`SharedAssetStore`] via
///    `ensure_repacked_otf`, validate with `MmapSharedAsset::open(&path, true)`,
///    and register a [`SkrifaFace`] in [`FontRegistry`].
pub fn load_shared_fonts(data_dir: &Path) -> (FontRegistry, FontLoadInfo) {
    let mut registry = FontRegistry::new_fallback();

    let (store, store_root) = select_shared_store(data_dir);
    let mut info = FontLoadInfo {
        store_root: store_root.clone(),
        sans_path: None,
        serif_path: None,
        font_fingerprint: 0,
        sans_reused: false,
        mmap_bytes: 0,
    };

    // 1. Optional explicit env overrides.
    if let Some(path) = std::env::var_os("AIDOKU_FONT_SANS").map(PathBuf::from)
        && let Some((face, len)) = load_mmap_skrifa_face(&path)
    {
        registry.set_sans(face);
        info.sans_path = Some(path);
        info.sans_reused = true;
        info.mmap_bytes = len;
    }
    if let Some(path) = std::env::var_os("AIDOKU_FONT_SERIF").map(PathBuf::from)
        && let Some((face, _)) = load_mmap_skrifa_face(&path)
    {
        registry.set_serif(face);
        info.serif_path = Some(path);
    }

    // 2. Scan shared store (and `/var/local/kindle-shared/fonts` read-only) for
    // full CJK NotoSansSC / NotoSerifSC already installed by any Kindle app.
    let mut search_dirs = vec![store_root.join(FONTS_SUBDIR)];
    let canonical_fonts = PathBuf::from(DEFAULT_SHARED_ROOT).join(FONTS_SUBDIR);
    if canonical_fonts != search_dirs[0] {
        search_dirs.push(canonical_fonts);
    }
    search_dirs.push(data_dir.join("fonts"));

    if info.sans_path.is_none()
        && let Some(found) = find_preferred_font(&search_dirs, &["NotoSansSC-Regular", "NotoSansSC", "StartupSansSC-Regular"])
        && let Some((face, len)) = load_mmap_skrifa_face(&found)
    {
        registry.set_sans(face);
        info.sans_path = Some(found);
        info.sans_reused = true;
        info.mmap_bytes = len;
    }

    if info.serif_path.is_none()
        && let Some(found) = find_preferred_font(&search_dirs, &["NotoSerifSC-Regular", "NotoSerifSC"])
        && let Some((face, _)) = load_mmap_skrifa_face(&found)
    {
        registry.set_serif(face);
        info.serif_path = Some(found);
    }

    // 3. Seed the minimal StartupSansSC.otf into SharedAssetStore if no full
    // Sans font was found yet.
    if info.sans_path.is_none()
        && let Ok(entry) = store.ensure_repacked_otf("StartupSansSC", SEED_STARTUP_SANS_OTF)
        && let Some((face, len)) = load_mmap_skrifa_face(&entry.path)
    {
        registry.set_sans(face);
        info.sans_path = Some(entry.path);
        info.sans_reused = entry.reused;
        info.mmap_bytes = len;
    }

    info.font_fingerprint =
        compute_font_fingerprint(info.sans_path.as_deref(), info.serif_path.as_deref());
    if info.font_fingerprint != 0 {
        let _ = registry.load_warm_cache(
            &data_dir.join("eink-glyph-cache.bin"),
            info.font_fingerprint,
        );
    }

    (registry, info)
}

fn select_shared_store(data_dir: &Path) -> (SharedAssetStore, PathBuf) {
    let default_root = PathBuf::from(DEFAULT_SHARED_ROOT);
    let default_store = SharedAssetStore::new(&default_root);
    // Probe whether `/var/local/kindle-shared` exists and is writable or can be created.
    let can_use_default = if default_root.is_dir() {
        let fonts_dir = default_root.join(FONTS_SUBDIR);
        fonts_dir.is_dir() || fs::create_dir_all(&fonts_dir).is_ok()
    } else {
        fs::create_dir_all(default_root.join(FONTS_SUBDIR)).is_ok()
    };
    if can_use_default {
        // Test writability with a zero-overhead permission check by attempting
        // to ensure our seed if the directory is empty; fall back cleanly on EACCES.
        if default_store
            .ensure_repacked_otf("StartupSansSC", SEED_STARTUP_SANS_OTF)
            .is_ok()
        {
            return (default_store, default_root);
        }
    }

    let fallback_root = data_dir.join("shared-fonts");
    let _ = fs::create_dir_all(&fallback_root);
    let fallback_store = SharedAssetStore::with_min_free_bytes(&fallback_root, 0);
    (fallback_store, fallback_root)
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

fn load_mmap_skrifa_face(path: &Path) -> Option<(Arc<SkrifaFace>, usize)> {
    // Open via `MmapSharedAsset` with `advise_random = true` (`MADV_RANDOM`)
    // to validate symlink safety and suppress sequential kernel readahead.
    let shared = MmapSharedAsset::open(path, true).ok()?;
    let len = shared.len();
    drop(shared);
    let face = SkrifaFace::from_file(path, 0).ok()?;
    Some((Arc::new(face), len))
}
