//! Non-blocking background worker bridge moving ALL `SourceManager`, WASM,
//! HTTP, repository, and chapter download operations off the E-ink UI thread.
//!
//! Built directly on `kindle_eink_ui::{AppProxy, BackgroundWorker}` so the main
//! `poll(2)` loop wakes cleanly via `WakePipe` only when background results arrive.
//! Reuses a single persistent [`SourceManager`] (keeping its SQLite cache index,
//! live `WasmSourcePool`, RFC 6265 `SourceCookieJar`, and rate-limit state warm
//! across all background jobs).

use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use kindle_eink_ui::{AppProxy, BackgroundWorker};

use crate::domain::{Book, Chapter, DownloadJob, Page, SourceConfig};
use crate::sources::{FetchPriority, RepositorySource, SourceManager};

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
/// page fetch, and background chapter download jobs without ever blocking
/// `EinkApp::update()`.
pub struct SourceWorker {
    worker: BackgroundWorker<Action>,
    proxy: AppProxy<Action>,
    slot: SharedManagerSlot,
    offline: bool,
    paused_chapters: Arc<Mutex<HashSet<String>>>,
    cancelled_chapters: Arc<Mutex<HashSet<String>>>,
}

impl SourceWorker {
    pub fn spawn(
        proxy: AppProxy<Action>,
        data_dir: PathBuf,
        sources: Vec<SourceConfig>,
        offline: bool,
    ) -> io::Result<Self> {
        let worker = BackgroundWorker::new(proxy.clone(), 2, 64)?;
        Ok(Self {
            worker,
            proxy,
            slot: SharedManagerSlot::new(data_dir, sources),
            offline,
            paused_chapters: Arc::new(Mutex::new(HashSet::new())),
            cancelled_chapters: Arc::new(Mutex::new(HashSet::new())),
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

    /// Spawn background chapter downloads, pushing live [`Action::DownloadJobUpdated`]
    /// progress updates to the UI loop via [`AppProxy`].
    pub fn start_chapter_downloads(
        &self,
        book: Book,
        chapters: Vec<(Chapter, Vec<Page>)>,
    ) {
        if self.offline || chapters.is_empty() {
            return;
        }
        if let Ok(mut cancelled) = self.cancelled_chapters.lock() {
            for (ch, _) in &chapters {
                cancelled.remove(&ch.id);
            }
        }
        let slot = self.slot.clone();
        let proxy = self.proxy.clone();
        let paused = Arc::clone(&self.paused_chapters);
        let cancelled = Arc::clone(&self.cancelled_chapters);

        let _ = self.worker.try_submit(move |token| {
            let mgr = match slot.get_or_open() {
                Ok(m) => m,
                Err(err) => {
                    for (ch, _) in chapters {
                        proxy.send(Action::DownloadJobUpdated {
                            job: DownloadJob {
                                chapter_id: ch.id,
                                book_id: book.id.clone(),
                                state: "failed".to_owned(),
                                completed: 0,
                                total: ch.page_count.max(1),
                                error: err.to_string(),
                            },
                            downloaded_pages: None,
                        });
                    }
                    return None;
                }
            };

            for (ch, existing_pages) in chapters {
                if token.is_cancelled()
                    || cancelled
                        .lock()
                        .is_ok_and(|set| set.contains(&ch.id))
                {
                    continue;
                }
                if paused.lock().is_ok_and(|set| set.contains(&ch.id)) {
                    continue;
                }

                let mut pages = if existing_pages.is_empty() {
                    match mgr.pages(&book, &ch) {
                        Ok(list) => list,
                        Err(err) => {
                            proxy.send(Action::DownloadJobUpdated {
                                job: DownloadJob {
                                    chapter_id: ch.id,
                                    book_id: book.id.clone(),
                                    state: "failed".to_owned(),
                                    completed: 0,
                                    total: ch.page_count.max(1),
                                    error: err.to_string(),
                                },
                                downloaded_pages: None,
                            });
                            continue;
                        }
                    }
                } else {
                    existing_pages
                };

                let total = pages.len().max(1) as u32;
                let mut completed = 0u32;
                let mut failed_err: Option<String> = None;
                let mut stopped_early = false;

                proxy.send(Action::DownloadJobUpdated {
                    job: DownloadJob {
                        chapter_id: ch.id.clone(),
                        book_id: book.id.clone(),
                        state: "downloading".to_owned(),
                        completed: 0,
                        total,
                        error: String::new(),
                    },
                    downloaded_pages: None,
                });

                for page in &mut pages {
                    if token.is_cancelled()
                        || cancelled.lock().is_ok_and(|set| set.contains(&ch.id))
                    {
                        stopped_early = true;
                        break;
                    }
                    if paused.lock().is_ok_and(|set| set.contains(&ch.id)) {
                        proxy.send(Action::DownloadJobUpdated {
                            job: DownloadJob {
                                chapter_id: ch.id.clone(),
                                book_id: book.id.clone(),
                                state: "paused".to_owned(),
                                completed,
                                total,
                                error: String::new(),
                            },
                            downloaded_pages: None,
                        });
                        stopped_early = true;
                        break;
                    }

                    if page.local_path.as_ref().is_some_and(|p| p.is_file()) {
                        completed += 1;
                    } else if !page.url.is_empty() {
                        let fetch_res = if book.source_id.is_empty() || book.source_id == "local" {
                            mgr.fetch_page(page, FetchPriority::Background, Some(&ch.id))
                        } else {
                            mgr.fetch_page_for_source(
                                &book.source_id,
                                page,
                                FetchPriority::Background,
                                Some(&ch.id),
                            )
                        };
                        match fetch_res {
                            Ok(local_path) => {
                                page.local_path = Some(local_path);
                                completed += 1;
                            }
                            Err(err) => {
                                failed_err = Some(err.to_string());
                                break;
                            }
                        }
                    } else {
                        completed += 1;
                    }

                    proxy.send(Action::DownloadJobUpdated {
                        job: DownloadJob {
                            chapter_id: ch.id.clone(),
                            book_id: book.id.clone(),
                            state: "downloading".to_owned(),
                            completed,
                            total,
                            error: String::new(),
                        },
                        downloaded_pages: None,
                    });
                }

                if stopped_early {
                    continue;
                }

                if let Some(err) = failed_err {
                    proxy.send(Action::DownloadJobUpdated {
                        job: DownloadJob {
                            chapter_id: ch.id,
                            book_id: book.id.clone(),
                            state: "failed".to_owned(),
                            completed,
                            total,
                            error: err,
                        },
                        downloaded_pages: None,
                    });
                } else {
                    proxy.send(Action::DownloadJobUpdated {
                        job: DownloadJob {
                            chapter_id: ch.id,
                            book_id: book.id.clone(),
                            state: "completed".to_owned(),
                            completed: total,
                            total,
                            error: String::new(),
                        },
                        downloaded_pages: Some(pages),
                    });
                }
            }
            None
        });
    }

    pub fn set_download_paused(&self, chapter_id: &str, paused: bool) {
        if let Ok(mut set) = self.paused_chapters.lock() {
            if paused {
                set.insert(chapter_id.to_owned());
            } else {
                set.remove(chapter_id);
            }
        }
    }

    pub fn cancel_download(&self, chapter_id: &str) {
        if let Ok(mut set) = self.cancelled_chapters.lock() {
            set.insert(chapter_id.to_owned());
        }
    }
}
