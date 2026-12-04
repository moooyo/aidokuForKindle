//! Background preparation of bounded visible cover textures.

use super::*;

const FINAL_LOCAL_GRACE: Duration = Duration::from_millis(40);
const STARTUP_COVER_PUBLICATION_WINDOW: Duration = Duration::from_millis(450);
const MAX_LOCAL_COVER_INFLIGHT: usize = 2;

#[derive(Default)]
struct LastCoverGrace {
    local_hits: HashSet<String>,
    last_local_job: Option<u64>,
    timer: Option<slint::Timer>,
}

impl LastCoverGrace {
    fn eligible(&self, visible: &[String], pending: &str, inflight: Option<u64>) -> bool {
        visible.len() >= 2
            && inflight.is_some()
            && self.last_local_job == inflight
            && visible.iter().any(|id| id == pending)
            && !self.local_hits.contains(pending)
            && visible
                .iter()
                .all(|id| id == pending || self.local_hits.contains(id))
    }

    fn retire(self, mark: &'static str) {
        if self.timer.is_some() {
            crate::reader_timing::mark(mark);
        }
    }
}

pub(super) struct StartupCoverPublication {
    lifecycle_generation: u64,
    source_revision: u64,
    visible: Vec<String>,
    grace: Option<LastCoverGrace>,
}

impl App {
    /// Gather initial cover results during the startup publication interval so
    /// fast local cover batches land in a single clean e-ink refresh instead of
    /// splitting across intermediate repaints. Still flushes immediately once
    /// all visible covers finish. No UI model is changed from the frame observer.
    pub fn begin_startup_cover_publication(&mut self, grace_enabled: bool) {
        self.next_background_ui = Instant::now() + STARTUP_COVER_PUBLICATION_WINDOW;
        self.startup_cover_publication =
            (self.route == "library" && self.modal.is_empty()).then(|| StartupCoverPublication {
                lifecycle_generation: self.lifecycle_generation,
                source_revision: self.source_revision,
                visible: self.visible_cover_ids(),
                grace: grace_enabled.then(LastCoverGrace::default),
            });
    }

    pub(super) fn mark_cover_dirty(&mut self) {
        if self.startup_cover_grace_active() {
            self.cover_ui_dirty = true;
        } else {
            self.background_ui_dirty = true;
        }
    }

    fn startup_cover_grace_active(&self) -> bool {
        self.startup_cover_publication
            .as_ref()
            .is_some_and(|startup| startup.grace.is_some())
    }

    fn retire_startup_cover_grace(&mut self, event: &'static str) {
        if let Some(grace) = self
            .startup_cover_publication
            .as_mut()
            .and_then(|startup| startup.grace.take())
        {
            grace.retire(event);
        }
    }

    pub(super) fn cancel_startup_cover_grace(&mut self) {
        self.retire_startup_cover_grace("startup_cover_last_grace_cancelled");
    }

    fn last_cover_can_wait(&self, startup: &StartupCoverPublication, visible: &[String]) -> bool {
        self.cover_ui_dirty
            && !self.background_ui_dirty
            && !self.shutting_down
            && !self.suspended
            && !self.resume_frame_pending
            && self.route == "library"
            && self.modal.is_empty()
            && self.lifecycle_generation == startup.lifecycle_generation
            && self.source_revision == startup.source_revision
            && self.cover_queue.is_empty()
            && self.cover_pending.len() == 1
            && self.cover_retry_after.is_empty()
            && self.cover_view == startup.visible
            && visible == startup.visible.as_slice()
            && self.cover_inflight.len() == 1
            && self.cover_pending.iter().next().is_some_and(|id| {
                startup
                    .grace
                    .as_ref()
                    .is_some_and(|grace| grace.eligible(visible, id, self.cover_inflight.first().copied()))
            })
    }

    pub(super) fn defer_last_startup_cover(&mut self, now: Instant) -> bool {
        let Some(startup) = &self.startup_cover_publication else {
            return false;
        };
        if startup.grace.is_none() || now < self.next_background_ui {
            return false;
        }
        let end = self.next_background_ui + FINAL_LOCAL_GRACE;
        // Slint deadlines are integer milliseconds. Its single-shot wake can
        // precede the high-resolution deadline by a fraction of a millisecond.
        // A spent timer cannot wake us again, so publish on that same turn.
        let timer_spent = startup
            .grace
            .as_ref()
            .and_then(|grace| grace.timer.as_ref())
            .is_some_and(|timer| !timer.running());
        if now >= end || timer_spent {
            self.retire_startup_cover_grace("startup_cover_last_grace_expired");
            return false;
        }
        if self.cover_pending.len() != 1
            || !self.last_cover_can_wait(startup, &self.visible_cover_ids())
        {
            self.cancel_startup_cover_grace();
            return false;
        }
        let Some(grace) = self
            .startup_cover_publication
            .as_mut()
            .and_then(|startup| startup.grace.as_mut())
        else {
            return false;
        };
        if grace.timer.is_none() {
            // Workers already wake the dispatcher on completion. Wake it once
            // at the original deadline plus 40 ms even if the last item stalls.
            let ui = self.ui.clone();
            let timer = slint::Timer::default();
            let remaining = end.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let millis = remaining.as_nanos().div_ceil(1_000_000) as u64;
            timer.start(
                slint::TimerMode::SingleShot,
                Duration::from_millis(millis),
                move || {
                    if let Some(ui) = ui.upgrade() {
                        ui.global::<Commands>().invoke_job_ready();
                    }
                },
            );
            grace.timer = Some(timer);
            crate::reader_timing::mark("startup_cover_last_grace_started");
        }
        true
    }

    pub(super) fn startup_cover_publication_due(&mut self) -> bool {
        if self.startup_cover_publication.is_none()
            || self.cover_work_pending()
            || !self.cover_pending.is_empty()
        {
            return false;
        }
        let visible = self.visible_cover_ids();
        self.finish_startup_cover_publication(&visible)
    }

    fn finish_startup_cover_publication(&mut self, visible: &[String]) -> bool {
        let Some(startup) = self.startup_cover_publication.as_ref() else {
            return false;
        };
        if self.shutting_down
            || self.suspended
            || self.resume_frame_pending
            || self.route != "library"
            || !self.modal.is_empty()
            || self.lifecycle_generation != startup.lifecycle_generation
            || self.source_revision != startup.source_revision
            || visible != startup.visible.as_slice()
        {
            self.cancel_startup_cover_grace();
            self.startup_cover_publication = None;
            return false;
        }
        if self.cover_work_pending()
            || !self.cover_pending.is_empty()
            || self.cover_view.as_slice() != visible
        {
            return false;
        }
        // Retire this one-time opportunity even if no pixels changed or a
        // failed cover is waiting for its normal retry/publication cadence.
        let publish = (self.background_ui_dirty || self.cover_ui_dirty)
            && !visible
                .iter()
                .any(|id| self.cover_retry_after.contains_key(id));
        if let Some(grace) = self.startup_cover_publication.take().and_then(|s| s.grace)
            && grace.timer.is_some()
        {
            let event = if !publish || !visible.iter().all(|id| grace.local_hits.contains(id)) {
                "startup_cover_last_grace_cancelled"
            } else if Instant::now() >= self.next_background_ui + FINAL_LOCAL_GRACE {
                "startup_cover_last_grace_expired"
            } else {
                "startup_cover_last_grace_completed"
            };
            grace.retire(event);
        }
        publish
    }

    pub(super) fn request_covers(&mut self, _books: &[Book]) -> Result<()> {
        // A result may contain hundreds of books. Only the currently visible
        // rows are eligible for the single cover worker after sync_view.
        self.cover_view.clear();
        self.visible_library_books.clear();
        Ok(())
    }

    pub(super) fn visible_cover_ids(&self) -> Vec<String> {
        let Some(ui) = self.ui.upgrade() else {
            return Vec::new();
        };
        let state = ui.global::<State>();
        let large = self.platform.profile().is_scribe();
        let mut ids = Vec::new();
        match self.route.as_str() {
            "library" => {
                if state.get_library_count() > 0 && (large || !self.selection_mode) {
                    ids.push(state.get_current_book().id.to_string());
                }
                let books = state.get_books();
                for row in 0..books.row_count() {
                    if let Some(book) = books.row_data(row) {
                        ids.push(book.id.to_string());
                    }
                }
            }
            "detail" if large || self.page == 1 => {
                ids.push(state.get_current_book().id.to_string());
            }
            "catalog" => {
                let books = state.get_catalog();
                for row in 0..books.row_count() {
                    if let Some(book) = books.row_data(row) {
                        ids.push(book.id.to_string());
                    }
                }
            }
            "search" => {
                let typing = self.keyboard_target == "search"
                    && (self.modal == "keyboard"
                        || self.modal == "choices" && self.modal_context == "search-scope:typing");
                if typing {
                    let books = state.get_search_local_matches();
                    for row in 0..books.row_count() {
                        if let Some(book) = books.row_data(row) {
                            ids.push(book.id.to_string());
                        }
                    }
                } else if !typing {
                    let groups = state.get_search_groups();
                    for row in 0..groups.row_count() {
                        if let Some(group) = groups.row_data(row) {
                            for item in 0..group.books.row_count() {
                                if let Some(book) = group.books.row_data(item) {
                                    ids.push(book.id.to_string());
                                }
                            }
                        }
                    }
                }
            }
            "history" => {
                let history = state.get_history();
                for row in 0..history.row_count() {
                    if let Some(book) = history.row_data(row) {
                        ids.push(book.id.to_string());
                    }
                }
            }
            "settings" if state.get_settings_section() == "wifi-sleep-exit" => {
                ids.push(state.get_current_book().id.to_string());
            }
            _ => {}
        }
        if self.modal == "downloads" {
            let queue = state.get_download_queue();
            for row in 0..queue.row_count() {
                if let Some(job) = queue.row_data(row) {
                    ids.push(job.book_id.to_string());
                }
            }
        }
        if self.modal == "choices" && self.modal_context == "migration" {
            let candidates = state.get_migration_candidates();
            for row in 0..candidates.row_count() {
                if let Some(book) = candidates.row_data(row) {
                    ids.push(book.id.to_string());
                }
            }
        }
        let mut unique = HashSet::new();
        ids.retain(|id| !id.is_empty() && unique.insert(id.clone()));
        ids
    }

    fn visible_cover_book(&self, id: &str) -> Result<Option<Book>> {
        if let Some(book) = self.migration_cover_book(id) {
            return Ok(Some(book));
        }
        self.cover_book_for_view(id)
    }

    fn visible_cover_options(&self, id: &str) -> ImageOptions {
        let large_detail = self.platform.profile().is_scribe()
            && self.route == "detail"
            && self.current_book_id.as_deref() == Some(id);
        let (width, height) = if large_detail { (612, 840) } else { (376, 514) };
        cover_options(width, height)
    }

    fn prepared_cover(&self, book: &Book, options: &ImageOptions) -> bool {
        let path = self
            .cover_paths
            .get(&book.id)
            .filter(|_| self.cover_uris.get(&book.id) == Some(&book.cover));
        let image = path
            .and_then(|path| self.cover_cache.get(&(book.id.clone(), path.clone())))
            .or_else(|| {
                self.cover_cache
                    .get(&(book.id.clone(), PathBuf::from(&book.cover)))
            });
        image.is_some_and(|image| {
            let size = image.size();
            cover_pixels_fit(size.width, size.height, options)
        })
    }

    fn retain_visible_cover_state(&mut self, needed: &HashSet<String>) {
        self.cover_cache.retain(|(id, _), _| needed.contains(id));
        self.cover_paths.retain(|id, _| needed.contains(id));
        self.cover_uris.retain(|id, _| needed.contains(id));
        self.cover_retry_after.retain(|id, _| needed.contains(id));
        self.cover_pending.retain(|id| needed.contains(id));
        self.cover_queue.retain(|book| needed.contains(&book.id));
    }

    pub(super) fn refresh_visible_covers(&mut self) -> Result<bool> {
        if self.shutting_down || self.suspended || self.resume_frame_pending {
            return Ok(false);
        }
        let now = Instant::now();
        if self
            .cover_retry_after
            .values()
            .any(|deadline| *deadline <= now)
        {
            self.cover_retry_after.retain(|_, deadline| *deadline > now);
            self.cover_view.clear();
        }
        let visible = self.visible_cover_ids();
        let needed = visible.iter().cloned().collect::<HashSet<_>>();
        self.retain_visible_cover_state(&needed);
        // A one-book library and its detail view can have identical IDs while
        // the detail cover needs a larger resident texture.
        let needs_larger_texture = visible.iter().any(|id| {
            if self.cover_pending.contains(id) || self.cover_retry_after.contains_key(id) {
                return false;
            }
            let Some(path) = self.cover_paths.get(id) else {
                return false;
            };
            self.cover_cache
                .get(&(id.clone(), path.clone()))
                .is_some_and(|image| {
                    let size = image.size();
                    !cover_pixels_fit(size.width, size.height, &self.visible_cover_options(id))
                })
        });
        if visible != self.cover_view || needs_larger_texture {
            self.cover_view = visible.clone();
            for id in visible {
                if self.cover_pending.contains(&id) || self.cover_retry_after.contains_key(&id) {
                    continue;
                }
                let Some(book) = self.visible_cover_book(&id)? else {
                    continue;
                };
                if book.cover.is_empty()
                    || self.prepared_cover(&book, &self.visible_cover_options(&id))
                {
                    continue;
                }
                if self.cover_pending.insert(id) {
                    self.cover_queue.push_back(book);
                }
            }
        }
        self.start_cover_job()
    }

    pub(super) fn start_cover_job(&mut self) -> Result<bool> {
        if self.shutting_down
            || self.suspended
            || self.resume_frame_pending
            || self.cover_inflight.len() >= MAX_LOCAL_COVER_INFLIGHT
            || self.platform.startup_render_pending()
        {
            return Ok(false);
        }
        while self.cover_inflight.len() < MAX_LOCAL_COVER_INFLIGHT {
            let Some(queued) = self.cover_queue.pop_front() else {
                break;
            };
            let id = queued.id;
            if !self.cover_view.contains(&id) {
                self.cover_pending.remove(&id);
                continue;
            }
            let Some(book) = self.visible_cover_book(&id)? else {
                self.cover_pending.remove(&id);
                continue;
            };
            let options = self.visible_cover_options(&id);
            if book.cover.is_empty() || self.prepared_cover(&book, &options) {
                self.cover_pending.remove(&id);
                continue;
            }
            let migration_origin = self.modal_context == "migration"
                && self.current_book_id.as_deref() == Some(id.as_str());
            let allow_network = !self.options.offline
                && !self.options.demo
                && !self.resume_network_pending
                && !migration_origin;
            let local_only = book.source_id == "local" || !allow_network;
            if !local_only && !self.cover_inflight.is_empty() {
                self.cover_queue.push_front(book);
                break;
            }
            let final_local = self.startup_cover_grace_active()
                && self.cover_queue.is_empty()
                && book.source_id == "local";
            // Reuse the same snapshot source_jobs needs for manager creation.
            // Looking up a disabled origin must not call configuration(), which
            // rejects it before its existing cache aliases can be inspected.
            let result = (|| -> Result<u64> {
                let configurations = match self.source_configurations.as_ref() {
                    Some(configurations) => configurations.clone(),
                    None => {
                        let configurations = Arc::new(self.store.sources()?);
                        self.source_configurations = Some(configurations.clone());
                        configurations
                    }
                };
                let configuration = configurations
                    .iter()
                    .find(|source| source.id == book.source_id)
                    .cloned();
                self.spawn_job_kind(false, JobKind::Cover(id.clone()), move |manager| {
                    prepare_cover(manager, book, options, allow_network, configuration)
                })
            })();
            match result {
                Ok(job) => {
                    self.cover_inflight.push(job);
                    if final_local
                        && let Some(grace) = self
                            .startup_cover_publication
                            .as_mut()
                            .and_then(|startup| startup.grace.as_mut())
                    {
                        grace.last_local_job = Some(job);
                    }
                    if !local_only {
                        break;
                    }
                }
                Err(error) => {
                    self.cover_pending.remove(&id);
                    self.cover_retry_after
                        .insert(id.clone(), Instant::now() + Duration::from_secs(30));
                    eprintln!("aidoku: cover {id}: {error:#}");
                }
            }
        }
        Ok(false)
    }

    pub(super) fn accept_cover(
        &mut self,
        context: &JobContext,
        id: String,
        uri: String,
        path: PathBuf,
        image: prepared_pixels::PreparedPixels,
        local_derivative_hit: bool,
    ) -> Result<()> {
        self.cover_pending.remove(&id);
        self.cover_retry_after.remove(&id);
        if self.shutting_down
            || self.suspended
            || self.resume_frame_pending
            || context.lifecycle_generation != self.lifecycle_generation
            || context.source_revision != self.source_revision
        {
            self.cover_view.clear();
            return Ok(());
        }
        let visible = self.visible_cover_ids();
        let needed = visible.iter().cloned().collect::<HashSet<_>>();
        self.retain_visible_cover_state(&needed);
        if !needed.contains(&id) {
            return Ok(());
        }
        let Some(book) = self.visible_cover_book(&id)? else {
            self.cover_view.clear();
            return Ok(());
        };
        if book.cover != uri {
            self.cover_view.clear();
            return Ok(());
        }
        anyhow::ensure!(
            image.width() > 0 && image.height() > 0,
            "The prepared cover contains no pixels"
        );
        let texture = image.into_image();
        if let Some(startup) = &mut self.startup_cover_publication
            && let Some(grace) = &mut startup.grace
        {
            if local_derivative_hit && book.source_id == "local" && startup.visible == visible {
                grace.local_hits.insert(id.clone());
            } else {
                self.cancel_startup_cover_grace();
            }
        }
        self.cover_cache
            .retain(|(cached_id, _), _| cached_id != &id);
        self.cover_cache.insert((id.clone(), path.clone()), texture);
        self.cover_uris.insert(id.clone(), uri);
        self.cover_paths.insert(id, path);
        if self.modal == "downloads" {
            self.download_ui_dirty = true;
        }
        Ok(())
    }
}

pub(super) fn cover_options(width: u32, height: u32) -> ImageOptions {
    ImageOptions {
        media_acceleration: Default::default(),
        width,
        height,
        crop_borders: false,
        dither: true,
        hardware_dither: false,
        spatial_dither: None,
        contrast: 0,
    }
}

fn cover_pixels_fit(width: u32, height: u32, options: &ImageOptions) -> bool {
    width > 0 && height > 0 && (width >= options.width || height >= options.height)
}

pub(super) fn local_cover_path(cover: &str, local_source: bool) -> Result<Option<PathBuf>> {
    if let Ok(url) = url::Url::parse(cover) {
        if url.scheme() == "file" {
            return url
                .to_file_path()
                .map(Some)
                .map_err(|_| anyhow::anyhow!("The local cover URI is not a filesystem path"));
        }
        if !local_source && !windows_drive_path(cover) {
            return Ok(None);
        }
    }
    let path = PathBuf::from(cover);
    Ok((local_source || path.is_absolute() || windows_drive_path(cover)).then_some(path))
}

fn windows_drive_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

pub(super) fn remote_cover_identity(book: &Book, configuration: &SourceConfig) -> Result<String> {
    // Include credentials and request options without persisting plaintext in
    // an alias or render key. Listing labels and connection verification are
    // derived UI metadata updated without invalidating the source pool.
    let mut configuration = configuration.clone();
    configuration.options.remove("_cached_listings");
    configuration.options.remove("_connection_verified");
    // Disabling a source closes network admission without changing the bytes
    // or credentials of its already cached images.
    configuration.enabled = true;
    cover_identity_with_configuration(book, &configuration)
}

fn cover_identity_with_configuration(book: &Book, configuration: &SourceConfig) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"aidoku-cover-source-v2");
    for value in [book.id.as_bytes(), book.cover.as_bytes()] {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value);
    }
    let configuration = serde_json::to_vec(configuration)?;
    hash.update((configuration.len() as u64).to_le_bytes());
    hash.update(configuration);
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn legacy_metadata_cover_identities(
    book: &Book,
    configuration: &SourceConfig,
) -> Result<Vec<String>> {
    // C3 excluded cached listings but retained the boolean verification salt.
    // Only that known UI metadata varies: account credentials, source kind,
    // version, URI, and every request option remain exactly current.
    let mut configuration = configuration.clone();
    configuration.enabled = true;
    configuration.options.remove("_cached_listings");
    let first = configuration
        .options
        .get("_connection_verified")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    [first, !first]
        .into_iter()
        .map(|verified| {
            configuration
                .options
                .insert("_connection_verified".into(), json!(verified));
            cover_identity_with_configuration(book, &configuration)
        })
        .collect()
}

pub(super) fn cover_source_alias(identity: &str) -> String {
    format!("cover-source-v2:{identity}")
}

fn cover_render_alias(identity: &str, options: &ImageOptions) -> String {
    format!(
        "cover-render-v2:{identity}:{}x{}:{}:{}:{}",
        options.width, options.height, options.crop_borders, options.dither, options.contrast
    )
}

pub(super) fn local_cover_render_alias(
    book: &Book,
    raw: &Path,
    rendered: &crate::render_cache::RenderedPage,
    options: &ImageOptions,
) -> Option<String> {
    if rendered.cache_path.as_path() == raw {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(b"aidoku-local-cover-render-v2");
    let path = rendered.cache_path.to_string_lossy();
    for value in [book.id.as_bytes(), book.cover.as_bytes(), path.as_bytes()] {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value);
    }
    Some(cover_render_alias(
        &format!("{:x}", hash.finalize()),
        options,
    ))
}

pub(super) fn cover_source_allows_network(configuration: &SourceConfig) -> bool {
    configuration.enabled
        && matches!(
            configuration.kind.to_ascii_lowercase().as_str(),
            "komga" | "kavita" | "suwayomi" | "mangadex" | "wasm"
        )
}

fn prepare_cover(
    manager: Arc<SourceManager>,
    book: Book,
    options: ImageOptions,
    allow_network: bool,
    configuration: Option<SourceConfig>,
) -> Result<JobResult> {
    crate::reader_timing::mark("cover_preparation_started");
    let result = imaging::with_background_decode(None, || {
        prepare_cover_pixels(manager, book, options, allow_network, configuration)
    });
    crate::reader_timing::mark("cover_preparation_finished");
    result
}

fn prepare_cover_pixels(
    manager: Arc<SourceManager>,
    book: Book,
    options: ImageOptions,
    allow_network: bool,
    configuration: Option<SourceConfig>,
) -> Result<JobResult> {
    let cache = manager.cache();
    let local = local_cover_path(&book.cover, book.source_id == "local")?.or_else(|| {
        (url::Url::parse(&book.cover).is_err() && Path::new(&book.cover).is_file())
            .then(|| PathBuf::from(&book.cover))
    });
    let local_path = local.is_some();
    let rendered = if let Some(path) = local {
        let raw = fs::canonicalize(&path).context("Resolve the local cover image")?;
        let request = Page {
            local_path: Some(path),
            ..Page::default()
        };
        let rendered = crate::render_cache::render_local_cover(cache, &request, &raw, &options)?;
        if rendered.memory_hit {
            crate::reader_timing::mark("cover_local_derivative_memory_hit");
        }
        crate::reader_timing::mark(if rendered.cache_hit {
            "cover_local_derivative_reused"
        } else {
            "cover_local_derivative_prepared"
        });
        manager
            .network_control()
            .check_epoch(manager.network_epoch())?;
        if let Some(alias) = local_cover_render_alias(&book, &raw, &rendered, &options) {
            publish_rendered_cover_alias(cache, &alias, &raw, &rendered);
        }
        rendered
    } else {
        let configuration = configuration.context("The cover source is not installed")?;
        let allow_network = allow_network && cover_source_allows_network(&configuration);
        let identity = remote_cover_identity(&book, &configuration)?;
        let source_alias = cover_source_alias(&identity);
        let render_alias = cover_render_alias(&identity, &options);
        // This synthetic identity is used only for rendering. Resolving a real
        // cover request can evaluate WASM or log in, so cache-only work never
        // calls cover_page(), even when the image URL already looks complete.
        let render_identity = Page {
            url: format!("aidoku-cover:{identity}"),
            ..Page::default()
        };
        let raw = cache.lookup_alias(&source_alias)?;
        // A concurrent clear can remove the artifact between alias lookup and
        // leasing. That is a cache miss, so the processed fallback still runs.
        let leased_raw = raw.and_then(|raw| cache.lease_path(&raw).ok().map(|lease| (raw, lease)));
        if let Some((raw, _lease)) = leased_raw {
            let rendered = crate::render_cache::render(
                cache,
                &render_identity,
                &raw,
                &options,
                false,
                0,
                1.0,
            )?;
            manager
                .network_control()
                .check_epoch(manager.network_epoch())?;
            publish_rendered_cover_alias(cache, &render_alias, &raw, &rendered);
            rendered
        } else if let Some(rendered) =
            crate::render_cache::load_alias(cache, &render_alias, &options)?
        {
            rendered
        } else if let Some(rendered) = migrate_legacy_cover_aliases(
            manager.as_ref(),
            &book,
            &configuration,
            &identity,
            &options,
        )? {
            rendered
        } else {
            anyhow::ensure!(
                allow_network,
                "The cover image is not available in the offline cache"
            );
            let request = manager.cover_page(&book)?;
            let raw = manager.fetch_page_for_source(
                &book.source_id,
                &request,
                FetchPriority::Background,
                None,
            )?;
            let _lease = cache.lease_path(&raw)?;
            let rendered = crate::render_cache::render(
                cache,
                &render_identity,
                &raw,
                &options,
                false,
                0,
                1.0,
            )?;
            manager
                .network_control()
                .check_epoch(manager.network_epoch())?;
            if let Err(error) = cache.set_alias(&source_alias, &raw) {
                eprintln!("aidoku: cover source alias: {error:#}");
            }
            publish_rendered_cover_alias(cache, &render_alias, &raw, &rendered);
            rendered
        }
    };
    manager
        .network_control()
        .check_epoch(manager.network_epoch())?;
    crate::reader_timing::mark("cover_render_ready");
    Ok(JobResult::Cover {
        local_derivative_hit: local_path && rendered.cache_hit,
        id: book.id,
        uri: book.cover,
        path: rendered.cache_path,
        image: prepared_pixels::prepare(rendered.image),
    })
}

fn migrate_legacy_cover_aliases(
    manager: &SourceManager,
    book: &Book,
    configuration: &SourceConfig,
    identity: &str,
    options: &ImageOptions,
) -> Result<Option<crate::render_cache::RenderedPage>> {
    let cache = manager.cache();
    let source_alias = cover_source_alias(identity);
    let render_alias = cover_render_alias(identity, options);
    let render_identity = Page {
        url: format!("aidoku-cover:{identity}"),
        ..Page::default()
    };
    let legacy_identities = legacy_metadata_cover_identities(book, configuration)?;
    // Every known raw source takes precedence over every legacy derivative,
    // including one saved under the other verification metadata value.
    for legacy_identity in &legacy_identities {
        manager
            .network_control()
            .check_epoch(manager.network_epoch())?;
        let raw = cache.lookup_alias(&cover_source_alias(&legacy_identity))?;
        let leased_raw = raw.and_then(|raw| cache.lease_path(&raw).ok().map(|lease| (raw, lease)));
        if let Some((raw, _lease)) = leased_raw {
            // A present source wins over an older derivative. Rendering from
            // its validated fingerprint also produces the canonical key.
            let rendered =
                crate::render_cache::render(cache, &render_identity, &raw, options, false, 0, 1.0)?;
            manager
                .network_control()
                .check_epoch(manager.network_epoch())?;
            if let Err(error) = cache.set_alias(&source_alias, &raw) {
                eprintln!("aidoku: promoted cover source alias: {error:#}");
            }
            publish_rendered_cover_alias(cache, &render_alias, &raw, &rendered);
            return Ok(Some(rendered));
        }
    }
    for legacy_identity in &legacy_identities {
        manager
            .network_control()
            .check_epoch(manager.network_epoch())?;
        if let Some(rendered) = crate::render_cache::load_alias(
            cache,
            &cover_render_alias(&legacy_identity, options),
            options,
        )? {
            // Keep the validated artifact alive only through alias promotion;
            // the returned pixel Arc does not retain a persistent disk lease.
            let Ok(_lease) = cache.lease_path(&rendered.cache_path) else {
                continue;
            };
            manager
                .network_control()
                .check_epoch(manager.network_epoch())?;
            publish_processed_cover_alias(cache, &render_alias, &rendered.cache_path);
            return Ok(Some(rendered));
        }
    }
    Ok(None)
}

fn publish_rendered_cover_alias(
    cache: &crate::cache::CacheManager,
    render_alias: &str,
    raw: &Path,
    rendered: &crate::render_cache::RenderedPage,
) {
    // render() can intentionally fall back to an unpersisted raw path under
    // storage pressure. Such a file is not a processed PNG alias.
    if rendered.cache_path.as_path() == raw {
        return;
    }
    publish_processed_cover_alias(cache, render_alias, &rendered.cache_path);
}

fn publish_processed_cover_alias(cache: &crate::cache::CacheManager, alias: &str, path: &Path) {
    if let Err(error) = cache.ensure_processed_cover_alias(alias, path) {
        eprintln!("aidoku: cover rendered alias: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Luma};
    use std::io::Cursor;

    fn pending_startup_publication(app: &mut App, visible: &[String]) {
        app.startup_cover_publication = Some(StartupCoverPublication {
            lifecycle_generation: app.lifecycle_generation,
            source_revision: app.source_revision,
            visible: visible.to_vec(),
            grace: None,
        });
        app.cover_view = visible.to_vec();
        app.background_ui_dirty = true;
        app.next_background_ui = Instant::now() + Duration::from_secs(5);
    }

    fn last_job(app: &mut App, ids: &[String]) {
        pending_startup_publication(app, ids);
        app.background_ui_dirty = false;
        app.cover_ui_dirty = true;
        app.cover_inflight = vec![17];
        app.cover_pending = HashSet::from([ids[1].clone()]);
        let grace = app
            .startup_cover_publication
            .as_mut()
            .unwrap()
            .grace
            .insert(LastCoverGrace::default());
        grace.local_hits.insert(ids[0].clone());
        grace.last_local_job = Some(17);
    }

    #[test]
    fn disabled_grace_keeps_ordinary_dirty_and_final_publication() {
        let mut fixture = crate::app::tests::DemoRouteFixture::new(
            "library",
            crate::platform::DeviceProfile::Pw5,
            false,
        );
        let app = &mut fixture.app;
        app.begin_startup_cover_publication(false);
        assert!(
            app.startup_cover_publication
                .as_ref()
                .unwrap()
                .grace
                .is_none()
        );
        app.mark_cover_dirty();
        assert!(app.background_ui_dirty);
        assert!(!app.cover_ui_dirty);
        assert!(!app.defer_last_startup_cover(app.next_background_ui));
        let visible = app.visible_cover_ids();
        app.cover_view = visible.clone();
        assert!(app.finish_startup_cover_publication(&visible));
        assert!(!app.finish_startup_cover_publication(&visible));
    }

    #[test]
    fn cancelling_grace_does_not_discard_unpublished_pixels() {
        let mut fixture = crate::app::tests::DemoRouteFixture::new(
            "library",
            crate::platform::DeviceProfile::Pw5,
            false,
        );
        let app = &mut fixture.app;
        app.begin_startup_cover_publication(true);
        app.mark_cover_dirty();
        assert!(!app.background_ui_dirty);
        assert!(app.capture_projection_pending());
        app.cancel_startup_cover_grace();
        assert!(!app.defer_last_startup_cover(app.next_background_ui));
        assert!(app.capture_projection_pending());
        let visible = app.visible_cover_ids();
        app.cover_view = visible.clone();
        assert!(app.finish_startup_cover_publication(&visible));
    }

    #[test]
    fn grace_requires_only_cover_work_and_a_single_owned_final_local_job() {
        let mut fixture = crate::app::tests::DemoRouteFixture::new(
            "library",
            crate::platform::DeviceProfile::Pw5,
            false,
        );
        let app = &mut fixture.app;
        let ids = ["a".to_owned(), "b".to_owned()];
        let eligible = |app: &App| {
            app.last_cover_can_wait(app.startup_cover_publication.as_ref().unwrap(), &ids)
        };
        last_job(app, &ids);
        assert!(eligible(app));
        assert!(
            !app.last_cover_can_wait(app.startup_cover_publication.as_ref().unwrap(), &ids[..1])
        );
        app.background_ui_dirty = true;
        assert!(!eligible(app));
        app.background_ui_dirty = false;
        app.cover_inflight = vec![18];
        assert!(!eligible(app));
        app.cover_inflight = vec![17];
        app.cover_pending.insert("a".into());
        assert!(!eligible(app));
        app.cover_pending.remove("a");
        app.cover_retry_after.insert("a".into(), Instant::now());
        assert!(!eligible(app));
        app.cover_retry_after.clear();
        app.modal = "settings".into();
        assert!(!eligible(app));
        app.modal.clear();
        app.source_revision += 1;
        assert!(!eligible(app));
        app.source_revision -= 1;
        app.startup_cover_publication
            .as_mut()
            .unwrap()
            .grace
            .as_mut()
            .unwrap()
            .local_hits
            .clear();
        assert!(!eligible(app));
    }

    #[test]
    fn expired_grace_is_never_rearmed_and_completed_cover_work_can_publish() {
        let mut fixture = crate::app::tests::DemoRouteFixture::new(
            "library",
            crate::platform::DeviceProfile::Pw5,
            false,
        );
        let app = &mut fixture.app;
        let ids = ["a".to_owned(), "b".to_owned()];
        last_job(app, &ids);
        let absolute_end = app.next_background_ui + FINAL_LOCAL_GRACE;
        assert!(!app.defer_last_startup_cover(absolute_end));
        assert!(
            app.startup_cover_publication
                .as_ref()
                .unwrap()
                .grace
                .is_none()
        );
        assert!(!app.defer_last_startup_cover(app.next_background_ui));
        app.cover_inflight.clear();
        app.cover_pending.clear();
        assert!(app.finish_startup_cover_publication(&ids));
        assert!(!app.finish_startup_cover_publication(&ids));
    }

    #[test]
    fn final_startup_cover_flush_waits_for_all_work_and_happens_once() {
        use crate::app::tests::DemoRouteFixture;
        let mut fixture =
            DemoRouteFixture::new("library", crate::platform::DeviceProfile::Pw5, false);
        let visible = vec!["cover-a".to_owned(), "cover-b".to_owned()];
        let app = &mut fixture.app;
        pending_startup_publication(app, &visible);
        let ordinary_deadline = app.next_background_ui;
        app.cover_queue.push_back(Book {
            id: visible[0].clone(),
            ..Book::default()
        });
        assert!(!app.finish_startup_cover_publication(&visible));
        app.cover_queue.clear();
        app.cover_inflight = vec![7];
        app.cover_pending.insert(visible[0].clone());
        assert!(!app.finish_startup_cover_publication(&visible));
        app.cover_inflight.clear();
        assert!(!app.finish_startup_cover_publication(&visible));
        app.cover_pending.clear();
        assert!(app.finish_startup_cover_publication(&visible));
        assert!(!app.finish_startup_cover_publication(&visible));
        assert_eq!(app.next_background_ui, ordinary_deadline);
    }

    #[test]
    fn startup_flush_waits_until_the_visible_queue_has_been_established() {
        use crate::app::tests::DemoRouteFixture;
        let mut fixture =
            DemoRouteFixture::new("library", crate::platform::DeviceProfile::Pw5, false);
        let visible = vec!["cover-a".to_owned()];
        let app = &mut fixture.app;
        pending_startup_publication(app, &visible);
        app.cover_view.clear();
        assert!(!app.finish_startup_cover_publication(&visible));
        assert!(app.startup_cover_publication.is_some());
        app.cover_view = visible.clone();
        assert!(app.finish_startup_cover_publication(&visible));
    }

    #[test]
    fn startup_flush_rejects_stale_or_unowned_presentations() {
        use crate::app::tests::DemoRouteFixture;
        for scenario in 0..7 {
            let mut fixture =
                DemoRouteFixture::new("library", crate::platform::DeviceProfile::Pw5, false);
            let visible = vec!["cover-a".to_owned()];
            let app = &mut fixture.app;
            pending_startup_publication(app, &visible);
            match scenario {
                0 => app.lifecycle_generation += 1,
                1 => app.source_revision += 1,
                2 => app.route = "catalog".into(),
                3 => app.modal = "downloads".into(),
                4 => app.suspended = true,
                5 => app.resume_frame_pending = true,
                _ => app.shutting_down = true,
            }
            assert!(
                !app.finish_startup_cover_publication(&visible),
                "scenario {scenario}"
            );
            assert!(app.startup_cover_publication.is_none());
            assert!(app.background_ui_dirty);
        }
    }

    #[test]
    fn changed_visible_books_cancel_the_startup_flush() {
        use crate::app::tests::DemoRouteFixture;
        let mut fixture =
            DemoRouteFixture::new("library", crate::platform::DeviceProfile::Pw5, false);
        let visible = vec!["cover-a".to_owned()];
        pending_startup_publication(&mut fixture.app, &visible);
        assert!(
            !fixture
                .app
                .finish_startup_cover_publication(&["cover-b".into()])
        );
        assert!(fixture.app.startup_cover_publication.is_none());
    }

    #[test]
    fn failed_or_unchanged_covers_keep_the_normal_publication_cadence() {
        use crate::app::tests::DemoRouteFixture;
        let mut fixture =
            DemoRouteFixture::new("library", crate::platform::DeviceProfile::Pw5, false);
        let visible = vec!["cover-a".to_owned()];
        let app = &mut fixture.app;
        pending_startup_publication(app, &visible);
        app.cover_retry_after
            .insert(visible[0].clone(), Instant::now() + Duration::from_secs(30));
        assert!(!app.finish_startup_cover_publication(&visible));
        assert!(app.background_ui_dirty);
        app.cover_retry_after.clear();
        pending_startup_publication(app, &visible);
        app.background_ui_dirty = false;
        assert!(!app.finish_startup_cover_publication(&visible));
        app.background_ui_dirty = true;
        assert!(!app.finish_startup_cover_publication(&visible));
    }

    #[test]
    fn first_frame_priority_keeps_cover_admission_closed_until_released() {
        use crate::app::tests::DemoRouteFixture;
        let mut fixture =
            DemoRouteFixture::new("catalog", crate::platform::DeviceProfile::Pw5, false);
        let book = Book {
            id: "pending-cover".into(),
            cover: "/missing-cover.png".into(),
            ..Book::default()
        };
        fixture.app.catalog.push(book.clone());
        fixture.app.cover_view.push(book.id.clone());
        fixture.app.cover_pending.insert(book.id.clone());
        fixture.app.cover_queue.push_back(book);
        fixture.app.platform.set_startup_render_priority(true);
        fixture.app.start_cover_job().unwrap();
        assert_eq!(fixture.app.cover_queue.len(), 1);
        assert!(fixture.app.cover_inflight.is_empty());
        assert!(fixture.app.platform.release_startup_render_priority());
        fixture.app.suspended = true;
        fixture.app.start_cover_job().unwrap();
        assert!(fixture.app.cover_inflight.is_empty());
        fixture.app.suspended = false;
        fixture.app.start_cover_job().unwrap();
        assert_eq!(fixture.app.cover_inflight.len(), 1);
        assert!(fixture.app.cover_queue.is_empty());
    }

    struct LegacyCoverFixture {
        manager: Arc<SourceManager>,
        book: Book,
        configuration: SourceConfig,
        options: ImageOptions,
        identity: String,
        raw: PathBuf,
        rendered: crate::render_cache::RenderedPage,
        _directory: tempfile::TempDir,
    }

    impl LegacyCoverFixture {
        fn store_raw(cache: &crate::cache::CacheManager, book: &Book, gray: u8) -> PathBuf {
            let mut encoded = Cursor::new(Vec::new());
            GrayImage::from_pixel(8, 12, Luma([gray]))
                .write_to(&mut encoded, ImageFormat::Png)
                .unwrap();
            let bytes = encoded.into_inner();
            let request = Page {
                url: book.cover.clone(),
                headers: [("Authorization".into(), "Bearer account-token".into())].into(),
                ..Page::default()
            };
            let write = cache.begin_raw(&request, None, bytes.len() as u64).unwrap();
            fs::write(write.temp_path(), bytes).unwrap();
            write.commit().unwrap()
        }

        fn new(verified: bool) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let book = Book {
                id: "source:book".into(),
                source_id: "source".into(),
                cover: "https://example.test/cover.png".into(),
                ..Book::default()
            };
            let mut configuration = SourceConfig {
                id: "source".into(),
                kind: "komga".into(),
                base_url: "https://example.test".into(),
                token: "account-token".into(),
                version: 3,
                enabled: true,
                ..SourceConfig::default()
            };
            configuration
                .options
                .insert("_connection_verified".into(), json!(verified));
            let manager =
                Arc::new(SourceManager::new(directory.path(), &[configuration.clone()]).unwrap());
            let cache = manager.cache();
            let raw = Self::store_raw(cache, &book, 170);
            let options = ImageOptions {
                media_acceleration: Default::default(),
                width: 8,
                height: 12,
                crop_borders: false,
                dither: false,
                hardware_dither: false,
                spatial_dither: None,
                contrast: 0,
            };
            // Seed exactly the C3 configuration serialization, including the
            // explicit verification boolean, rather than a canonical C4 key.
            let identity = cover_identity_with_configuration(&book, &configuration).unwrap();
            let render_identity = Page {
                url: format!("aidoku-cover:{identity}"),
                ..Page::default()
            };
            let rendered =
                crate::render_cache::render(cache, &render_identity, &raw, &options, false, 0, 1.0)
                    .unwrap();
            cache
                .set_alias(&cover_source_alias(&identity), &raw)
                .unwrap();
            cache
                .set_alias(
                    &cover_render_alias(&identity, &options),
                    &rendered.cache_path,
                )
                .unwrap();
            Self {
                manager,
                book,
                configuration,
                options,
                identity,
                raw,
                rendered,
                _directory: directory,
            }
        }
    }

    #[test]
    fn legacy_verification_raw_aliases_are_promoted_without_network() {
        for verified in [false, true] {
            let fixture = LegacyCoverFixture::new(verified);
            let mut configuration = fixture.configuration.clone();
            configuration.enabled = false;
            let identity = remote_cover_identity(&fixture.book, &configuration).unwrap();
            let cache = fixture.manager.cache();
            assert_ne!(identity, fixture.identity);
            assert!(
                cache
                    .lookup_alias(&cover_source_alias(&identity))
                    .unwrap()
                    .is_none()
            );
            let result = prepare_cover(
                fixture.manager.clone(),
                fixture.book.clone(),
                fixture.options.clone(),
                false,
                Some(configuration),
            )
            .unwrap();
            let JobResult::Cover { path, image, .. } = result else {
                panic!("Expected the cached cover result");
            };
            assert_eq!(
                image.as_bytes(),
                prepared_pixels::prepare(fixture.rendered.image.clone()).as_bytes()
            );
            assert_eq!(
                cache.lookup_alias(&cover_source_alias(&identity)).unwrap(),
                Some(fixture.raw.clone())
            );
            assert_eq!(
                cache
                    .lookup_alias(&cover_render_alias(&identity, &fixture.options))
                    .unwrap(),
                Some(path)
            );
            assert_eq!(cache.stats().leased_entries, 0);
        }
    }

    #[test]
    fn legacy_processed_only_covers_keep_renderer_validation_during_promotion() {
        let fixture = LegacyCoverFixture::new(true);
        let cache = fixture.manager.cache();
        let keep_processed = cache.lease_path(&fixture.rendered.cache_path).unwrap();
        cache.clear_unpinned().unwrap();
        drop(keep_processed);
        assert!(
            cache
                .lookup_alias(&cover_source_alias(&fixture.identity))
                .unwrap()
                .is_none()
        );
        let identity = remote_cover_identity(&fixture.book, &fixture.configuration).unwrap();
        let result = prepare_cover(
            fixture.manager.clone(),
            fixture.book.clone(),
            fixture.options.clone(),
            false,
            Some(fixture.configuration.clone()),
        )
        .unwrap();
        let JobResult::Cover { path, image, .. } = result else {
            panic!("Expected the processed cached cover result");
        };
        assert_eq!(path, fixture.rendered.cache_path);
        assert_eq!(
            image.as_bytes(),
            prepared_pixels::prepare(fixture.rendered.image.clone()).as_bytes()
        );
        assert!(
            cache
                .lookup_alias(&cover_source_alias(&identity))
                .unwrap()
                .is_none()
        );
        let alias = cover_render_alias(&identity, &fixture.options);
        assert_eq!(cache.lookup_alias(&alias).unwrap(), Some(path));
        let promoted = crate::render_cache::load_alias(cache, &alias, &fixture.options)
            .unwrap()
            .unwrap();
        assert!(promoted.cache_hit);
        // A misleading legacy alias cannot bypass the actual embedded options.
        let mut changed_options = fixture.options.clone();
        changed_options.contrast = 1;
        cache
            .set_alias(
                &cover_render_alias(&fixture.identity, &changed_options),
                &fixture.rendered.cache_path,
            )
            .unwrap();
        assert!(
            prepare_cover(
                fixture.manager.clone(),
                fixture.book.clone(),
                changed_options.clone(),
                false,
                Some(fixture.configuration.clone()),
            )
            .is_err()
        );
        assert!(
            cache
                .lookup_alias(&cover_render_alias(&identity, &changed_options))
                .unwrap()
                .is_none()
        );
        assert_eq!(cache.stats().leased_entries, 0);
    }

    #[test]
    fn any_legacy_raw_source_precedes_an_older_processed_metadata_variant() {
        let fixture = LegacyCoverFixture::new(true);
        let cache = fixture.manager.cache();
        let keep_processed = cache.lease_path(&fixture.rendered.cache_path).unwrap();
        cache.clear_unpinned().unwrap();
        drop(keep_processed);
        assert!(
            cache
                .lookup_alias(&cover_source_alias(&fixture.identity))
                .unwrap()
                .is_none()
        );
        let mut other_metadata = fixture.configuration.clone();
        other_metadata
            .options
            .insert("_connection_verified".into(), json!(false));
        let other_identity =
            cover_identity_with_configuration(&fixture.book, &other_metadata).unwrap();
        let newer_raw = LegacyCoverFixture::store_raw(cache, &fixture.book, 68);
        cache
            .set_alias(&cover_source_alias(&other_identity), &newer_raw)
            .unwrap();
        let result = prepare_cover(
            fixture.manager.clone(),
            fixture.book.clone(),
            fixture.options.clone(),
            false,
            Some(fixture.configuration.clone()),
        )
        .unwrap();
        let JobResult::Cover { image, .. } = result else {
            panic!("Expected the current cached raw cover result");
        };
        assert!(image.as_bytes().iter().all(|component| *component == 68));
        assert_ne!(
            image.as_bytes(),
            prepared_pixels::prepare(fixture.rendered.image.clone()).as_bytes()
        );
        let identity = remote_cover_identity(&fixture.book, &fixture.configuration).unwrap();
        assert_eq!(
            cache.lookup_alias(&cover_source_alias(&identity)).unwrap(),
            Some(newer_raw)
        );
        assert_eq!(cache.stats().leased_entries, 0);
    }

    #[test]
    fn legacy_metadata_fallback_never_probes_another_request_configuration() {
        let fixture = LegacyCoverFixture::new(true);
        let mut configurations = Vec::new();
        let mut changed = fixture.configuration.clone();
        changed.username = "another-account".into();
        configurations.push(changed);
        let mut changed = fixture.configuration.clone();
        changed.password = "another-password".into();
        configurations.push(changed);
        let mut changed = fixture.configuration.clone();
        changed.token = "another-token".into();
        configurations.push(changed);
        let mut changed = fixture.configuration.clone();
        changed.base_url = "https://another.example.test".into();
        configurations.push(changed);
        let mut changed = fixture.configuration.clone();
        changed.kind = "kavita".into();
        configurations.push(changed);
        let mut changed = fixture.configuration.clone();
        changed.version += 1;
        configurations.push(changed);
        let mut changed = fixture.configuration.clone();
        changed.options.insert("auth_mode".into(), json!("basic"));
        configurations.push(changed);
        for configuration in configurations {
            let identity = remote_cover_identity(&fixture.book, &configuration).unwrap();
            assert!(
                !legacy_metadata_cover_identities(&fixture.book, &configuration)
                    .unwrap()
                    .contains(&fixture.identity)
            );
            assert!(
                prepare_cover(
                    fixture.manager.clone(),
                    fixture.book.clone(),
                    fixture.options.clone(),
                    false,
                    Some(configuration),
                )
                .is_err()
            );
            assert!(
                fixture
                    .manager
                    .cache()
                    .lookup_alias(&cover_source_alias(&identity))
                    .unwrap()
                    .is_none()
            );
            assert!(
                fixture
                    .manager
                    .cache()
                    .lookup_alias(&cover_render_alias(&identity, &fixture.options))
                    .unwrap()
                    .is_none()
            );
        }
        assert!(
            fixture
                .manager
                .cache()
                .lookup_alias(&cover_source_alias(&fixture.identity))
                .unwrap()
                .is_some()
        );
        assert_eq!(fixture.manager.cache().stats().leased_entries, 0);
    }

    #[test]
    fn source_credentials_and_options_isolate_persistent_cover_aliases() {
        let book = Book {
            id: "source:book".into(),
            cover: "https://example.test/cover.png".into(),
            ..Book::default()
        };
        let configuration = SourceConfig {
            id: "source".into(),
            password: "private-password".into(),
            enabled: true,
            ..SourceConfig::default()
        };
        let first = remote_cover_identity(&book, &configuration).unwrap();
        let mut changed = configuration.clone();
        changed.password = "another-password".into();
        assert_ne!(first, remote_cover_identity(&book, &changed).unwrap());
        changed = configuration.clone();
        changed.options.insert("quality".into(), json!("high"));
        assert_ne!(first, remote_cover_identity(&book, &changed).unwrap());
        let alias = cover_source_alias(&first);
        assert!(!alias.contains(&book.cover));
        assert!(!alias.contains(&configuration.password));
    }

    #[test]
    fn book_identity_and_render_geometry_cannot_share_an_alias() {
        let mut book = Book {
            id: "source:first".into(),
            cover: "https://example.test/cover.png".into(),
            ..Book::default()
        };
        let configuration = SourceConfig::default();
        let first = remote_cover_identity(&book, &configuration).unwrap();
        book.id = "source:second".into();
        assert_ne!(first, remote_cover_identity(&book, &configuration).unwrap());
        let mut options = ImageOptions::default();
        let alias = cover_render_alias(&first, &options);
        options.width += 1;
        assert_ne!(alias, cover_render_alias(&first, &options));
        options.width -= 1;
        options.dither = !options.dither;
        assert_ne!(alias, cover_render_alias(&first, &options));
    }

    #[test]
    fn cached_listing_labels_do_not_discard_offline_covers_after_restart() {
        let book = Book {
            id: "source:book".into(),
            cover: "https://example.test/cover.png".into(),
            ..Book::default()
        };
        let mut configuration = SourceConfig::default();
        let identity = remote_cover_identity(&book, &configuration).unwrap();
        configuration.options.insert(
            "_cached_listings".into(),
            json!([["popular", "Popular"], ["latest", "Latest"],]),
        );
        assert_eq!(
            identity,
            remote_cover_identity(&book, &configuration).unwrap()
        );
        configuration
            .options
            .insert("request_interval_ms".into(), json!(250));
        assert_ne!(
            identity,
            remote_cover_identity(&book, &configuration).unwrap()
        );
    }

    #[test]
    fn connection_verification_metadata_keeps_the_same_persistent_alias() {
        let book = Book {
            id: "source:book".into(),
            cover: "https://example.test/cover.png".into(),
            ..Book::default()
        };
        let mut configuration = SourceConfig {
            id: "source".into(),
            enabled: true,
            ..SourceConfig::default()
        };
        let identity = remote_cover_identity(&book, &configuration).unwrap();
        for verified in [false, true] {
            configuration
                .options
                .insert("_connection_verified".into(), json!(verified));
            assert_eq!(
                identity,
                remote_cover_identity(&book, &configuration).unwrap()
            );
        }
        configuration.token = "another-account-token".into();
        assert_ne!(
            identity,
            remote_cover_identity(&book, &configuration).unwrap()
        );
    }

    #[test]
    fn disabling_a_source_reuses_cached_covers_without_network_admission() {
        let book = Book {
            id: "source:book".into(),
            cover: "https://example.test/cover.png".into(),
            ..Book::default()
        };
        let mut configuration = SourceConfig {
            id: "source".into(),
            kind: "komga".into(),
            enabled: true,
            token: "account-token".into(),
            ..SourceConfig::default()
        };
        let identity = remote_cover_identity(&book, &configuration).unwrap();
        let source_alias = cover_source_alias(&identity);
        let options = ImageOptions::default();
        let rendered_alias = cover_render_alias(&identity, &options);
        assert!(cover_source_allows_network(&configuration));
        configuration.enabled = false;
        let disabled_identity = remote_cover_identity(&book, &configuration).unwrap();
        assert_eq!(source_alias, cover_source_alias(&disabled_identity));
        assert_eq!(
            rendered_alias,
            cover_render_alias(&disabled_identity, &options)
        );
        assert!(!cover_source_allows_network(&configuration));
        configuration.version += 1;
        assert_ne!(
            identity,
            remote_cover_identity(&book, &configuration).unwrap()
        );
        configuration.version -= 1;
        configuration.token = "another-account-token".into();
        assert_ne!(
            identity,
            remote_cover_identity(&book, &configuration).unwrap()
        );
    }

    #[test]
    fn unsupported_source_kinds_never_admit_cover_network_requests() {
        for kind in ["browser", "unsupported", "local", ""] {
            let configuration = SourceConfig {
                kind: kind.into(),
                enabled: true,
                ..SourceConfig::default()
            };
            assert!(!cover_source_allows_network(&configuration));
        }
        let mut configuration = SourceConfig {
            kind: "WASM".into(),
            enabled: true,
            ..SourceConfig::default()
        };
        assert!(cover_source_allows_network(&configuration));
        configuration.enabled = false;
        assert!(!cover_source_allows_network(&configuration));
    }

    #[test]
    fn only_persisted_local_derivatives_receive_a_cover_alias() {
        let book = Book {
            id: "local:book".into(),
            cover: "/data/local/cover.png".into(),
            ..Book::default()
        };
        let raw = Path::new(&book.cover);
        let options = ImageOptions::default();
        let mut rendered = crate::render_cache::RenderedPage {
            image: Arc::new(GrayImage::new(1, 1)),
            cache_path: raw.to_path_buf(),
            source_proof: None,
            retained_raster: None,
            scaled_height: 0,
            viewport_height: 0,
            cache_hit: false,
            memory_hit: false,
        };
        assert!(local_cover_render_alias(&book, raw, &rendered, &options).is_none());
        rendered.cache_path = PathBuf::from("/cache/processed/first.png");
        let alias = local_cover_render_alias(&book, raw, &rendered, &options).unwrap();
        assert!(alias.starts_with("cover-render-v2:"));
        assert!(!alias.contains(&book.cover));
        rendered.cache_path = PathBuf::from("/cache/processed/replaced.png");
        assert_ne!(
            alias,
            local_cover_render_alias(&book, raw, &rendered, &options).unwrap()
        );
    }

    #[test]
    fn absolute_local_and_demo_paths_never_need_a_source_request() {
        for path in [
            "/data/demo-assets/cover.png",
            "C:\\Books\\cover.png",
            "C:/Books/cover.png",
        ] {
            assert!(local_cover_path(path, false).unwrap().is_some());
        }
        assert!(
            local_cover_path("relative/cover.png", true)
                .unwrap()
                .is_some()
        );
        assert!(
            local_cover_path("https://example.test/cover.png", false)
                .unwrap()
                .is_none()
        );
        assert!(
            local_cover_path("custom-cover:asset", false)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_larger_detail_cover_requires_more_pixels_than_a_grid_cover() {
        let options = ImageOptions {
            width: 612,
            height: 840,
            ..ImageOptions::default()
        };
        assert!(!cover_pixels_fit(376, 514, &options));
        assert!(cover_pixels_fit(600, 840, &options));
        assert!(cover_pixels_fit(612, 800, &options));
        assert!(!cover_pixels_fit(0, 840, &options));
    }

    #[test]
    fn local_covers_pipeline_two_wide_while_remote_network_covers_stay_serial() {
        let mut fixture = crate::app::tests::DemoRouteFixture::new(
            "library",
            crate::platform::DeviceProfile::Scribe,
            false,
        );
        fixture.app.options.offline = false;
        fixture.app.options.demo = false;
        fixture.app.cover_view.clear();
        fixture.app.cover_pending.clear();
        fixture.app.cover_queue.clear();
        fixture.app.cover_inflight.clear();
        for index in 1..=3 {
            let book = Book {
                id: format!("local:pipe-{index}"),
                source_id: "local".into(),
                remote_id: format!("pipe-{index}"),
                title: format!("Pipe {index}"),
                cover: format!("/tmp/missing-pipe-{index}.png"),
                in_library: true,
                ..Book::default()
            };
            fixture.app.store.upsert_book(&book).unwrap();
            fixture.app.cover_view.push(book.id.clone());
            fixture.app.cover_pending.insert(book.id.clone());
            fixture.app.cover_queue.push_back(book);
        }
        fixture.app.start_cover_job().unwrap();
        assert_eq!(fixture.app.cover_inflight.len(), MAX_LOCAL_COVER_INFLIGHT);
        assert_eq!(fixture.app.cover_queue.len(), 1);

        fixture.app.cover_inflight.clear();
        fixture.app.cover_queue.clear();
        fixture.app.cover_pending.clear();
        fixture.app.cover_view.clear();
        for index in 1..=2 {
            let book = Book {
                id: format!("komga:remote-{index}"),
                source_id: "komga".into(),
                remote_id: format!("remote-{index}"),
                title: format!("Remote {index}"),
                cover: format!("https://example.test/cover-{index}.png"),
                in_library: true,
                ..Book::default()
            };
            fixture.app.store.upsert_book(&book).unwrap();
            fixture.app.cover_view.push(book.id.clone());
            fixture.app.cover_pending.insert(book.id.clone());
            fixture.app.cover_queue.push_back(book);
        }
        fixture.app.start_cover_job().unwrap();
        assert_eq!(fixture.app.cover_inflight.len(), 1);
        assert_eq!(fixture.app.cover_queue.len(), 1);
    }
}
