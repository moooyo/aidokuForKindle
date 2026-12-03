//! Incremental registration of build-expanded, immutable bundled fonts.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[cfg(feature = "startup-stage-diagnostics")]
use aidoku_kindle::reader_timing::{StartupTransition, startup_transition};
use aidoku_kindle::ui::{AppWindow, Theme};
use anyhow::{Result, ensure};
use slint::{ComponentHandle, fontique_010::fontique};

const STARTUP_FAMILY: &str = "BiliComics Startup";
const LOCALE_FALLBACK_FAMILY: &str = "Aidoku Locale Fallback";
/// `(family, weight, library_first_frame, bytes)`.
/// Faces with `library_first_frame == false` (`NotoSansSC` 500, `NotoSerifSC` 400
/// and 900; ~17 MB uncompressed OTF) are unused on the initial Library shelf
/// frame and can be registered immediately after Frame #1 submits to the EPDC.
static BUNDLED_FONTS: &[(&str, f32, bool, &[u8])] = &[
    (
        "Noto Sans CJK SC",
        400.0,
        true,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSansSC-Regular.otf")),
    ),
    (
        "Noto Sans CJK SC",
        500.0,
        false,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSansSC-Medium.otf")),
    ),
    (
        "Noto Sans CJK SC",
        700.0,
        true,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSansSC-Bold.otf")),
    ),
    (
        "Noto Serif CJK SC",
        400.0,
        false,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSerifSC-Regular.otf")),
    ),
    (
        "Noto Serif CJK SC",
        700.0,
        true,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSerifSC-Bold.otf")),
    ),
    (
        "Noto Serif CJK SC",
        900.0,
        false,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSerifSC-Black.otf")),
    ),
    (
        "Literata",
        400.0,
        true,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/Literata-Regular.ttf")),
    ),
    (
        "Literata",
        600.0,
        true,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/Literata-SemiBold.ttf")),
    ),
    (
        "Literata",
        700.0,
        true,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/Literata-Bold.ttf")),
    ),
    (
        LOCALE_FALLBACK_FAMILY,
        400.0,
        true,
        include_bytes!("../assets/fonts/LocaleFallback.otf"),
    ),
];

type FontBytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

pub struct PreparedFont {
    index: usize,
    bytes: FontBytes,
}

#[derive(Default)]
pub struct Fonts {
    faces: Vec<FontBytes>,
    registered: usize,
    registered_mask: u16,
    deferred_pending: bool,
}

impl Fonts {
    /// Valid uncompressed bytes keep backend setup ahead of every worker.
    pub fn bootstrap_bytes() -> &'static [u8] {
        include_bytes!("../assets/fonts/StartupSansSC.otf")
    }

    pub fn register_bootstrap(ui: &AppWindow) -> Result<()> {
        register_face(Arc::new(Self::bootstrap_bytes()), STARTUP_FAMILY, 400.0)?;
        ui.global::<Theme>().set_sans(STARTUP_FAMILY.into());
        ui.global::<Theme>().set_serif(STARTUP_FAMILY.into());
        ui.global::<Theme>().set_numbers(STARTUP_FAMILY.into());
        Ok(())
    }

    /// Share static ELF-backed bytes without runtime expansion or full copies.
    pub fn prepare_faces(
        cancelled: &AtomicBool,
        mut deliver: impl FnMut(PreparedFont) -> Result<()>,
    ) -> Result<()> {
        for (index, (_, _, _, bytes)) in BUNDLED_FONTS.iter().enumerate() {
            if cancelled.load(Ordering::Acquire) {
                return Ok(());
            }
            let face = PreparedFont {
                index,
                bytes: Arc::new(*bytes),
            };
            #[cfg(feature = "startup-stage-diagnostics")]
            if index + 1 == BUNDLED_FONTS.len() {
                startup_transition(StartupTransition::FontsReady);
            }
            deliver(face)?;
        }
        aidoku_kindle::reader_timing::mark("fonts_loaded");
        prefault_primary_library_fonts(cancelled);
        Ok(())
    }

    pub fn accept(&mut self, face: PreparedFont) -> Result<()> {
        ensure!(
            face.index == self.faces.len() && face.index < BUNDLED_FONTS.len(),
            "Bundled font faces arrived out of order"
        );
        self.faces.push(face.bytes);
        #[cfg(feature = "startup-stage-diagnostics")]
        if self.faces.len() == BUNDLED_FONTS.len() {
            startup_transition(StartupTransition::FontsReceived);
        }
        Ok(())
    }

    pub fn can_register_next(&self) -> bool {
        self.registered < self.faces.len()
    }

    /// Register one face per event-loop turn without switching UI families.
    pub fn register_next(&mut self) -> Result<bool> {
        let Some(bytes) = self.faces.get(self.registered) else {
            return Ok(self.registered == BUNDLED_FONTS.len());
        };
        let (family, weight, _, _) = BUNDLED_FONTS[self.registered];
        let bit = 1u16 << self.registered;
        if self.registered_mask & bit == 0 {
            register_face(bytes.clone(), family, weight)?;
            self.registered_mask |= bit;
        }
        self.registered += 1;
        Ok(self.registered == BUNDLED_FONTS.len())
    }

    /// Register the faces rendered on Library Frame #1 directly from static ELF
    /// slices and switch UI theme families in one pass for the direct first-screen
    /// shelf path. The remaining non-Library faces are registered right after
    /// Frame #1 submits via `register_deferred_direct()`.
    pub fn register_library_direct(&mut self, ui: &AppWindow) -> Result<()> {
        for (index, &(family, weight, library_first_frame, bytes)) in
            BUNDLED_FONTS.iter().enumerate()
        {
            if !library_first_frame {
                continue;
            }
            let bit = 1u16 << index;
            if self.registered_mask & bit == 0 {
                register_face(Arc::new(bytes), family, weight)?;
                self.registered_mask |= bit;
            }
        }
        self.deferred_pending = self.registered_mask != ((1u16 << BUNDLED_FONTS.len()) - 1);
        #[cfg(feature = "startup-stage-diagnostics")]
        {
            startup_transition(StartupTransition::FontsReady);
            startup_transition(StartupTransition::FontsReceived);
        }
        aidoku_kindle::reader_timing::mark("fonts_loaded");
        self.publish_families(ui);
        Ok(())
    }

    /// Hint the kernel to sequentially readahead the primary Library font slices
    /// during the idle direct-shelf wait before `App::prepare()` finishes.
    /// Hints are submitted in priority order (small status/pager faces, then UI
    /// sans, then title serif) in bounded chunks and stop immediately once
    /// `should_stop()` returns `true` so warm starts never wait on readahead.
    pub fn prefault_library_direct(mut should_stop: impl FnMut() -> bool) {
        #[cfg(target_os = "linux")]
        {
            const CHUNK_BYTES: usize = 512 * 1024;
            let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            if page_size <= 0 {
                return;
            }
            let page_size = page_size as usize;
            // Priority order: Literata (6..=8) + LocaleFallback (9) (~0.75 MB),
            // NotoSansSC Regular (0) + Bold (2) (~3.27 MB), and only the first
            // 256 KiB table header of NotoSerifSC Bold (4, 4.23 MB) so single-queue
            // eMMC readahead does not contend with Store::open().
            const SERIF_HEADER_CAP: usize = 256 * 1024;
            const ORDER: &[(usize, usize)] = &[
                (6, usize::MAX),
                (7, usize::MAX),
                (8, usize::MAX),
                (9, usize::MAX),
                (0, usize::MAX),
                (2, usize::MAX),
                (4, SERIF_HEADER_CAP),
            ];
            for &(index, max_bytes) in ORDER {
                let (_, _, library_first_frame, bytes) = BUNDLED_FONTS[index];
                if !library_first_frame || bytes.is_empty() {
                    continue;
                }
                let limit = bytes.len().min(max_bytes);
                let mut offset = 0usize;
                while offset < limit {
                    if should_stop() {
                        return;
                    }
                    let end = (offset + CHUNK_BYTES).min(limit);
                    let slice = &bytes[offset..end];
                    let start = slice.as_ptr() as usize;
                    let aligned = start & !(page_size - 1);
                    let len = slice.len() + (start - aligned);
                    // SAFETY: `bytes` points into immutable static ELF rodata mapped
                    // for the process lifetime; MADV_WILLNEED is a read-only hint.
                    unsafe {
                        let _ =
                            libc::madvise(aligned as *mut libc::c_void, len, libc::MADV_WILLNEED);
                    }
                    offset = end;
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = should_stop();
        }
    }

    /// Register any bundled faces deferred across Library Frame #1 without
    /// altering UI theme properties or re-counting font initialization.
    pub fn register_deferred_direct(&mut self) -> Result<()> {
        if !self.deferred_pending {
            return Ok(());
        }
        for (index, &(family, weight, _, bytes)) in BUNDLED_FONTS.iter().enumerate() {
            let bit = 1u16 << index;
            if self.registered_mask & bit == 0 {
                register_face(Arc::new(bytes), family, weight)?;
                self.registered_mask |= bit;
            }
        }
        self.registered = BUNDLED_FONTS.len();
        self.deferred_pending = false;
        aidoku_kindle::reader_timing::mark("fonts_deferred_registered");
        Ok(())
    }

    /// Publish the complete family set only after every requested weight exists.
    pub fn finish(&self, ui: &AppWindow) -> Result<()> {
        ensure!(
            self.registered == BUNDLED_FONTS.len(),
            "Bundled font registration is not complete"
        );
        self.publish_families(ui);
        Ok(())
    }

    fn publish_families(&self, ui: &AppWindow) {
        {
            let mut collection = slint::fontique_010::shared_collection();
            let fallback = collection.family_id(LOCALE_FALLBACK_FAMILY);
            if let Some(fallback) = fallback {
                for tag in [*b"Hani", *b"Hira", *b"Kana", *b"Latn", *b"Zyyy"] {
                    let script = fontique::Script::from_bytes(tag);
                    collection.append_fallbacks(script, std::iter::once(fallback));
                    for locale in ["zh-CN", "zh-TW", "ja"] {
                        collection.append_fallbacks((script, locale), std::iter::once(fallback));
                    }
                }
            }
        }
        ui.global::<Theme>().set_sans("Noto Sans CJK SC".into());
        ui.global::<Theme>().set_serif("Noto Serif CJK SC".into());
        ui.global::<Theme>().set_numbers("Literata".into());
        crate::FONT_INITIALIZATIONS.fetch_add(1, Ordering::AcqRel);
        #[cfg(feature = "startup-stage-diagnostics")]
        startup_transition(StartupTransition::FontsRegistered);
        aidoku_kindle::reader_timing::mark("fonts_registered");
    }
}

fn register_face(bytes: FontBytes, family: &str, weight: f32) -> Result<()> {
    let mut collection = slint::fontique_010::shared_collection();
    let registered = collection.register_fonts(fontique::Blob::new(bytes), None);
    ensure!(
        registered.iter().any(|(id, faces)| {
            collection.family_name(*id) == Some(family)
                && faces.iter().any(|face| face.weight().value() == weight)
        }),
        "Bundled font did not register as {family} weight {weight}"
    );
    Ok(())
}

/// Hint the kernel to page in the primary Library UI font slices asynchronously
/// while the initial loading frame settles, reducing major page faults in the
/// first Library draw without blocking cancellation.
fn prefault_primary_library_fonts(cancelled: &AtomicBool) {
    #[cfg(target_os = "linux")]
    {
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if page_size <= 0 {
            return;
        }
        let page_size = page_size as usize;
        for (family, _, _, bytes) in BUNDLED_FONTS {
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            if *family == "Noto Serif CJK SC" || bytes.is_empty() {
                continue;
            }
            let start = bytes.as_ptr() as usize;
            let aligned = start & !(page_size - 1);
            let len = bytes.len() + (start - aligned);
            // SAFETY: `bytes` points into immutable static ELF rodata that stays
            // mapped for the process lifetime; MADV_WILLNEED is a read-only hint.
            unsafe {
                let _ = libc::madvise(aligned as *mut libc::c_void, len, libc::MADV_WILLNEED);
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cancelled;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_font_delivery_cannot_finish_the_family_switch() {
        let mut fonts = Fonts::default();
        assert!(!fonts.can_register_next());
        assert!(!fonts.register_next().unwrap());
        fonts
            .accept(PreparedFont {
                index: 0,
                bytes: Arc::new(vec![1]),
            })
            .unwrap();
        assert!(fonts.can_register_next());
        assert_eq!(fonts.registered, 0);
    }

    #[test]
    fn out_of_order_or_repeated_faces_preserve_existing_bytes() {
        let mut fonts = Fonts::default();
        assert!(
            fonts
                .accept(PreparedFont {
                    index: 1,
                    bytes: Arc::new(vec![2]),
                })
                .is_err()
        );
        fonts
            .accept(PreparedFont {
                index: 0,
                bytes: Arc::new(vec![1]),
            })
            .unwrap();
        assert!(
            fonts
                .accept(PreparedFont {
                    index: 0,
                    bytes: Arc::new(vec![9]),
                })
                .is_err()
        );
        assert_eq!(fonts.faces[0].as_ref().as_ref(), &[1]);
    }

    #[test]
    fn cancellation_before_work_does_not_publish_a_face() {
        let mut deliveries = 0;
        Fonts::prepare_faces(&AtomicBool::new(true), |_| {
            deliveries += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(deliveries, 0);
    }

    #[test]
    fn prefault_library_direct_stops_immediately_when_signaled() {
        let mut checks = 0usize;
        Fonts::prefault_library_direct(|| {
            checks += 1;
            true
        });
        assert_eq!(checks, 1);
    }

    #[test]
    fn expanded_fonts_match_the_existing_published_payloads() {
        use sha2::{Digest, Sha256};
        use std::collections::BTreeSet;

        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../assets/fonts/manifest.json")).unwrap();
        let expected = manifest["fonts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|font| {
                (
                    font["uncompressed_sha256"].as_str().unwrap().to_owned(),
                    font["uncompressed_bytes"].as_u64().unwrap(),
                )
            })
            .collect::<BTreeSet<_>>();
        // The raw locale fallback is checked by font registration, not by
        // the manifest of build-expanded gzip assets.
        let observed = BUNDLED_FONTS
            .iter()
            .filter(|(family, _, _, _)| *family != LOCALE_FALLBACK_FAMILY)
            .map(|(_, _, _, bytes)| (format!("{:x}", Sha256::digest(bytes)), bytes.len() as u64))
            .collect::<BTreeSet<_>>();
        assert_eq!(observed.len(), BUNDLED_FONTS.len() - 1);
        assert_eq!(observed, expected);
    }

    #[test]
    fn prepared_faces_borrow_the_embedded_payloads() {
        let mut delivered = 0;
        Fonts::prepare_faces(&AtomicBool::new(false), |face| {
            let bytes = face.bytes.as_ref().as_ref();
            assert_eq!(bytes.as_ptr(), BUNDLED_FONTS[face.index].3.as_ptr());
            assert_eq!(bytes.len(), BUNDLED_FONTS[face.index].3.len());
            delivered += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(delivered, BUNDLED_FONTS.len());
    }

    #[test]
    fn library_first_frame_faces_cover_library_weights_and_defer_unused_faces() {
        let immediate: Vec<(&str, f32)> = BUNDLED_FONTS
            .iter()
            .filter(|(_, _, library_first_frame, _)| *library_first_frame)
            .map(|(family, weight, _, _)| (*family, *weight))
            .collect();
        let deferred: Vec<(&str, f32)> = BUNDLED_FONTS
            .iter()
            .filter(|(_, _, library_first_frame, _)| !*library_first_frame)
            .map(|(family, weight, _, _)| (*family, *weight))
            .collect();
        assert_eq!(
            immediate,
            vec![
                ("Noto Sans CJK SC", 400.0),
                ("Noto Sans CJK SC", 700.0),
                ("Noto Serif CJK SC", 700.0),
                ("Literata", 400.0),
                ("Literata", 600.0),
                ("Literata", 700.0),
                (LOCALE_FALLBACK_FAMILY, 400.0),
            ]
        );
        assert_eq!(
            deferred,
            vec![
                ("Noto Sans CJK SC", 500.0),
                ("Noto Serif CJK SC", 400.0),
                ("Noto Serif CJK SC", 900.0),
            ]
        );
    }
}
