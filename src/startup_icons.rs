use slint::ComponentHandle;

use crate::ui::{AppWindow, StartupIcons};

include!(concat!(env!("OUT_DIR"), "/startup_icons.rs"));

fn tier_id(large_screen: bool, scale_factor: f32) -> i32 {
    let hi_dpi = scale_factor >= 1.5;
    match (large_screen, hi_dpi) {
        (false, false) => 1,
        (true, false) => 2,
        (false, true) => 3,
        (true, true) => 4,
    }
}

fn tier_for_id(id: i32) -> &'static StartupIconTier {
    match id {
        1 => &TIER_SMALL_1X,
        2 => &TIER_LARGE_1X,
        3 => &TIER_SMALL_2X,
        _ => &TIER_LARGE_2X,
    }
}

fn mask_image(spec: AlphaMaskSpec) -> slint::Image {
    let alpha = &STARTUP_ICON_ATLAS[spec.offset..spec.offset + spec.len];
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(spec.width, spec.height);
    for (pixel, &a) in buffer.make_mut_slice().iter_mut().zip(alpha) {
        *pixel = slint::Rgba8Pixel {
            r: 0,
            g: 0,
            b: 0,
            a,
        };
    }
    slint::Image::from_rgba8_premultiplied(buffer)
}

/// Populate the Slint `StartupIcons` global with build-time pre-rasterized
/// monochrome alpha textures matching the active screen class and DPI tier.
/// Returns `true` when icons were populated or switched to a new tier.
pub fn sync(ui: &AppWindow, large_screen: bool) -> bool {
    let id = tier_id(large_screen, ui.window().scale_factor());
    let icons = ui.global::<StartupIcons>();
    if icons.get_loaded_tier() == id {
        return false;
    }
    let tier = tier_for_id(id);
    icons.set_wifi(mask_image(tier.wifi));
    icons.set_sliders(mask_image(tier.sliders));
    icons.set_more(mask_image(tier.more));
    icons.set_download(mask_image(tier.download));
    icons.set_pager_prev(mask_image(tier.pager_prev));
    icons.set_pager_next(mask_image(tier.pager_next));
    icons.set_nav_0_active(mask_image(tier.nav_active[0]));
    icons.set_nav_0_inactive(mask_image(tier.nav_inactive[0]));
    icons.set_nav_1_active(mask_image(tier.nav_active[1]));
    icons.set_nav_1_inactive(mask_image(tier.nav_inactive[1]));
    icons.set_nav_2_active(mask_image(tier.nav_active[2]));
    icons.set_nav_2_inactive(mask_image(tier.nav_inactive[2]));
    icons.set_nav_3_active(mask_image(tier.nav_active[3]));
    icons.set_nav_3_inactive(mask_image(tier.nav_inactive[3]));
    icons.set_nav_4_active(mask_image(tier.nav_active[4]));
    icons.set_nav_4_inactive(mask_image(tier.nav_inactive[4]));
    icons.set_loaded_tier(id);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_non_empty(spec: AlphaMaskSpec, expected_size: u32) {
        assert_eq!(spec.width, expected_size);
        assert_eq!(spec.height, expected_size);
        assert_eq!(spec.len, (expected_size * expected_size) as usize);
        let slice = &STARTUP_ICON_ATLAS[spec.offset..spec.offset + spec.len];
        let opaque_pixels = slice.iter().filter(|&&a| a > 0).count();
        assert!(
            opaque_pixels > 0 && opaque_pixels < slice.len(),
            "icon mask should have visible strokes and transparent margins"
        );
    }

    #[test]
    fn all_tiers_match_expected_physical_dimensions_and_have_coverage() {
        for (tier, wifi, btn, dl, pager, nav) in [
            (&TIER_SMALL_1X, 17, 24, 15, 22, 24),
            (&TIER_LARGE_1X, 19, 27, 16, 24, 27),
            (&TIER_SMALL_2X, 34, 48, 30, 44, 48),
            (&TIER_LARGE_2X, 38, 54, 32, 48, 54),
        ] {
            assert_non_empty(tier.wifi, wifi);
            assert_non_empty(tier.sliders, btn);
            assert_non_empty(tier.more, btn);
            assert_non_empty(tier.download, dl);
            assert_non_empty(tier.pager_prev, pager);
            assert_non_empty(tier.pager_next, pager);
            for idx in 0..5 {
                assert_non_empty(tier.nav_active[idx], nav);
                assert_non_empty(tier.nav_inactive[idx], nav);
                let active_mass: u64 = STARTUP_ICON_ATLAS
                    [tier.nav_active[idx].offset..tier.nav_active[idx].offset + tier.nav_active[idx].len]
                    .iter()
                    .map(|&a| u64::from(a))
                    .sum();
                let inactive_mass: u64 = STARTUP_ICON_ATLAS
                    [tier.nav_inactive[idx].offset..tier.nav_inactive[idx].offset + tier.nav_inactive[idx].len]
                    .iter()
                    .map(|&a| u64::from(a))
                    .sum();
                assert!(
                    active_mass > inactive_mass,
                    "active nav icon {idx} should have heavier stroke than inactive"
                );
            }
        }
    }

    #[test]
    fn tier_id_distinguishes_device_size_and_dpi() {
        assert_eq!(tier_id(false, 1.0), 1);
        assert_eq!(tier_id(true, 1.0), 2);
        assert_eq!(tier_id(false, 2.0), 3);
        assert_eq!(tier_id(true, 2.0), 4);
    }
}
