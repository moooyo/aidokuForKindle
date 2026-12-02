//! Persistent fast frames and native page-animation selection.

use super::*;
use crate::display::DisplayMode;

impl App {
    /// Present directly via the native Kindle Gray8 framebuffer bypass when the
    /// reader screen is closed-menu, single-page, portrait, unzoomed, and free
    /// of overlays; otherwise publish into Slint's image properties.
    pub(super) fn publish_display_pixels_or_direct(
        &mut self,
        ui: &AppWindow,
        first: prepared_pixels::PreparedPixels,
        second: Option<prepared_pixels::PreparedPixels>,
        preferences: &Preferences,
    ) -> bool {
        let fast = preferences.display_mode == DisplayMode::Fast;
        let can_direct = self.platform.is_kindle()
            && self.route == "reader"
            && !fast
            && second.is_none()
            && self.modal.is_empty()
            && self.message.is_empty()
            && self.reader_recovery.is_none()
            && !preferences.spread
            && !preferences.landscape
            && self.reader.as_ref().is_some_and(|reader| {
                !reader.menu_open
                    && !reader.landscape
                    && !reader.spread
                    && (reader.zoom - 1.0).abs() < 0.001
            });
        let (vw, vh) = self.platform.runtime_logical_size(false);
        let (pw, ph) = (vw.saturating_mul(2), vh.saturating_mul(2));
        if can_direct
            && let Some(gray) = first.direct_gray().cloned()
            && gray.width() <= pw
            && gray.height() <= ph
            && (gray.width() == pw || gray.height() == ph)
        {
            let _preparation = crate::reader_timing::Stage::new(
                crate::reader_timing::token(self.reader_generation, self.lifecycle_generation),
                "display_pixels_prepared",
            );
            let paper = if preferences.night_mode { 0x11 } else { 0xff };
            self.direct_gray_generation = self.direct_gray_generation.wrapping_add(1);
            self.displayed_direct_gray = Some((gray.clone(), paper));
            self.platform
                .set_direct_reader_gray(Some((gray, paper, self.direct_gray_generation)));
            let state = ui.global::<State>();
            state.set_reader_fast_frame(false);
            return false;
        }
        self.displayed_direct_gray = None;
        self.platform.set_direct_reader_gray(None);
        self.publish_display_pixels(ui, first, second, preferences)
    }

    pub(super) fn direct_reader_gray_allowed(&self) -> bool {
        let effective = self.effective_reader_preferences();
        self.platform.is_kindle()
            && self.route == "reader"
            && self.displayed_direct_gray.is_some()
            && self.modal.is_empty()
            && self.message.is_empty()
            && self.reader_recovery.is_none()
            && !effective.spread
            && !effective.landscape
            && effective.display_mode != DisplayMode::Fast
            && self.reader.as_ref().is_some_and(|reader| {
                !reader.menu_open
                    && !reader.landscape
                    && !reader.spread
                    && (reader.zoom - 1.0).abs() < 0.001
            })
    }

    /// Keep the native direct Gray8 bypass aligned with current UI overlays.
    /// Leaving closed-menu reading lazily materializes the held GrayImage into
    /// Slint so menus, modals, toasts, and route switches render seamlessly.
    pub(super) fn sync_direct_reader_gray(&mut self, ui: &AppWindow) {
        if self.displayed_direct_gray.is_none() {
            return;
        }
        if self.direct_reader_gray_allowed() {
            let expected_paper = if self.prefs.night_mode { 0x11 } else { 0xff };
            if let Some((gray, paper)) = self.displayed_direct_gray.as_mut()
                && *paper != expected_paper
            {
                *paper = expected_paper;
                self.direct_gray_generation = self.direct_gray_generation.wrapping_add(1);
                self.platform.set_direct_reader_gray(Some((
                    gray.clone(),
                    expected_paper,
                    self.direct_gray_generation,
                )));
            }
            return;
        }
        let gray = self.displayed_direct_gray.take().map(|(gray, _)| gray);
        self.platform.set_direct_reader_gray(None);
        if self.route == "reader"
            && let Some(gray) = gray
        {
            let image = prepared_pixels::PreparedPixels::from_grayscale(&gray).into_image();
            ui.global::<State>().set_reader_image(image);
            ui.window().request_redraw();
        }
    }

    /// Materialize a direct Gray8 reader frame into Slint before `take_snapshot()`.
    pub fn ensure_slint_reader_image(&self, ui: &AppWindow) {
        if self.route == "reader"
            && let Some((gray, _)) = self.displayed_direct_gray.as_ref()
        {
            let image = prepared_pixels::PreparedPixels::from_grayscale(gray).into_image();
            ui.global::<State>().set_reader_image(image);
            self.platform.set_direct_reader_gray(None);
        }
    }

    /// Fast frames remain monochrome until a later publication replaces them.
    pub(super) fn publish_display_pixels(
        &self,
        ui: &AppWindow,
        first: prepared_pixels::PreparedPixels,
        second: Option<prepared_pixels::PreparedPixels>,
        preferences: &Preferences,
    ) -> bool {
        let _preparation = crate::reader_timing::Stage::new(
            crate::reader_timing::token(self.reader_generation, self.lifecycle_generation),
            "display_pixels_prepared",
        );
        let fast = preferences.display_mode == DisplayMode::Fast;
        let image = |pixels: prepared_pixels::PreparedPixels| {
            if fast {
                pixels.into_fast_image()
            } else {
                pixels.into_image()
            }
        };
        let state = ui.global::<State>();
        state.set_reader_image(image(first));
        state.set_reader_image_next(second.map(image).unwrap_or_default());
        state.set_reader_fast_frame(fast);
        fast
    }

    pub(super) fn page_animation_direction(&self, preferences: &Preferences) -> Option<bool> {
        if preferences.display_mode != DisplayMode::Kindle
            || matches!(
                preferences.reading_direction.as_str(),
                "vertical" | "vertical-pages"
            )
        {
            return None;
        }
        let previous = self.displayed_reader.as_ref()?;
        let reader = self.reader.as_ref()?;
        let old_chapter = reader
            .chapters()
            .iter()
            .position(|chapter| chapter.id == previous.session.chapter_id)?;
        let old = (
            old_chapter,
            previous.session.page,
            previous.session.wide_half,
        );
        let new = (reader.chapter_index(), reader.page, reader.wide_half);
        if old == new {
            return None;
        }
        Some((new > old) != (preferences.reading_direction == "rtl"))
    }
}
