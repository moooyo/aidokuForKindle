//! Application state machine and [`EinkApp`] implementation for `aidoku-eink`.
//!
//! Connects `kindle-eink-ui` directly to `aidokuForKindle`'s Slint-free core:
//! - [`crate::store::Store`] (SQLite library, chapters, pages, progress, downloads, preferences)
//! - [`crate::local::LocalLibrary`] (local CBZ/EPUB/folder comic import)
//! - [`crate::sources::SourceManager`] (WASM `wasmi` + local sources)
//! - [`crate::demo`] (deterministic offline demo catalog)
//! - [`crate::imaging`] + [`super::imaging_bridge::MangaImageCache`] (pre-encoded `PhotoRaw` pages)
//! - [`kindle_ime::ImeController`] + [`kindle_eink_ui::TextInputState`] (Pinyin search input)

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use kindle_eink_ui::{
    AdmissionPolicy, AppContext, EinkApp, Gesture, GrayImageRef, KeyboardAction, KeyboardOutcome,
    RefreshIntent, Rotation, SurfaceGeometry, TextInputState, Ui,
};
use kindle_hw::epdc::FrameRenderSpec;
use kindle_hw::frontlight::FRONTLIGHT_MAX_LEVEL;
use kindle_hw::profile::DeviceProfile;
use kindle_hw::refresh::SwipeDirection;
use kindle_hw::refresh_policy::{RefreshPolicyConfig, RefreshPreset};
use kindle_ime::ImeController;

use crate::demo;
use crate::domain::{Book, Bookmark, Chapter, DownloadJob, Page, Preferences, Progress, SourceConfig};
use crate::imaging::{ReaderFit, SpatialDither};
use crate::input::bundled_dictionary;
use crate::local::LocalLibrary;
use crate::reader::ReadingDirection;
use crate::sources::SourceManager;
use crate::store::Store;

use super::EinkAppConfig;
use super::fonts::FontLoadInfo;
use super::imaging_bridge::{
    MangaImageCache, PageCacheKey, make_synthetic_manga_page, prepare_manga_page_preencoded,
    spec_from_geometry,
};
use super::views;

/// Top-level screen in the native E-ink manga client.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Screen {
    #[default]
    Library,
    Browse,
    Search,
    Detail {
        book_id: String,
    },
    Reader,
    History,
    Downloads,
    Settings,
}

impl Screen {
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "library" => Some(Self::Library),
            "browse" | "sources" | "catalog" => Some(Self::Browse),
            "search" => Some(Self::Search),
            "detail" => Some(Self::Detail {
                book_id: String::new(),
            }),
            "reader" => Some(Self::Reader),
            "history" => Some(Self::History),
            "downloads" => Some(Self::Downloads),
            "settings" => Some(Self::Settings),
            _ => None,
        }
    }

    pub fn route_name(&self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::Browse => "browse",
            Self::Search => "search",
            Self::Detail { .. } => "detail",
            Self::Reader => "reader",
            Self::History => "history",
            Self::Downloads => "downloads",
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

/// Library grid sort order.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LibrarySort {
    #[default]
    Recent,
    Title,
    Unread,
}

impl LibrarySort {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Recent => "Recent",
            Self::Title => "Title",
            Self::Unread => "Unread",
        }
    }
}

/// Target field bound to [`ImeController`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SearchTarget {
    CatalogSearch,
}

/// Active reader session state.
#[derive(Clone, Debug)]
pub struct ReaderSession {
    pub book: Book,
    pub chapters: Vec<Chapter>,
    pub chapter_idx: usize,
    pub pages: Vec<Page>,
    pub page_idx: usize,
    pub bookmarked: bool,
    pub current_image: Option<GrayImageRef>,
}

/// All user and system actions handled by [`AidokuEinkApp`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
    // Navigation
    Navigate(Screen),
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
    LibraryPrevPage,
    LibraryNextPage,

    // Browse & Search
    BrowsePrevPage,
    BrowseNextPage,
    FocusSearchInput,
    ClearSearchInput,
    SearchKeyboard(KeyboardAction),
    SubmitSearch,
    SearchPrevPage,
    SearchNextPage,

    // Detail controls
    ToggleLibrary(String),
    DownloadBookChapters(String),
    DetailPrevChapterPage,
    DetailNextChapterPage,

    // Reader controls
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
    SetReaderFit(ReaderFit),
    SetSpatialDither(SpatialDither),
    ToggleCropBorders,

    // Frontlight & Refresh Policy
    SetBrightness(u8),
    SetWarmth(u8),
    ApplyFrontlightPreset(u8, u8),
    SetRefreshPreset(RefreshPreset),
    SetFullRefreshEvery(u32),
    ManualCleanFlash,

    // History / Downloads / Settings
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
    OpenSettingsFrontlight,
    OpenSettingsRefresh,
    CloseSettingsSubPanel,
    DismissToast,

    // Lifecycle
    WarmVisibleCovers,
    FlushReadingProgress,
    EnterSleepCover,
    ExitSleepCover,
    Quit,
}

/// Complete native `kindle-eink-ui` manga application backed by real core stores.
pub struct AidokuEinkApp {
    pub data_dir: PathBuf,
    pub device: DeviceProfile,
    pub demo: bool,
    pub offline: bool,

    pub store: Store,
    pub sources_mgr: Option<SourceManager>,
    pub font_info: Option<FontLoadInfo>,

    pub screen: Screen,
    pub prev_screen: Option<Screen>,
    pub sleep_cover_active: bool,

    // Preferences & display policy
    pub prefs: Preferences,
    pub refresh_preset: RefreshPreset,
    pub full_refresh_every: u32,
    pub fb_spec: FrameRenderSpec,

    // Library state
    pub library_books: Vec<Book>,
    pub categories: Vec<String>,
    pub selected_category_idx: usize,
    pub filter_unread: bool,
    pub filter_downloaded: bool,
    pub sort: LibrarySort,
    pub sort_popover_open: bool,
    pub library_page: usize,

    // Browse state
    pub sources: Vec<SourceConfig>,
    pub active_source_id: Option<String>,
    pub browse_books: Vec<Book>,
    pub browse_page: usize,

    // Search state
    pub search_input: TextInputState,
    pub ime: ImeController<SearchTarget>,
    pub search_results: Vec<Book>,
    pub search_page: usize,

    // Detail state
    pub detail_book: Option<Book>,
    pub detail_chapters: Vec<Chapter>,
    pub detail_chapter_page: usize,

    // Reader state
    pub reader: Option<ReaderSession>,
    pub reader_chrome_visible: bool,
    pub reader_panel: Option<ReaderSubPanel>,
    pub reader_chapter_page: usize,

    // History & Downloads & Settings state
    pub history_entries: Vec<(Progress, Option<Book>, Option<Chapter>)>,
    pub history_page: usize,
    pub downloads: Vec<DownloadJob>,
    pub downloads_page: usize,
    pub settings_sub_panel: Option<ReaderSubPanel>,

    // Caches & transient UI feedback
    pub images: MangaImageCache,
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
    /// comics, initialize `SourceManager`, and prepare the initial screen.
    pub fn open(config: EinkAppConfig, geom: SurfaceGeometry) -> Result<Self> {
        let effective_dir = if config.demo {
            config.data_dir.join("demo")
        } else {
            config.data_dir.clone()
        };
        fs::create_dir_all(&effective_dir)
            .with_context(|| format!("create data dir {}", effective_dir.display()))?;

        let db_path = effective_dir.join("aidoku.sqlite");
        let store = Store::open(&db_path)?;

        if config.demo {
            demo::seed(&store, &effective_dir)?;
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
        let mut sources = store.sources().unwrap_or_default();
        if sources.is_empty() && config.demo {
            sources = demo::sources();
        }
        // Defer WASM SourceManager initialization until Browse/Search/online
        // fetching so cold first-screen startup never pays WASM setup overhead.
        let sources_mgr = None;

        let refresh_preset = prefs.display_mode.to_refresh_preset();
        let full_refresh_every = prefs.refresh_every;

        let mut search_input = TextInputState::new("Search manga title or author...")
            .with_policy(AdmissionPolicy::search_query(128, 64));
        search_input.set_focused(false);

        let cover_thumb_dir = effective_dir.join("cover-thumbs");
        let mut app = Self {
            data_dir: effective_dir,
            device: config.device,
            demo: config.demo,
            offline: config.offline,
            store,
            sources_mgr,
            font_info: None,
            screen: Screen::Library,
            prev_screen: None,
            sleep_cover_active: false,
            prefs,
            refresh_preset,
            full_refresh_every,
            fb_spec: spec_from_geometry(geom),
            library_books: Vec::new(),
            categories: vec!["All".to_owned()],
            selected_category_idx: 0,
            filter_unread: false,
            filter_downloaded: false,
            sort: LibrarySort::Recent,
            sort_popover_open: false,
            library_page: 0,
            sources,
            active_source_id: None,
            browse_books: Vec::new(),
            browse_page: 0,
            search_input,
            ime: ImeController::default(),
            search_results: Vec::new(),
            search_page: 0,
            detail_book: None,
            detail_chapters: Vec::new(),
            detail_chapter_page: 0,
            reader: None,
            reader_chrome_visible: false,
            reader_panel: None,
            reader_chapter_page: 0,
            history_entries: Vec::new(),
            history_page: 0,
            downloads: Vec::new(),
            downloads_page: 0,
            settings_sub_panel: None,
            images: MangaImageCache::new().with_cover_thumb_dir(cover_thumb_dir),
            progress_dirty: false,
            toast_message: None,
        };

        app.reload_library_cached_only();
        app.navigate_initial(config.initial_screen);
        Ok(app)
    }

    /// Lazily instantiate the WASM/HTTP [`SourceManager`] on first online need.
    pub fn ensure_sources_mgr(&mut self) -> Option<&SourceManager> {
        if self.sources_mgr.is_none() && !self.offline {
            self.sources_mgr = SourceManager::new(&self.data_dir, &self.sources).ok();
        }
        self.sources_mgr.as_ref()
    }

    pub fn set_font_info(&mut self, info: FontLoadInfo) {
        self.font_info = Some(info);
    }

    /// Update the active native framebuffer spec (e.g. after rotation or polarity change).
    pub fn set_surface_geometry(&mut self, geom: SurfaceGeometry) {
        let next = spec_from_geometry(geom);
        if self.fb_spec != next {
            self.fb_spec = next;
            self.images.clear_pages();
            if self.reader.is_some() {
                self.prepare_current_reader_page();
            }
        }
    }

    pub fn refresh_policy_config(&self) -> RefreshPolicyConfig {
        let mut cfg = RefreshPolicyConfig::manga_default();
        cfg.preset = self.refresh_preset;
        cfg.reader_full_every = self.full_refresh_every;
        cfg
    }

    fn navigate_initial(&mut self, target: Screen) {
        match target {
            Screen::Library => {
                self.screen = Screen::Library;
            }
            Screen::Browse => {
                self.screen = Screen::Browse;
            }
            Screen::Search => {
                self.screen = Screen::Search;
                self.search_input.open_ime(
                    &mut self.ime,
                    SearchTarget::CatalogSearch,
                    "Search manga",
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
            Screen::Settings => {
                self.screen = Screen::Settings;
            }
        }
    }

    fn reload_library_metadata(&mut self) {
        let all = self.store.books().unwrap_or_default();
        self.library_books = all.into_iter().filter(|b| b.in_library).collect();

        let mut cats = vec!["All".to_owned()];
        for b in &self.library_books {
            let cat = b.category.trim();
            if !cat.is_empty() && !cats.iter().any(|c| c == cat) && cats.len() < 4 {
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
            .unwrap_or("All");
        let mut items: Vec<&Book> = self
            .library_books
            .iter()
            .filter(|b| {
                if active_cat != "All" && b.category.trim() != active_cat {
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
            LibrarySort::Recent => items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at)),
            LibrarySort::Title => items.sort_by(|a, b| a.title.cmp(&b.title)),
            LibrarySort::Unread => items.sort_by(|a, b| b.unread.cmp(&a.unread).then_with(|| a.title.cmp(&b.title))),
        }
        items
    }

    pub fn library_grid_cols(&self) -> usize {
        if self.device.is_scribe() { 4 } else { 3 }
    }

    pub fn library_page_size(&self) -> usize {
        // 2 rows per page: 8 covers on KSC (4x2), 6 covers on KPW6 (3x2).
        self.library_grid_cols() * 2
    }

    pub fn warm_visible_library_covers(&mut self) -> usize {
        self.warm_visible_library_covers_impl(true)
    }

    fn warm_visible_library_covers_impl(&mut self, decode_missing: bool) -> usize {
        let before = self.images.cover_cache_len();
        let page_size = self.library_page_size();
        let start = self.library_page * page_size;
        let visible_books: Vec<Book> = self
            .filtered_library_books()
            .into_iter()
            .skip(start)
            .take(page_size)
            .cloned()
            .collect();
        let (tw, th) = if self.device.is_scribe() {
            (360, 480)
        } else {
            (320, 420)
        };
        for book in &visible_books {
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
        let load_from_path = |images: &mut MangaImageCache, id: &str, p: &Path| {
            if decode_missing {
                images.get_or_load_cover(id, p, target_w, target_h)
            } else {
                images.get_or_load_cached_cover_only(id, p, target_w, target_h)
            }
        };
        if self.demo
            && let Some(demo_path) =
                demo::library_cover(&self.data_dir, book, self.device.is_scribe())
            && demo_path.is_file()
            && let Some(img) = load_from_path(&mut self.images, &book.id, &demo_path)
        {
            return Some(img);
        }
        if !book.cover.is_empty() {
            let p = Path::new(&book.cover);
            if p.is_file()
                && let Some(img) = load_from_path(&mut self.images, &book.id, p)
            {
                return Some(img);
            }
            let rel = self.data_dir.join(&book.cover);
            if rel.is_file()
                && let Some(img) = load_from_path(&mut self.images, &book.id, &rel)
            {
                return Some(img);
            }
        }
        None
    }

    pub fn reload_history(&mut self) {
        let raw = self.store.history().unwrap_or_default();
        self.history_entries = raw
            .into_iter()
            .map(|p| {
                let book = self.store.book(&p.book_id).ok().flatten();
                let chapter = self.store.chapter(&p.chapter_id).ok().flatten();
                (p, book, chapter)
            })
            .collect();
    }

    pub fn reload_downloads(&mut self) {
        self.downloads = self.store.downloads().unwrap_or_default();
    }

    fn open_source_catalog(&mut self, source_id: &str) {
        self.active_source_id = Some(source_id.to_owned());
        self.browse_page = 0;
        let books = if self.demo {
            demo::catalog(&self.store, &self.data_dir, self.device.is_scribe()).unwrap_or_default()
        } else if !self.offline
            && let Some(mgr) = self.ensure_sources_mgr()
            && let Ok(page) = mgr.browse_page(source_id, 1, "popular")
        {
            page.books
        } else {
            self.store.books_for_source(source_id).unwrap_or_default()
        };
        self.browse_books = books;
        let to_warm: Vec<Book> = self.browse_books.iter().take(self.library_page_size()).cloned().collect();
        for b in &to_warm {
            self.load_cover_for_book(b, 320, 420);
        }
    }

    fn execute_search(&mut self) {
        let query = self.search_input.text().trim().to_owned();
        self.search_page = 0;
        if query.is_empty() {
            self.search_results.clear();
            return;
        }
        let q_lower = query.to_ascii_lowercase();
        let mut results: Vec<Book> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        // 1. Local SQLite store search.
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

        // 2. Demo search catalog when in demo mode.
        if self.demo
            && let Ok(groups) = demo::search(&self.store, &self.data_dir, &query)
        {
            for group in groups {
                for book in group.books {
                    if seen.insert(book.id.clone()) {
                        results.push(book);
                    }
                }
            }
        } else if !self.offline {
            let _ = self.ensure_sources_mgr();
            if let Some(mgr) = self.sources_mgr.as_ref() {
                // 3. Online WASM sources search.
                for src in self.sources.iter().filter(|s| s.enabled).take(3) {
                    if let Ok(page) = mgr.search_page(&src.id, &query, 1) {
                        for book in page.books {
                            if seen.insert(book.id.clone()) {
                                results.push(book);
                            }
                        }
                    }
                }
            }
        }

        self.search_results = results;
        let to_warm: Vec<Book> = self.search_results.iter().take(6).cloned().collect();
        for b in &to_warm {
            self.load_cover_for_book(b, 320, 420);
        }
    }

    pub fn open_book_detail(&mut self, book_id: &str) {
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
            if chapters.is_empty()
                && !self.offline
                && let Some(mgr) = self.ensure_sources_mgr()
                && let Ok(fetched) = mgr.chapters(&book)
            {
                let _ = self.store.save_chapters(&book.id, &fetched);
                chapters = fetched;
            }
            self.load_cover_for_book(&book, 400, 560);
            self.prev_screen = Some(self.screen.clone());
            self.detail_book = Some(book.clone());
            self.detail_chapters = chapters;
            self.detail_chapter_page = 0;
            self.screen = Screen::Detail { book_id: book.id };
        }
    }

    pub fn open_reader(
        &mut self,
        book_id: &str,
        chapter_id: Option<&str>,
        page: Option<usize>,
    ) {
        let book = self
            .store
            .book(book_id)
            .ok()
            .flatten()
            .or_else(|| self.detail_book.clone())
            .or_else(|| self.library_books.first().cloned());
        let Some(book) = book else {
            self.toast_message = Some("No manga available to read".to_owned());
            return;
        };

        let mut chapters = self.store.chapters(&book.id).unwrap_or_default();
        if chapters.is_empty() {
            // Synthesize a single playable chapter when no chapters exist yet.
            chapters.push(Chapter {
                id: format!("{}::ch-1", book.id),
                book_id: book.id.clone(),
                source_id: book.source_id.clone(),
                remote_id: "ch-1".to_owned(),
                number: 1.0,
                title: "Chapter 1".to_owned(),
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

        let active_chapter = &chapters[chapter_idx];
        let mut pages = self.store.pages(&active_chapter.id).unwrap_or_default();
        if pages.is_empty()
            && !self.offline
            && let Some(mgr) = self.ensure_sources_mgr()
            && let Ok(fetched) = mgr.pages(&book, active_chapter)
        {
            let _ = self.store.save_pages(&active_chapter.id, &fetched);
            pages = fetched;
        }
        if pages.is_empty() {
            let count = active_chapter.page_count.max(8) as usize;
            pages = (0..count).map(|_| Page::default()).collect();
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

        let bookmarked = self
            .store
            .has_bookmark(&active_chapter.id, initial_page as u32)
            .unwrap_or(false);

        if self.screen != Screen::Reader {
            self.prev_screen = Some(self.screen.clone());
        }
        self.reader = Some(ReaderSession {
            book,
            chapters,
            chapter_idx,
            pages,
            page_idx: initial_page,
            bookmarked,
            current_image: None,
        });
        self.reader_chrome_visible = false;
        self.reader_panel = None;
        self.reader_chapter_page = 0;
        self.screen = Screen::Reader;
        self.prepare_current_reader_page();
        self.persist_reader_progress();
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
            "floyd_steinberg" => SpatialDither::FloydSteinberg,
            "hardware" => SpatialDither::Off,
            _ => SpatialDither::Bayer8,
        }
    }

    /// Decode (or fetch from pre-encoded LRU cache) the active reader page and
    /// pre-encode it into [`Self::fb_spec`] for zero-copy full-screen scanout.
    pub fn prepare_current_reader_page(&mut self) {
        let Some(session) = self.reader.as_ref() else {
            return;
        };
        let chapter_id = session.chapters[session.chapter_idx].id.clone();
        let page_idx = session.page_idx;
        let total_pages = session.pages.len().max(1);
        let page_ref = session.pages.get(page_idx).cloned();

        let fit = self.reader_fit();
        let dither = self.spatial_dither();
        let crop_borders = self.prefs.crop_borders;
        let contrast = self.prefs.contrast;
        let fb_spec = self.fb_spec;

        let key = PageCacheKey {
            chapter_id: chapter_id.clone(),
            page_index: page_idx,
            fb_width: fb_spec.width,
            fb_height: fb_spec.height,
            rotation: fb_spec.rotation,
            invert: fb_spec.invert,
            fit_key: fit.key(),
            dither,
            crop_borders,
            contrast,
        };

        let img = if let Some(cached) = self.images.get_cached_page(&key) {
            cached
        } else {
            let gen_id = self.images.alloc_generation();
            let decoded = page_ref
                .as_ref()
                .and_then(|p| self.read_page_bytes(p))
                .and_then(|bytes| {
                    prepare_manga_page_preencoded(
                        &bytes,
                        fb_spec,
                        fit,
                        dither,
                        crop_borders,
                        contrast,
                        gen_id,
                    )
                    .ok()
                })
                .unwrap_or_else(|| {
                    make_synthetic_manga_page(page_idx, total_pages, fb_spec, dither, gen_id)
                });
            self.images.insert_page(key, decoded.clone());
            decoded
        };

        if let Some(session) = self.reader.as_mut() {
            session.current_image = Some(img);
        }
    }

    /// Pre-warm upcoming pages (`page_idx + 1 ..= page_idx + count`) into the
    /// pre-encoded `FrameRenderSpec` cache so subsequent turns complete in < 3 ms.
    pub fn prewarm_reader_pages(&mut self, count: usize) {
        let Some(session) = self.reader.as_ref() else {
            return;
        };
        let chapter_id = session.chapters[session.chapter_idx].id.clone();
        let start = session.page_idx;
        let total = session.pages.len();
        let pages: Vec<(usize, Page)> = (1..=count)
            .filter_map(|delta| {
                let idx = start + delta;
                session.pages.get(idx).cloned().map(|p| (idx, p))
            })
            .collect();

        let fit = self.reader_fit();
        let dither = self.spatial_dither();
        let crop_borders = self.prefs.crop_borders;
        let contrast = self.prefs.contrast;
        let fb_spec = self.fb_spec;

        for (idx, page_ref) in pages {
            let key = PageCacheKey {
                chapter_id: chapter_id.clone(),
                page_index: idx,
                fb_width: fb_spec.width,
                fb_height: fb_spec.height,
                rotation: fb_spec.rotation,
                invert: fb_spec.invert,
                fit_key: fit.key(),
                dither,
                crop_borders,
                contrast,
            };
            if self.images.get_cached_page(&key).is_some() {
                continue;
            }
            let gen_id = self.images.alloc_generation();
            let decoded = self
                .read_page_bytes(&page_ref)
                .and_then(|bytes| {
                    prepare_manga_page_preencoded(
                        &bytes,
                        fb_spec,
                        fit,
                        dither,
                        crop_borders,
                        contrast,
                        gen_id,
                    )
                    .ok()
                })
                .unwrap_or_else(|| {
                    make_synthetic_manga_page(idx, total.max(1), fb_spec, dither, gen_id)
                });
            self.images.insert_page(key, decoded);
        }
    }

    fn read_page_bytes(&self, page: &Page) -> Option<Vec<u8>> {
        if let Some(ref lp) = page.local_path {
            if lp.is_file() {
                return fs::read(lp).ok();
            }
            let joined = self.data_dir.join(lp);
            if joined.is_file() {
                return fs::read(joined).ok();
            }
        }
        if !self.offline
            && !page.url.is_empty()
            && let Some(mgr) = self.sources_mgr.as_ref()
            && let Ok(cached_path) =
                mgr.fetch_page(page, crate::sources::FetchPriority::Interactive, None)
        {
            return fs::read(cached_path).ok();
        }
        None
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

    fn step_reader_page(&mut self, delta: isize, swipe: Option<SwipeDirection>, ctx: &mut AppContext<Action>) {
        let Some(session) = self.reader.as_mut() else {
            return;
        };
        let total = session.pages.len().max(1);
        let next_idx = if delta > 0 {
            if session.page_idx + 1 < total {
                session.page_idx + 1
            } else if session.chapter_idx + 1 < session.chapters.len() {
                // Advance to next chapter.
                let next_ch = session.chapter_idx + 1;
                let ch_id = session.chapters[next_ch].id.clone();
                let book_id = session.book.id.clone();
                self.open_reader(&book_id, Some(&ch_id), Some(0));
                ctx.request_refresh(RefreshIntent::PageTurn { swipe });
                return;
            } else {
                self.toast_message = Some("End of chapter".to_owned());
                ctx.request_refresh(RefreshIntent::UiNormal);
                return;
            }
        } else if session.page_idx > 0 {
            session.page_idx - 1
        } else if session.chapter_idx > 0 {
            let prev_ch = session.chapter_idx - 1;
            let ch_id = session.chapters[prev_ch].id.clone();
            let book_id = session.book.id.clone();
            self.open_reader(&book_id, Some(&ch_id), Some(0));
            ctx.request_refresh(RefreshIntent::PageTurn { swipe });
            return;
        } else {
            self.toast_message = Some("First page".to_owned());
            ctx.request_refresh(RefreshIntent::UiNormal);
            return;
        };

        session.page_idx = next_idx;
        self.reader_chrome_visible = false;
        self.reader_panel = None;
        self.prepare_current_reader_page();
        // Defer SQLite progress write off the synchronous page-turn path;
        // flushed on CloseReader / EnterSleepCover / Quit / Drop.
        self.progress_dirty = true;
        ctx.request_refresh(RefreshIntent::PageTurn { swipe });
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
            self.toast_message = Some("Place CBZ/EPUB files in data/import/".to_owned());
            return;
        }
        let Ok(local_lib) = LocalLibrary::new(&self.data_dir) else {
            self.toast_message = Some("Local library directory error".to_owned());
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
                self.toast_message = Some(format!("Imported {count} local manga"));
            }
            Ok(_) => {
                self.toast_message = Some("No CBZ/EPUB comics found in data/import/".to_owned());
            }
            Err(err) => {
                self.toast_message = Some(format!("Import failed: {err}"));
            }
        }
    }

    /// Return sleep cover title, subtitle, and optional cover image for `sleep_screen`.
    pub fn sleep_cover_content(&self) -> (String, String, Option<GrayImageRef>) {
        if let Some(ref session) = self.reader {
            let cover = self.images.get_cached_cover(&session.book.id);
            let ch = &session.chapters[session.chapter_idx];
            let sub = format!(
                "{} - Page {} / {}",
                ch.title,
                session.page_idx + 1,
                session.pages.len().max(1)
            );
            return (session.book.title.clone(), sub, cover);
        }
        if let Some(book) = self.library_books.first() {
            let cover = self.images.get_cached_cover(&book.id);
            return (book.title.clone(), "Aidoku on Kindle".to_owned(), cover);
        }
        ("Aidoku".to_owned(), "Kindle E-Ink Manga Reader".to_owned(), None)
    }
}

impl EinkApp for AidokuEinkApp {
    type Action = Action;

    fn update(&mut self, action: Action, ctx: &mut AppContext<Action>) {
        // Clear stale toast on most interactions.
        if !matches!(action, Action::DismissToast) {
            self.toast_message = None;
        }

        match action {
            Action::Navigate(target) => {
                self.sort_popover_open = false;
                self.settings_sub_panel = None;
                match target {
                    Screen::Library => {
                        self.reload_library();
                        self.screen = Screen::Library;
                    }
                    Screen::Browse => {
                        self.screen = Screen::Browse;
                    }
                    Screen::Search => {
                        self.screen = Screen::Search;
                        self.search_input.open_ime(
                            &mut self.ime,
                            SearchTarget::CatalogSearch,
                            "Search manga",
                            false,
                        );
                    }
                    Screen::History => {
                        self.reload_history();
                        self.screen = Screen::History;
                    }
                    Screen::Downloads => {
                        self.reload_downloads();
                        self.screen = Screen::Downloads;
                    }
                    Screen::Settings => {
                        self.screen = Screen::Settings;
                    }
                    Screen::Detail { book_id } => {
                        self.open_book_detail(&book_id);
                    }
                    Screen::Reader => {
                        if let Some(book) = self.detail_book.clone().or_else(|| self.library_books.first().cloned()) {
                            self.open_reader(&book.id, None, None);
                        }
                    }
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::OpenBookDetail(book_id) => {
                self.sort_popover_open = false;
                self.open_book_detail(&book_id);
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::OpenSourceCatalog(source_id) => {
                self.open_source_catalog(&source_id);
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::BackFromSourceCatalog => {
                self.active_source_id = None;
                self.browse_books.clear();
                self.browse_page = 0;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::OpenReader {
                book_id,
                chapter_id,
                page,
            } => {
                self.open_reader(&book_id, chapter_id.as_deref(), page);
                ctx.request_refresh(RefreshIntent::PageTurn { swipe: None });
            }
            Action::CloseReader => {
                self.persist_reader_progress();
                self.reader_chrome_visible = false;
                self.reader_panel = None;
                self.reload_library();
                self.reload_history();
                self.screen = self.prev_screen.take().unwrap_or(Screen::Library);
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SelectCategory(idx) => {
                if idx < self.categories.len() {
                    self.selected_category_idx = idx;
                    self.library_page = 0;
                    self.warm_visible_library_covers();
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleUnreadFilter => {
                self.filter_unread = !self.filter_unread;
                self.library_page = 0;
                self.warm_visible_library_covers();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleDownloadedFilter => {
                self.filter_downloaded = !self.filter_downloaded;
                self.library_page = 0;
                self.warm_visible_library_covers();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleSortPopover => {
                self.sort_popover_open = !self.sort_popover_open;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetLibrarySort(sort) => {
                self.sort = sort;
                self.sort_popover_open = false;
                self.library_page = 0;
                self.warm_visible_library_covers();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::LibraryPrevPage => {
                if self.library_page > 0 {
                    self.library_page -= 1;
                    self.warm_visible_library_covers();
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::LibraryNextPage => {
                let total = self.filtered_library_books().len();
                let page_size = self.library_page_size().max(1);
                let total_pages = total.div_ceil(page_size).max(1);
                if self.library_page + 1 < total_pages {
                    self.library_page += 1;
                    self.warm_visible_library_covers();
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::BrowsePrevPage => {
                if self.browse_page > 0 {
                    self.browse_page -= 1;
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::BrowseNextPage => {
                let page_size = self.library_page_size().max(1);
                let total_pages = self.browse_books.len().div_ceil(page_size).max(1);
                if self.browse_page + 1 < total_pages {
                    self.browse_page += 1;
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::FocusSearchInput => {
                if !self.ime.is_open() {
                    self.search_input.open_ime(
                        &mut self.ime,
                        SearchTarget::CatalogSearch,
                        "Search manga",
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
                        self.toast_message = Some("Search query limit reached".to_owned());
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    }
                    KeyboardOutcome::Changed | KeyboardOutcome::Closed => {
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
            Action::SearchPrevPage => {
                if self.search_page > 0 {
                    self.search_page -= 1;
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::SearchNextPage => {
                let total_pages = self.search_results.len().div_ceil(5).max(1);
                if self.search_page + 1 < total_pages {
                    self.search_page += 1;
                    ctx.request_refresh(RefreshIntent::UiNormal);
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
                        "Added to library".to_owned()
                    } else {
                        "Removed from library".to_owned()
                    });
                    self.reload_library();
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::DownloadBookChapters(book_id) => {
                let jobs: Vec<DownloadJob> = self
                    .detail_chapters
                    .iter()
                    .filter(|c| !c.downloaded)
                    .take(5)
                    .map(|c| DownloadJob {
                        chapter_id: c.id.clone(),
                        book_id: book_id.clone(),
                        state: "queued".to_owned(),
                        completed: 0,
                        total: c.page_count.max(1),
                        error: String::new(),
                    })
                    .collect();
                if jobs.is_empty() {
                    self.toast_message = Some("All chapters already downloaded".to_owned());
                } else {
                    let count = jobs.len();
                    for job in &jobs {
                        let _ = self.store.save_download(job);
                    }
                    self.reload_downloads();
                    self.toast_message = Some(format!("Queued {count} chapter(s) for download"));
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::DetailPrevChapterPage => {
                if self.detail_chapter_page > 0 {
                    self.detail_chapter_page -= 1;
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::DetailNextChapterPage => {
                let total_pages = self.detail_chapters.len().div_ceil(6).max(1);
                if self.detail_chapter_page + 1 < total_pages {
                    self.detail_chapter_page += 1;
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::ReaderNextPage { swipe } => {
                self.step_reader_page(1, swipe, ctx);
            }
            Action::ReaderPrevPage { swipe } => {
                self.step_reader_page(-1, swipe, ctx);
            }
            Action::ReaderSelectChapter(idx) => {
                if let Some(session) = self.reader.as_ref()
                    && let Some(ch) = session.chapters.get(idx)
                {
                    let book_id = session.book.id.clone();
                    let ch_id = ch.id.clone();
                    self.open_reader(&book_id, Some(&ch_id), Some(0));
                    ctx.request_refresh(RefreshIntent::PageTurn { swipe: None });
                }
            }
            Action::ReaderChaptersPrevPage => {
                if self.reader_chapter_page > 0 {
                    self.reader_chapter_page -= 1;
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::ReaderChaptersNextPage => {
                if let Some(ref session) = self.reader {
                    let per_page = if self.device.is_scribe() { 12 } else { 8 };
                    let total_pages = session.chapters.len().div_ceil(per_page).max(1);
                    if self.reader_chapter_page + 1 < total_pages {
                        self.reader_chapter_page += 1;
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    }
                }
            }
            Action::ToggleReaderChrome => {
                self.reader_panel = None;
                self.reader_chrome_visible = !self.reader_chrome_visible;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleReaderPanel(panel) => {
                if self.reader_panel == Some(panel) {
                    self.reader_panel = None;
                } else {
                    self.reader_panel = Some(panel);
                    self.reader_chrome_visible = true;
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::CloseReaderPanel => {
                self.reader_panel = None;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleBookmark => {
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
                        self.toast_message = Some(if active {
                            "Bookmark added".to_owned()
                        } else {
                            "Bookmark removed".to_owned()
                        });
                    }
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetReadingDirection(dir) => {
                self.prefs.reading_direction = match dir {
                    ReadingDirection::LeftToRight => "ltr",
                    ReadingDirection::VerticalPages => "vertical-pages",
                    ReadingDirection::Vertical => "vertical",
                    ReadingDirection::RightToLeft => "rtl",
                }
                .to_owned();
                self.save_preferences();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetReaderFit(fit) => {
                self.prefs.reader_fit = fit.key().to_owned();
                self.save_preferences();
                self.images.clear_pages();
                self.prepare_current_reader_page();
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
                    SpatialDither::FloydSteinberg => {
                        self.prefs.dither = true;
                        self.prefs.dither_method = "floyd_steinberg".to_owned();
                    }
                }
                self.save_preferences();
                self.images.clear_pages();
                self.prepare_current_reader_page();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ToggleCropBorders => {
                self.prefs.crop_borders = !self.prefs.crop_borders;
                self.save_preferences();
                self.images.clear_pages();
                self.prepare_current_reader_page();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetBrightness(level) => {
                self.prefs.brightness = level.min(FRONTLIGHT_MAX_LEVEL);
                self.save_preferences();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetWarmth(level) => {
                self.prefs.warmth = level.min(FRONTLIGHT_MAX_LEVEL);
                self.save_preferences();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ApplyFrontlightPreset(brightness, warmth) => {
                self.prefs.brightness = brightness.min(FRONTLIGHT_MAX_LEVEL);
                self.prefs.warmth = warmth.min(FRONTLIGHT_MAX_LEVEL);
                self.save_preferences();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetRefreshPreset(preset) => {
                self.refresh_preset = preset;
                self.prefs.display_mode = crate::display::DisplayMode::from_refresh_preset(preset);
                self.save_preferences();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::SetFullRefreshEvery(cadence) => {
                self.full_refresh_every = cadence.min(20);
                self.prefs.refresh_every = self.full_refresh_every;
                self.save_preferences();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::ManualCleanFlash => {
                ctx.request_refresh(RefreshIntent::CleanFlash);
            }
            Action::ResumeHistory {
                book_id,
                chapter_id,
                page,
            } => {
                self.open_reader(&book_id, Some(&chapter_id), Some(page));
                ctx.request_refresh(RefreshIntent::PageTurn { swipe: None });
            }
            Action::ClearHistory => {
                let _ = self.store.clear_history();
                self.reload_history();
                self.history_page = 0;
                self.toast_message = Some("Reading history cleared".to_owned());
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::HistoryPrevPage => {
                if self.history_page > 0 {
                    self.history_page -= 1;
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::HistoryNextPage => {
                let total_pages = self.history_entries.len().div_ceil(8).max(1);
                if self.history_page + 1 < total_pages {
                    self.history_page += 1;
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::ToggleDownloadPause(chapter_id) => {
                if let Some(job) = self.downloads.iter().find(|j| j.chapter_id == chapter_id) {
                    let next_state = if job.state == "paused" {
                        "queued"
                    } else {
                        "paused"
                    };
                    let _ = self.store.set_user_download_state(&chapter_id, next_state);
                    self.reload_downloads();
                }
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::DeleteDownload(chapter_id) => {
                let _ = self.store.delete_download(&chapter_id);
                self.reload_downloads();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::DownloadsPrevPage => {
                if self.downloads_page > 0 {
                    self.downloads_page -= 1;
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::DownloadsNextPage => {
                let total_pages = self.downloads.len().div_ceil(8).max(1);
                if self.downloads_page + 1 < total_pages {
                    self.downloads_page += 1;
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::ImportLocalDirectory => {
                self.import_local_comics_from_inbox();
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::OpenSettingsFrontlight => {
                self.settings_sub_panel = Some(ReaderSubPanel::Frontlight);
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::OpenSettingsRefresh => {
                self.settings_sub_panel = Some(ReaderSubPanel::RefreshPolicy);
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::CloseSettingsSubPanel => {
                self.settings_sub_panel = None;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::DismissToast => {
                self.toast_message = None;
                ctx.request_refresh(RefreshIntent::UiNormal);
            }
            Action::WarmVisibleCovers => {
                if self.warm_visible_library_covers() > 0 {
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
            Action::FlushReadingProgress => {
                self.flush_reading_progress();
            }
            Action::EnterSleepCover => {
                self.flush_reading_progress();
                self.sleep_cover_active = true;
                ctx.request_refresh(RefreshIntent::CleanFlash);
            }
            Action::ExitSleepCover => {
                self.sleep_cover_active = false;
                ctx.request_refresh(RefreshIntent::CleanFlash);
            }
            Action::Quit => {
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
            Screen::Search => views::view_search(self, ui),
            Screen::Detail { .. } => views::view_detail(self, ui),
            Screen::Reader => views::view_reader(self, ui),
            Screen::History => views::view_history(self, ui),
            Screen::Downloads => views::view_downloads(self, ui),
            Screen::Settings => views::view_settings(self, ui),
        }
    }

    fn on_gesture(&mut self, gesture: Gesture, ctx: &mut AppContext<Action>) {
        if self.sleep_cover_active {
            return;
        }
        if self.screen == Screen::Reader {
            let rtl = self.reading_direction() != ReadingDirection::LeftToRight;
            match gesture {
                Gesture::Swipe { direction, .. } => match direction {
                    SwipeDirection::Left => {
                        let delta = if rtl { -1 } else { 1 };
                        self.step_reader_page(delta, Some(SwipeDirection::Left), ctx);
                    }
                    SwipeDirection::Right => {
                        let delta = if rtl { 1 } else { -1 };
                        self.step_reader_page(delta, Some(SwipeDirection::Right), ctx);
                    }
                    SwipeDirection::Up => {
                        self.step_reader_page(1, Some(SwipeDirection::Up), ctx);
                    }
                    SwipeDirection::Down => {
                        self.step_reader_page(-1, Some(SwipeDirection::Down), ctx);
                    }
                },
                Gesture::Tap { x, y } => {
                    if self.reader_panel.is_some() {
                        self.reader_panel = None;
                        ctx.request_refresh(RefreshIntent::UiNormal);
                        return;
                    }
                    let t = ctx.theme();
                    let w = t.logical_width as i32;
                    let h = t.logical_height as i32;
                    let in_center_x = x >= (w * 30) / 100 && x <= (w * 70) / 100;
                    let in_center_y = y >= (h * 20) / 100 && y <= (h * 80) / 100;

                    if self.reader_chrome_visible {
                        // Tapping the exposed manga canvas closes the overlay chrome.
                        self.reader_chrome_visible = false;
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    } else if in_center_x && in_center_y {
                        self.reader_chrome_visible = true;
                        ctx.request_refresh(RefreshIntent::UiNormal);
                    } else if x < w / 2 {
                        let delta = if rtl { 1 } else { -1 };
                        self.step_reader_page(delta, None, ctx);
                    } else {
                        let delta = if rtl { -1 } else { 1 };
                        self.step_reader_page(delta, None, ctx);
                    }
                }
                Gesture::LongPress { .. } => {
                    self.reader_chrome_visible = !self.reader_chrome_visible;
                    ctx.request_refresh(RefreshIntent::UiNormal);
                }
            }
        } else if self.sort_popover_open && matches!(gesture, Gesture::Tap { .. }) {
            self.sort_popover_open = false;
            ctx.request_refresh(RefreshIntent::UiNormal);
        }
    }
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Parse rotation degrees into [`Rotation`].
#[allow(dead_code)]
pub const fn rotation_from_degrees(deg: u32) -> Rotation {
    Rotation::from_degrees(deg)
}
