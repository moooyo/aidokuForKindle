pub mod backup;
pub mod cache;
pub mod demo;
pub mod display;
pub mod domain;
pub mod downloads;
pub mod eink_ui;
pub mod gestures;
pub mod hot_pages;
pub mod imaging;
pub mod input;
pub mod local;
pub mod localization;
#[cfg(all(target_os = "linux", any(test, feature = "kindle")))]
pub(crate) mod native_query;
pub mod pairing;
pub mod reader;
pub mod reader_timing;
pub mod render_cache;
pub mod sources;
pub mod startup_options;
pub mod startup_style;
pub mod store;
pub mod tracking;

pub fn tr(key: &str) -> String {
    localization::translate(key)
}
