//! Non-blocking background worker bridge moving ALL `SourceManager`, WASM,
//! HTTP, repository, cover decoding, and chapter download operations off the
//! E-ink UI thread.
//!
//! Built directly on `kindle_eink_ui::{AppProxy, BackgroundWorker}` and the
//! production [`crate::downloads::DownloadWorker`] so the main `poll(2)` loop
//! wakes cleanly via `WakePipe` only when background results or download events
//! arrive. Reuses a single persistent [`SourceManager`] (keeping its SQLite
//! cache index, live `WasmSourcePool`, RFC 6265 `SourceCookieJar`, and
//! rate-limit state warm across all background jobs).

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use kindle_comic_kit::{CoverThumbConfig, CoverThumbStore};
use kindle_eink_ui::{AppProxy, BackgroundWorker};
use kindle_imaging::SpatialDither;

use crate::demo;
use crate::domain::{Book, Chapter, DownloadJob, Page, SourceConfig};
use crate::downloads::{DownloadEvent, DownloadOptions, DownloadWorker};
use crate::imaging::decode_gray_raw;
use crate::sources::{FetchPriority, RepositorySource, SourceManager};

use super::imaging_bridge::cover_versioned_key;
use super::state::Action;

/// Aggregate live download queue summary displayed in Settings, Downloads,
/// and the unified reader's `"下载"` extension slot.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DownloadQueueStatus {
    pub active: usize,
    pub queued: usize,
    pub paused: usize,
    pub completed: usize,
    pub failed: usize,
}

impl DownloadQueueStatus {
    pub fn from_jobs(jobs: &[DownloadJob]) -> Self {
        let mut status = Self::default();
        for job in jobs {
            match job.state.as_str() {
                "downloading" => status.active += 1,
                "queued" => status.queued += 1,
                "paused" => status.paused += 1,
                "completed" => status.completed += 1,
                "failed" => status.failed += 1,
                _ => {}
            }
        }
        status
    }

    pub fn pending(&self) -> usize {
        self.active + self.queued
    }
}

#[derive(Clone)]
struct SharedManagerSlot {
    data_dir: PathBuf,
    sources: Arc<RwLock<Vec<SourceConfig>>>,
    manager: Arc<RwLock<Option<Arc<SourceManager>>>>,
}

impl SharedManagerSlot {
    fn new(data_dir: PathBuf, sources: Vec<SourceConfig>) -> Self {
        Self {
            data_dir,
            sources: Arc::new(RwLock::new(sources)),
            manager: Arc::new(RwLock::new(None)),
        }
    }

    fn get_or_open(&self) -> anyhow::Result<Arc<SourceManager>> {
        if let Ok(guard) = self.manager.read()
            && let Some(mgr) = guard.as_ref()
        {
            return Ok(Arc::clone(mgr));
        }
        let sources_snapshot = self
            .sources
            .read()
            .map_err(|_| anyhow::anyhow!("Source config lock poisoned"))?
            .clone();
        let mut guard = self
            .manager
            .write()
            .map_err(|_| anyhow::anyhow!("SourceManager lock poisoned"))?;
        if let Some(mgr) = guard.as_ref() {
            return Ok(Arc::clone(mgr));
        }
        let created = Arc::new(SourceManager::new(&self.data_dir, &sources_snapshot)?);
        *guard = Some(Arc::clone(&created));
        Ok(created)
    }

    fn update_sources(&self, sources: Vec<SourceConfig>) {
        if let Ok(mut guard) = self.sources.write() {
            *guard = sources;
        }
        if let Ok(mut mgr) = self.manager.write() {
            *mgr = None;
        }
    }

    fn sources_snapshot(&self) -> Vec<SourceConfig> {
        self.sources
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

/// Non-blocking handle owned by `AidokuEinkApp` to dispatch source catalog,
/// search, filters, repository install/refresh, chapter/page metadata, remote
/// page fetch, cover decoding, and production [`DownloadWorker`] chapter
/// download jobs without ever blocking `EinkApp::update()`.
pub struct SourceWorker {
    worker: BackgroundWorker<Action>,
    proxy: AppProxy<Action>,
    slot: SharedManagerSlot,
    downloads: DownloadWorker,
    cover_store_lock: Arc<Mutex<()>>,
    offline: bool,
}

impl SourceWorker {
    pub fn spawn(
        proxy: AppProxy<Action>,
        data_dir: PathBuf,
        sources: Vec<SourceConfig>,
        offline: bool,
    ) -> io::Result<Self> {
        let worker = BackgroundWorker::new(proxy.clone(), 2, 64)?;
        let db_path = data_dir.join("aidoku.sqlite");
        let downloads = DownloadWorker::start_initialized_deferred(
            data_dir.clone(),
            db_path,
            DownloadOptions {
                offline,
                page_concurrency: 2,
            },
            false,
        )
        .map_err(|err| io::Error::other(format!("init DownloadWorker: {err:#}")))?;

        let dl_proxy = proxy.clone();
        downloads.set_event_callback(move |event| match event {
            DownloadEvent::Progress(job)
            | DownloadEvent::Completed(job)
            | DownloadEvent::Failed(job)
            | DownloadEvent::StateChanged(job) => {
                dl_proxy.send(Action::DownloadJobUpdated {
                    job,
                    downloaded_pages: None,
                });
            }
            DownloadEvent::Removed { .. }
            | DownloadEvent::BatchAccepted { .. }
            | DownloadEvent::QueueChanged { .. }
            | DownloadEvent::DownloadedMetadataChanged { .. } => {
                dl_proxy.send(Action::DownloadQueueSynced { error: None });
            }
            DownloadEvent::BookRemovalFinished { error, .. } => {
                dl_proxy.send(Action::DownloadQueueSynced { error });
            }
            DownloadEvent::Error(err) => {
                dl_proxy.send(Action::DownloadQueueSynced { error: Some(err) });
            }
            DownloadEvent::Suspended | DownloadEvent::Resumed { .. } => {}
        });

        Ok(Self {
            worker,
            proxy,
            slot: SharedManagerSlot::new(data_dir, sources),
            downloads,
            cover_store_lock: Arc::new(Mutex::new(())),
            offline,
        })
    }

    pub fn update_sources(&mut self, sources: Vec<SourceConfig>) {
        self.slot.update_sources(sources);
    }

    /// Access or initialize the shared pooled [`SourceManager`] (used by tests
    /// and companion cookie import helpers).
    pub fn shared_manager(&self) -> anyhow::Result<Arc<SourceManager>> {
        self.slot.get_or_open()
    }

    /// Asynchronously load a source's browse catalog page off the UI thread.
    pub fn fetch_browse_catalog(&self, source_id: String, page: u32, listing: String) {
        if self.offline {
            return;
        }
        let slot = self.slot.clone();
        let _ = self.worker.try_submit(move |token| {
            if token.is_cancelled() {
                return None;
            }
            let result = slot
                .get_or_open()
                .and_then(|mgr| mgr.browse_page(&source_id, page, &listing));
            if token.is_cancelled() {
                return None;
            }
            Some(match result {
                Ok(sp) => Action::SourceBrowseCompleted {
                    source_id,
                    books: sp.books,
                    error: None,
                },
                Err(err) => Action::SourceBrowseCompleted {
                    source_id,
                    books: Vec::new(),
                    error: Some(err.to_string()),
                },
            })
        });
    }

    /// Asynchronously fetch a source's filter definitions (`get_filters` / `filters.json`).
    pub fn fetch_source_filters(&self, source_id: String) {
        if self.offline {
            return;
        }
        let slot = self.slot.clone();
        let _ = self.worker.try_submit(move |token| {
            if token.is_cancelled() {
                return None;
            }
            let result = slot
                .get_or_open()
                .and_then(|mgr| mgr.filters(&source_id));
            if token.is_cancelled() {
                return None;
            }
            Some(match result {
                Ok(filters) => Action::SourceFiltersLoaded {
                    source_id,
                    filters,
                    error: None,
                },
                Err(err) => Action::SourceFiltersLoaded {
                    source_id,
                    filters: Vec::new(),
                    error: Some(err.to_string()),
                },
            })
        });
    }

    /// Asynchronously fetch a source repository index (`index.min.json`).
    pub fn fetch_repository(&self, url: String) {
        if self.offline {
            return;
        }
        let slot = self.slot.clone();
        let _ = self.worker.try_submit(move |token| {
            if token.is_cancelled() {
                return None;
            }
            let result = slot
                .get_or_open()
                .and_then(|mgr| mgr.fetch_repository(&url));
            if token.is_cancelled() {
                return None;
            }
            Some(match result {
                Ok(repo) => Action::RepositoryLoaded {
                    url,
                    repository: Some(repo),
                    error: None,
                },
                Err(err) => Action::RepositoryLoaded {
                    url,
                    repository: None,
                    error: Some(err.to_string()),
                },
            })
        });
    }

    /// Asynchronously install or update a `.aix` source package from a repository.
    pub fn install_repository_source(&self, source: RepositorySource) {
        if self.offline {
            return;
        }
        let slot = self.slot.clone();
        let _ = self.worker.try_submit(move |token| {
            if token.is_cancelled() {
                return None;
            }
            let result = slot
                .get_or_open()
                .and_then(|mgr| mgr.install_repository_source(&source));
            if token.is_cancelled() {
                return None;
            }
            Some(match result {
                Ok(config) => Action::RepositorySourceInstalled {
                    config: Some(config),
                    error: None,
                },
                Err(err) => Action::RepositorySourceInstalled {
                    config: None,
                    error: Some(err.to_string()),
                },
            })
        });
    }

    /// Asynchronously search enabled online sources off the UI thread.
    pub fn fetch_search(&self, query: String) {
        if self.offline || query.trim().is_empty() {
            return;
        }
        let slot = self.slot.clone();
        let _ = self.worker.try_submit(move |token| {
            if token.is_cancelled() {
                return None;
            }
            let mgr = match slot.get_or_open() {
                Ok(m) => m,
                Err(err) => {
                    return Some(Action::SourceSearchCompleted {
                        query,
                        books: Vec::new(),
                        error: Some(err.to_string()),
                    });
                }
            };
            let sources = slot.sources_snapshot();
            let mut books = Vec::new();
            let mut seen = HashSet::new();
            let mut last_error = None;
            for src in sources.iter().filter(|s| s.enabled && s.kind != "local").take(3) {
                if token.is_cancelled() {
                    return None;
                }
                match mgr.search_page(&src.id, &query, 1) {
                    Ok(sp) => {
                        for b in sp.books {
                            if seen.insert(b.id.clone()) {
                                books.push(b);
                            }
                        }
                    }
                    Err(err) => {
                        last_error = Some(err.to_string());
                    }
                }
            }
            Some(Action::SourceSearchCompleted {
                query,
                books,
                error: last_error,
            })
        });
    }

    /// Asynchronously fetch chapter list for a manga detail screen off the UI thread.
    pub fn fetch_book_chapters(&self, book: Book) {
        if self.offline || book.source_id == "local" {
            return;
        }
        let slot = self.slot.clone();
        let _ = self.worker.try_submit(move |token| {
            if token.is_cancelled() {
                return None;
            }
            let book_id = book.id.clone();
            let res = slot.get_or_open().and_then(|mgr| mgr.chapters(&book));
            if token.is_cancelled() {
                return None;
            }
            Some(match res {
                Ok(chapters) => Action::BookChaptersLoaded {
                    book_id,
                    chapters,
                    error: None,
                },
                Err(err) => Action::BookChaptersLoaded {
                    book_id,
                    chapters: Vec::new(),
                    error: Some(err.to_string()),
                },
            })
        });
    }

    /// Asynchronously fetch page descriptors for an active chapter off the UI thread.
    pub fn fetch_chapter_pages(&self, book: Book, chapter: Chapter) {
        if self.offline || book.source_id == "local" {
            return;
        }
        let slot = self.slot.clone();
        let _ = self.worker.try_submit(move |token| {
            if token.is_cancelled() {
                return None;
            }
            let book_id = book.id.clone();
            let chapter_id = chapter.id.clone();
            let res = slot
                .get_or_open()
                .and_then(|mgr| mgr.pages(&book, &chapter));
            if token.is_cancelled() {
                return None;
            }
            Some(match res {
                Ok(pages) => Action::ChapterPagesLoaded {
                    book_id,
                    chapter_id,
                    pages,
                    error: None,
                },
                Err(err) => Action::ChapterPagesLoaded {
                    book_id,
                    chapter_id,
                    pages: Vec::new(),
                    error: Some(err.to_string()),
                },
            })
        });
    }

    /// Asynchronously fetch a single remote page image into the local disk cache,
    /// injecting per-source cookies and running `process_page_image` when exported.
    pub fn fetch_remote_page(
        &self,
        source_id: String,
        chapter_id: String,
        page_idx: usize,
        page: Page,
    ) {
        if self.offline || page.url.is_empty() {
            return;
        }
        let slot = self.slot.clone();
        let _ = self.worker.try_submit(move |token| {
            if token.is_cancelled() {
                return None;
            }
            let path = slot.get_or_open().ok().and_then(|mgr| {
                if source_id.is_empty() || source_id == "local" {
                    mgr.fetch_page(&page, FetchPriority::Interactive, None).ok()
                } else {
                    mgr.fetch_page_for_source(&source_id, &page, FetchPriority::Interactive, None)
                        .ok()
                }
            });
            if token.is_cancelled() {
                return None;
            }
            Some(Action::RemotePageFetched {
                chapter_id,
                page_idx,
                local_path: path,
            })
        });
    }

    /// Asynchronously decode and cache a book cover thumbnail into the shared
    /// `.g8` [`CoverThumbStore`] off the UI thread, then wake the UI via
    /// [`Action::CoverDecoded`].
    #[allow(clippy::too_many_arguments)]
    pub fn decode_cover(
        &self,
        book_id: String,
        path: PathBuf,
        demo_data_dir: Option<PathBuf>,
        target_w: u32,
        target_h: u32,
        thumb_dir: PathBuf,
        thumb_config: CoverThumbConfig,
    ) {
        let cover_store_lock = Arc::clone(&self.cover_store_lock);
        let _ = self.worker.try_submit(move |token| {
            if token.is_cancelled() {
                return None;
            }
            if let Some(dir) = demo_data_dir.as_deref() {
                let _ = demo::ensure_demo_cover_materialized(dir, &path);
            }
            if let Ok(bytes) = fs::read(&path)
                && let Ok((src_w, src_h, src_gray)) = decode_gray_raw(&bytes)
            {
                let tw = target_w.max(32);
                let th = target_h.max(32);
                let versioned = cover_versioned_key(&book_id, &path);
                if let Ok(_guard) = cover_store_lock.lock() {
                    let mut store = CoverThumbStore::new(thumb_dir, thumb_config);
                    let _ = store.prepare_and_put(
                        &versioned,
                        &src_gray,
                        src_w,
                        src_h,
                        tw,
                        th,
                        SpatialDither::Bayer8,
                    );
                }
            }
            if token.is_cancelled() {
                return None;
            }
            Some(Action::CoverDecoded {
                book_id,
                path,
                target_w,
                target_h,
            })
        });
    }

    /// Enqueue chapter downloads onto the production [`DownloadWorker`] pipeline
    /// (2-way concurrent page fetching, durable cache lease pinning, opt-in
    /// prepared page processing, pause/resume/cancel, and live
    /// [`Action::DownloadJobUpdated`] callbacks via [`AppProxy`]).
    pub fn start_chapter_downloads(&self, book: Book, chapters: Vec<Chapter>) {
        if chapters.is_empty() {
            return;
        }
        if let Err(err) = self.downloads.enqueue_many(&book, &chapters) {
            self.proxy.send(Action::DownloadQueueSynced {
                error: Some(format!("{err:#}")),
            });
        }
    }

    /// Directly enqueue chapters onto [`DownloadWorker`], returning any
    /// validation or queue submission error to the caller.
    pub fn enqueue_chapters(&self, book: &Book, chapters: &[Chapter]) -> anyhow::Result<()> {
        self.downloads.enqueue_many(book, chapters)
    }

    /// Forward logical panel dimensions for opt-in offline prepared-page
    /// processing without spawning the deferred download worker thread.
    pub fn set_download_viewport(&self, width: u32, height: u32) {
        let _ = self.downloads.set_processing_viewport(width, height);
    }

    /// Activate the deferred [`DownloadWorker`] after Frame #1 so any
    /// persisted queued downloads from a prior session resume automatically.
    pub fn activate_downloads(&self) {
        self.downloads.activate_deferred();
    }

    pub fn pause_chapter(&self, chapter_id: &str) {
        let _ = self.downloads.pause(chapter_id);
    }

    pub fn resume_chapter(&self, chapter_id: &str) {
        let _ = self.downloads.resume(chapter_id);
    }

    pub fn set_download_paused(&self, chapter_id: &str, paused: bool) {
        if paused {
            self.pause_chapter(chapter_id);
        } else {
            self.resume_chapter(chapter_id);
        }
    }

    pub fn cancel_chapter(&self, chapter_id: &str) {
        let _ = self.downloads.cancel(chapter_id);
    }

    pub fn cancel_download(&self, chapter_id: &str) {
        self.cancel_chapter(chapter_id);
    }

    pub fn remove_or_cancel_chapter(&self, book_id: &str, chapter_id: &str) {
        let _ = self.downloads.remove_or_cancel(book_id, chapter_id);
    }

    pub fn remove_completed_chapter(&self, chapter_id: &str) {
        let _ = self.downloads.remove_completed(chapter_id);
    }

    pub fn pause_all_downloads(&self) {
        let _ = self.downloads.pause_all();
    }

    pub fn resume_all_downloads(&self) {
        let _ = self.downloads.resume_all();
    }

    pub fn cancel_all_downloads(&self) {
        let _ = self.downloads.cancel_all();
    }

    pub fn suspend_downloads(&self) {
        let _ = self.downloads.pause_for_suspend();
    }

    pub fn resume_downloads(&self, network_ready: bool) {
        let _ = self.downloads.resume_owned(network_ready);
    }

    pub fn shutdown_downloads(&self) {
        self.downloads.shutdown();
    }

    pub fn download_worker(&self) -> &DownloadWorker {
        &self.downloads
    }
}
