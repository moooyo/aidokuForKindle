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
static BUNDLED_FONTS: &[(&str, f32, &[u8])] = &[
    (
        "Noto Sans CJK SC",
        400.0,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSansSC-Regular.otf")),
    ),
    (
        "Noto Sans CJK SC",
        500.0,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSansSC-Medium.otf")),
    ),
    (
        "Noto Sans CJK SC",
        700.0,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSansSC-Bold.otf")),
    ),
    (
        "Noto Serif CJK SC",
        400.0,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSerifSC-Regular.otf")),
    ),
    (
        "Noto Serif CJK SC",
        700.0,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSerifSC-Bold.otf")),
    ),
    (
        "Noto Serif CJK SC",
        900.0,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSerifSC-Black.otf")),
    ),
    (
        "Literata",
        400.0,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/Literata-Regular.ttf")),
    ),
    (
        "Literata",
        600.0,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/Literata-SemiBold.ttf")),
    ),
    (
        "Literata",
        700.0,
        include_bytes!(concat!(env!("OUT_DIR"), "/fonts/Literata-Bold.ttf")),
    ),
    (
        LOCALE_FALLBACK_FAMILY,
        400.0,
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
        for (index, (_, _, bytes)) in BUNDLED_FONTS.iter().enumerate() {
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
        let (family, weight, _) = BUNDLED_FONTS[self.registered];
        register_face(bytes.clone(), family, weight)?;
        self.registered += 1;
        Ok(self.registered == BUNDLED_FONTS.len())
    }

    /// Register every bundled font directly from static ELF slices and switch
    /// UI theme families in one pass for the direct first-screen shelf path.
    /// Avoids synchronous `MADV_WILLNEED` prefaulting on the main thread so cold
    /// launches only demand-page the glyphs actually needed for Frame #1.
    pub fn register_all_direct(&mut self, ui: &AppWindow) -> Result<()> {
        for index in self.registered..BUNDLED_FONTS.len() {
            let (family, weight, bytes) = BUNDLED_FONTS[index];
            let shared: FontBytes = Arc::new(bytes);
            if self.faces.len() == index {
                self.faces.push(shared.clone());
            }
            register_face(shared, family, weight)?;
            self.registered = index + 1;
        }
        #[cfg(feature = "startup-stage-diagnostics")]
        {
            startup_transition(StartupTransition::FontsReady);
            startup_transition(StartupTransition::FontsReceived);
        }
        aidoku_kindle::reader_timing::mark("fonts_loaded");
        self.finish(ui)?;
        Ok(())
    }

    /// Publish the complete family set only after every requested weight exists.
    pub fn finish(&self, ui: &AppWindow) -> Result<()> {
        ensure!(
            self.registered == BUNDLED_FONTS.len(),
            "Bundled font registration is not complete"
        );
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
        Ok(())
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
        for (family, _, bytes) in BUNDLED_FONTS {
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
            .filter(|(family, _, _)| *family != LOCALE_FALLBACK_FAMILY)
            .map(|(_, _, bytes)| (format!("{:x}", Sha256::digest(bytes)), bytes.len() as u64))
            .collect::<BTreeSet<_>>();
        assert_eq!(observed.len(), BUNDLED_FONTS.len() - 1);
        assert_eq!(observed, expected);
    }

    #[test]
    fn prepared_faces_borrow_the_embedded_payloads() {
        let mut delivered = 0;
        Fonts::prepare_faces(&AtomicBool::new(false), |face| {
            let bytes = face.bytes.as_ref().as_ref();
            assert_eq!(bytes.as_ptr(), BUNDLED_FONTS[face.index].2.as_ptr());
            assert_eq!(bytes.len(), BUNDLED_FONTS[face.index].2.len());
            delivered += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(delivered, BUNDLED_FONTS.len());
    }
}
