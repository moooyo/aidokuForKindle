pub mod app;
pub mod backup;
pub mod cache;
pub mod demo;
pub mod display;
pub mod domain;
pub mod downloads;
pub mod gestures;
pub mod imaging;
pub mod input;
pub mod local;
pub mod localization;
pub mod native_media;
#[cfg(all(feature = "kindle", target_os = "linux"))]
pub mod native_presentation;
#[cfg(all(target_os = "linux", any(test, feature = "kindle")))]
pub(crate) mod native_query;
pub mod pairing;
pub mod platform;
pub mod reader;
pub mod reader_timing;
pub mod render_cache;
pub mod resident;
pub mod sources;
pub mod startup_icons;
pub mod startup_options;
pub mod startup_style;
pub mod store;
pub mod tracking;

pub mod ui {
    slint::include_modules!();
}

pub fn tr(key: &str) -> String {
    localization::translate(key)
}
