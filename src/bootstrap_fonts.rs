//! Incremental registration of build-expanded, immutable bundled fonts.

use std::sync::{Arc, atomic::Ordering};
#[cfg(test)]
use std::sync::atomic::AtomicBool;

#[cfg(feature = "startup-stage-diagnostics")]
use aidoku_kindle::reader_timing::{StartupTransition, startup_transition};
use aidoku_kindle::ui::{AppWindow, State, Theme};
use anyhow::{Result, ensure};
use kindle_fonts::{
    FontBytes, cold_deferred_bytes, ranges_cover_text as covers_text, startup_hot_bytes,
};
use slint::{ComponentHandle, Model, fontique_010::fontique};

const STARTUP_FAMILY: &str = "BiliComics Startup";
const STARTUP_SANS_FAMILY: &str = "Aidoku Startup Sans";
const STARTUP_SERIF_FAMILY: &str = "Aidoku Startup Serif";
const STARTUP_NUMBERS_FAMILY: &str = "Aidoku Startup Numbers";
const LOCALE_FALLBACK_FAMILY: &str = "Aidoku Locale Fallback";

include!(concat!(env!("OUT_DIR"), "/startup_font_coverage.rs"));

static STARTUP_SANS_REGULAR_BYTES: &[u8] =
    startup_hot_bytes!(concat!(env!("OUT_DIR"), "/fonts/StartupSansSC-Regular.otf"));
static STARTUP_SANS_BOLD_BYTES: &[u8] =
    startup_hot_bytes!(concat!(env!("OUT_DIR"), "/fonts/StartupSansSC-Bold.otf"));
static STARTUP_SERIF_BOLD_BYTES: &[u8] =
    startup_hot_bytes!(concat!(env!("OUT_DIR"), "/fonts/StartupSerifSC-Bold.otf"));
static STARTUP_NUMBERS_REGULAR_BYTES: &[u8] =
    startup_hot_bytes!(concat!(env!("OUT_DIR"), "/fonts/StartupLiterata-Regular.ttf"));
static STARTUP_NUMBERS_SEMIBOLD_BYTES: &[u8] =
    startup_hot_bytes!(concat!(env!("OUT_DIR"), "/fonts/StartupLiterata-SemiBold.ttf"));
static STARTUP_NUMBERS_BOLD_BYTES: &[u8] =
    startup_hot_bytes!(concat!(env!("OUT_DIR"), "/fonts/StartupLiterata-Bold.ttf"));
static STARTUP_BOOTSTRAP_BYTES: &[u8] =
    startup_hot_bytes!("../third_party/kindle-dev-kit/assets/fonts/StartupSansSC.otf");
/// `(family, weight, library_first_frame, bytes)`.
/// Faces with `library_first_frame == false` (`NotoSansSC` 500, `NotoSerifSC` 400
/// and 900; ~17 MB uncompressed OTF) are unused on the initial Library shelf
/// frame and can be registered immediately after Frame #1 submits to the EPDC.
static BUNDLED_FONTS: &[(&str, f32, bool, &[u8])] = &[
    (
        "Noto Sans CJK SC",
        400.0,
        true,
        cold_deferred_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSansSC-Regular.otf")),
    ),
    (
        "Noto Sans CJK SC",
        500.0,
        false,
        cold_deferred_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSansSC-Medium.otf")),
    ),
    (
        "Noto Sans CJK SC",
        700.0,
        true,
        cold_deferred_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSansSC-Bold.otf")),
    ),
    (
        "Noto Serif CJK SC",
        400.0,
        false,
        cold_deferred_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSerifSC-Regular.otf")),
    ),
    (
        "Noto Serif CJK SC",
        700.0,
        true,
        cold_deferred_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSerifSC-Bold.otf")),
    ),
    (
        "Noto Serif CJK SC",
        900.0,
        false,
        cold_deferred_bytes!(concat!(env!("OUT_DIR"), "/fonts/NotoSerifSC-Black.otf")),
    ),
    (
        "Literata",
        400.0,
        true,
        cold_deferred_bytes!(concat!(env!("OUT_DIR"), "/fonts/Literata-Regular.ttf")),
    ),
    (
        "Literata",
        600.0,
        true,
        cold_deferred_bytes!(concat!(env!("OUT_DIR"), "/fonts/Literata-SemiBold.ttf")),
    ),
    (
        "Literata",
        700.0,
        true,
        cold_deferred_bytes!(concat!(env!("OUT_DIR"), "/fonts/Literata-Bold.ttf")),
    ),
    (
        LOCALE_FALLBACK_FAMILY,
        400.0,
        true,
        cold_deferred_bytes!("../assets/fonts/LocaleFallback.otf"),
    ),
];

#[cfg(test)]
pub struct PreparedFont {
    index: usize,
    bytes: FontBytes,
}

#[derive(Default)]
pub struct Fonts {
    #[cfg(test)]
    faces: Vec<FontBytes>,
    registered: usize,
    registered_mask: u16,
    deferred_pending: bool,
    using_startup_sans: bool,
    using_startup_serif: bool,
    using_startup_numbers: bool,
    startup_sans_bold_registered: bool,
    startup_sans_regular_registered: bool,
    startup_serif_registered: bool,
    startup_numbers_semibold_registered: bool,
    startup_numbers_regular_registered: bool,
    startup_numbers_bold_registered: bool,
    locale_fallback_wired: bool,
}

impl Fonts {
    /// Valid uncompressed bytes keep backend setup ahead of every worker.
    pub fn bootstrap_bytes() -> &'static [u8] {
        STARTUP_BOOTSTRAP_BYTES
    }

    pub fn register_bootstrap(ui: &AppWindow) -> Result<()> {
        register_face(Arc::new(Self::bootstrap_bytes()), STARTUP_FAMILY, 400.0)?;
        ui.global::<Theme>().set_sans(STARTUP_FAMILY.into());
        ui.global::<Theme>().set_serif(STARTUP_FAMILY.into());
        ui.global::<Theme>().set_numbers(STARTUP_FAMILY.into());
        let kt = ui.global::<aidoku_kindle::ui::KindleTheme>();
        kt.set_sans_font(STARTUP_FAMILY.into());
        kt.set_serif_font(STARTUP_FAMILY.into());
        kt.set_numeric_font(STARTUP_FAMILY.into());
        Ok(())
    }

    /// Share static ELF-backed bytes without runtime expansion or full copies.
    #[cfg(test)]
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

    #[cfg(test)]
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

    #[cfg(test)]
    pub fn can_register_next(&self) -> bool {
        self.registered < self.faces.len()
    }

    pub fn has_deferred_pending(&self) -> bool {
        self.deferred_pending
    }

    /// Register one face per event-loop turn without switching UI families.
    #[cfg(test)]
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

    /// Pre-register only the tiny startup faces unconditionally required by every
    /// Library Frame #1 (`StartupSansSC-Bold` 164 KiB and `StartupLiterata-SemiBold`
    /// 26 KiB) while SQLite opens in parallel. Regular Sans and Bold Serif are
    /// deferred until `ensure_frame1_coverage()` inspects actual visible titles,
    /// avoiding double-faulting unused startup subsets on populated shelves.
    pub fn register_library_core_direct(&mut self) -> Result<()> {
        if !self.startup_sans_bold_registered {
            register_face(Arc::new(STARTUP_SANS_BOLD_BYTES), STARTUP_SANS_FAMILY, 700.0)?;
            self.startup_sans_bold_registered = true;
        }
        if !self.startup_numbers_semibold_registered {
            register_face(
                Arc::new(STARTUP_NUMBERS_SEMIBOLD_BYTES),
                STARTUP_NUMBERS_FAMILY,
                600.0,
            )?;
            self.startup_numbers_semibold_registered = true;
        }
        self.using_startup_sans = true;
        self.using_startup_serif = true;
        self.using_startup_numbers = true;
        self.deferred_pending = true;
        Ok(())
    }

    fn ensure_locale_fallback(&mut self) -> Result<()> {
        let index = BUNDLED_FONTS.len() - 1;
        let (family, weight, _, bytes) = BUNDLED_FONTS[index];
        debug_assert_eq!(family, LOCALE_FALLBACK_FAMILY);
        let bit = 1u16 << index;
        if self.registered_mask & bit == 0 {
            register_face(Arc::new(bytes), family, weight)?;
            self.registered_mask |= bit;
        }
        if !self.locale_fallback_wired {
            wire_locale_fallback();
            self.locale_fallback_wired = true;
        }
        Ok(())
    }

    /// Inspect live Library Frame #1 strings and register only the minimal face
    /// needed for each weight before Frame #1 renders:
    /// - Never faults `StartupSansSC-Regular` (841 KiB) or `StartupSerifSC-Bold`
    ///   (2.27 MiB) when a visible title already requires full Noto SC.
    /// - Keeps `StartupSansSC-Bold` (164 KiB) for weight 700 even when weight 400
    ///   uses `NotoSansSC-Regular` (1.60 MiB), avoiding `NotoSansSC-Bold` (1.60 MiB)
    ///   whenever all visible bold labels are covered by the compact bold subset.
    pub fn ensure_frame1_coverage(&mut self, ui: &AppWindow) -> Result<()> {
        if !self.using_startup_sans && !self.using_startup_serif && !self.using_startup_numbers {
            return Ok(());
        }
        let state = ui.global::<State>();
        let books = state.get_books();
        let mut any_unread = false;
        let non_zhs_locale = !matches!(state.get_language().as_str(), "zh-CN" | "en" | "");
        let mut need_locale_fallback = non_zhs_locale;

        let current = state.get_current_book();
        let has_continuation = !current.id.is_empty() && !state.get_selection_mode();
        let mut need_serif = has_continuation;
        // `StartupSerifSC-Bold.otf` omits `locl` alternates (JAN/KOR/ZHT) to keep
        // cold-start working set minimal, so non-zh-CN/en locales use full Noto Serif.
        let mut serif_startup_covered = !non_zhs_locale
            && (!has_continuation
                || covers_text(STARTUP_SERIF_BOLD_RANGES, current.title.as_str()));
        let mut serif_full_covered =
            !has_continuation || covers_text(FULL_SERIF_SC_RANGES, current.title.as_str());
        let mut sans_regular_startup_covered = true;
        let mut sans_regular_full_covered = true;
        let mut sans_bold_startup_covered = true;
        let mut sans_bold_full_covered = true;

        for index in 0..books.row_count() {
            if let Some(book) = books.row_data(index) {
                if book.unread > 0 {
                    any_unread = true;
                }
                if self.using_startup_sans {
                    if sans_regular_startup_covered
                        && (!covers_text(STARTUP_SANS_REGULAR_RANGES, book.title.as_str())
                            || !covers_text(
                                STARTUP_SANS_REGULAR_RANGES,
                                book.display_title.as_str(),
                            ))
                    {
                        sans_regular_startup_covered = false;
                    }
                    if sans_regular_full_covered
                        && (!covers_text(FULL_SANS_SC_RANGES, book.title.as_str())
                            || !covers_text(FULL_SANS_SC_RANGES, book.display_title.as_str()))
                    {
                        sans_regular_full_covered = false;
                    }
                }
                // Empty cover placeholders without a pending cover image render
                // `TitleText` in `Theme.serif`.
                if book.cover.size().width == 0 && !book.cover_pending {
                    need_serif = true;
                    if self.using_startup_serif {
                        if serif_startup_covered
                            && !covers_text(STARTUP_SERIF_BOLD_RANGES, book.title.as_str())
                        {
                            serif_startup_covered = false;
                        }
                        if serif_full_covered
                            && !covers_text(FULL_SERIF_SC_RANGES, book.title.as_str())
                        {
                            serif_full_covered = false;
                        }
                    }
                }
            }
        }

        let mut sans_family = STARTUP_SANS_FAMILY;
        if self.using_startup_sans {
            let extra_regular = [
                state.get_current_chapter(),
                state.get_category_reading_name(),
                state.get_category_planned_name(),
                state.get_category_completed_name(),
                state.get_message(),
            ];
            if sans_regular_startup_covered
                && extra_regular
                    .iter()
                    .any(|text| !covers_text(STARTUP_SANS_REGULAR_RANGES, text.as_str()))
            {
                sans_regular_startup_covered = false;
            }
            if sans_regular_full_covered
                && extra_regular
                    .iter()
                    .any(|text| !covers_text(FULL_SANS_SC_RANGES, text.as_str()))
            {
                sans_regular_full_covered = false;
            }
            let active_bold = match state.get_library_filter() {
                1 => Some(state.get_category_reading_name()),
                2 => Some(state.get_category_planned_name()),
                3 => Some(state.get_category_completed_name()),
                _ => None,
            };
            if let Some(label) = active_bold {
                if !covers_text(STARTUP_SANS_BOLD_RANGES, label.as_str()) {
                    sans_bold_startup_covered = false;
                }
                if !covers_text(FULL_SANS_SC_RANGES, label.as_str()) {
                    sans_bold_full_covered = false;
                }
            }

            if sans_regular_startup_covered && sans_bold_startup_covered {
                if !self.startup_sans_bold_registered {
                    register_face(Arc::new(STARTUP_SANS_BOLD_BYTES), STARTUP_SANS_FAMILY, 700.0)?;
                    self.startup_sans_bold_registered = true;
                }
                if !self.startup_sans_regular_registered {
                    register_face(
                        Arc::new(STARTUP_SANS_REGULAR_BYTES),
                        STARTUP_SANS_FAMILY,
                        400.0,
                    )?;
                    self.startup_sans_regular_registered = true;
                }
            } else if sans_bold_startup_covered {
                if !self.startup_sans_bold_registered {
                    register_face(Arc::new(STARTUP_SANS_BOLD_BYTES), STARTUP_SANS_FAMILY, 700.0)?;
                    self.startup_sans_bold_registered = true;
                }
                if !self.startup_sans_regular_registered {
                    // Pair full NotoSansSC-Regular (400) with compact StartupSansSC-Bold
                    // (700, 164 KiB) under STARTUP_SANS_FAMILY so NotoSansSC-Bold (1.60 MiB)
                    // stays completely untouched before Frame #1 submits.
                    let (_, weight, _, bytes) = BUNDLED_FONTS[0];
                    register_face_with_override(
                        Arc::new(bytes),
                        STARTUP_SANS_FAMILY,
                        weight,
                        Some(STARTUP_SANS_FAMILY),
                    )?;
                    self.startup_sans_regular_registered = true;
                }
                if !sans_regular_full_covered {
                    need_locale_fallback = true;
                }
            } else {
                for index in [0usize, 2] {
                    let (family, weight, _, bytes) = BUNDLED_FONTS[index];
                    let bit = 1u16 << index;
                    if self.registered_mask & bit == 0 {
                        register_face(Arc::new(bytes), family, weight)?;
                        self.registered_mask |= bit;
                    }
                }
                if !sans_regular_full_covered || !sans_bold_full_covered {
                    need_locale_fallback = true;
                }
                sans_family = "Noto Sans CJK SC";
                self.using_startup_sans = false;
            }
        }

        let mut serif_family = STARTUP_SERIF_FAMILY;
        if self.using_startup_serif && need_serif {
            if serif_startup_covered {
                if !self.startup_serif_registered {
                    register_face(
                        Arc::new(STARTUP_SERIF_BOLD_BYTES),
                        STARTUP_SERIF_FAMILY,
                        700.0,
                    )?;
                    self.startup_serif_registered = true;
                }
            } else {
                let index = 4usize;
                let (family, weight, _, bytes) = BUNDLED_FONTS[index];
                let bit = 1u16 << index;
                if self.registered_mask & bit == 0 {
                    register_face(Arc::new(bytes), family, weight)?;
                    self.registered_mask |= bit;
                }
                if !serif_full_covered {
                    need_locale_fallback = true;
                }
                serif_family = "Noto Serif CJK SC";
                self.using_startup_serif = false;
            }
        }

        if self.using_startup_numbers {
            if !self.startup_numbers_semibold_registered {
                register_face(
                    Arc::new(STARTUP_NUMBERS_SEMIBOLD_BYTES),
                    STARTUP_NUMBERS_FAMILY,
                    600.0,
                )?;
                self.startup_numbers_semibold_registered = true;
            }
            let multi_page = state.get_page_count() > 1;
            if (has_continuation || multi_page) && !self.startup_numbers_regular_registered {
                register_face(
                    Arc::new(STARTUP_NUMBERS_REGULAR_BYTES),
                    STARTUP_NUMBERS_FAMILY,
                    400.0,
                )?;
                self.startup_numbers_regular_registered = true;
            }
            if (multi_page || any_unread) && !self.startup_numbers_bold_registered {
                register_face(
                    Arc::new(STARTUP_NUMBERS_BOLD_BYTES),
                    STARTUP_NUMBERS_FAMILY,
                    700.0,
                )?;
                self.startup_numbers_bold_registered = true;
            }
        }

        if need_locale_fallback {
            self.ensure_locale_fallback()?;
        }

        #[cfg(feature = "startup-stage-diagnostics")]
        {
            startup_transition(StartupTransition::FontsReady);
            startup_transition(StartupTransition::FontsReceived);
        }
        aidoku_kindle::reader_timing::mark("fonts_loaded");
        self.publish_families_named(ui, sans_family, serif_family, STARTUP_NUMBERS_FAMILY);
        Ok(())
    }

    /// Register any bundled faces deferred across Library Frame #1 and promote
    /// startup font families to the complete Noto CJK and Literata families
    /// without re-counting font initialization.
    pub fn register_deferred_direct(&mut self, ui: &AppWindow) -> Result<()> {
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
        if !self.locale_fallback_wired {
            wire_locale_fallback();
            self.locale_fallback_wired = true;
        }
        let kt = ui.global::<aidoku_kindle::ui::KindleTheme>();
        if self.using_startup_sans {
            ui.global::<Theme>().set_sans("Noto Sans CJK SC".into());
            kt.set_sans_font("Noto Sans CJK SC".into());
            self.using_startup_sans = false;
        }
        if self.using_startup_serif {
            ui.global::<Theme>().set_serif("Noto Serif CJK SC".into());
            kt.set_serif_font("Noto Serif CJK SC".into());
            self.using_startup_serif = false;
        }
        if self.using_startup_numbers {
            ui.global::<Theme>().set_numbers("Literata".into());
            kt.set_numeric_font("Literata".into());
            self.using_startup_numbers = false;
        }
        self.registered = BUNDLED_FONTS.len();
        self.deferred_pending = false;
        aidoku_kindle::reader_timing::mark("fonts_deferred_registered");
        Ok(())
    }

    /// Publish the complete family set only after every requested weight exists.
    #[cfg(test)]
    pub fn finish(&mut self, ui: &AppWindow) -> Result<()> {
        ensure!(
            self.registered == BUNDLED_FONTS.len(),
            "Bundled font registration is not complete"
        );
        self.publish_families(ui);
        Ok(())
    }

    #[cfg(test)]
    fn publish_families(&mut self, ui: &AppWindow) {
        if !self.locale_fallback_wired {
            wire_locale_fallback();
            self.locale_fallback_wired = true;
        }
        self.publish_families_named(ui, "Noto Sans CJK SC", "Noto Serif CJK SC", "Literata");
    }

    fn publish_families_named(&self, ui: &AppWindow, sans: &str, serif: &str, numbers: &str) {
        ui.global::<Theme>().set_sans(sans.into());
        ui.global::<Theme>().set_serif(serif.into());
        ui.global::<Theme>().set_numbers(numbers.into());
        let kt = ui.global::<aidoku_kindle::ui::KindleTheme>();
        kt.set_sans_font(sans.into());
        kt.set_serif_font(serif.into());
        kt.set_numeric_font(numbers.into());
        crate::FONT_INITIALIZATIONS.fetch_add(1, Ordering::AcqRel);
        #[cfg(feature = "startup-stage-diagnostics")]
        startup_transition(StartupTransition::FontsRegistered);
        aidoku_kindle::reader_timing::mark("fonts_registered");
    }
}

fn wire_locale_fallback() {
    let mut collection = slint::fontique_010::shared_collection();
    if let Some(fallback) = collection.family_id(LOCALE_FALLBACK_FAMILY) {
        for tag in [*b"Hani", *b"Hira", *b"Kana", *b"Latn", *b"Zyyy"] {
            let script = fontique::Script::from_bytes(tag);
            collection.append_fallbacks(script, std::iter::once(fallback));
            for locale in ["zh-CN", "zh-TW", "ja"] {
                collection.append_fallbacks((script, locale), std::iter::once(fallback));
            }
        }
    }
}

fn register_face(bytes: FontBytes, family: &str, weight: f32) -> Result<()> {
    register_face_with_override(bytes, family, weight, None)
}

fn register_face_with_override(
    bytes: FontBytes,
    family: &str,
    weight: f32,
    family_override: Option<&str>,
) -> Result<()> {
    let mut collection = slint::fontique_010::shared_collection();
    let info_override = family_override.map(|family_name| fontique::FontInfoOverride {
        family_name: Some(family_name),
        width: None,
        style: None,
        weight: None,
        axes: None,
    });
    let registered = collection.register_fonts(fontique::Blob::new(bytes), info_override);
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
#[cfg(test)]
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
    fn expanded_fonts_match_the_existing_published_payloads() {
        use flate2::read::GzDecoder;
        use sha2::{Digest, Sha256};
        use std::collections::BTreeSet;
        use std::io::Read;

        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../assets/fonts/manifest.json")).unwrap();
        let expected = manifest["fonts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|font| {
                let file = font["file"].as_str().unwrap();
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("assets/fonts")
                    .join(file);
                let compressed = std::fs::File::open(&path).unwrap();
                let mut raw = Vec::new();
                GzDecoder::new(compressed).read_to_end(&mut raw).unwrap();
                assert_eq!(
                    format!("{:x}", Sha256::digest(&raw)),
                    font["uncompressed_sha256"].as_str().unwrap(),
                    "manifest uncompressed_sha256 mismatch for {file}"
                );
                assert_eq!(
                    raw.len() as u64,
                    font["uncompressed_bytes"].as_u64().unwrap(),
                    "manifest uncompressed_bytes mismatch for {file}"
                );
                let embedded = if file.ends_with(".otf.gz") {
                    kindle_fonts::otf::repack_otf_for_fast_startup(&raw).unwrap()
                } else {
                    raw
                };
                (
                    format!("{:x}", Sha256::digest(&embedded)),
                    embedded.len() as u64,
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

    #[test]
    fn startup_font_subsets_register_and_verify_codepoint_coverage() {
        let mut collection = fontique::Collection::new(fontique::CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        for (bytes, family, weight) in [
            (STARTUP_SANS_REGULAR_BYTES, STARTUP_SANS_FAMILY, 400.0_f32),
            (STARTUP_SANS_BOLD_BYTES, STARTUP_SANS_FAMILY, 700.0_f32),
            (STARTUP_SERIF_BOLD_BYTES, STARTUP_SERIF_FAMILY, 700.0_f32),
            (
                STARTUP_NUMBERS_REGULAR_BYTES,
                STARTUP_NUMBERS_FAMILY,
                400.0_f32,
            ),
            (
                STARTUP_NUMBERS_SEMIBOLD_BYTES,
                STARTUP_NUMBERS_FAMILY,
                600.0_f32,
            ),
            (
                STARTUP_NUMBERS_BOLD_BYTES,
                STARTUP_NUMBERS_FAMILY,
                700.0_f32,
            ),
        ] {
            let registered = collection.register_fonts(fontique::Blob::new(Arc::new(bytes)), None);
            assert!(
                registered.iter().any(|(id, faces)| {
                    collection.family_name(*id) == Some(family)
                        && faces.iter().any(|face| face.weight().value() == weight)
                }),
                "Startup subset did not register as {family} weight {weight}"
            );
        }
        assert!(covers_text(
            STARTUP_SANS_REGULAR_RANGES,
            "全部 正在阅读 想看 已看完 未分类 书架 1 / 12 进击的巨人 テスト"
        ));
        assert!(covers_text(
            STARTUP_SANS_BOLD_RANGES,
            "全部 正在阅读 想看 已看完 未分类 书架 继续阅读"
        ));
        assert!(covers_text(
            STARTUP_SERIF_BOLD_RANGES,
            "海贼王 鬼灭之刃 进击的巨人 One Piece"
        ));
        assert!(!covers_text(STARTUP_SANS_REGULAR_RANGES, "测试𠀀😀"));
        assert!(!covers_text(STARTUP_SERIF_BOLD_RANGES, "测试𠀀😀"));
    }

    #[test]
    fn startup_and_full_sc_ranges_cover_level2_characters_without_locale_fallback() {
        for sample in ["葬送的芙莉莲", "咒术回战", "药屋少女的呢喃"] {
            assert!(covers_text(STARTUP_SANS_REGULAR_RANGES, sample));
            assert!(covers_text(STARTUP_SERIF_BOLD_RANGES, sample));
            assert!(covers_text(FULL_SANS_SC_RANGES, sample));
            assert!(covers_text(FULL_SERIF_SC_RANGES, sample));
        }
        assert!(!covers_text(STARTUP_SANS_REGULAR_RANGES, "한글"));
        assert!(!covers_text(STARTUP_SERIF_BOLD_RANGES, "한글"));
        assert!(!covers_text(FULL_SANS_SC_RANGES, "한글"));
        assert!(!covers_text(FULL_SERIF_SC_RANGES, "한글"));
    }

    #[test]
    fn full_regular_pairs_with_startup_bold_via_family_override() {
        let mut collection = fontique::Collection::new(fontique::CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        let bold = collection.register_fonts(
            fontique::Blob::new(Arc::new(STARTUP_SANS_BOLD_BYTES)),
            None,
        );
        let regular = collection.register_fonts(
            fontique::Blob::new(Arc::new(BUNDLED_FONTS[0].3)),
            Some(fontique::FontInfoOverride {
                family_name: Some(STARTUP_SANS_FAMILY),
                width: None,
                style: None,
                weight: None,
                axes: None,
            }),
        );
        assert!(bold.iter().any(|(id, faces)| {
            collection.family_name(*id) == Some(STARTUP_SANS_FAMILY)
                && faces.iter().any(|f| f.weight().value() == 700.0)
        }));
        assert!(regular.iter().any(|(id, faces)| {
            collection.family_name(*id) == Some(STARTUP_SANS_FAMILY)
                && faces.iter().any(|f| f.weight().value() == 400.0)
        }));
    }
}
