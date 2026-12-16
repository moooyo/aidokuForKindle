//! Zero-Slint native Kindle E-ink manga frontend (`aidoku-eink`) built on
//! `kindle-eink-ui`, `kindle-comic-kit`, `SharedFontBundle`, and
//! `aidokuForKindle`'s core library, local CBZ/EPUB importer, WASM source
//! runtime, and `kindle-imaging` pipeline.

pub mod bench;
pub mod fonts;
pub mod imaging_bridge;
pub mod source_worker;
pub mod state;
pub mod views;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use kindle_hw::profile::DeviceProfile;

pub use bench::{PageTurnSample, PerfBenchReport, run_headless_perf_bench};
#[cfg(target_os = "linux")]
pub use bench::run_kindle_perf_bench;
pub use fonts::{FontLoadInfo, load_shared_fonts};
pub use imaging_bridge::{MangaImageCache, prepare_manga_page_preencoded};
pub use kindle_comic_kit::ReadingMode;
pub use source_worker::SourceWorker;
pub use state::{
    Action, AidokuEinkApp, DetailFilter, LibrarySort, ReaderSubPanel, ReadingDirection, Screen,
    SearchTarget,
};

/// Startup configuration for [`AidokuEinkApp`].
#[derive(Clone, Debug)]
pub struct EinkAppConfig {
    pub data_dir: PathBuf,
    pub device: DeviceProfile,
    pub demo: bool,
    pub offline: bool,
    pub initial_screen: Screen,
    pub import_path: Option<PathBuf>,
}

impl EinkAppConfig {
    pub fn new(data_dir: PathBuf, device: DeviceProfile) -> Self {
        Self {
            data_dir,
            device,
            demo: false,
            offline: false,
            initial_screen: Screen::Library,
            import_path: None,
        }
    }
}
