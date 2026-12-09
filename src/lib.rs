pub mod backup;
pub mod cache;
pub mod demo;
pub mod display;
pub mod domain;
pub mod downloads;
pub mod eink_ui;
pub mod hot_pages;
pub mod imaging;
pub mod input;
pub mod local;
pub mod localization;
pub mod pairing;
pub mod sources;
pub mod store;
pub mod tracking;

pub fn tr(key: &str) -> String {
    localization::translate(key)
}
