//! Reader display presets, independent of panel precision and image decoding.

use kindle_hw::RefreshPreset;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayMode {
    Fast,
    HighQuality,
    Kindle,
    #[default]
    #[serde(other)]
    Normal,
}

impl DisplayMode {
    pub const fn to_refresh_preset(self) -> RefreshPreset {
        match self {
            Self::Fast => RefreshPreset::Fast,
            Self::Normal => RefreshPreset::Normal,
            Self::HighQuality => RefreshPreset::HighQuality,
            Self::Kindle => RefreshPreset::KindleSwipe,
        }
    }

    pub const fn from_refresh_preset(preset: RefreshPreset) -> Self {
        match preset {
            RefreshPreset::Fast => Self::Fast,
            RefreshPreset::Normal => Self::Normal,
            RefreshPreset::HighQuality => Self::HighQuality,
            RefreshPreset::KindleSwipe => Self::Kindle,
        }
    }

    pub const fn as_str(self) -> &'static str {
        self.to_refresh_preset().as_str()
    }

    pub fn parse(value: &str) -> Option<Self> {
        RefreshPreset::parse(value).map(Self::from_refresh_preset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_have_stable_persisted_names() {
        for mode in [
            DisplayMode::Fast,
            DisplayMode::Normal,
            DisplayMode::HighQuality,
            DisplayMode::Kindle,
        ] {
            assert_eq!(DisplayMode::parse(mode.as_str()), Some(mode));
            assert_eq!(
                serde_json::from_str::<DisplayMode>(&serde_json::to_string(&mode).unwrap())
                    .unwrap(),
                mode
            );
        }
        assert_eq!(
            DisplayMode::parse("high-quality"),
            Some(DisplayMode::HighQuality)
        );
        assert_eq!(DisplayMode::parse("automatic"), None);
        assert_eq!(
            serde_json::from_str::<DisplayMode>("\"future_mode\"").unwrap(),
            DisplayMode::Normal
        );
    }

    #[test]
    fn legacy_preferences_default_to_normal_and_fast_keeps_one_software_owner() {
        let mut preferences: crate::domain::Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(preferences.display_mode, DisplayMode::Normal);
        preferences.dither_method = "hardware".into();
        assert!(preferences.uses_hardware_dither(true));
        preferences.display_mode = DisplayMode::Fast;
        assert!(!preferences.uses_hardware_dither(true));
        for mode in [
            DisplayMode::Normal,
            DisplayMode::HighQuality,
            DisplayMode::Kindle,
        ] {
            preferences.display_mode = mode;
            assert!(preferences.uses_hardware_dither(true));
            assert!(!preferences.uses_hardware_dither(false));
        }
    }
}
