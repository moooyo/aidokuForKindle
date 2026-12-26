//! Application state machine and [`EinkApp`] implementation for `aidoku-eink`.
//!
//! Architecture:
//! - UI thread is strictly non-blocking: ALL `SourceManager` / WASM / HTTP /
//!   download work runs on [`super::source_worker::SourceWorker`] via
//!   `kindle_eink_ui::{BackgroundWorker, AppProxy}`.
//! - Manga reader is powered by `kindle-comic-kit`:
//!   - [`ComicPrefetchPipeline`] (`current > +1 > +2 > -1` real background
//!     read-ahead with generation cancellation and bounded RAM LRU).
//!   - [`ComicReaderController`] supporting `RightToLeft`, `LeftToRight`,
//!     `VerticalStrip`, `DoubleSpread`, `PanelSplit`, and `1.0x..=3.0x` Zoom/Pan.
//! - Live hardware controls wired through [`AppContext`]: `set_dark_mode`,
//!   `set_refresh_policy`, and `set_frontlight`.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use kindle_app_shell::{
    FULL_REFRESH_INTERVALS, ShelfSort, index_to_refresh_preset,
};
use kindle_comic_kit::{
    ComicAction, ComicFitMode, ComicPrefetchPipeline, ComicReaderController, ComicRenderOptions,
    ComicViewportOptions, ComicViewportOutcome, PrefetchPipelineConfig, PreparedComicPage,
    ReaderTurnIntent, ReadingMode, SpreadOptions, SpreadPair, compose_comic_viewport,
};
use kindle_eink_ui::{
    AdmissionPolicy, AppContext, AppProxy, EinkApp, Gesture, GrayImageRef, IconId, KeyboardAction,
    KeyboardOutcome, RefreshIntent, Rotation, SurfaceGeometry, TextInputState, Ui,
};
use kindle_hw::epdc::FrameRenderSpec;
use kindle_hw::frontlight::FRONTLIGHT_MAX_LEVEL;
use kindle_hw::gestures::TapZonePreset;
use kindle_hw::profile::DeviceProfile;
use kindle_hw::refresh::SwipeDirection;
use kindle_hw::refresh_policy::{RefreshPolicyConfig, RefreshPreset};
use kindle_hw::status::{SystemStatusProvider, SystemStatusSnapshot};
use kindle_ime::ImeController;
use kindle_reader_kit::{
    BookmarkEntry, ComicControlState, ComicDirection, ComicLayoutMode, ControlProfile,
    NavigationRequest, PageScene, PanelActionButton, PanelRow, ReaderAction, ReaderAppConfig,
    ReaderAppTab, ReaderController, ReaderDrawerState, ReaderDrawerTab, ReaderPanelTab, TocItem,
};

use crate::cache::CacheManager;
use crate::demo;
use crate::domain::{Book, Bookmark, Chapter, DownloadJob, Page, Preferences, Progress, SourceConfig};
use crate::imaging::{ReaderFit, SpatialDither};
use crate::input::bundled_dictionary;
use crate::local::LocalLibrary;
use crate::localization;
use crate::sources::{Repository, RepositorySource, SourceFilter};
use crate::store::Store;
use crate::{tr, tr_ref};

use super::EinkAppConfig;
use super::fonts::FontLoadInfo;
use super::imaging_bridge::{
    AidokuChapterDecoder, MangaImageCache, make_synthetic_manga_page, pack_prepared_page_to_fb,
    spec_from_geometry,
};
use super::source_worker::{DownloadQueueStatus, SourceWorker};
use super::views;

/// Timer ID for non-blocking cold-page decode polling when a live UI loop is attached.
pub const READER_COLD_PAGE_POLL_TIMER_ID: u64 = 0xA1D0_0101;
/// Coalesces bursts of background shelf cover arrivals into a single EPDC repaint.
pub const COVER_REFRESH_TIMER_ID: u64 = 0xA1D0_0102;
const LIVE_COLD_PAGE_WAIT: Duration = Duration::from_millis(25);
const LIVE_SPREAD_COMPANION_WAIT: Duration = Duration::from_millis(10);
const COLD_PAGE_POLL_INTERVAL: Duration = Duration::from_millis(25);
const COLD_PAGE_MAX_POLL_ATTEMPTS: u8 = 80;
const COLD_PAGE_PLACEHOLDER_AFTER_ATTEMPT: u8 = 10;

/// Top-level screen in the native E-ink manga client.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Screen {
    #[default]
    Library,
    Browse,
    Sources,
    Search,
    Detail {
        book_id: String,
    },
    Reader,
    History,
    Downloads,
    Tracking,
    Settings,
}

impl Screen {
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "library" => Some(Self::Library),
            "browse" | "discover" | "catalog" => Some(Self::Browse),
            "sources" => Some(Self::Sources),
            "search" => Some(Self::Search),
            "detail" => Some(Self::Detail {
                book_id: String::new(),
            }),
            "reader" => Some(Self::Reader),
            "history" => Some(Self::History),
            "downloads" => Some(Self::Downloads),
            "tracking" => Some(Self::Tracking),
            "settings" => Some(Self::Settings),
            _ => None,
        }
    }

    pub fn route_name(&self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::Browse => "browse",
            Self::Sources => "sources",
            Self::Search => "search",
            Self::Detail { .. } => "detail",
            Self::Reader => "reader",
            Self::History => "history",
            Self::Downloads => "downloads",
            Self::Tracking => "tracking",
            Self::Settings => "settings",
        }
    }
}

/// Active sub-panel inside the manga reader overlay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReaderSubPanel {
    Chapters,
    Settings,
    Frontlight,
    RefreshPolicy,
}

/// Library grid sort order aligned with `kindle_app_shell::ShelfSort`.
pub type LibrarySort = ShelfSort;

/// Active catalog filter on the Manga Detail screen.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DetailFilter {
    #[default]
    All,
    Unread,
    Cached,
    Bookmarks,
}

fn tap_zone_from_pref(value: &str) -> TapZonePreset {
    match value {
        "right-asym" => TapZonePreset::AsymmetricRightHanded,
        "full-next" => TapZonePreset::FullScreenAdvance,
        "l-shaped" => TapZonePreset::LShaped,
        "swipe-only" => TapZonePreset::SwipeOnly,
        _ => TapZonePreset::StandardThreeZone,
    }
}

fn tap_zone_to_pref(preset: TapZonePreset) -> &'static str {
    match preset {
        TapZonePreset::StandardThreeZone => "thirds",
        TapZonePreset::AsymmetricRightHanded => "right-asym",
        TapZonePreset::FullScreenAdvance => "full-next",
        TapZonePreset::LShaped => "l-shaped",
        TapZonePreset::SwipeOnly => "swipe-only",
    }
}

/// Target field bound to [`ImeController`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SearchTarget {
    CatalogSearch,
}

/// Reading direction preference for the manga reader.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadingDirection {
    RightToLeft,
    LeftToRight,
    VerticalPages,
    Vertical,
}

impl ReadingDirection {
    pub fn from_preference(value: &str) -> Self {
        match value {
            "ltr" => Self::LeftToRight,
            "vertical-pages" => Self::VerticalPages,
            "vertical" => Self::Vertical,
            _ => Self::RightToLeft,
        }
    }
}

/// Active reader session powered by unified `kindle-reader-kit` + `kindle-comic-kit`.
pub struct ReaderSession {
    pub book: Book,
    pub chapters: Vec<Chapter>,
    pub chapter_idx: usize,
    pub pages: Vec<Page>,
    pub page_idx: usize,
    pub bookmarked: bool,
    pub bookmarked_pages: HashSet<u32>,
    pub controller: ComicReaderController,
    pub unified: ReaderController,
    pub toc: Vec<TocItem>,
    pub scene: Option<PageScene>,
    pub sharpen: f32,
    pub decoder: Arc<AidokuChapterDecoder>,
    pub prefetch: ComicPrefetchPipeline,
    pub current_image: Option<GrayImageRef>,
    pub current_prepared: Option<Arc<PreparedComicPage>>,
}

/// All user, system, and background-worker actions handled by [`AidokuEinkApp`].
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    // Navigation
    Navigate(Screen),
    NavigateBack,
    OpenBookDetail(String),
    OpenSourceCatalog(String),
    BackFromSourceCatalog,
    OpenReader {
        book_id: String,
        chapter_id: Option<String>,
        page: Option<usize>,
    },
    CloseReader,

    // Library controls
    SelectCategory(usize),
    ToggleUnreadFilter,
    ToggleDownloadedFilter,
    ToggleSortPopover,
    SetLibrarySort(LibrarySort),
    ToggleShelfShowProgress,
    ToggleShelfShowBadge,
    ToggleShelfFilterOverflow,
    SetLibraryPage(usize),
    ToggleShelfJump,
    SetShelfJumpGroup(usize),
    LibraryPrevPage,
    LibraryNextPage,
    FlushCoverRefresh,

    // Browse, Sources & Search
    SourcesPrevPage,
    SourcesNextPage,
    ToggleSourceEnabled(String),
    BrowsePrevPage,
    BrowseNextPage,
    SelectSourceFilter(usize),
    FetchRepository(String),
    InstallRepositorySource(RepositorySource),
    FocusSearchInput,
    ClearSearchInput,
    ApplyRecentQuery(String),
    ClearRecentQueries,
    SearchKeyboard(KeyboardAction),
    SubmitSearch,
    SetSearchPage(usize),
    ToggleSearchJump,
    SetSearchJumpGroup(usize),
    SearchPrevPage,
    SearchNextPage,

    // Detail controls
    ToggleLibrary(String),
    DownloadBookChapters(String),
    SetDetailFilter(DetailFilter),
    ToggleDetailSort,
    ToggleDetailSynopsisModal,
    SetDetailPage(usize),
    ToggleDetailJump,
    SetDetailJumpGroup(usize),
    DeleteDetailBookmark {
        book_id: String,
        chapter_id: String,
        page: u32,
    },
    DetailPrevChapterPage,
    DetailNextChapterPage,

    // Reader controls (unified `kindle-reader-kit` + direct comic controls)
    Reader(ReaderAction),
    ReaderNextPage {
        swipe: Option<SwipeDirection>,
    },
    ReaderPrevPage {
        swipe: Option<SwipeDirection>,
    },
    ReaderSelectChapter(usize),
    ReaderChaptersPrevPage,
    ReaderChaptersNextPage,
    ToggleReaderChrome,
    ToggleReaderPanel(ReaderSubPanel),
    CloseReaderPanel,
    ToggleBookmark,
    SetReadingDirection(ReadingDirection),
    SetReadingMode(ReadingMode),
    SetReaderFit(ReaderFit),
    SetSpatialDither(SpatialDither),
    ToggleCropBorders,
    ToggleSplitWide,
    SetZoomLevel(u16), // percentage: 100, 150, 200, 300
    ZoomReset,
    ZoomQuadrant(u8, u8),

    // Display, Frontlight & Refresh Policy
    ToggleDarkMode,
    SetBrightness(u8),
    SetWarmth(u8),
    ApplyFrontlightPreset(u8, u8),
    SetRefreshPreset(RefreshPreset),
    SelectRefreshPresetIndex(usize),
    SetFullRefreshEvery(u32),
    SelectFullRefreshIndex(usize),
    ToggleNavFullRefresh,
    TogglePortrait180,
    ManualCleanFlash,

    // History / Downloads / Tracking / Settings
    ResumeHistory {
        book_id: String,
        chapter_id: String,
        page: usize,
    },
    ClearHistory,
    HistoryPrevPage,
    HistoryNextPage,
    ToggleDownloadPause(String),
    DeleteDownload(String),
    DownloadsPrevPage,
    DownloadsNextPage,
    ImportLocalDirectory,
    SelectSettingsGroup(usize),
    CloseSettingsGroup,
    ToggleSleepCover,
    ToggleTapCoverOpenReader,
    ToggleKeepAwake,
    ToggleTrackingAutoSync,
    ToggleTrackingQueueOffline,
    OpenTapZonesDialog,
    SelectTapZonePreset(TapZonePreset),
    OpenClearCacheDialog,
    ConfirmClearCache,
    OpenExitDialog,
    CloseSettingsDialogs,
    DismissToast,

    // Async background worker completions (via AppProxy)
    SourceBrowseCompleted {
        source_id: String,
        books: Vec<Book>,
        error: Option<String>,
    },
    SourceFiltersLoaded {
        source_id: String,
        filters: Vec<SourceFilter>,
        error: Option<String>,
    },
    RepositoryLoaded {
        url: String,
        repository: Option<Repository>,
        error: Option<String>,
    },
    RepositorySourceInstalled {
        config: Option<SourceConfig>,
        error: Option<String>,
    },
    SourceSearchCompleted {
        query: String,
        books: Vec<Book>,
        error: Option<String>,
    },
    BookChaptersLoaded {
        book_id: String,
        chapters: Vec<Chapter>,
        error: Option<String>,
    },
    ChapterPagesLoaded {
        book_id: String,
        chapter_id: String,
        pages: Vec<Page>,
        error: Option<String>,
    },
    RemotePageFetched {
        chapter_id: String,
        page_idx: usize,
        local_path: Option<PathBuf>,
    },
    DownloadJobUpdated {
        job: DownloadJob,
        downloaded_pages: Option<Vec<Page>>,
    },
    DownloadQueueSynced {
        error: Option<String>,
    },
    PollReaderPageReady {
        chapter_id: String,
        page_idx: usize,
        attempt: u8,
    },
    CoverDecoded {
        book_id: String,
        path: PathBuf,
        target_w: u32,
        target_h: u32,
    },

    // Lifecycle
    WarmVisibleCovers,
    FlushReadingProgress,
    EnterSleepCover,
    ExitSleepCover,
    Quit,
}

/// Complete native `kindle-eink-ui` manga application backed by real core stores
/// and non-blocking background workers.
pub struct AidokuEinkApp {
    pub data_dir: PathBuf,
    pub device: DeviceProfile,
    pub demo: bool,
    pub offline: bool,

    pub store: Store,
    pub source_worker: Option<SourceWorker>,
    pub font_info: Option<FontLoadInfo>,

    pub screen: Screen,
    pub nav_stack: Vec<Screen>,
    pub sleep_cover_active: bool,

    // System status bar snapshot (`SystemStatusProvider`)
    pub status_provider: SystemStatusProvider,
    pub status_snapshot: SystemStatusSnapshot,

    // Preferences & display policy
    pub prefs: Preferences,
    pub comic_rtl: bool,
    pub tap_zone_preset: TapZonePreset,
    pub refresh_preset: RefreshPreset,
    pub full_refresh_every: u32,
    pub nav_full_refresh: bool,
    pub portrait_rotated_180: bool,
    pub fb_spec: FrameRenderSpec,

    // Library state
    pub library_books: Vec<Book>,
    pub categories: Vec<String>,
    pub selected_category_idx: usize,
    pub filter_unread: bool,
    pub filter_downloaded: bool,
    pub sort: LibrarySort,
    pub sort_popover_open: bool,
    pub shelf_show_progress: bool,
    pub shelf_show_badge: bool,
    pub shelf_filter_overflow_open: bool,
    pub shelf_jump_open: bool,
    pub shelf_jump_group: usize,
    pub library_page: usize,

    // Browse & Sources state
    pub sources: Vec<SourceConfig>,
    pub sources_loaded: bool,
    pub sources_page: usize,
    pub active_source_id: Option<String>,
    pub active_source_filters: Vec<SourceFilter>,
    pub selected_filter_idx: Option<usize>,
    pub repository: Option<Repository>,
    pub repository_loading: bool,
    pub browse_books: Vec<Book>,
    pub browse_page: usize,
    pub browse_loading: bool,

    // Search state
    pub search_input: TextInputState,
    pub ime: ImeController<SearchTarget>,
    pub recent_queries: Vec<String>,
    pub search_results: Vec<Book>,
    pub search_page: usize,
    pub search_jump_open: bool,
    pub search_jump_group: usize,
    pub search_loading: bool,

    // Detail state
    pub detail_book: Option<Book>,
    pub detail_chapters: Vec<Chapter>,
    pub detail_bookmarks: Vec<Bookmark>,
    pub detail_current_chapter_id: Option<String>,
    pub detail_filter: DetailFilter,
    pub detail_sort_asc: bool,
    pub detail_synopsis_open: bool,
    pub detail_chapter_page: usize,
    pub detail_jump_open: bool,
    pub detail_jump_group: usize,
    pub detail_loading: bool,

    // Reader state
    pub reader: Option<ReaderSession>,
    pub reader_chrome_visible: bool,
    pub reader_panel: Option<ReaderSubPanel>,
    pub reader_chapter_page: usize,
    pub last_page_turn_warm_hit: bool,

    // History & Downloads & Settings state
    pub history_entries: Vec<(Progress, Option<Book>, Option<Chapter>)>,
    pub history_page: usize,
    pub downloads: Vec<DownloadJob>,
    pub downloads_page: usize,
    pub settings_active_group: Option<usize>,
    pub show_tap_zones_dialog: bool,
    pub show_clear_cache_dialog: bool,
    pub show_exit_dialog: bool,
    pub cache_unpinned_bytes: u64,

    // Caches & transient UI feedback
    pub images: MangaImageCache,
    pub in_flight_covers: HashSet<String>,
    pub progress_dirty: bool,
    pub toast_message: Option<String>,
}

impl Drop for AidokuEinkApp {
    fn drop(&mut self) {
        self.flush_reading_progress();
    }
}

impl AidokuEinkApp {
    /// Open the SQLite store, optionally seed demo catalog or import local
    /// comics, initialize localization, and prepare the initial screen without
    /// any synchronous network or WASM execution.
    pub fn open(config: EinkAppConfig, geom: SurfaceGeometry) -> Result<Self> {
        let effective_dir = if config.demo {
            config.data_dir.join("demo")
        } else {
            config.data_dir.clone()
        };
        fs::create_dir_all(&effective_dir)
            .with_context(|| format!("create data dir {}", effective_dir.display()))?;

        crate::sources::configure_wasm_memory_budget(config.device.is_scribe());
        crate::input::configure_pinyin_data_dir(&effective_dir);

        let db_path = effective_dir.join("aidoku.sqlite");
        let store = Store::open(&db_path)?;

        if config.demo {
            demo::seed_for_startup(&store, &effective_dir)?;
        }

        if let Some(import_path) = config.import_path.as_deref() {
            let local_lib = LocalLibrary::new(&effective_dir)?;
            let imported = local_lib.scan(import_path)?;
            for item in imported {
                store.upsert_book(&item.book)?;
                store.save_chapters(&item.book.id, &item.chapters)?;
                for (chapter_id, pages) in &item.pages {
                    store.save_pages(chapter_id, pages)?;
                }
            }
        }

        let prefs = store.preferences().unwrap_or_default();
        // Restore persisted interface language (defaults to Simplified Chinese `zh-CN`).
        crate::localization::set_language(&prefs.language);

        // Defer `store.sources()` query off Frame #1 when booting straight into Library.
        let load_sources_now = config.initial_screen != Screen::Library;
        let sources = if load_sources_now {
            let mut s = store.sources().unwrap_or_default();
            if s.is_empty() && config.demo {
                s = demo::sources();
            }
            s
        } else {
            Vec::new()
        };

        let refresh_preset = prefs.display_mode.to_refresh_preset();
        let full_refresh_every = prefs.refresh_every;
        let tap_zone_preset = tap_zone_from_pref(&prefs.tap_layout);
        let comic_rtl = prefs.reading_direction != "ltr";

        let mut status_provider = SystemStatusProvider::new();
        let status_snapshot = status_provider.snapshot(Instant::now());

        let mut search_input = TextInputState::new(tr_ref("suite.search.placeholder"))
            .with_policy(AdmissionPolicy::search_query(128, 64));
        search_input.set_focused(false);

        let cover_thumb_dir = effective_dir.join("cover-thumbs");
        let images = MangaImageCache::for_device(config.device, cover_thumb_dir);
        let mut app = Self {
            data_dir: effective_dir,
            device: config.device,
            demo: config.demo,
            offline: config.offline,
            store,
            source_worker: None,
            font_info: None,
            screen: Screen::Library,
            nav_stack: Vec::new(),
            sleep_cover_active: false,
            status_provider,
            status_snapshot,
            prefs,
            comic_rtl,
            tap_zone_preset,
            refresh_preset,
            full_refresh_every,
            nav_full_refresh: false,
            portrait_rotated_180: false,
            fb_spec: spec_from_geometry(geom),
            library_books: Vec::new(),
            categories: vec![tr("suite.shelf.filter_all")],
            selected_category_idx: 0,
            filter_unread: false,
            filter_downloaded: false,
            sort: ShelfSort::Recent,
            sort_popover_open: false,
            shelf_show_progress: true,
            shelf_show_badge: true,
            shelf_filter_overflow_open: false,
            shelf_jump_open: false,
            shelf_jump_group: 0,
            library_page: 0,
            sources,
            sources_loaded: load_sources_now,
            sources_page: 0,
            active_source_id: None,
            active_source_filters: Vec::new(),
            selected_filter_idx: None,
            repository: None,
            repository_loading: false,
            browse_books: Vec::new(),
            browse_page: 0,
            browse_loading: false,
            search_input,
            ime: ImeController::default(),
            recent_queries: Vec::new(),
            search_results: Vec::new(),
            search_page: 0,
            search_jump_open: false,
            search_jump_group: 0,
            search_loading: false,
            detail_book: None,
            detail_chapters: Vec::new(),
            detail_bookmarks: Vec::new(),
            detail_current_chapter_id: None,
            detail_filter: DetailFilter::All,
            detail_sort_asc: true,
            detail_synopsis_open: false,
            detail_chapter_page: 0,
            detail_jump_open: false,
            detail_jump_group: 0,
            detail_loading: false,
            reader: None,
            reader_chrome_visible: false,
            reader_panel: None,
            reader_chapter_page: 0,
            last_page_turn_warm_hit: false,
            history_entries: Vec::new(),
            history_page: 0,
            downloads: Vec::new(),
            downloads_page: 0,
            settings_active_group: None,
            show_tap_zones_dialog: false,
            show_clear_cache_dialog: false,
            show_exit_dialog: false,
            cache_unpinned_bytes: 0,
            images,
            in_flight_covers: HashSet::new(),
            progress_dirty: false,
            toast_message: None,
        };

        app.reload_library_metadata();
        app.navigate_initial(config.initial_screen);
        Ok(app)
    }

    /// Attach the host [`EventLoopCore`]'s [`AppProxy`] to spawn the non-blocking
    /// [`SourceWorker`] for online WASM/HTTP/download/cover jobs.
    pub fn attach_worker_proxy(&mut self, proxy: AppProxy<Action>) {
        if let Ok(worker) = SourceWorker::spawn(
            proxy,
            self.data_dir.clone(),
            self.sources.clone(),
            self.offline,
        ) {
            let (cw, ch) = self.canvas_dimensions();
            worker.set_download_viewport(cw, ch);
            self.source_worker = Some(worker);
        }
    }

    pub fn set_font_info(&mut self, info: FontLoadInfo) {
        self.font_info = Some(info);
    }

    /// Update the active native framebuffer spec (e.g. after rotation or polarity change).
    pub fn set_surface_geometry(&mut self, geom: SurfaceGeometry) {
        let next = spec_from_geometry(geom);
        if self.fb_spec != next {
            self.fb_spec = next;
            if let Some(ref worker) = self.source_worker {
                let (cw, ch) = self.canvas_dimensions();
                worker.set_download_viewport(cw, ch);
            }
            self.images.clear_pages();
            self.reconfigure_reader_pipeline();
        }
    }

    pub fn refresh_policy_config(&self) -> RefreshPolicyConfig {
        let mut cfg = RefreshPolicyConfig::manga_default();
        cfg.preset = self.refresh_preset;
        cfg.reader_full_every = self.full_refresh_every;
        cfg
    }

    pub fn reading_mode(&self) -> ReadingMode {
        match self.prefs.reading_direction.as_str() {
            "ltr" | "left-to-right" => ReadingMode::LeftToRight,
            "vertical" | "vertical-pages" | "webtoon" => ReadingMode::VerticalStrip,
            "double-spread" | "spread" => ReadingMode::DoubleSpread,
            "panel-split" | "panel" => ReadingMode::PanelSplit,
            _ => ReadingMode::RightToLeft,
        }
    }

    pub fn reading_direction(&self) -> ReadingDirection {
        ReadingDirection::from_preference(&self.prefs.reading_direction)
    }

    pub fn reader_fit(&self) -> ReaderFit {
        ReaderFit::from_key(&self.prefs.reader_fit)
    }

    pub fn spatial_dither(&self) -> SpatialDither {
        if !self.prefs.dither {
            return SpatialDither::Off;
        }
        match self.prefs.normalized_dither_method() {
            "blue_noise" => SpatialDither::BlueNoise,
            "floyd_steinberg" => SpatialDither::FloydSteinberg,
            "hardware" => SpatialDither::Off,
            _ => SpatialDither::Bayer8,
        }
    }

    pub fn is_landscape(&self) -> bool {
        matches!(
            Rotation::from_degrees(self.fb_spec.rotation),
            Rotation::Deg90 | Rotation::Deg270
        )
    }

    pub fn download_queue_status(&self) -> DownloadQueueStatus {
        DownloadQueueStatus::from_jobs(&self.downloads)
    }

    fn comic_control_state_from_prefs(&self) -> ComicControlState {
        let mode = self.reading_mode();
        let dir_from_pref = if self.comic_rtl {
            ComicDirection::Rtl
        } else {
            ComicDirection::Ltr
        };
        let (layout_mode, direction) = match mode {
            ReadingMode::VerticalStrip => (ComicLayoutMode::VerticalStrip, dir_from_pref),
            ReadingMode::PanelSplit => (ComicLayoutMode::PanelSplit, dir_from_pref),
            ReadingMode::LeftToRight => (ComicLayoutMode::Single, ComicDirection::Ltr),
            ReadingMode::RightToLeft => (ComicLayoutMode::Single, ComicDirection::Rtl),
            ReadingMode::DoubleSpread => (ComicLayoutMode::Single, dir_from_pref),
        };
        let fit_mode = match self.reader_fit() {
            ReaderFit::Width => ComicFitMode::FitWidth,
            ReaderFit::Height => ComicFitMode::Cover,
            ReaderFit::Page | ReaderFit::Original => ComicFitMode::WholePage,
        };
        ComicControlState {
            layout_mode,
            direction,
            fit_mode,
            smart_crop: self.prefs.crop_borders,
            split_wide: self.prefs.split_wide,
            contrast: self.prefs.contrast,
            gamma: 1.0,
            sharpen: 0.0,
            dither: self.spatial_dither(),
            zoom: 1.0,
        }
    }

    fn sync_unified_reader_display(&mut self) {
        let synced = self.comic_control_state_from_prefs();
        let dither = self.spatial_dither();
        let dark_mode = self.prefs.night_mode;
        let brightness = self.prefs.brightness;
        let warmth = self.prefs.warmth;
        let supports_frontlight = self.device.has_frontlight();
        let supports_warmth = self.device.has_warmth();
        let refresh_preset = self.refresh_preset;
        let full_refresh_every = self.full_refresh_every;
        let rotation = if self.portrait_rotated_180 {
            Rotation::Deg180
        } else {
            Rotation::from_degrees(self.fb_spec.rotation)
        };
        let crop_borders = self.prefs.crop_borders;
        let split_wide = self.prefs.split_wide;
        let contrast = self.prefs.contrast;
        let tap_zone = self.tap_zone_preset;

        if let Some(ref mut session) = self.reader {
            session.controller.set_tap_zone_preset(tap_zone);
            session.unified.set_tap_zone_preset(tap_zone);
            session.unified.panel.display.dark_mode = dark_mode;
            session.unified.panel.display.set_brightness(brightness);
            session.unified.panel.display.set_warmth(warmth);
            session.unified.panel.display.supports_frontlight = supports_frontlight;
            session.unified.panel.display.supports_warmth = supports_warmth;
            session.unified.panel.display.refresh_preset = refresh_preset;
            session.unified.panel.display.full_refresh_every = full_refresh_every;
            session.unified.panel.display.rotation = rotation;
            if let ControlProfile::Comic(ref mut comic) = session.unified.panel.profile {
                comic.layout_mode = synced.layout_mode;
                comic.direction = synced.direction;
                comic.fit_mode = synced.fit_mode;
                comic.smart_crop = crop_borders;
                comic.split_wide = split_wide;
                comic.contrast = contrast;
                comic.sharpen = session.sharpen;
                comic.dither = dither;
                comic.set_zoom(session.controller.zoom_pan.zoom);
            }
            let ch = &session.chapters[session.chapter_idx];
            session.unified.set_chapter_info(
                session.chapter_idx,
                session.chapters.len(),
                ch.title.clone(),
                session.page_idx,
                session.pages.len(),
            );
        }
    }

    pub fn refresh_cache_stats(&mut self) {
        self.cache_unpinned_bytes = CacheManager::open(&self.data_dir)
            .map(|c| c.stats().unpinned_bytes)
            .unwrap_or(0);
    }

    fn canvas_dimensions(&self) -> (u32, u32) {
        kindle_comic_kit::render::upright_canvas_size(self.fb_spec)
    }

    fn build_prefetch_config(&self) -> PrefetchPipelineConfig {
        let (canvas_w, canvas_h) = self.canvas_dimensions();
        let mut cfg = if self.device.is_scribe() {
            PrefetchPipelineConfig::for_scribe()
        } else {
            PrefetchPipelineConfig::for_kpw6()
        };
        cfg.viewport_w = canvas_w;
        cfg.viewport_h = canvas_h;
        cfg.rotation_deg = self.fb_spec.rotation as u16;
        cfg.invert_y8 = self.fb_spec.invert;
        cfg.dark_mode = self.prefs.night_mode;
        cfg.pad_to_viewport = true;
        cfg.dst_stride = self.fb_spec.width as usize;
        cfg.crop_borders = self.prefs.crop_borders;
        cfg.dither = self.spatial_dither();
        cfg.retain_canonical_gray = true;
        cfg
    }

    /// Clear active reader page caches (used by honest continuous-turn benchmarks
    /// and setting changes).
    pub fn reset_reader_caches(&mut self) {
        self.images.clear_pages();
        if let Some(ref mut session) = self.reader {
            session.prefetch.clear();
            session.current_prepared = None;
        }
    }

    fn reconfigure_reader_pipeline(&mut self) {
        self.reconfigure_reader_pipeline_in(None);
    }

    fn reconfigure_reader_pipeline_in(&mut self, ctx: Option<&mut AppContext<Action>>) {
        let cfg = self.build_prefetch_config();
        let (cw, ch) = self.canvas_dimensions();
        if let Some(ref mut session) = self.reader {
            session.prefetch.reconfigure(cfg);
            session.controller.vertical.viewport_width = cw;
            session.controller.vertical.viewport_height = ch;
            session.current_prepared = None;
        }
        if self.reader.is_some() {
            let _ = self.prepare_current_reader_page_in(ctx);
        }
    }

    fn navigate_initial(&mut self, target: Screen) {
        match target {
            Screen::Library => {
                self.screen = Screen::Library;
            }
            Screen::Browse => {
                self.screen = Screen::Browse;
            }
            Screen::Sources => {
                self.screen = Screen::Sources;
            }
            Screen::Search => {
                self.screen = Screen::Search;
                self.search_input.open_ime(
                    &mut self.ime,
                    SearchTarget::CatalogSearch,
                    tr("suite.kb.action_search"),
                    false,
                );
            }
            Screen::Detail { book_id } => {
                let id = if !book_id.is_empty() {
                    book_id
                } else {
                    self.library_books
                        .first()
                        .map(|b| b.id.clone())
                        .unwrap_or_else(demo::primary_id)
                };
                self.open_book_detail(&id);
            }
            Screen::Reader => {
                let id = self
                    .library_books
                    .first()
                    .map(|b| b.id.clone())
                    .unwrap_or_else(demo::primary_id);
                self.open_reader(&id, None, None);
            }
            Screen::History => {
                self.reload_history();
                self.screen = Screen::History;
            }
            Screen::Downloads => {
                self.reload_downloads();
                self.screen = Screen::Downloads;
            }
            Screen::Tracking => {
                self.screen = Screen::Tracking;
            }
            Screen::Settings => {
                self.reload_downloads();
                self.refresh_cache_stats();
                self.screen = Screen::Settings;
            }
        }
    }

    pub fn ensure_sources_loaded(&mut self) {
        if self.sources_loaded {
            return;
        }
        let mut s = self.store.sources().unwrap_or_default();
        if s.is_empty() && self.demo {
            s = demo::sources();
        }
        self.sources = s;
        self.sources_loaded = true;
        if let Some(ref mut worker) = self.source_worker {
            worker.update_sources(self.sources.clone());
        }
    }

    fn reload_library_metadata(&mut self) {
        self.library_books = self.store.library_books().unwrap_or_default();

        let all_label = tr("suite.shelf.filter_all");
        let mut cats = vec![all_label];
        for b in &self.library_books {
            let cat = b.category.trim();
            if !cat.is_empty() && !cats.iter().any(|c| c == cat) {
                cats.push(cat.to_owned());
            }
        }
        self.categories = cats;
        if self.selected_category_idx >= self.categories.len() {
            self.selected_category_idx = 0;
        }
    }

    /// Startup Frame #1 path: reload library metadata and attach only cached
    /// `.g8` disk thumbnails without running synchronous PNG decoding.
    pub fn reload_library_cached_only(&mut self) {
        self.reload_library_metadata();
        self.warm_visible_library_covers_impl(false);
    }

    pub fn reload_library(&mut self) {
        self.reload_library_metadata();
        self.warm_visible_library_covers();
    }

    pub fn filtered_library_books(&self) -> Vec<&Book> {
        let active_cat = self
            .categories
            .get(self.selected_category_idx)
            .map(String::as_str)
            .unwrap_or("");
        let is_all = self.selected_category_idx == 0;
        let mut items: Vec<&Book> = self
            .library_books
            .iter()
            .filter(|b| {
                if !is_all && b.category.trim() != active_cat {
                    return false;
                }
                if self.filter_unread && b.unread == 0 {
                    return false;
                }
                if self.filter_downloaded {
                    let has_dl = self
                        .store
                        .chapters(&b.id)
                        .map(|chs| chs.iter().any(|c| c.downloaded))
                        .unwrap_or(false);
                    if !has_dl {
                        return false;
                    }
                }
                true
            })
            .collect();

        match self.sort {
            ShelfSort::Recent => items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at)),
            ShelfSort::Title => items.sort_by(|a, b| a.title.cmp(&b.title)),
            ShelfSort::Progress => items.sort_by(|a, b| {
                let a_read = a.chapter_count.saturating_sub(a.unread);
                let b_read = b.chapter_count.saturating_sub(b.unread);
                b_read.cmp(&a_read).then_with(|| a.title.cmp(&b.title))
            }),
            ShelfSort::Updated => {
                items.sort_by(|a, b| b.unread.cmp(&a.unread).then_with(|| b.updated_at.cmp(&a.updated_at)))
            }
        }
        items
    }

    pub fn library_grid_cols(&self) -> usize {
        if self.device.is_scribe() { 5 } else { 3 }
    }

    pub fn library_page_size(&self) -> usize {
        // KS1 5x3 = 15 covers/page, KPW6 3x2 = 6 covers/page (`kindle_app_shell::shelf_grid_dims`).
        if self.device.is_scribe() { 15 } else { 6 }
    }

    pub fn warm_visible_library_covers(&mut self) -> usize {
        self.warm_visible_library_covers_impl(true)
    }

    fn is_book_visible_on_current_shelf_page(&self, book_id: &str) -> bool {
        let page_size = self.library_page_size().max(1);
        let filtered = self.filtered_library_books();
        let total_pages = filtered.len().div_ceil(page_size).max(1);
        let page = self.library_page.min(total_pages - 1);
        let start = page * page_size;
        let end = (start + page_size).min(filtered.len());
        filtered[start..end].iter().any(|b| b.id == book_id)
    }

    fn warm_visible_library_covers_impl(&mut self, decode_missing: bool) -> usize {
        let before = self.images.cover_cache_len();
        let page_size = self.library_page_size().max(1);
        let filtered = self.filtered_library_books();
        let total_pages = filtered.len().div_ceil(page_size).max(1);
        let page = self.library_page.min(total_pages - 1);

        // Warm current page first, then adjacent pages (`page + 1`, `page - 1`)
        // so continuous left/right shelf paging hits RAM 100% with zero lag.
        let mut pages_to_warm = Vec::with_capacity(3);
        pages_to_warm.push(page);
        if page + 1 < total_pages {
            pages_to_warm.push(page + 1);
        }
        if page > 0 {
            pages_to_warm.push(page - 1);
        }
        let mut books_to_warm: Vec<Book> = Vec::with_capacity(page_size * pages_to_warm.len());
        for p in pages_to_warm {
            let start = p * page_size;
            let end = (start + page_size).min(filtered.len());
            for book in &filtered[start..end] {
                books_to_warm.push((*book).clone());
            }
        }
        // Exact physical size of shelf cover cards (`150 x 200` logical at `scale = 2`
        // on both KSC and KPW6) so `surface.blit_image` hits the 1:1 row `memcpy` fast path.
        let (tw, th) = (300, 400);
        for book in &books_to_warm {
            self.load_cover_for_book_impl(book, tw, th, decode_missing);
        }
        self.images.cover_cache_len().saturating_sub(before)
    }

    pub fn load_cover_for_book(
        &mut self,
        book: &Book,
        target_w: u32,
        target_h: u32,
    ) -> Option<GrayImageRef> {
        self.load_cover_for_book_impl(book, target_w, target_h, true)
    }

    fn load_cover_for_book_impl(
        &mut self,
        book: &Book,
        target_w: u32,
        target_h: u32,
        decode_missing: bool,
    ) -> Option<GrayImageRef> {
        if let Some(cached) = self.images.get_cached_cover(&book.id) {
            return Some(cached);
        }

        let demo_path = self
            .demo
            .then(|| demo::library_cover(&self.data_dir, book, self.device.is_scribe()))
            .flatten();

        // 1. Always check the fast RAM / `.g8` disk thumbnail cache first.
        if let Some(ref path) = demo_path
            && path.is_file()
            && let Some(img) =
                self.images
                    .get_or_load_cached_cover_only(&book.id, path, target_w, target_h)
        {
            return Some(img);
        }
        if !book.cover.is_empty() {
            let p = Path::new(&book.cover);
            if p.is_file()
                && let Some(img) =
                    self.images
                        .get_or_load_cached_cover_only(&book.id, p, target_w, target_h)
            {
                return Some(img);
            }
            let rel = self.data_dir.join(&book.cover);
            if rel.is_file()
                && let Some(img) =
                    self.images
                        .get_or_load_cached_cover_only(&book.id, &rel, target_w, target_h)
            {
                return Some(img);
            }
        }

        if !decode_missing {
            return None;
        }

        // 2. When a live UI event loop (`SourceWorker`) is attached, offload
        //    cover PNG/JPEG decoding + dithering off the UI thread!
        if let (Some(worker), Some(thumb_dir)) =
            (self.source_worker.as_ref(), self.images.thumb_dir())
        {
            let candidate = demo_path.or_else(|| {
                if book.cover.is_empty() {
                    return None;
                }
                let p = PathBuf::from(&book.cover);
                if p.is_file() {
                    return Some(p);
                }
                let rel = self.data_dir.join(&book.cover);
                if rel.is_file() || self.demo {
                    return Some(rel);
                }
                None
            });
            if let Some(path) = candidate
                && self.in_flight_covers.insert(book.id.clone())
            {
                worker.decode_cover(
                    book.id.clone(),
                    path,
                    self.demo.then(|| self.data_dir.clone()),
                    target_w,
                    target_h,
                    thumb_dir.to_path_buf(),
                    self.images.thumb_config().clone(),
                );
            }
            return None;
        }

        // 3. Deterministic synchronous path for proxy-less headless tests / benchmarks.
        if let Some(ref path) = demo_path {
            let _ = demo::ensure_demo_cover_materialized(&self.data_dir, path);
            if path.is_file()
                && let Some(img) = self.images.get_or_load_cover(&book.id, path, target_w, target_h)
            {
                return Some(img);
            }
        }
        if !book.cover.is_empty() {
            let p = Path::new(&book.cover);
            if self.demo {
                let _ = demo::ensure_demo_cover_materialized(&self.data_dir, p);
            }
            if p.is_file()
                && let Some(img) = self.images.get_or_load_cover(&book.id, p, target_w, target_h)
            {
                return Some(img);
            }
            let rel = self.data_dir.join(&book.cover);
            if self.demo {
                let _ = demo::ensure_demo_cover_materialized(&self.data_dir, &rel);
            }
            if rel.is_file()
                && let Some(img) = self.images.get_or_load_cover(&book.id, &rel, target_w, target_h)
            {
                return Some(img);
            }
        }
        None
    }

    pub fn reload_history(&mut self) {
        self.history_entries = self.store.history_with_metadata().unwrap_or_default();
    }

    pub fn reload_downloads(&mut self) {
        self.downloads = self.store.downloads().unwrap_or_default();
    }

    fn push_nav_history(&mut self, from: Screen) {
        if self.nav_stack.last() != Some(&from) {
            self.nav_stack.push(from);
            if self.nav_stack.len() > 16 {
                self.nav_stack.remove(0);
            }
        }
    }

    fn warm_visible_browse_covers(&mut self) {
        let page_size = self.library_page_size().max(1);
        let start = self.browse_page * page_size;
        let to_warm: Vec<Book> = self
            .browse_books
            .iter()
            .skip(start)
            .take(page_size)
            .cloned()
            .collect();
        for b in &to_warm {
            self.load_cover_for_book(b, 300, 400);
        }
    }

    fn warm_visible_search_covers(&mut self, per_page: usize) {
        let per_page = per_page.max(1);
        let start = self.search_page * per_page;
        let to_warm: Vec<Book> = self
            .search_results
            .iter()
            .skip(start)
            .take(per_page)
            .cloned()
            .collect();
        for b in &to_warm {
            self.load_cover_for_book(b, 300, 400);
        }
    }

    fn detail_filtered_item_count(&self) -> usize {
        match self.detail_filter {
            DetailFilter::All => self.detail_chapters.len(),
            DetailFilter::Unread => self.detail_chapters.iter().filter(|c| !c.read).count(),
            DetailFilter::Cached => self.detail_chapters.iter().filter(|c| c.downloaded).count(),
            DetailFilter::Bookmarks => self.detail_bookmarks.len(),
        }
    }

    fn sync_unified_bookmarks(&mut self) {
        let Some(ref mut session) = self.reader else {
            return;
        };
        let book_bookmarks = self.store.bookmarks(&session.book.id).unwrap_or_default();
        let active_ch_id = session.chapters[session.chapter_idx].id.clone();
        session.bookmarked_pages = book_bookmarks
            .iter()
            .filter(|bm| bm.chapter_id == active_ch_id)
            .map(|bm| bm.page)
            .collect();
        session.bookmarked = session.bookmarked_pages.contains(&(session.page_idx as u32));
        for (idx, item) in session.toc.iter_mut().enumerate() {
            if let Some(ch) = session.chapters.get(idx) {
                item.has_bookmark = book_bookmarks.iter().any(|bm| bm.chapter_id == ch.id);
            }
        }
        let entries: Vec<BookmarkEntry> = book_bookmarks
            .iter()
            .filter_map(|bm| {
                let ch_idx = session.chapters.iter().position(|c| c.id == bm.chapter_id)?;
                let ch = &session.chapters[ch_idx];
                let display_page = if ch.page_count > 0 {
                    (bm.page + 1).min(ch.page_count)
                } else {
                    bm.page + 1
                };
                let location_meta = localization::format(
                    "suite.list.jump_page_fmt",
                    &[("page", display_page.to_string())],
                );
                Some(BookmarkEntry {
                    chapter_index: ch_idx,
                    page_index: bm.page as usize,
                    byte_offset: 0,
                    label: ch.title.clone(),
                    location_meta,
                    deleted: false,
                })
            })
            .collect();
        session.unified.set_bookmarks(entries);
    }

    fn build_reader_app_config(
        &self,
        book: &Book,
        chapter: &Chapter,
        page_count: usize,
        has_next_undownloaded: bool,
    ) -> ReaderAppConfig {
        let source_name = self
            .sources
            .iter()
            .find(|s| s.id == book.source_id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| book.source_id.clone());
        let page_unit = tr("pages_unit");
        let chapter_summary = format!("{} · {}{page_unit}", chapter.title, page_count.max(1));

        ReaderAppConfig {
            search: false,
            script: false,
            source_label: None,
            tabs: vec![
                ReaderAppTab {
                    id: "download".to_owned(),
                    label: tr("download"),
                    icon: IconId::Download,
                    rows: vec![PanelRow::Actions {
                        label: tr("download"),
                        buttons: vec![
                            PanelActionButton::new(
                                tr("reader_tab_this_chapter"),
                                "download_current_chapter",
                            )
                            .with_enabled(!chapter.downloaded),
                            PanelActionButton::new(
                                tr("reader_tab_next_10_chapters"),
                                "download_next_10_chapters",
                            )
                            .with_enabled(has_next_undownloaded),
                        ],
                    }],
                },
                ReaderAppTab {
                    id: "source".to_owned(),
                    label: tr("source"),
                    icon: IconId::Source,
                    rows: vec![
                        PanelRow::Value {
                            label: tr("source"),
                            value: source_name,
                            button: None,
                        },
                        PanelRow::Value {
                            label: tr("reader_tab_this_chapter"),
                            value: chapter_summary,
                            button: Some(PanelActionButton::new(
                                tr("reader_tab_reload"),
                                "reload_chapter",
                            )),
                        },
                    ],
                },
            ],
        }
    }

    fn sync_reader_app_config(&mut self) {
        let Some((book, chapter, page_count, has_next_undownloaded)) =
            self.reader.as_ref().map(|session| {
                let ch = session.chapters[session.chapter_idx].clone();
                let has_next = session
                    .chapters
                    .iter()
                    .skip(session.chapter_idx + 1)
                    .any(|c| !c.downloaded);
                (session.book.clone(), ch, session.pages.len(), has_next)
            })
        else {
            return;
        };
        let app_config =
            self.build_reader_app_config(&book, &chapter, page_count, has_next_undownloaded);
        if let Some(ref mut session) = self.reader {
            session.unified.panel.app_config = app_config;
        }
    }

    fn enqueue_reader_chapter_downloads(&mut self, max_chapters: usize) {
        let Some((book, pending)) = self.reader.as_ref().map(|session| {
            let chapters: Vec<Chapter> = if max_chapters == 1 {
                session
                    .chapters
                    .get(session.chapter_idx)
                    .filter(|c| !c.downloaded)
                    .cloned()
                    .into_iter()
                    .collect()
            } else {
                session
                    .chapters
                    .iter()
                    .skip(session.chapter_idx + 1)
                    .filter(|c| !c.downloaded)
                    .take(max_chapters)
                    .cloned()
                    .collect()
            };
            (session.book.clone(), chapters)
        }) else {
            return;
        };

        if pending.is_empty() {
            self.toast_message = Some(tr("download_complete"));
            return;
        }

        let count = pending.len();
        if let Some(worker) = self.source_worker.as_ref() {
            worker.start_chapter_downloads(book, pending);
        } else {
            for ch in &pending {
                let job = DownloadJob {
                    chapter_id: ch.id.clone(),
                    book_id: book.id.clone(),
                    state: "queued".to_owned(),
                    completed: 0,
                    total: ch.page_count.max(1),
                    error: String::new(),
                };
                let _ = self.store.save_download(&job);
            }
            self.reload_downloads();
        }
        self.toast_message = Some(localization::format(
            "queued_chapters_fmt",
            &[("count", count.to_string())],
        ));
    }

    fn reload_active_reader_chapter(&mut self, ctx: Option<&mut AppContext<Action>>) {
        let Some((book, chapter)) = self
            .reader
            .as_ref()
            .map(|s| (s.book.clone(), s.chapters[s.chapter_idx].clone()))
        else {
            return;
        };
        self.reset_reader_caches();
        if !self.offline
            && !self.demo
            && book.source_id != "local"
            && let Some(ref worker) = self.source_worker
        {
            worker.fetch_chapter_pages(book, chapter);
        } else {
            let _ = self.prepare_current_reader_page_in(ctx);
        }
        self.sync_reader_app_config();
        self.toast_message = Some(tr("reader_chapter_reloaded"));
    }

    fn transition_back_to(&mut self, target: Screen) {
        self.ime.close();
        self.search_input.set_focused(false);
        self.sort_popover_open = false;
        self.shelf_filter_overflow_open = false;
        self.shelf_jump_open = false;
        self.show_tap_zones_dialog = false;
        self.show_clear_cache_dialog = false;
        self.show_exit_dialog = false;

        match target {
            Screen::Library => {
                self.reload_library();
                self.screen = Screen::Library;
            }
            Screen::Browse => {
                self.ensure_sources_loaded();
                self.warm_visible_browse_covers();
                self.screen = Screen::Browse;
            }
            Screen::Sources => {
                self.ensure_sources_loaded();
                self.screen = Screen::Sources;
            }
            Screen::Search => {
                self.ensure_sources_loaded();
                self.screen = Screen::Search;
            }
            Screen::History => {
                self.reload_history();
                self.screen = Screen::History;
            }
            Screen::Downloads => {
                self.reload_downloads();
                self.screen = Screen::Downloads;
            }
            Screen::Tracking => {
                self.screen = Screen::Tracking;
            }
            Screen::Settings => {
                self.ensure_sources_loaded();
                self.reload_downloads();
                self.refresh_cache_stats();
                self.screen = Screen::Settings;
            }
            Screen::Detail { book_id } => {
                if self.detail_book.as_ref().is_some_and(|b| b.id == book_id) {
                    if let Ok(Some(fresh_book)) = self.store.book(&book_id) {
                        self.detail_book = Some(fresh_book);
                    }
                    if let Ok(chapters) = self.store.chapters(&book_id)
                        && !chapters.is_empty()
                    {
                        self.detail_chapters = chapters;
                    }
                    self.detail_bookmarks = self.store.bookmarks(&book_id).unwrap_or_default();
                    self.detail_current_chapter_id = self
                        .store
                        .progress(&book_id)
                        .ok()
                        .flatten()
                        .map(|p| p.chapter_id);
                    self.screen = Screen::Detail { book_id };
                } else {
                    self.open_book_detail_internal(&book_id, false);
                }
            }
            Screen::Reader => {
                self.screen = if self.reader.is_some() {
                    Screen::Reader
                } else {
                    Screen::Library
                };
            }
        }
    }

    fn open_source_catalog(&mut self, source_id: &str) {
        self.active_source_id = Some(source_id.to_owned());
        self.active_source_filters.clear();
        self.selected_filter_idx = None;
        self.browse_page = 0;
        self.browse_loading = false;

        if self.demo {
            self.browse_books =
                demo::catalog(&self.store, &self.data_dir, self.device.is_scribe())
                    .unwrap_or_default();
        } else {
            self.browse_books = self.store.books_for_source(source_id).unwrap_or_default();
            if !self.offline
                && let Some(ref worker) = self.source_worker
            {
                self.browse_loading = true;
                worker.fetch_browse_catalog(source_id.to_owned(), 1, "popular".to_owned());
                worker.fetch_source_filters(source_id.to_owned());
            }
        }

        self.warm_visible_browse_covers();
    }

    fn execute_search(&mut self) {
        let query = self.search_input.text().trim().to_owned();
        self.search_page = 0;
        self.search_jump_open = false;
        self.search_jump_group = 0;
        self.search_loading = false;
        if query.is_empty() {
            self.search_results.clear();
            return;
        }
        self.recent_queries.retain(|q| q != &query);
        self.recent_queries.insert(0, query.clone());
        self.recent_queries.truncate(8);

        let q_lower = query.to_ascii_lowercase();
        let mut results: Vec<Book> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        // 1. Immediate local SQLite search (non-blocking).
        for book in self.store.books().unwrap_or_default() {
            if book.title.to_ascii_lowercase().contains(&q_lower)
                || book.author.to_ascii_lowercase().contains(&q_lower)
                || book.title.contains(&query)
                || book.author.contains(&query)
            {
                if seen.insert(book.id.clone()) {
                    results.push(book);
                }
            }
        }

        // 2. Demo search catalog when in demo mode; otherwise dispatch online
        // WASM/HTTP source search to the background `SourceWorker`.
        if self.demo {
            if let Ok(groups) = demo::search(&self.store, &self.data_dir, &query) {
                for group in groups {
                    for book in group.books {
                        if seen.insert(book.id.clone()) {
                            results.push(book);
                        }
                    }
                }
            }
        } else if !self.offline
            && let Some(ref worker) = self.source_worker
        {
            self.search_loading = true;
            worker.fetch_search(query);
        }

        self.search_results = results;
        let to_warm: Vec<Book> = self.search_results.iter().take(6).cloned().collect();
        for b in &to_warm {
            self.load_cover_for_book(b, 300, 400);
        }
    }

    pub fn open_book_detail(&mut self, book_id: &str) {
        self.open_book_detail_internal(book_id, true);
    }

    fn open_book_detail_internal(&mut self, book_id: &str, push_history: bool) {
        let book = self
            .store
            .book(book_id)
            .ok()
            .flatten()
            .or_else(|| self.browse_books.iter().find(|b| b.id == book_id).cloned())
            .or_else(|| self.search_results.iter().find(|b| b.id == book_id).cloned());
        if let Some(book) = book {
            let _ = self.store.upsert_book(&book);
            let mut chapters = self.store.chapters(&book.id).unwrap_or_default();
            // `Store::chapters` queries `ORDER BY number DESC`; sort ascending
            // so `detail_sort_asc = true` ("正序") genuinely orders `1..=N` and
            // `initial_ch_page` lands on the page containing `current_ch_id`.
            chapters.sort_by(|a, b| a.number.total_cmp(&b.number).then_with(|| a.id.cmp(&b.id)));
            let bookmarks = self.store.bookmarks(&book.id).unwrap_or_default();
            let current_ch_id = self
                .store
                .progress(&book.id)
                .ok()
                .flatten()
                .map(|p| p.chapter_id);
            self.detail_loading = false;
            if chapters.is_empty()
                && !self.offline
                && !self.demo
                && book.source_id != "local"
                && let Some(ref worker) = self.source_worker
            {
                self.detail_loading = true;
                worker.fetch_book_chapters(book.clone());
            }
            self.load_cover_for_book(&book, 400, 560);
            let target = Screen::Detail {
                book_id: book.id.clone(),
            };
            if push_history && self.screen != target {
                let prev = self.screen.clone();
                self.push_nav_history(prev);
            }
            self.ime.close();
            self.search_input.set_focused(false);
            let resolved_current_id = current_ch_id
                .filter(|cid| chapters.iter().any(|c| c.id == *cid))
                .or_else(|| {
                    if chapters.iter().any(|c| c.read) {
                        chapters
                            .iter()
                            .find(|c| !c.read)
                            .or_else(|| chapters.last())
                            .map(|c| c.id.clone())
                    } else {
                        None
                    }
                });
            let per_page = if self.device.is_scribe() { 48 } else { 24 };
            let initial_ch_page = resolved_current_id
                .as_deref()
                .and_then(|cid| chapters.iter().position(|c| c.id == cid))
                .map_or(0, |pos| pos / per_page);
            self.detail_book = Some(book);
            self.detail_chapters = chapters;
            self.detail_bookmarks = bookmarks;
            self.detail_current_chapter_id = resolved_current_id;
            self.detail_filter = DetailFilter::All;
            self.detail_sort_asc = true;
            self.detail_synopsis_open = false;
            self.detail_chapter_page = initial_ch_page;
            self.detail_jump_open = false;
            self.detail_jump_group = 0;
            self.screen = target;
        }
    }

    pub fn open_reader(
        &mut self,
        book_id: &str,
        chapter_id: Option<&str>,
        page: Option<usize>,
    ) {
        self.open_reader_in(book_id, chapter_id, page, None);
    }

    fn open_reader_in(
        &mut self,
        book_id: &str,
        chapter_id: Option<&str>,
        page: Option<usize>,
        ctx: Option<&mut AppContext<Action>>,
    ) {
        let book = self
            .store
            .book(book_id)
            .ok()
            .flatten()
            .or_else(|| {
                self.detail_book
                    .as_ref()
                    .filter(|b| b.id == book_id)
                    .cloned()
            })
            .or_else(|| self.browse_books.iter().find(|b| b.id == book_id).cloned())
            .or_else(|| self.search_results.iter().find(|b| b.id == book_id).cloned())
            .or_else(|| self.library_books.first().cloned());
        let Some(book) = book else {
            self.toast_message = Some(tr("chapters_empty"));
            return;
        };
        let _ = self.store.upsert_book(&book);

        let mut chapters = self.store.chapters(&book.id).unwrap_or_default();
        let has_real_chapters = !chapters.is_empty();
        if chapters.is_empty() {
            chapters.push(Chapter {
                id: format!("{}::ch-1", book.id),
                book_id: book.id.clone(),
                source_id: book.source_id.clone(),
                remote_id: "ch-1".to_owned(),
                number: 1.0,
                title: format!("{}1{}", tr("chapter_prefix"), tr("chapter_suffix")),
                date: String::new(),
                page_count: 8,
                downloaded: false,
                read: false,
            });
        }

        let saved_progress = self.store.progress(&book.id).ok().flatten();
        let chapter_idx = if let Some(cid) = chapter_id {
            chapters.iter().position(|c| c.id == cid).unwrap_or(0)
        } else if let Some(ref prog) = saved_progress {
            chapters
                .iter()
                .position(|c| c.id == prog.chapter_id)
                .unwrap_or(0)
        } else {
            0
        };

        let active_chapter = chapters[chapter_idx].clone();
        if self.demo {
            let _ = demo::ensure_demo_pages_seeded(&self.store, &self.data_dir, &active_chapter.id);
        }
        let mut pages = self.store.pages(&active_chapter.id).unwrap_or_default();
        let needs_remote_pages =
            pages.is_empty() && !self.offline && !self.demo && book.source_id != "local";
        if pages.is_empty() {
            let count = active_chapter.page_count.max(8) as usize;
            pages = (0..count).map(|_| Page::default()).collect();
        }
        if !has_real_chapters
            && !self.offline
            && !self.demo
            && book.source_id != "local"
            && let Some(ref worker) = self.source_worker
        {
            // Local catalog is missing (e.g. opened reader directly before visiting
            // manga detail). Fetch the real chapter list first so `BookChaptersLoaded`
            // reloads the reader with real chapter IDs instead of querying `"ch-1"`.
            worker.fetch_book_chapters(book.clone());
        } else if needs_remote_pages
            && let Some(ref worker) = self.source_worker
        {
            worker.fetch_chapter_pages(book.clone(), active_chapter.clone());
        }

        let initial_page = page
            .or_else(|| {
                saved_progress
                    .as_ref()
                    .filter(|p| p.chapter_id == active_chapter.id)
                    .map(|p| p.page as usize)
            })
            .unwrap_or(0)
            .min(pages.len().saturating_sub(1));

        let book_bookmarks = self.store.bookmarks(&book.id).unwrap_or_default();
        let bookmarked_pages: HashSet<u32> = book_bookmarks
            .iter()
            .filter(|bm| bm.chapter_id == active_chapter.id)
            .map(|bm| bm.page)
            .collect();
        let bookmarked = bookmarked_pages.contains(&(initial_page as u32));

        let (canvas_w, canvas_h) = self.canvas_dimensions();
        let mode = self.reading_mode();
        let mut controller = ComicReaderController::new(mode, canvas_w, canvas_h);
        controller.set_tap_zone_preset(self.tap_zone_preset);
        let default_dims: Vec<(u32, u32)> = vec![(canvas_w, canvas_h); pages.len()];
        controller.set_spread_options(
            SpreadOptions {
                cover_alone: self.prefs.cover_alone,
                rtl: self.comic_rtl,
                wide_aspect_threshold: 1.15,
            },
            &default_dims,
        );
        controller.set_page_index(initial_page);

        self.ensure_sources_loaded();

        let decoder = Arc::new(AidokuChapterDecoder::new(
            self.data_dir.clone(),
            pages.clone(),
            canvas_w,
            canvas_h,
        ));
        let prefetch_cfg = self.build_prefetch_config();
        let prefetch = ComicPrefetchPipeline::new(Arc::clone(&decoder), prefetch_cfg);

        // Initialize unified `kindle-reader-kit` controller with `ControlProfile::Comic`
        // and the Aidoku 5-tab comic profile (TOC · Display · Comic · Download · Source).
        let mut unified = ReaderController::new(
            book.id.clone(),
            book.title.clone(),
            ControlProfile::Comic(self.comic_control_state_from_prefs()),
            Instant::now(),
        );
        unified.set_chapter_info(
            chapter_idx,
            chapters.len(),
            active_chapter.title.clone(),
            initial_page,
            pages.len(),
        );
        unified.set_tap_zone_preset(self.tap_zone_preset);
        unified.panel.display.dark_mode = self.prefs.night_mode;
        unified.panel.display.set_brightness(self.prefs.brightness);
        unified.panel.display.set_warmth(self.prefs.warmth);
        unified.panel.display.supports_frontlight = self.device.has_frontlight();
        unified.panel.display.supports_warmth = self.device.has_warmth();
        unified.panel.display.refresh_preset = self.refresh_preset;
        unified.panel.display.full_refresh_every = self.full_refresh_every;
        unified.panel.display.rotation = if self.portrait_rotated_180 {
            Rotation::Deg180
        } else {
            Rotation::from_degrees(self.fb_spec.rotation)
        };
        let has_next_undownloaded = chapters
            .iter()
            .skip(chapter_idx + 1)
            .any(|c| !c.downloaded);
        unified.panel.app_config = self.build_reader_app_config(
            &book,
            &active_chapter,
            pages.len(),
            has_next_undownloaded,
        );
        let drawer_per_page = if self.device.is_scribe() { 16 } else { 12 };
        unified.panel.toc_page = chapter_idx / drawer_per_page;

        let page_unit = tr("pages_unit");
        let toc: Vec<TocItem> = chapters
            .iter()
            .enumerate()
            .map(|(idx, ch)| {
                let mut item = TocItem::new(idx, ch.title.clone())
                    .with_meta(format!("{}{page_unit}", ch.page_count.max(1)));
                item.is_read = ch.read;
                item.has_bookmark = book_bookmarks.iter().any(|bm| bm.chapter_id == ch.id);
                item
            })
            .collect();

        if self.screen != Screen::Reader {
            let prev = self.screen.clone();
            self.push_nav_history(prev);
        }
        self.ime.close();
        self.search_input.set_focused(false);
        self.reader = Some(ReaderSession {
            book,
            chapters,
            chapter_idx,
            pages,
            page_idx: initial_page,
            bookmarked,
            bookmarked_pages,
            controller,
            unified,
            toc,
            scene: None,
            sharpen: 0.0,
            decoder,
            prefetch,
            current_image: None,
            current_prepared: None,
        });
        self.sync_unified_bookmarks();
        self.reader_chrome_visible = false;
        self.reader_panel = None;
        self.reader_chapter_page = 0;
        self.screen = Screen::Reader;
        let _ = self.prepare_current_reader_page_in(ctx);
        self.persist_reader_progress();
    }

    /// Drive `ComicPrefetchPipeline` (`current > +1 > +2 > -1`) for the active
    /// page and project it into the active [`ReadingMode`] / [`ZoomPanState`].
    pub fn prepare_current_reader_page(&mut self) {
        let _ = self.prepare_current_reader_page_in(None);
    }

    /// Returns `true` when the active page was ready immediately (or running in
    /// proxy-less headless mode), and `false` when a live UI loop is attached and
    /// a non-blocking poll timer was scheduled while background decoding finishes.
    fn prepare_current_reader_page_in(&mut self, ctx: Option<&mut AppContext<Action>>) -> bool {
        let Some(session) = self.reader.as_ref() else {
            return true;
        };
        let page_idx = session.page_idx;
        let total_pages = session.pages.len().max(1);
        let chapter_id = session.chapters[session.chapter_idx].id.clone();
        let has_live_loop = self.source_worker.is_some();

        // Schedule asynchronous remote fetch for any uncached online pages
        // in the read-ahead window (never blocking the UI thread).
        if !self.offline
            && !self.demo
            && let Some(ref worker) = self.source_worker
        {
            for target_idx in [
                Some(page_idx),
                (page_idx + 1 < total_pages).then_some(page_idx + 1),
                (page_idx + 2 < total_pages).then_some(page_idx + 2),
            ]
            .into_iter()
            .flatten()
            {
                if let Some(p) = session.pages.get(target_idx)
                    && p.local_path.is_none()
                    && !p.url.is_empty()
                {
                    worker.fetch_remote_page(
                        session.book.source_id.clone(),
                        chapter_id.clone(),
                        target_idx,
                        p.clone(),
                    );
                }
            }
        }

        // Check if `ComicPrefetchPipeline` already has the current page warm in RAM!
        let warm = session.prefetch.get_cached(page_idx);
        self.last_page_turn_warm_hit = warm.is_some();

        // Re-target background prefetch window: current > +1 > +2 > -1.
        session.prefetch.set_current_page(page_idx, total_pages);

        // When a live UI event loop (`SourceWorker` / `AppProxy`) is attached,
        // never block the UI thread for 2 seconds on a cold turn: give a short
        // 25ms warm-hit grace window and poll asynchronously if still decoding.
        // Preserve the deterministic 2s wait for proxy-less headless tests & benches.
        let wait_budget = if has_live_loop {
            LIVE_COLD_PAGE_WAIT
        } else {
            Duration::from_secs(2)
        };
        let prepared = warm.or_else(|| session.prefetch.wait_for_page(page_idx, wait_budget));

        if let Some(prep) = prepared {
            self.apply_prepared_page_and_render(prep, total_pages);
            if let Some(ctx) = ctx {
                if has_live_loop && self.double_spread_companion_missing() {
                    ctx.schedule_timer(
                        READER_COLD_PAGE_POLL_TIMER_ID,
                        COLD_PAGE_POLL_INTERVAL,
                        Action::PollReaderPageReady {
                            chapter_id,
                            page_idx,
                            attempt: 1,
                        },
                    );
                } else {
                    ctx.cancel_timer(READER_COLD_PAGE_POLL_TIMER_ID);
                }
            }
            return true;
        }

        if has_live_loop {
            let needs_placeholder = self.reader.as_ref().is_some_and(|s| {
                s.current_image.is_none()
                    || s.pages
                        .get(page_idx)
                        .is_some_and(|p| p.local_path.is_none() && !p.url.is_empty())
            });
            if let Some(session) = self.reader.as_mut() {
                session.current_prepared = None;
                let ch_title = session.chapters[session.chapter_idx].title.clone();
                session.unified.set_chapter_info(
                    session.chapter_idx,
                    session.chapters.len(),
                    ch_title,
                    session.page_idx,
                    session.pages.len(),
                );
            }
            if needs_placeholder {
                self.render_placeholder_reader_page(total_pages);
            }
            if let Some(ctx) = ctx {
                ctx.schedule_timer(
                    READER_COLD_PAGE_POLL_TIMER_ID,
                    COLD_PAGE_POLL_INTERVAL,
                    Action::PollReaderPageReady {
                        chapter_id,
                        page_idx,
                        attempt: 1,
                    },
                );
            }
            return false;
        }

        self.render_placeholder_reader_page(total_pages);
        true
    }

    fn apply_prepared_page_and_render(
        &mut self,
        prep: Arc<PreparedComicPage>,
        total_pages: usize,
    ) {
        let fb_spec = self.fb_spec;
        let dither = self.spatial_dither();
        let dark_mode = self.prefs.night_mode;
        let gen_id = self.images.alloc_generation();
        let mode = self
            .reader
            .as_ref()
            .map_or(ReadingMode::RightToLeft, |s| s.controller.mode());
        let rtl = self.comic_rtl;
        let (canvas_w, _) = self.canvas_dimensions();

        if let Some(session) = self.reader.as_mut() {
            let page_idx = session.page_idx;
            let scaled_h = if prep.source_width > 0 {
                ((prep.source_height as f64) * (canvas_w as f64) / (prep.source_width as f64))
                    .round()
                    .max(1.0) as u32
            } else {
                prep.display_height
            };
            if session.current_prepared.as_ref().map(|p| p.page_index) != Some(page_idx) {
                session.controller.vertical.reset_for_strip(scaled_h, false);
                if mode == ReadingMode::PanelSplit
                    && let Some(ref gray) = prep.canonical_gray
                {
                    session.controller.panels.load_from_gray(
                        gray,
                        prep.display_width,
                        prep.display_height,
                        rtl,
                        false,
                    );
                }
            }
            session.current_prepared = Some(prep);
        }

        let img = self.render_active_reader_view(fb_spec, dither, dark_mode, gen_id, total_pages);
        if let Some(session) = self.reader.as_mut() {
            session.scene = Some(PageScene::FullBleedRaster(img.clone()));
            session.current_image = Some(img);
            let ch_title = session.chapters[session.chapter_idx].title.clone();
            session.unified.set_chapter_info(
                session.chapter_idx,
                session.chapters.len(),
                ch_title,
                session.page_idx,
                session.pages.len(),
            );
        }
    }

    fn render_placeholder_reader_page(&mut self, total_pages: usize) {
        let fb_spec = self.fb_spec;
        let dither = self.spatial_dither();
        let dark_mode = self.prefs.night_mode;
        let gen_id = self.images.alloc_generation();
        if let Some(session) = self.reader.as_mut() {
            session.current_prepared = None;
        }
        let img = self.render_active_reader_view(fb_spec, dither, dark_mode, gen_id, total_pages);
        if let Some(session) = self.reader.as_mut() {
            session.scene = Some(PageScene::FullBleedRaster(img.clone()));
            session.current_image = Some(img);
            let ch_title = session.chapters[session.chapter_idx].title.clone();
            session.unified.set_chapter_info(
                session.chapter_idx,
                session.chapters.len(),
                ch_title,
                session.page_idx,
                session.pages.len(),
            );
        }
    }

    fn double_spread_companion_missing(&self) -> bool {
        let Some(session) = self.reader.as_ref() else {
            return false;
        };
        if session.controller.mode() != ReadingMode::DoubleSpread {
            return false;
        }
        if let Some(SpreadPair::Pair { left, right, .. }) = session.controller.current_spread() {
            return session.prefetch.get_cached(left).is_none()
                || session.prefetch.get_cached(right).is_none();
        }
        false
    }

    fn render_active_reader_view(
        &mut self,
        fb_spec: FrameRenderSpec,
        dither: SpatialDither,
        dark_mode: bool,
        gen_id: u64,
        total_pages: usize,
    ) -> GrayImageRef {
        let fit_mode = match self.reader_fit() {
            ReaderFit::Width => ComicFitMode::FitWidth.to_imaging_fit_mode(),
            ReaderFit::Height => ComicFitMode::Cover.to_imaging_fit_mode(),
            ReaderFit::Page | ReaderFit::Original => ComicFitMode::WholePage.to_imaging_fit_mode(),
        };
        let rtl = self.comic_rtl;
        let Some(session) = self.reader.as_mut() else {
            return make_synthetic_manga_page(0, total_pages, fb_spec, dither, gen_id);
        };
        let Some(prepared) = session.current_prepared.clone() else {
            return make_synthetic_manga_page(session.page_idx, total_pages, fb_spec, dither, gen_id);
        };
        let page_idx = session.page_idx;
        let companion_wait = if self.source_worker.is_some() {
            LIVE_SPREAD_COMPANION_WAIT
        } else {
            Duration::from_millis(500)
        };
        let viewport_opts = ComicViewportOptions {
            render: ComicRenderOptions {
                dark_mode,
                contrast: self.prefs.contrast.clamp(i32::from(i8::MIN), i32::from(i8::MAX)) as i8,
                sharpen: session.sharpen,
                dither,
                fit_mode,
                spread_gutter_px: 8,
            },
            prepared_includes_adjustments: false,
            split_wide_single: self.prefs.split_wide,
        };
        let prefetch = &session.prefetch;
        let prepared_ref = &prepared;

        match compose_comic_viewport(
            &mut session.controller,
            page_idx,
            total_pages,
            rtl,
            fb_spec,
            viewport_opts,
            gen_id,
            |idx| {
                if idx == prepared_ref.page_index {
                    Some(Arc::clone(prepared_ref))
                } else {
                    prefetch
                        .get_cached(idx)
                        .or_else(|| prefetch.wait_for_page(idx, companion_wait))
                }
            },
            |idx| {
                let p = if idx == prepared_ref.page_index {
                    Some(Arc::clone(prepared_ref))
                } else {
                    prefetch.get_cached(idx)
                }?;
                let gray = p.canonical_gray.as_ref()?;
                Some((Arc::clone(gray), p.display_width, p.display_height))
            },
        ) {
            ComicViewportOutcome::Ready(frame) => frame.image,
            ComicViewportOutcome::Pending => {
                pack_prepared_page_to_fb(&prepared, fb_spec, dark_mode, gen_id)
            }
        }
    }

    fn apply_comic_action(&mut self, action: ComicAction, ctx: &mut AppContext<Action>) {
        match action {
            ComicAction::None => {}
            ComicAction::ToggleMenu => {
                self.reader_panel = None;
                self.reader_chrome_visible = !self.reader_chrome_visible;
                if let Some(ref mut session) = self.reader {
                    session.unified.set_chrome_visible(self.reader_chrome_visible);
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            ComicAction::PageChanged { page_index, intent } => {
                if let Some(ref mut session) = self.reader {
                    session.page_idx = page_index;
                    session.bookmarked = session.bookmarked_pages.contains(&(page_index as u32));
                    session.unified.set_chrome_visible(false);
                }
                self.reader_chrome_visible = false;
                self.reader_panel = None;
                let ready = self.prepare_current_reader_page_in(Some(ctx));
                self.progress_dirty = true;
                let remote_placeholder = !ready
                    && self.reader.as_ref().is_some_and(|s| {
                        s.pages
                            .get(s.page_idx)
                            .is_some_and(|p| p.local_path.is_none() && !p.url.is_empty())
                    });
                if ready || remote_placeholder {
                    ctx.request_refresh(intent);
                }
            }
            ComicAction::SpreadChanged { spread, intent, .. } => {
                let page_index = spread.primary_page();
                if let Some(ref mut session) = self.reader {
                    session.page_idx = page_index;
                    session.bookmarked = session.bookmarked_pages.contains(&(page_index as u32));
                    session.unified.set_chrome_visible(false);
                }
                self.reader_chrome_visible = false;
                self.reader_panel = None;
                let ready = self.prepare_current_reader_page_in(Some(ctx));
                self.progress_dirty = true;
                let remote_placeholder = !ready
                    && self.reader.as_ref().is_some_and(|s| {
                        s.pages
                            .get(s.page_idx)
                            .is_some_and(|p| p.local_path.is_none() && !p.url.is_empty())
                    });
                if ready || remote_placeholder {
                    ctx.request_refresh(intent);
                }
            }
            ComicAction::VerticalScrolled { intent, .. }
            | ComicAction::PanelChanged { intent, .. }
            | ComicAction::Panned { intent } => {
                self.reader_chrome_visible = false;
                self.reader_panel = None;
                if let Some(ref mut session) = self.reader {
                    session.unified.set_chrome_visible(false);
                }
                let fb_spec = self.fb_spec;
                let dither = self.spatial_dither();
                let dark = self.prefs.night_mode;
                let gen_id = self.images.alloc_generation();
                let total = self.reader.as_ref().map_or(1, |s| s.pages.len().max(1));
                let img = self.render_active_reader_view(fb_spec, dither, dark, gen_id, total);
                if let Some(ref mut session) = self.reader {
                    session.scene = Some(PageScene::FullBleedRaster(img.clone()));
                    session.current_image = Some(img);
                }
                ctx.request_refresh(intent);
            }
            ComicAction::NeedNextChapter => {
                if let Some(session) = self.reader.as_ref() {
                    if session.chapter_idx + 1 < session.chapters.len() {
                        let next_ch = session.chapters[session.chapter_idx + 1].id.clone();
                        let book_id = session.book.id.clone();
                        self.open_reader_in(&book_id, Some(&next_ch), Some(0), Some(ctx));
                        ctx.request_refresh(RefreshIntent::PageTurn { swipe: None });
                    } else {
                        self.toast_message = Some(tr("last_chapter"));
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    }
                }
            }
            ComicAction::NeedPreviousChapter => {
                if let Some(session) = self.reader.as_ref() {
                    if session.chapter_idx > 0 {
                        let prev_ch = session.chapters[session.chapter_idx - 1].id.clone();
                        let book_id = session.book.id.clone();
                        self.open_reader_in(&book_id, Some(&prev_ch), Some(0), Some(ctx));
                        ctx.request_refresh(RefreshIntent::PageTurn { swipe: None });
                    } else {
                        self.toast_message = Some(tr("first_chapter"));
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    }
                }
            }
        }
    }

    /// Process a unified [`kindle_reader_kit::ReaderAction`] against the active
    /// [`ReaderController`] and project changes into `AidokuEinkApp` preferences,
    /// `ComicReaderController`, `SourceWorker`, and hardware controls.
    pub fn handle_reader_action(&mut self, action: ReaderAction, ctx: &mut AppContext<Action>) {
        // Intercept actions that require host-level page-turn / DB side effects.
        match action {
            ReaderAction::ToggleBookmark => {
                ctx.dispatch(Action::ToggleBookmark);
                return;
            }
            ReaderAction::PrevPage => {
                ctx.dispatch(Action::ReaderPrevPage { swipe: None });
                return;
            }
            ReaderAction::NextPage => {
                ctx.dispatch(Action::ReaderNextPage { swipe: None });
                return;
            }
            _ => {}
        }

        let Some(res) = (if let Some(ref mut session) = self.reader {
            let scene_clone = session.scene.clone();
            Some(
                session
                    .unified
                    .apply_action(action.clone(), scene_clone.as_ref(), Instant::now()),
            )
        } else {
            None
        }) else {
            return;
        };

        // Persist any C8 soft-deleted bookmarks finalized when leaving Bookmarks / closing drawer.
        if !res.committed_deleted_bookmarks.is_empty() {
            let mut affected_book_id: Option<String> = None;
            if let Some(ref mut session) = self.reader {
                for entry in &res.committed_deleted_bookmarks {
                    if let Some(ch) = session.chapters.get(entry.chapter_index) {
                        let bm = Bookmark {
                            book_id: session.book.id.clone(),
                            chapter_id: ch.id.clone(),
                            page: entry.page_index as u32,
                            created_at: 0,
                        };
                        let _ = self.store.toggle_bookmark(&bm);
                        if entry.chapter_index == session.chapter_idx {
                            session.bookmarked_pages.remove(&bm.page);
                            session.bookmarked =
                                session.bookmarked_pages.contains(&(session.page_idx as u32));
                        }
                        affected_book_id = Some(session.book.id.clone());
                    }
                }
            }
            if let Some(book_id) = affected_book_id
                && self.detail_book.as_ref().is_some_and(|b| b.id == book_id)
            {
                self.detail_bookmarks = self.store.bookmarks(&book_id).unwrap_or_default();
            }
        }

        // Keep legacy `reader_chrome_visible` / `reader_panel` fields synchronized.
        if let Some(ref session) = self.reader {
            self.reader_chrome_visible = session.unified.is_any_menu_open();
            self.reader_panel = if session.unified.panel.drawer.is_open() {
                Some(ReaderSubPanel::Chapters)
            } else {
                match session.unified.panel.active_tab {
                    ReaderPanelTab::None => None,
                    ReaderPanelTab::Display => Some(ReaderSubPanel::Frontlight),
                    ReaderPanelTab::ModeSettings => Some(ReaderSubPanel::Settings),
                    ReaderPanelTab::App(_) => None,
                }
            };
        }

        // Apply display / hardware deltas emitted by `ReaderController::apply_action`.
        let delta = res.display_delta;
        if delta.full_refresh_requested {
            self.reader_chrome_visible = false;
            self.reader_panel = None;
            ctx.request_refresh(RefreshIntent::CleanFlash);
            return;
        }
        if delta.dark_mode.is_some() {
            ctx.dispatch(Action::ToggleDarkMode);
            return;
        }
        if let (Some(b), Some(w)) = (delta.frontlight_brightness, delta.frontlight_warmth) {
            ctx.dispatch(Action::ApplyFrontlightPreset(b, w));
            return;
        }
        if let Some(b) = delta.frontlight_brightness {
            ctx.dispatch(Action::SetBrightness(b));
            return;
        }
        if let Some(w) = delta.frontlight_warmth {
            ctx.dispatch(Action::SetWarmth(w));
            return;
        }
        if let Some(preset) = delta.refresh_preset {
            ctx.dispatch(Action::SetRefreshPreset(preset));
            return;
        }
        if let Some(every) = delta.full_refresh_every {
            ctx.dispatch(Action::SetFullRefreshEvery(every));
            return;
        }
        if res.comic_zoom_reset {
            ctx.dispatch(Action::ZoomReset);
            return;
        }

        // Handle comic profile mutations emitted by `ReaderControlPanel`.
        match action {
            ReaderAction::ToggleRotate180 => {
                self.portrait_rotated_180 = !self.portrait_rotated_180;
                self.sync_unified_reader_display();
                ctx.request_refresh(RefreshIntent::CleanFlash);
                return;
            }
            ReaderAction::SetComicLayout(layout) => {
                let mode = match layout {
                    ComicLayoutMode::VerticalStrip => ReadingMode::VerticalStrip,
                    ComicLayoutMode::PanelSplit => ReadingMode::PanelSplit,
                    ComicLayoutMode::Single => {
                        if self.comic_rtl {
                            ReadingMode::RightToLeft
                        } else {
                            ReadingMode::LeftToRight
                        }
                    }
                };
                ctx.dispatch(Action::SetReadingMode(mode));
                return;
            }
            ReaderAction::SetComicDirection(dir) => {
                let rtl = matches!(dir, ComicDirection::Rtl);
                self.comic_rtl = rtl;
                let current_mode = self
                    .reader
                    .as_ref()
                    .map_or_else(|| self.reading_mode(), |s| s.controller.mode());
                match current_mode {
                    ReadingMode::PanelSplit | ReadingMode::DoubleSpread => {
                        let (cw, ch) = self.canvas_dimensions();
                        if let Some(ref mut session) = self.reader {
                            let dims = vec![(cw, ch); session.pages.len()];
                            let mut opts = session.controller.spread_options();
                            opts.rtl = rtl;
                            session.controller.set_spread_options(opts, &dims);
                            if current_mode == ReadingMode::PanelSplit
                                && let Some(ref prep) = session.current_prepared
                                && let Some(ref gray) = prep.canonical_gray
                            {
                                session.controller.panels.load_from_gray(
                                    gray,
                                    prep.display_width,
                                    prep.display_height,
                                    rtl,
                                    false,
                                );
                            }
                        }
                        self.sync_unified_reader_display();
                        let _ = self.prepare_current_reader_page_in(Some(ctx));
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    }
                    ReadingMode::VerticalStrip => {
                        self.sync_unified_reader_display();
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    }
                    ReadingMode::RightToLeft | ReadingMode::LeftToRight => {
                        let mode = if rtl {
                            ReadingMode::RightToLeft
                        } else {
                            ReadingMode::LeftToRight
                        };
                        ctx.dispatch(Action::SetReadingMode(mode));
                    }
                }
                return;
            }
            ReaderAction::SetComicFit(fit_mode) => {
                let fit = match fit_mode {
                    ComicFitMode::WholePage => ReaderFit::Page,
                    ComicFitMode::FitWidth => ReaderFit::Width,
                    ComicFitMode::Cover => ReaderFit::Height,
                };
                ctx.dispatch(Action::SetReaderFit(fit));
                return;
            }
            ReaderAction::ToggleSmartCrop => {
                ctx.dispatch(Action::ToggleCropBorders);
                return;
            }
            ReaderAction::ToggleComicSplitWide => {
                ctx.dispatch(Action::ToggleSplitWide);
                return;
            }
            ReaderAction::SetComicContrast(val) => {
                self.prefs.contrast = val.clamp(-100, 100);
                self.save_preferences();
                let _ = self.prepare_current_reader_page_in(Some(ctx));
            }
            ReaderAction::SetComicSharpenPercent(pct) => {
                if let Some(ref mut session) = self.reader {
                    session.sharpen = (f32::from(pct) / 100.0).clamp(0.0, 2.0);
                }
                let _ = self.prepare_current_reader_page_in(Some(ctx));
            }
            ReaderAction::SetComicDither(dither) => {
                ctx.dispatch(Action::SetSpatialDither(dither));
                return;
            }
            _ => {}
        }

        // Handle navigation emitted by `ReaderController`.
        if let Some(nav) = res.navigation {
            match nav {
                NavigationRequest::ExitReader => {
                    ctx.dispatch(Action::CloseReader);
                    return;
                }
                NavigationRequest::LoadChapter {
                    chapter_index,
                    start_at_end,
                } => {
                    if let Some(session) = self.reader.as_ref()
                        && let Some(ch) = session.chapters.get(chapter_index)
                    {
                        let book_id = session.book.id.clone();
                        let ch_id = ch.id.clone();
                        let start_page = if start_at_end {
                            ch.page_count.saturating_sub(1) as usize
                        } else {
                            0
                        };
                        self.open_reader_in(&book_id, Some(&ch_id), Some(start_page), Some(ctx));
                    }
                }
                NavigationRequest::JumpToBookmark(bm) => {
                    if let Some(session) = self.reader.as_ref()
                        && let Some(ch) = session.chapters.get(bm.chapter_index)
                    {
                        let book_id = session.book.id.clone();
                        let ch_id = ch.id.clone();
                        self.open_reader_in(&book_id, Some(&ch_id), Some(bm.page_index), Some(ctx));
                    }
                }
                NavigationRequest::ScrubToPercent(_) => {
                    if let Some(ref mut session) = self.reader {
                        let target = session.unified.page_index();
                        session.page_idx = target.min(session.pages.len().saturating_sub(1));
                        session.controller.set_page_index(session.page_idx);
                        session.bookmarked =
                            session.bookmarked_pages.contains(&(session.page_idx as u32));
                    }
                    let _ = self.prepare_current_reader_page_in(Some(ctx));
                    self.progress_dirty = true;
                }
            }
        } else if res.page_changed {
            // Sync comic chapter strip `ScrubComicPage` / `ReturnFromComicJump` into active raster.
            if let Some(ref mut session) = self.reader {
                let target = session.unified.page_index();
                session.page_idx = target.min(session.pages.len().saturating_sub(1));
                session.controller.set_page_index(session.page_idx);
                session.bookmarked =
                    session.bookmarked_pages.contains(&(session.page_idx as u32));
            }
            let _ = self.prepare_current_reader_page_in(Some(ctx));
            self.progress_dirty = true;
        }

        // Handle optional app actions dispatched from `ReaderAction::AppAction`.
        if let Some(ext_id) = res.extension_triggered {
            match ext_id.as_str() {
                "download_current_chapter" => {
                    self.enqueue_reader_chapter_downloads(1);
                    ctx.request_refresh(RefreshIntent::UiNormal);
                    return;
                }
                "download_next_10_chapters" => {
                    self.enqueue_reader_chapter_downloads(10);
                    ctx.request_refresh(RefreshIntent::UiNormal);
                    return;
                }
                "reload_chapter" => {
                    self.reload_active_reader_chapter(Some(ctx));
                    ctx.request_refresh(RefreshIntent::UiNormal);
                    return;
                }
                "tracking" => {
                    ctx.dispatch(Action::ToggleTrackingAutoSync);
                    return;
                }
                _ => {}
            }
        }

        ctx.request_refresh(res.refresh_intent);
    }

    fn persist_reader_progress(&mut self) {
        if self.prefs.incognito {
            return;
        }
        let Some(session) = self.reader.as_ref() else {
            return;
        };
        let chapter = &session.chapters[session.chapter_idx];
        let total = session.pages.len().max(1) as u32;
        let now = unix_now_secs();
        let completed = (session.page_idx as u32 + 1) >= total;
        let progress = Progress {
            book_id: session.book.id.clone(),
            chapter_id: chapter.id.clone(),
            page: session.page_idx as u32,
            total,
            updated_at: now,
            completed,
        };
        let _ = self.store.save_progress(&progress);
        let _ = self.store.record_book_open(&session.book.id, now);
    }

    pub fn flush_reading_progress(&mut self) {
        if self.progress_dirty {
            self.progress_dirty = false;
            self.persist_reader_progress();
        }
    }

    fn save_preferences(&self) {
        let _ = self.store.save_preferences(&self.prefs);
    }

    fn import_local_comics_from_inbox(&mut self) {
        let import_dir = self.data_dir.join("import");
        if !import_dir.exists() {
            let _ = fs::create_dir_all(&import_dir);
            self.toast_message = Some(tr("import_inbox_create_hint"));
            return;
        }
        let Ok(local_lib) = LocalLibrary::new(&self.data_dir) else {
            self.toast_message = Some(tr("error"));
            return;
        };
        match local_lib.scan(&import_dir) {
            Ok(imported) if !imported.is_empty() => {
                let count = imported.len();
                for item in imported {
                    let _ = self.store.upsert_book(&item.book);
                    let _ = self.store.save_chapters(&item.book.id, &item.chapters);
                    for (chapter_id, pages) in &item.pages {
                        let _ = self.store.save_pages(chapter_id, pages);
                    }
                }
                self.reload_library();
                self.toast_message = Some(localization::format(
                    "imported_books_fmt",
                    &[("count", count.to_string())],
                ));
            }
            Ok(_) => {
                self.toast_message = Some(tr("import_inbox_empty_hint"));
            }
            Err(err) => {
                self.toast_message = Some(format!("{}: {err}", tr("error")));
            }
        }
    }

    /// Return sleep cover title, subtitle, and optional cover image for `sleep_screen`.
    pub fn sleep_cover_content(&self) -> (String, String, Option<GrayImageRef>) {
        if let Some(ref session) = self.reader {
            let cover = self.images.get_cached_cover(&session.book.id);
            let ch = &session.chapters[session.chapter_idx];
            let progress = localization::format(
                "page_progress_fmt",
                &[
                    ("page", (session.page_idx + 1).to_string()),
                    ("total", session.pages.len().max(1).to_string()),
                ],
            );
            let sub = format!("{} · {progress}", ch.title);
            return (session.book.title.clone(), sub, cover);
        }
        if let Some(book) = self.library_books.first() {
            let cover = self.images.get_cached_cover(&book.id);
            return (book.title.clone(), tr("sleep_subtitle_default"), cover);
        }
        ("Aidoku".to_owned(), tr("sleep_subtitle_default"), None)
    }
}

impl EinkApp for AidokuEinkApp {
    type Action = Action;

    fn update(&mut self, action: Action, ctx: &mut AppContext<Action>) {
        self.status_snapshot = self.status_provider.snapshot(Instant::now());
        if !matches!(action, Action::DismissToast) {
            self.toast_message = None;
        }

        match action {
            Action::Navigate(target) => {
                self.sort_popover_open = false;
                self.shelf_filter_overflow_open = false;
                self.shelf_jump_open = false;
                self.show_tap_zones_dialog = false;
                self.show_clear_cache_dialog = false;
                self.show_exit_dialog = false;
                let nav_intent = if self.nav_full_refresh {
                    RefreshIntent::CleanFlash
                } else {
                    RefreshIntent::UiNormal
                };
                match target {
                    Screen::Library => {
                        self.nav_stack.clear();
                        self.ime.close();
                        self.search_input.set_focused(false);
                        self.reload_library();
                        self.screen = Screen::Library;
                    }
                    Screen::Browse => {
                        self.nav_stack.clear();
                        self.ime.close();
                        self.search_input.set_focused(false);
                        self.ensure_sources_loaded();
                        self.screen = Screen::Browse;
                    }
                    Screen::Sources => {
                        self.nav_stack.clear();
                        self.ime.close();
                        self.search_input.set_focused(false);
                        self.ensure_sources_loaded();
                        self.screen = Screen::Sources;
                    }
                    Screen::Search => {
                        if self.screen != Screen::Search {
                            let prev = self.screen.clone();
                            self.push_nav_history(prev);
                        }
                        self.ensure_sources_loaded();
                        self.screen = Screen::Search;
                        self.search_input.open_ime(
                            &mut self.ime,
                            SearchTarget::CatalogSearch,
                            tr("suite.kb.action_search"),
                            false,
                        );
                    }
                    Screen::History => {
                        self.nav_stack.clear();
                        self.ime.close();
                        self.search_input.set_focused(false);
                        self.reload_history();
                        self.screen = Screen::History;
                    }
                    Screen::Downloads => {
                        if self.screen != Screen::Downloads {
                            let prev = self.screen.clone();
                            self.push_nav_history(prev);
                        }
                        self.ime.close();
                        self.search_input.set_focused(false);
                        self.reload_downloads();
                        self.screen = Screen::Downloads;
                    }
                    Screen::Tracking => {
                        if self.screen != Screen::Tracking {
                            let prev = self.screen.clone();
                            self.push_nav_history(prev);
                        }
                        self.ime.close();
                        self.search_input.set_focused(false);
                        self.screen = Screen::Tracking;
                    }
                    Screen::Settings => {
                        self.nav_stack.clear();
                        self.ime.close();
                        self.search_input.set_focused(false);
                        self.ensure_sources_loaded();
                        self.reload_downloads();
                        self.refresh_cache_stats();
                        self.screen = Screen::Settings;
                    }
                    Screen::Detail { book_id } => {
                        self.open_book_detail(&book_id);
                    }
                    Screen::Reader => {
                        if let Some(book) = self
                            .detail_book
                            .clone()
                            .or_else(|| self.library_books.first().cloned())
                        {
                            self.open_reader_in(&book.id, None, None, Some(ctx));
                        }
                    }
                }
                ctx.request_refresh(nav_intent);
            }
            Action::NavigateBack => {
                let fallback = if self.screen == Screen::Tracking {
                    Screen::Settings
                } else {
                    Screen::Library
                };
                let target = self.nav_stack.pop().unwrap_or(fallback);
                self.transition_back_to(target);
                ctx.request_refresh(if self.nav_full_refresh {
                    RefreshIntent::CleanFlash
                } else {
                    RefreshIntent::UiNormal
                });
            }
            Action::OpenBookDetail(book_id) => {
                self.sort_popover_open = false;
                self.shelf_filter_overflow_open = false;
                self.open_book_detail(&book_id);
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::OpenSourceCatalog(source_id) => {
                self.open_source_catalog(&source_id);
                self.screen = Screen::Browse;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::BackFromSourceCatalog => {
                self.active_source_id = None;
                self.browse_books.clear();
                self.browse_page = 0;
                self.browse_loading = false;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::OpenReader {
                book_id,
                chapter_id,
                page,
            } => {
                self.sort_popover_open = false;
                self.shelf_filter_overflow_open = false;
                self.open_reader_in(&book_id, chapter_id.as_deref(), page, Some(ctx));
                ctx.request_refresh(RefreshIntent::PageTurn { swipe: None });
            }
            Action::CloseReader => {
                ctx.cancel_timer(READER_COLD_PAGE_POLL_TIMER_ID);
                self.persist_reader_progress();
                self.reader_chrome_visible = false;
                self.reader_panel = None;
                if let Some(ref mut session) = self.reader {
                    session.unified.set_chrome_visible(false);
                }
                self.reload_library();
                self.reload_history();
                let target = self.nav_stack.pop().unwrap_or(Screen::Library);
                self.transition_back_to(target);
                ctx.request_refresh(if self.nav_full_refresh {
                    RefreshIntent::CleanFlash
                } else {
                    RefreshIntent::UiNormal
                });
            }
            Action::SelectCategory(idx) => {
                if idx < self.categories.len() {
                    self.selected_category_idx = idx;
                    self.shelf_filter_overflow_open = false;
                    self.shelf_jump_open = false;
                    self.library_page = 0;
                    self.warm_visible_library_covers();
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleUnreadFilter => {
                self.filter_unread = !self.filter_unread;
                self.sort_popover_open = false;
                self.library_page = 0;
                self.warm_visible_library_covers();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleDownloadedFilter => {
                self.filter_downloaded = !self.filter_downloaded;
                self.sort_popover_open = false;
                self.library_page = 0;
                self.warm_visible_library_covers();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleSortPopover => {
                self.sort_popover_open = !self.sort_popover_open;
                self.shelf_filter_overflow_open = false;
                self.shelf_jump_open = false;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetLibrarySort(sort) => {
                self.sort = sort;
                self.sort_popover_open = false;
                self.library_page = 0;
                self.warm_visible_library_covers();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleShelfShowProgress => {
                self.shelf_show_progress = !self.shelf_show_progress;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleShelfShowBadge => {
                self.shelf_show_badge = !self.shelf_show_badge;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleShelfFilterOverflow => {
                self.shelf_filter_overflow_open = !self.shelf_filter_overflow_open;
                self.sort_popover_open = false;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetLibraryPage(page) => {
                ctx.cancel_timer(COVER_REFRESH_TIMER_ID);
                let total = self.filtered_library_books().len();
                let page_size = self.library_page_size().max(1);
                let total_pages = total.div_ceil(page_size).max(1);
                self.library_page = page.min(total_pages.saturating_sub(1));
                self.shelf_jump_open = false;
                self.warm_visible_library_covers();
                ctx.request_refresh(RefreshIntent::FastUi);
            }
            Action::ToggleShelfJump => {
                self.shelf_jump_open = !self.shelf_jump_open;
                self.shelf_jump_group = self.library_page / 10;
                ctx.request_refresh(RefreshIntent::FastUi);
            }
            Action::SetShelfJumpGroup(group) => {
                self.shelf_jump_group = group;
                ctx.request_refresh(RefreshIntent::FastUi);
            }
            Action::LibraryPrevPage => {
                if self.library_page > 0 {
                    ctx.cancel_timer(COVER_REFRESH_TIMER_ID);
                    self.library_page -= 1;
                    self.shelf_jump_open = false;
                    self.warm_visible_library_covers();
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::LibraryNextPage => {
                let total = self.filtered_library_books().len();
                let page_size = self.library_page_size().max(1);
                let total_pages = total.div_ceil(page_size).max(1);
                if self.library_page + 1 < total_pages {
                    ctx.cancel_timer(COVER_REFRESH_TIMER_ID);
                    self.library_page += 1;
                    self.shelf_jump_open = false;
                    self.warm_visible_library_covers();
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::FlushCoverRefresh => {
                if self.screen == Screen::Library {
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::SourcesPrevPage => {
                if self.sources_page > 0 {
                    self.sources_page -= 1;
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::SourcesNextPage => {
                let per_page =
                    views::browse_sources_per_page(ctx.theme(), self.repository.is_some()).0;
                let total_pages = self.sources.len().div_ceil(per_page.max(1)).max(1);
                if self.sources_page + 1 < total_pages {
                    self.sources_page += 1;
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::ToggleSourceEnabled(source_id) => {
                if let Some(src) = self.sources.iter_mut().find(|s| s.id == source_id) {
                    src.enabled = !src.enabled;
                    let cfg = src.clone();
                    let _ = self.store.save_source(&cfg);
                    if let Some(ref mut worker) = self.source_worker {
                        worker.update_sources(self.sources.clone());
                    }
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::BrowsePrevPage => {
                if self.browse_page > 0 {
                    self.browse_page -= 1;
                    self.warm_visible_browse_covers();
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::BrowseNextPage => {
                let page_size = self.library_page_size().max(1);
                let total_pages = self.browse_books.len().div_ceil(page_size).max(1);
                if self.browse_page + 1 < total_pages {
                    self.browse_page += 1;
                    self.warm_visible_browse_covers();
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::SelectSourceFilter(idx) => {
                if self.selected_filter_idx == Some(idx) {
                    self.selected_filter_idx = None;
                } else if idx < self.active_source_filters.len() {
                    self.selected_filter_idx = Some(idx);
                    if let (Some(src_id), Some(filter)) = (
                        self.active_source_id.clone(),
                        self.active_source_filters.get(idx),
                    ) && let Some(ref worker) = self.source_worker
                    {
                        self.browse_loading = true;
                        worker.fetch_browse_catalog(src_id, 1, filter.id.clone());
                    }
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::FetchRepository(url) => {
                if let Some(ref worker) = self.source_worker {
                    self.repository_loading = true;
                    worker.fetch_repository(url);
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::InstallRepositorySource(source) => {
                if let Some(ref worker) = self.source_worker {
                    self.toast_message = Some(localization::format(
                        "source_installing_fmt",
                        &[("name", source.name.clone())],
                    ));
                    worker.install_repository_source(source);
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::Reader(reader_action) => {
                self.handle_reader_action(reader_action, ctx);
            }
            Action::FocusSearchInput => {
                if !self.ime.is_open() {
                    self.search_input.open_ime(
                        &mut self.ime,
                        SearchTarget::CatalogSearch,
                        tr("suite.kb.action_search"),
                        false,
                    );
                } else {
                    self.search_input.set_focused(true);
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ClearSearchInput => {
                self.search_input.clear();
                self.ime.input.clear();
                self.search_results.clear();
                self.search_page = 0;
                self.search_jump_open = false;
                self.search_loading = false;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ApplyRecentQuery(query) => {
                self.search_input.clear();
                let _ = self.search_input.insert_str(&query);
                self.ime.close();
                self.search_input.set_focused(false);
                self.execute_search();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ClearRecentQueries => {
                self.recent_queries.clear();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SearchKeyboard(kb_action) => {
                let dict = bundled_dictionary();
                let outcome = self
                    .search_input
                    .apply_ime_action(&mut self.ime, dict, &kb_action);
                match outcome {
                    KeyboardOutcome::Submitted(_, _) => {
                        self.execute_search();
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    }
                    KeyboardOutcome::Rejected => {
                        self.toast_message = Some(tr("search_limit_reached"));
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    }
                    KeyboardOutcome::Changed => {
                        ctx.request_refresh(RefreshIntent::FastUi);
                    }
                    KeyboardOutcome::Closed => {
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    }
                    KeyboardOutcome::Ignored => {}
                }
            }
            Action::SubmitSearch => {
                self.ime.close();
                self.search_input.set_focused(false);
                self.execute_search();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetSearchPage(page) => {
                let per_page = views::search_rows_per_page(ctx.theme(), self.ime.is_open());
                let total_pages = self.search_results.len().div_ceil(per_page.max(1)).max(1);
                self.search_page = page.min(total_pages.saturating_sub(1));
                self.search_jump_open = false;
                self.warm_visible_search_covers(per_page);
                ctx.request_refresh(RefreshIntent::FastUi);
            }
            Action::ToggleSearchJump => {
                self.search_jump_open = !self.search_jump_open;
                self.search_jump_group = self.search_page / 10;
                ctx.request_refresh(RefreshIntent::FastUi);
            }
            Action::SetSearchJumpGroup(group) => {
                self.search_jump_group = group;
                ctx.request_refresh(RefreshIntent::FastUi);
            }
            Action::SearchPrevPage => {
                if self.search_page > 0 {
                    let per_page = views::search_rows_per_page(ctx.theme(), self.ime.is_open());
                    self.search_page -= 1;
                    self.search_jump_open = false;
                    self.warm_visible_search_covers(per_page);
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::SearchNextPage => {
                let per_page = views::search_rows_per_page(ctx.theme(), self.ime.is_open());
                let total_pages = self.search_results.len().div_ceil(per_page.max(1)).max(1);
                if self.search_page + 1 < total_pages {
                    self.search_page += 1;
                    self.search_jump_open = false;
                    self.warm_visible_search_covers(per_page);
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::ToggleLibrary(book_id) => {
                if let Some(ref mut book) = self.detail_book
                    && book.id == book_id
                {
                    book.in_library = !book.in_library;
                    let _ = self.store.set_library(&book_id, book.in_library);
                    if book.in_library {
                        let _ = self.store.record_library_added(&book_id, unix_now_secs());
                    }
                    self.toast_message = Some(if book.in_library {
                        tr("added")
                    } else {
                        tr("removed")
                    });
                    self.reload_library();
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::DownloadBookChapters(book_id) => {
                let pending: Vec<Chapter> = self
                    .detail_chapters
                    .iter()
                    .filter(|c| !c.downloaded)
                    .take(5)
                    .cloned()
                    .collect();
                if pending.is_empty() {
                    self.toast_message = Some(tr("download_complete"));
                } else {
                    let count = pending.len();
                    if let (Some(worker), Some(book)) =
                        (self.source_worker.as_ref(), self.detail_book.clone())
                    {
                        worker.start_chapter_downloads(book, pending);
                    } else {
                        for ch in &pending {
                            let job = DownloadJob {
                                chapter_id: ch.id.clone(),
                                book_id: book_id.clone(),
                                state: "queued".to_owned(),
                                completed: 0,
                                total: ch.page_count.max(1),
                                error: String::new(),
                            };
                            let _ = self.store.save_download(&job);
                        }
                        self.reload_downloads();
                    }
                    self.toast_message = Some(localization::format(
                        "queued_chapters_fmt",
                        &[("count", count.to_string())],
                    ));
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetDetailFilter(filter) => {
                self.detail_filter = filter;
                self.detail_chapter_page = 0;
                self.detail_jump_open = false;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleDetailSort => {
                self.detail_sort_asc = !self.detail_sort_asc;
                self.detail_chapter_page = 0;
                self.detail_jump_open = false;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleDetailSynopsisModal => {
                self.detail_synopsis_open = !self.detail_synopsis_open;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetDetailPage(page) => {
                let per_page = views::detail_chapters_per_page(ctx.theme()).max(1);
                let total_pages = self.detail_filtered_item_count().div_ceil(per_page).max(1);
                self.detail_chapter_page = page.min(total_pages.saturating_sub(1));
                self.detail_jump_open = false;
                ctx.request_refresh(RefreshIntent::FastUi);
            }
            Action::ToggleDetailJump => {
                self.detail_jump_open = !self.detail_jump_open;
                self.detail_jump_group = self.detail_chapter_page / 10;
                ctx.request_refresh(RefreshIntent::FastUi);
            }
            Action::SetDetailJumpGroup(group) => {
                self.detail_jump_group = group;
                ctx.request_refresh(RefreshIntent::FastUi);
            }
            Action::DeleteDetailBookmark {
                book_id,
                chapter_id,
                page,
            } => {
                let bm = Bookmark {
                    book_id: book_id.clone(),
                    chapter_id,
                    page,
                    created_at: 0,
                };
                let _ = self.store.toggle_bookmark(&bm);
                self.detail_bookmarks = self.store.bookmarks(&book_id).unwrap_or_default();
                let per_page = views::detail_chapters_per_page(ctx.theme()).max(1);
                let total_pages = self.detail_filtered_item_count().div_ceil(per_page).max(1);
                self.detail_chapter_page =
                    self.detail_chapter_page.min(total_pages.saturating_sub(1));
                if self.reader.as_ref().is_some_and(|s| s.book.id == book_id) {
                    self.sync_unified_bookmarks();
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::DetailPrevChapterPage => {
                if self.detail_chapter_page > 0 {
                    self.detail_chapter_page -= 1;
                    self.detail_jump_open = false;
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::DetailNextChapterPage => {
                let per_page = views::detail_chapters_per_page(ctx.theme()).max(1);
                let total_pages = self.detail_filtered_item_count().div_ceil(per_page).max(1);
                if self.detail_chapter_page + 1 < total_pages {
                    self.detail_chapter_page += 1;
                    self.detail_jump_open = false;
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::ReaderNextPage { swipe } => {
                let intent = match swipe {
                    Some(dir) => ReaderTurnIntent::Swipe(dir),
                    None => ReaderTurnIntent::Tap,
                };
                let act = self
                    .reader
                    .as_mut()
                    .map_or(ComicAction::None, |s| s.controller.step_next(intent));
                self.apply_comic_action(act, ctx);
            }
            Action::ReaderPrevPage { swipe } => {
                let intent = match swipe {
                    Some(dir) => ReaderTurnIntent::Swipe(dir),
                    None => ReaderTurnIntent::Tap,
                };
                let act = self
                    .reader
                    .as_mut()
                    .map_or(ComicAction::None, |s| s.controller.step_prev(intent));
                self.apply_comic_action(act, ctx);
            }
            Action::ReaderSelectChapter(idx) => {
                if let Some(session) = self.reader.as_ref()
                    && let Some(ch) = session.chapters.get(idx)
                {
                    let book_id = session.book.id.clone();
                    let ch_id = ch.id.clone();
                    self.open_reader_in(&book_id, Some(&ch_id), Some(0), Some(ctx));
                    ctx.request_refresh(RefreshIntent::PageTurn { swipe: None });
                }
            }
            Action::ReaderChaptersPrevPage => {
                if self.reader_chapter_page > 0 {
                    self.reader_chapter_page -= 1;
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::ReaderChaptersNextPage => {
                if let Some(ref session) = self.reader {
                    let per_page = if self.device.is_scribe() { 12 } else { 8 };
                    let total_pages = session.chapters.len().div_ceil(per_page).max(1);
                    if self.reader_chapter_page + 1 < total_pages {
                        self.reader_chapter_page += 1;
                        ctx.request_refresh(RefreshIntent::FastUi);
                    }
                }
            }
            Action::ToggleReaderChrome => {
                self.reader_panel = None;
                self.reader_chrome_visible = !self.reader_chrome_visible;
                if let Some(ref mut session) = self.reader {
                    session.unified.set_chrome_visible(self.reader_chrome_visible);
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleReaderPanel(panel) => {
                if self.reader_panel == Some(panel) {
                    self.reader_panel = None;
                    if let Some(ref mut session) = self.reader {
                        session.unified.panel.active_tab = ReaderPanelTab::None;
                        session.unified.panel.drawer = ReaderDrawerState::Closed;
                    }
                } else {
                    self.reader_panel = Some(panel);
                    self.reader_chrome_visible = true;
                    if let Some(ref mut session) = self.reader {
                        session.unified.set_chrome_visible(true);
                        match panel {
                            ReaderSubPanel::Chapters => {
                                session.unified.panel.active_tab = ReaderPanelTab::None;
                                session.unified.panel.drawer =
                                    ReaderDrawerState::Open(ReaderDrawerTab::Toc);
                            }
                            ReaderSubPanel::Settings => {
                                session.unified.panel.drawer = ReaderDrawerState::Closed;
                                session.unified.panel.active_tab = ReaderPanelTab::ModeSettings;
                            }
                            ReaderSubPanel::Frontlight | ReaderSubPanel::RefreshPolicy => {
                                session.unified.panel.drawer = ReaderDrawerState::Closed;
                                session.unified.panel.active_tab = ReaderPanelTab::Display;
                            }
                        }
                    }
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::CloseReaderPanel => {
                self.reader_panel = None;
                if let Some(ref mut session) = self.reader {
                    session.unified.panel.active_tab = ReaderPanelTab::None;
                    session.unified.panel.drawer = ReaderDrawerState::Closed;
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleBookmark => {
                let mut toggled_book_id: Option<String> = None;
                if let Some(ref mut session) = self.reader {
                    let ch = &session.chapters[session.chapter_idx];
                    let bm = Bookmark {
                        book_id: session.book.id.clone(),
                        chapter_id: ch.id.clone(),
                        page: session.page_idx as u32,
                        created_at: unix_now_secs(),
                    };
                    if let Ok(active) = self.store.toggle_bookmark(&bm) {
                        session.bookmarked = active;
                        if active {
                            session.bookmarked_pages.insert(bm.page);
                        } else {
                            session.bookmarked_pages.remove(&bm.page);
                        }
                        toggled_book_id = Some(session.book.id.clone());
                        self.toast_message = Some(if active {
                            tr("bookmark_added")
                        } else {
                            tr("bookmark_removed")
                        });
                    }
                }
                if let Some(book_id) = toggled_book_id
                    && self.detail_book.as_ref().is_some_and(|b| b.id == book_id)
                {
                    self.detail_bookmarks = self.store.bookmarks(&book_id).unwrap_or_default();
                }
                self.sync_unified_bookmarks();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetReadingDirection(dir) => {
                let mode = match dir {
                    ReadingDirection::LeftToRight => ReadingMode::LeftToRight,
                    ReadingDirection::Vertical | ReadingDirection::VerticalPages => {
                        ReadingMode::VerticalStrip
                    }
                    ReadingDirection::RightToLeft => ReadingMode::RightToLeft,
                };
                ctx.dispatch(Action::SetReadingMode(mode));
            }
            Action::SetReadingMode(mode) => {
                match mode {
                    ReadingMode::LeftToRight => self.comic_rtl = false,
                    ReadingMode::RightToLeft => self.comic_rtl = true,
                    ReadingMode::VerticalStrip
                    | ReadingMode::DoubleSpread
                    | ReadingMode::PanelSplit => {}
                }
                self.prefs.reading_direction = match mode {
                    ReadingMode::LeftToRight => "ltr",
                    ReadingMode::VerticalStrip => "vertical",
                    ReadingMode::DoubleSpread => "double-spread",
                    ReadingMode::PanelSplit => "panel-split",
                    ReadingMode::RightToLeft => "rtl",
                }
                .to_owned();
                self.prefs.spread = mode == ReadingMode::DoubleSpread;
                self.save_preferences();
                let rtl = self.comic_rtl;
                let (cw, ch) = self.canvas_dimensions();
                if let Some(ref mut session) = self.reader {
                    let dims = vec![(cw, ch); session.pages.len()];
                    let mut opts = session.controller.spread_options();
                    opts.rtl = rtl;
                    session.controller.set_spread_options(opts, &dims);
                    session.controller.set_mode(mode);
                    if mode == ReadingMode::PanelSplit
                        && let Some(ref prep) = session.current_prepared
                        && let Some(ref gray) = prep.canonical_gray
                    {
                        session.controller.panels.load_from_gray(
                            gray,
                            prep.display_width,
                            prep.display_height,
                            rtl,
                            false,
                        );
                    }
                }
                if self.reader.is_some() {
                    self.sync_unified_reader_display();
                    let _ = self.prepare_current_reader_page_in(Some(ctx));
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetReaderFit(fit) => {
                self.prefs.reader_fit = fit.key().to_owned();
                self.save_preferences();
                self.sync_unified_reader_display();
                self.reconfigure_reader_pipeline_in(Some(ctx));
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetSpatialDither(dither) => {
                match dither {
                    SpatialDither::Off => {
                        self.prefs.dither = false;
                        self.prefs.dither_method = "hardware".to_owned();
                    }
                    SpatialDither::Bayer8 => {
                        self.prefs.dither = true;
                        self.prefs.dither_method = "bayer8".to_owned();
                    }
                    SpatialDither::BlueNoise => {
                        self.prefs.dither = true;
                        self.prefs.dither_method = "blue_noise".to_owned();
                    }
                    SpatialDither::FloydSteinberg => {
                        self.prefs.dither = true;
                        self.prefs.dither_method = "floyd_steinberg".to_owned();
                    }
                }
                self.save_preferences();
                self.sync_unified_reader_display();
                self.reconfigure_reader_pipeline_in(Some(ctx));
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleCropBorders => {
                self.prefs.crop_borders = !self.prefs.crop_borders;
                self.save_preferences();
                self.sync_unified_reader_display();
                self.reconfigure_reader_pipeline_in(Some(ctx));
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleSplitWide => {
                self.prefs.split_wide = !self.prefs.split_wide;
                self.save_preferences();
                self.sync_unified_reader_display();
                self.reconfigure_reader_pipeline_in(Some(ctx));
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetZoomLevel(pct) => {
                let zoom = (f32::from(pct) / 100.0).clamp(1.0, 3.0);
                if let Some(ref mut session) = self.reader {
                    let (sw, sh) = session
                        .current_prepared
                        .as_ref()
                        .map_or((self.fb_spec.width, self.fb_spec.height), |p| {
                            (p.display_width, p.display_height)
                        });
                    session.controller.zoom_pan.set_zoom(zoom, sw, sh);
                }
                self.sync_unified_reader_display();
                if self.reader.is_some() {
                    let fb_spec = self.fb_spec;
                    let dither = self.spatial_dither();
                    let dark = self.prefs.night_mode;
                    let gen_id = self.images.alloc_generation();
                    let total = self.reader.as_ref().map_or(1, |s| s.pages.len().max(1));
                    let img = self.render_active_reader_view(fb_spec, dither, dark, gen_id, total);
                    if let Some(ref mut session) = self.reader {
                        session.scene = Some(PageScene::FullBleedRaster(img.clone()));
                        session.current_image = Some(img);
                    }
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ZoomReset => {
                if let Some(ref mut session) = self.reader {
                    session.controller.zoom_pan.reset();
                }
                self.sync_unified_reader_display();
                if self.reader.is_some() {
                    let _ = self.prepare_current_reader_page_in(Some(ctx));
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ZoomQuadrant(qx, qy) => {
                if let Some(ref mut session) = self.reader {
                    let (sw, sh) = session
                        .current_prepared
                        .as_ref()
                        .map_or((self.fb_spec.width, self.fb_spec.height), |p| {
                            (p.display_width, p.display_height)
                        });
                    if !session.controller.zoom_pan.is_zoomed() {
                        session.controller.zoom_pan.set_zoom(2.0, sw, sh);
                    }
                    session.controller.zoom_pan.jump_to_quadrant(qx, qy, sw, sh);
                }
                self.sync_unified_reader_display();
                if self.reader.is_some() {
                    let fb_spec = self.fb_spec;
                    let dither = self.spatial_dither();
                    let dark = self.prefs.night_mode;
                    let gen_id = self.images.alloc_generation();
                    let total = self.reader.as_ref().map_or(1, |s| s.pages.len().max(1));
                    let img = self.render_active_reader_view(fb_spec, dither, dark, gen_id, total);
                    if let Some(ref mut session) = self.reader {
                        session.scene = Some(PageScene::FullBleedRaster(img.clone()));
                        session.current_image = Some(img);
                    }
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleDarkMode => {
                self.prefs.night_mode = !self.prefs.night_mode;
                self.save_preferences();
                ctx.set_dark_mode(self.prefs.night_mode);
                self.sync_unified_reader_display();
                self.reconfigure_reader_pipeline_in(Some(ctx));
                ctx.request_refresh(RefreshIntent::CleanFlash);
            }
            Action::SetBrightness(level) => {
                let clamped = level.min(FRONTLIGHT_MAX_LEVEL);
                self.prefs.brightness = clamped;
                self.save_preferences();
                self.sync_unified_reader_display();
                ctx.set_frontlight(Some(clamped), None);
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetWarmth(level) => {
                let clamped = level.min(FRONTLIGHT_MAX_LEVEL);
                self.prefs.warmth = clamped;
                self.save_preferences();
                self.sync_unified_reader_display();
                ctx.set_frontlight(None, Some(clamped));
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ApplyFrontlightPreset(brightness, warmth) => {
                let b = brightness.min(FRONTLIGHT_MAX_LEVEL);
                let w = warmth.min(FRONTLIGHT_MAX_LEVEL);
                self.prefs.brightness = b;
                self.prefs.warmth = w;
                self.save_preferences();
                self.sync_unified_reader_display();
                ctx.set_frontlight(Some(b), Some(w));
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetRefreshPreset(preset) => {
                self.refresh_preset = preset;
                self.prefs.display_mode = crate::display::DisplayMode::from_refresh_preset(preset);
                self.save_preferences();
                self.sync_unified_reader_display();
                ctx.set_refresh_policy(self.refresh_policy_config());
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SelectRefreshPresetIndex(idx) => {
                let preset = index_to_refresh_preset(idx);
                ctx.dispatch(Action::SetRefreshPreset(preset));
            }
            Action::SetFullRefreshEvery(cadence) => {
                self.full_refresh_every = cadence.min(20);
                self.prefs.refresh_every = self.full_refresh_every;
                self.save_preferences();
                self.sync_unified_reader_display();
                ctx.set_refresh_policy(self.refresh_policy_config());
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SelectFullRefreshIndex(idx) => {
                if let Some(&interval) = FULL_REFRESH_INTERVALS.get(idx) {
                    ctx.dispatch(Action::SetFullRefreshEvery(interval));
                }
            }
            Action::ToggleNavFullRefresh => {
                self.nav_full_refresh = !self.nav_full_refresh;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::TogglePortrait180 => {
                self.portrait_rotated_180 = !self.portrait_rotated_180;
                self.sync_unified_reader_display();
                ctx.request_refresh(RefreshIntent::CleanFlash);
            }
            Action::ManualCleanFlash => {
                ctx.request_refresh(RefreshIntent::CleanFlash);
            }
            Action::ResumeHistory {
                book_id,
                chapter_id,
                page,
            } => {
                self.open_reader_in(&book_id, Some(&chapter_id), Some(page), Some(ctx));
                ctx.request_refresh(RefreshIntent::PageTurn { swipe: None });
            }
            Action::ClearHistory => {
                let _ = self.store.clear_history();
                self.reload_history();
                self.history_page = 0;
                self.toast_message = Some(tr("clear_history"));
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::HistoryPrevPage => {
                if self.history_page > 0 {
                    self.history_page -= 1;
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::HistoryNextPage => {
                let per_page = views::history_rows_per_page(ctx.theme());
                let total_pages = self.history_entries.len().div_ceil(per_page.max(1)).max(1);
                if self.history_page + 1 < total_pages {
                    self.history_page += 1;
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::ToggleDownloadPause(chapter_id) => {
                if let Some(job) = self.downloads.iter().find(|j| j.chapter_id == chapter_id) {
                    let will_pause = matches!(job.state.as_str(), "queued" | "downloading");
                    if let Some(ref worker) = self.source_worker {
                        if will_pause {
                            worker.pause_chapter(&chapter_id);
                        } else {
                            worker.resume_chapter(&chapter_id);
                        }
                    } else {
                        let next_state = if will_pause { "paused" } else { "queued" };
                        let _ = self.store.set_user_download_state(&chapter_id, next_state);
                        self.reload_downloads();
                    }
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::DeleteDownload(chapter_id) => {
                if let Some(ref worker) = self.source_worker {
                    if let Some(job) = self
                        .downloads
                        .iter()
                        .find(|j| j.chapter_id == chapter_id)
                        .cloned()
                    {
                        if job.state == "cancelled" {
                            let _ = self.store.delete_download(&chapter_id);
                            self.reload_downloads();
                        } else {
                            worker.remove_or_cancel_chapter(&job.book_id, &chapter_id);
                        }
                    } else {
                        worker.cancel_chapter(&chapter_id);
                    }
                } else {
                    let _ = self.store.delete_download(&chapter_id);
                    self.reload_downloads();
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::DownloadsPrevPage => {
                if self.downloads_page > 0 {
                    self.downloads_page -= 1;
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::DownloadsNextPage => {
                let per_page = views::downloads_rows_per_page(ctx.theme());
                let total_pages = self.downloads.len().div_ceil(per_page.max(1)).max(1);
                if self.downloads_page + 1 < total_pages {
                    self.downloads_page += 1;
                    ctx.request_refresh(RefreshIntent::FastUi);
                }
            }
            Action::ImportLocalDirectory => {
                self.import_local_comics_from_inbox();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SelectSettingsGroup(idx) => {
                self.settings_active_group = Some(idx);
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::CloseSettingsGroup => {
                self.settings_active_group = None;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleSleepCover => {
                self.prefs.sleep_cover = !self.prefs.sleep_cover;
                self.save_preferences();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleTapCoverOpenReader => {
                self.prefs.tap_cover_open_reader = !self.prefs.tap_cover_open_reader;
                self.save_preferences();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleKeepAwake => {
                self.prefs.keep_awake = !self.prefs.keep_awake;
                self.save_preferences();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleTrackingAutoSync => {
                self.prefs.tracking_auto_sync = !self.prefs.tracking_auto_sync;
                self.save_preferences();
                self.toast_message = Some(if self.prefs.tracking_auto_sync {
                    tr("tracking_enabled_toast")
                } else {
                    tr("tracking_disabled_toast")
                });
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleTrackingQueueOffline => {
                self.prefs.tracking_queue_offline = !self.prefs.tracking_queue_offline;
                self.save_preferences();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::OpenTapZonesDialog => {
                self.show_tap_zones_dialog = true;
                self.show_clear_cache_dialog = false;
                self.show_exit_dialog = false;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SelectTapZonePreset(preset) => {
                self.tap_zone_preset = preset;
                self.prefs.tap_layout = tap_zone_to_pref(preset).to_owned();
                self.save_preferences();
                self.sync_unified_reader_display();
                self.show_tap_zones_dialog = false;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::OpenClearCacheDialog => {
                self.show_clear_cache_dialog = true;
                self.show_tap_zones_dialog = false;
                self.show_exit_dialog = false;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ConfirmClearCache => {
                self.show_clear_cache_dialog = false;
                if let Ok(cache) = CacheManager::open(&self.data_dir) {
                    let _ = cache.clear_unpinned();
                }
                self.images.clear_pages();
                self.refresh_cache_stats();
                self.toast_message = Some(tr("cache_cleared_toast"));
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::OpenExitDialog => {
                self.show_exit_dialog = true;
                self.show_tap_zones_dialog = false;
                self.show_clear_cache_dialog = false;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::CloseSettingsDialogs => {
                self.show_tap_zones_dialog = false;
                self.show_clear_cache_dialog = false;
                self.show_exit_dialog = false;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::DismissToast => {
                self.toast_message = None;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SourceBrowseCompleted {
                source_id,
                books,
                error,
            } => {
                if self.active_source_id.as_deref() == Some(source_id.as_str()) {
                    self.browse_loading = false;
                    if !books.is_empty() {
                        self.browse_books = books;
                        self.warm_visible_browse_covers();
                    } else if let Some(err) = error {
                        self.toast_message = Some(err);
                    }
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::SourceFiltersLoaded {
                source_id,
                filters,
                error,
            } => {
                if self.active_source_id.as_deref() == Some(source_id.as_str()) {
                    self.active_source_filters = filters;
                    if let Some(err) = error
                        && self.active_source_filters.is_empty()
                    {
                        self.toast_message = Some(err);
                    }
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::RepositoryLoaded {
                repository, error, ..
            } => {
                self.repository_loading = false;
                if let Some(repo) = repository {
                    self.toast_message = Some(localization::format(
                        "repo_loaded_fmt",
                        &[
                            ("name", repo.name.clone()),
                            ("count", repo.sources.len().to_string()),
                        ],
                    ));
                    self.repository = Some(repo);
                } else if let Some(err) = error {
                    self.toast_message = Some(err);
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::RepositorySourceInstalled { config, error } => {
                if let Some(cfg) = config {
                    let _ = self.store.save_source(&cfg);
                    self.sources = self.store.sources().unwrap_or_default();
                    if let Some(ref mut worker) = self.source_worker {
                        worker.update_sources(self.sources.clone());
                    }
                    self.toast_message = Some(localization::format(
                        "source_installed_fmt",
                        &[
                            ("name", cfg.name.clone()),
                            ("version", cfg.version.to_string()),
                        ],
                    ));
                } else if let Some(err) = error {
                    self.toast_message = Some(err);
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SourceSearchCompleted {
                query,
                books,
                error,
            } => {
                if self.search_input.text().trim() == query {
                    self.search_loading = false;
                    let mut seen: std::collections::HashSet<String> =
                        self.search_results.iter().map(|b| b.id.clone()).collect();
                    for b in books {
                        if seen.insert(b.id.clone()) {
                            self.search_results.push(b);
                        }
                    }
                    let per_page = views::search_rows_per_page(ctx.theme(), self.ime.is_open());
                    self.warm_visible_search_covers(per_page);
                    if self.search_results.is_empty()
                        && let Some(err) = error
                    {
                        self.toast_message = Some(err);
                    }
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::BookChaptersLoaded {
                book_id,
                chapters,
                error,
            } => {
                let source_id = self
                    .store
                    .book(&book_id)
                    .ok()
                    .flatten()
                    .map(|b| b.source_id)
                    .or_else(|| {
                        self.detail_book
                            .as_ref()
                            .filter(|b| b.id == book_id)
                            .map(|b| b.source_id.clone())
                    })
                    .or_else(|| {
                        self.reader
                            .as_ref()
                            .filter(|s| s.book.id == book_id)
                            .map(|s| s.book.source_id.clone())
                    });
                let sanitized = sanitize_remote_chapters(&book_id, source_id.as_deref(), chapters);
                if !sanitized.is_empty()
                    && let Err(err) = self.store.save_chapters(&book_id, &sanitized)
                {
                    kindle_diag::diagnostic!(
                        "aidoku: save_chapters failed book_id={} chapters={} err={}",
                        book_id,
                        sanitized.len(),
                        err
                    );
                }
                if self
                    .detail_book
                    .as_ref()
                    .is_some_and(|b| b.id == book_id)
                {
                    self.detail_loading = false;
                    if !sanitized.is_empty() {
                        self.detail_chapters = sanitized.clone();
                    } else if let Some(ref err) = error {
                        self.toast_message = Some(err.clone());
                    }
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
                let placeholder_id = format!("{book_id}::ch-1");
                let waiting_in_reader = self.screen == Screen::Reader
                    && self.reader.as_ref().is_some_and(|s| {
                        s.book.id == book_id
                            && s.chapters.len() == 1
                            && s.chapters[0].id == placeholder_id
                            && s.chapters[0].remote_id == "ch-1"
                    });
                if waiting_in_reader {
                    if !sanitized.is_empty() {
                        self.open_reader_in(&book_id, None, None, Some(ctx));
                    } else if let Some(err) = error {
                        self.toast_message = Some(err);
                    }
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::ChapterPagesLoaded {
                book_id,
                chapter_id,
                pages,
                error,
            } => {
                if !pages.is_empty() {
                    let _ = self.store.save_pages(&chapter_id, &pages);
                }
                let matches_active = self.reader.as_ref().is_some_and(|s| {
                    s.book.id == book_id && s.chapters[s.chapter_idx].id == chapter_id
                });
                if matches_active {
                    if !pages.is_empty() {
                        let (cw, ch) = self.canvas_dimensions();
                        if let Some(ref mut session) = self.reader {
                            session.pages = pages.clone();
                            session.page_idx = session.page_idx.min(pages.len().saturating_sub(1));
                            let dims = vec![(cw, ch); pages.len()];
                            session.controller.set_pages(&dims);
                            session.controller.set_page_index(session.page_idx);
                            session.decoder.replace_pages(pages);
                            session.prefetch.clear();
                            session.current_prepared = None;
                        }
                        self.sync_reader_app_config();
                        let _ = self.prepare_current_reader_page_in(Some(ctx));
                    } else if let Some(err) = error {
                        self.toast_message = Some(err);
                    }
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::RemotePageFetched {
                chapter_id,
                page_idx,
                local_path,
            } => {
                let Some(path) = local_path else {
                    return;
                };
                let mut should_repaint = false;
                if let Some(ref mut session) = self.reader
                    && session.chapters[session.chapter_idx].id == chapter_id
                {
                    if let Some(page) = session.pages.get_mut(page_idx) {
                        page.local_path = Some(path.clone());
                    }
                    session.decoder.update_page_local_path(page_idx, path);
                    let _ = self.store.save_pages(&chapter_id, &session.pages);
                    if session.page_idx == page_idx {
                        session.prefetch.clear();
                        session.current_prepared = None;
                        should_repaint = true;
                    } else {
                        session
                            .prefetch
                            .set_current_page(session.page_idx, session.pages.len());
                    }
                }
                if should_repaint && self.prepare_current_reader_page_in(Some(ctx)) {
                    ctx.request_refresh(RefreshIntent::PageTurn { swipe: None });
                }
            }
            Action::DownloadJobUpdated {
                job,
                downloaded_pages,
            } => {
                // Production `DownloadWorker` is the sole SQLite writer for downloads
                // and emits `downloaded_pages: None` after committing. Only persist
                // directly when a legacy/direct caller supplies explicit pages.
                if let Some(pages) = downloaded_pages {
                    let _ = self.store.save_download(&job);
                    let _ = self.store.save_pages(&job.chapter_id, &pages);
                    let _ = self.store.set_chapter_downloaded(&job.chapter_id, true);
                }
                if job.state == "completed" {
                    if let Some(ch) = self
                        .detail_chapters
                        .iter_mut()
                        .find(|c| c.id == job.chapter_id)
                    {
                        ch.downloaded = true;
                    }
                    let refreshed_pages = self.store.pages(&job.chapter_id).ok();
                    if let Some(ref mut session) = self.reader {
                        for ch in &mut session.chapters {
                            if ch.id == job.chapter_id {
                                ch.downloaded = true;
                            }
                        }
                        if session.chapters[session.chapter_idx].id == job.chapter_id
                            && let Some(pages) = refreshed_pages
                            && !pages.is_empty()
                        {
                            session.pages = pages.clone();
                            session.decoder.replace_pages(pages);
                        }
                    }
                    self.sync_reader_app_config();
                }
                self.reload_downloads();
                if matches!(self.screen, Screen::Downloads | Screen::Detail { .. })
                    || (self.screen == Screen::Reader && self.reader_chrome_visible)
                {
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::DownloadQueueSynced { error } => {
                self.reload_downloads();
                if let Some(ref book) = self.detail_book
                    && let Ok(chapters) = self.store.chapters(&book.id)
                    && !chapters.is_empty()
                {
                    self.detail_chapters = chapters;
                }
                if let Some(err) = error {
                    self.toast_message = Some(err);
                    ctx.request_refresh(RefreshIntent::UiNormal);
                } else if matches!(self.screen, Screen::Downloads | Screen::Detail { .. }) {
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::PollReaderPageReady {
                chapter_id,
                page_idx,
                attempt,
            } => {
                let matches_active = self.screen == Screen::Reader
                    && self.reader.as_ref().is_some_and(|s| {
                        s.chapters[s.chapter_idx].id == chapter_id && s.page_idx == page_idx
                    });
                if !matches_active {
                    ctx.cancel_timer(READER_COLD_PAGE_POLL_TIMER_ID);
                    return;
                }
                let (cached, total_pages) = match self.reader.as_ref() {
                    Some(s) => (s.prefetch.get_cached(page_idx), s.pages.len().max(1)),
                    None => return,
                };
                if let Some(prep) = cached {
                    self.apply_prepared_page_and_render(prep, total_pages);
                    if self.double_spread_companion_missing()
                        && attempt < COLD_PAGE_MAX_POLL_ATTEMPTS
                    {
                        ctx.schedule_timer(
                            READER_COLD_PAGE_POLL_TIMER_ID,
                            COLD_PAGE_POLL_INTERVAL,
                            Action::PollReaderPageReady {
                                chapter_id,
                                page_idx,
                                attempt: attempt.saturating_add(1),
                            },
                        );
                    } else {
                        ctx.cancel_timer(READER_COLD_PAGE_POLL_TIMER_ID);
                    }
                    ctx.request_refresh(RefreshIntent::PageTurn { swipe: None });
                } else if attempt < COLD_PAGE_MAX_POLL_ATTEMPTS {
                    if attempt == COLD_PAGE_PLACEHOLDER_AFTER_ATTEMPT
                        && self
                            .reader
                            .as_ref()
                            .is_some_and(|s| s.current_prepared.is_none())
                    {
                        self.render_placeholder_reader_page(total_pages);
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    }
                    ctx.schedule_timer(
                        READER_COLD_PAGE_POLL_TIMER_ID,
                        COLD_PAGE_POLL_INTERVAL,
                        Action::PollReaderPageReady {
                            chapter_id,
                            page_idx,
                            attempt: attempt.saturating_add(1),
                        },
                    );
                } else {
                    ctx.cancel_timer(READER_COLD_PAGE_POLL_TIMER_ID);
                }
            }
            Action::CoverDecoded {
                book_id,
                path,
                target_w,
                target_h,
            } => {
                self.in_flight_covers.remove(&book_id);
                if self
                    .images
                    .get_or_load_cached_cover_only(&book_id, &path, target_w, target_h)
                    .is_some()
                {
                    match self.screen {
                        Screen::Library => {
                            if self.is_book_visible_on_current_shelf_page(&book_id) {
                                ctx.schedule_timer(
                                    COVER_REFRESH_TIMER_ID,
                                    Duration::from_millis(80),
                                    Action::FlushCoverRefresh,
                                );
                            }
                        }
                        Screen::Detail { .. } => {
                            if self
                                .detail_book
                                .as_ref()
                                .is_some_and(|b| b.id == book_id)
                            {
                                ctx.request_refresh(RefreshIntent::UiNormal);
                            }
                        }
                        Screen::Browse | Screen::Search => {
                            ctx.request_refresh(RefreshIntent::UiNormal);
                        }
                        _ => {}
                    }
                }
            }
            Action::WarmVisibleCovers => {
                self.ensure_sources_loaded();
                if !self.offline
                    && self.store.has_unfinished_downloads().unwrap_or(false)
                    && let Some(ref worker) = self.source_worker
                {
                    worker.activate_downloads();
                }
                if self.warm_visible_library_covers() > 0 {
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::FlushReadingProgress => {
                self.flush_reading_progress();
            }
            Action::EnterSleepCover => {
                self.sort_popover_open = false;
                self.shelf_filter_overflow_open = false;
                self.flush_reading_progress();
                self.sleep_cover_active = true;
                ctx.request_refresh(RefreshIntent::CleanFlash);
            }
            Action::ExitSleepCover => {
                self.sleep_cover_active = false;
                if let Some(ref worker) = self.source_worker {
                    worker.resume_downloads(!self.offline);
                }
                ctx.request_refresh(RefreshIntent::CleanFlash);
            }
            Action::Quit => {
                ctx.cancel_timer(READER_COLD_PAGE_POLL_TIMER_ID);
                if let Some(ref worker) = self.source_worker {
                    worker.shutdown_downloads();
                }
                self.persist_reader_progress();
                ctx.quit();
            }
        }
    }

    fn view(&self, ui: &mut Ui<'_, Action>) {
        if self.sleep_cover_active {
            views::view_sleep_cover(self, ui);
            return;
        }
        match &self.screen {
            Screen::Library => views::view_library(self, ui),
            Screen::Browse => views::view_browse(self, ui),
            Screen::Sources => views::view_sources(self, ui),
            Screen::Search => views::view_search(self, ui),
            Screen::Detail { .. } => views::view_detail(self, ui),
            Screen::Reader => views::view_reader(self, ui),
            Screen::History => views::view_history(self, ui),
            Screen::Downloads => views::view_downloads(self, ui),
            Screen::Tracking => views::view_tracking(self, ui),
            Screen::Settings => views::view_settings(self, ui),
        }
    }

    fn on_gesture(&mut self, gesture: Gesture, ctx: &mut AppContext<Action>) {
        if self.sleep_cover_active {
            if matches!(gesture, Gesture::Tap { .. }) {
                self.sleep_cover_active = false;
                if let Some(ref worker) = self.source_worker {
                    worker.resume_downloads(!self.offline);
                }
                ctx.request_refresh(RefreshIntent::CleanFlash);
            }
            return;
        }
        if self.screen == Screen::Reader {
            let t = ctx.theme();
            let vw = t.logical_width as f32;
            let vh = t.logical_height as f32;
            if let Some(ref session) = self.reader
                && session.unified.lightbox().is_some()
            {
                if let Some(act) =
                    session
                        .unified
                        .map_gesture(gesture, vw, vh, session.scene.as_ref())
                {
                    ctx.dispatch(Action::Reader(act));
                }
                return;
            }
            let has_open_panel_or_drawer = self.reader_panel.is_some()
                || self.reader.as_ref().is_some_and(|s| {
                    s.unified.panel.drawer.is_open()
                        || s.unified.panel.active_tab != ReaderPanelTab::None
                });
            if has_open_panel_or_drawer || self.reader_chrome_visible {
                if matches!(gesture, Gesture::Tap { .. }) {
                    if has_open_panel_or_drawer {
                        self.reader_panel = None;
                        if let Some(ref mut session) = self.reader {
                            session.unified.panel.active_tab = ReaderPanelTab::None;
                            session.unified.panel.drawer = ReaderDrawerState::Closed;
                            self.reader_chrome_visible = session.unified.is_any_menu_open();
                        }
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    } else if self.reader_chrome_visible {
                        self.reader_chrome_visible = false;
                        if let Some(ref mut session) = self.reader {
                            session.unified.set_chrome_visible(false);
                        }
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    }
                }
                return;
            }

            let comic_action = self
                .reader
                .as_mut()
                .map_or(ComicAction::None, |s| s.controller.handle_gesture(gesture, vw, vh));
            self.apply_comic_action(comic_action, ctx);
        } else if (self.sort_popover_open || self.shelf_filter_overflow_open)
            && matches!(gesture, Gesture::Tap { .. })
        {
            self.sort_popover_open = false;
            self.shelf_filter_overflow_open = false;
            ctx.request_refresh(RefreshIntent::UiNormal);
        } else if self.screen == Screen::Library
            && !self.sort_popover_open
            && !self.shelf_filter_overflow_open
            && !self.shelf_jump_open
            && let Gesture::Swipe { direction, .. } = gesture
        {
            match direction {
                kindle_hw::refresh::SwipeDirection::Left => {
                    ctx.dispatch(Action::LibraryNextPage);
                }
                kindle_hw::refresh::SwipeDirection::Right => {
                    ctx.dispatch(Action::LibraryPrevPage);
                }
                _ => {}
            }
        }
    }
}

fn sanitize_remote_chapters(
    book_id: &str,
    source_id: Option<&str>,
    chapters: Vec<Chapter>,
) -> Vec<Chapter> {
    let mut seen_ids = HashSet::with_capacity(chapters.len());
    let mut out = Vec::with_capacity(chapters.len());
    for (idx, mut ch) in chapters.into_iter().enumerate() {
        if ch.id.is_empty() || ch.remote_id.is_empty() {
            continue;
        }
        ch.book_id = book_id.to_owned();
        if let Some(src) = source_id {
            ch.source_id = src.to_owned();
        }
        if !ch.number.is_finite() {
            ch.number = (idx + 1) as f64;
        }
        if seen_ids.insert(ch.id.clone()) {
            out.push(ch);
        }
    }
    out
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
