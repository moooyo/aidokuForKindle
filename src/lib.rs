#[cfg(feature = "slint-ui")]
pub mod app;
pub mod backup;
pub mod cache;
pub mod demo;
pub mod display;
pub mod domain;
pub mod downloads;
#[cfg(feature = "eink-native")]
pub mod eink_ui;
pub mod gestures;
pub mod imaging;
pub mod input;
pub mod local;
pub mod localization;
#[cfg(all(feature = "kindle", target_os = "linux"))]
pub mod native_presentation;
#[cfg(all(target_os = "linux", any(test, feature = "kindle")))]
pub(crate) mod native_query;
pub mod pairing;
#[cfg(feature = "slint-ui")]
pub mod platform;
pub mod reader;
pub mod reader_timing;
pub mod render_cache;
#[cfg(feature = "slint-ui")]
pub mod resident;
pub mod sources;
#[cfg(feature = "slint-ui")]
pub mod startup_icons;
pub mod startup_options;
pub mod startup_style;
pub mod store;
pub mod tracking;

#[cfg(feature = "slint-ui")]
pub use aidoku_ui as ui;

pub fn tr(key: &str) -> String {
    localization::translate(key)
}
