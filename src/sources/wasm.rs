//! Executes current Aidoku `.aix` source packages without a JIT or Apple APIs.

use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use kindle_hw::MemoryGovernor;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use wasmi::{Config, Engine, ExternType, Instance, Linker, Module, Store, Val};

use super::{
    SourcePage, abi,
    cookies::SourceCookieJar,
    wasm_host::{self, Host, MAX_BUFFER},
};
use crate::domain::{Book, Chapter, Page, SourceConfig, compound_id};

const FUEL_PER_CALL: u64 = 80_000_000;
const WASM_INSTANCE_MEMORY_BYTES: usize = 32 * 1024 * 1024;
/// Conservative default pool cap (512 MiB KPW6: 2 instances) until
/// [`configure_wasm_memory_budget`] applies the active device profile.
const DEFAULT_WASM_POOL_LIMIT: usize = 2;

static WASM_POOL_LIMIT: AtomicUsize = AtomicUsize::new(DEFAULT_WASM_POOL_LIMIT);

/// Compute the device-tuned WASM module/instance pool ceiling from
/// [`MemoryGovernor::for_device`] assuming 32 MiB per live instance:
/// - 512 MiB Paperwhite 6 (`is_scribe = false`) -> 2 instances
/// - 1 GiB Scribe (`is_scribe = true`) -> 4 instances
pub fn wasm_pool_limit_for_device(is_scribe: bool) -> usize {
    let gov = MemoryGovernor::for_device(is_scribe);
    gov.recommended_wasm_pool_limit(WASM_INSTANCE_MEMORY_BYTES)
}

/// Configure the process-wide WASM module cache and live instance pool ceiling
/// from [`MemoryGovernor::for_device`], immediately trimming cached modules to
/// the new limit.
pub fn configure_wasm_memory_budget(is_scribe: bool) -> usize {
    let limit = wasm_pool_limit_for_device(is_scribe);
    WASM_POOL_LIMIT.store(limit, Ordering::Release);
    if let Some(cache) = MODULE_CACHE.get()
        && let Ok(mut guard) = cache.lock()
    {
        guard.trim_to(limit);
    }
    limit
}

/// Return the currently active WASM module/instance pool ceiling.
#[inline]
pub fn current_wasm_pool_limit() -> usize {
    WASM_POOL_LIMIT.load(Ordering::Acquire).max(1)
}

/// Normalized filter definition surfaced by an Aidoku WASM source (either from
/// `get_filters` export or static `Payload/filters.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFilter {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub options: Vec<String>,
    pub option_ids: Vec<String>,
}

/// Home screen section returned by a source's optional `get_home` export.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HomeSection {
    pub title: String,
    pub subtitle: String,
    pub listing_id: Option<String>,
    pub books: Vec<Book>,
}

struct PerSourceLock {
    busy: Mutex<bool>,
    changed: Condvar,
}

impl PerSourceLock {
    fn new() -> Self {
        Self {
            busy: Mutex::new(false),
            changed: Condvar::new(),
        }
    }

    #[cfg(test)]
    fn is_busy(&self) -> bool {
        self.busy.lock().map_or(true, |guard| *guard)
    }
}

pub(super) struct SourceExecutionPermit {
    lock: Arc<PerSourceLock>,
}

impl Drop for SourceExecutionPermit {
    fn drop(&mut self) {
        if let Ok(mut busy) = self.lock.busy.lock() {
            *busy = false;
        }
        self.lock.changed.notify_one();
    }
}

static SOURCE_LOCKS: OnceLock<Mutex<BTreeMap<String, Arc<PerSourceLock>>>> = OnceLock::new();

fn source_lock_for(source_id: &str) -> Result<Arc<PerSourceLock>> {
    let registry = SOURCE_LOCKS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut guard = registry
        .lock()
        .map_err(|_| anyhow!("The source execution lock registry was poisoned"))?;
    Ok(Arc::clone(
        guard
            .entry(source_id.to_owned())
            .or_insert_with(|| Arc::new(PerSourceLock::new())),
    ))
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ModuleCacheKey {
    source_id: String,
    mtime_secs: u64,
    mtime_nanos: u32,
    file_len: u64,
}

struct CompiledModule {
    engine: Engine,
    module: Module,
}

struct CompiledModuleCache {
    entries: VecDeque<(ModuleCacheKey, Arc<CompiledModule>)>,
}

impl CompiledModuleCache {
    fn new() -> Self {
        Self {
            entries: VecDeque::with_capacity(current_wasm_pool_limit()),
        }
    }

    fn get(&mut self, key: &ModuleCacheKey) -> Option<Arc<CompiledModule>> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        let (k, val) = self.entries.remove(pos)?;
        let cloned = Arc::clone(&val);
        self.entries.push_back((k, val));
        Some(cloned)
    }

    fn trim_to(&mut self, limit: usize) {
        let cap = limit.max(1);
        while self.entries.len() > cap {
            self.entries.pop_front();
        }
    }

    fn insert(&mut self, key: ModuleCacheKey, value: Arc<CompiledModule>) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(pos);
        }
        let limit = current_wasm_pool_limit();
        while self.entries.len() >= limit {
            self.entries.pop_front();
        }
        self.entries.push_back((key, value));
    }
}

static MODULE_CACHE: OnceLock<Mutex<CompiledModuleCache>> = OnceLock::new();

fn compiled_module_cache() -> &'static Mutex<CompiledModuleCache> {
    MODULE_CACHE.get_or_init(|| Mutex::new(CompiledModuleCache::new()))
}

fn load_or_compile_module(source_id: &str, wasm_path: &Path) -> Result<Arc<CompiledModule>> {
    let meta = fs::metadata(wasm_path).context("Inspect the installed source module")?;
    let file_len = meta.len();
    ensure!(
        file_len <= 32 * 1024 * 1024,
        "The source module exceeds 32 MiB"
    );
    let (mtime_secs, mtime_nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or((0, 0), |d| (d.as_secs(), d.subsec_nanos()));
    let key = ModuleCacheKey {
        source_id: source_id.to_owned(),
        mtime_secs,
        mtime_nanos,
        file_len,
    };

    if let Ok(mut cache) = compiled_module_cache().lock()
        && let Some(hit) = cache.get(&key)
    {
        return Ok(hit);
    }

    let wasm = fs::read(wasm_path).context("Read the installed source module")?;
    ensure!(
        wasm.len() <= 32 * 1024 * 1024,
        "The source module exceeds 32 MiB"
    );
    let mut engine_config = Config::default();
    engine_config.consume_fuel(true);
    let engine = Engine::new(&engine_config);
    let module = Module::new(&engine, &wasm)
        .context("Compile the source with the portable Wasmi interpreter")?;
    let required = [
        "get_search_manga_list",
        "get_manga_update",
        "get_page_list",
        "free_result",
    ];
    for name in required {
        ensure!(
            module.exports().any(|export| export.name() == name),
            "The source does not export {name}; legacy Aidoku source packages are not supported"
        );
    }
    let compiled = Arc::new(CompiledModule { engine, module });
    if let Ok(mut cache) = compiled_module_cache().lock() {
        cache.insert(key, Arc::clone(&compiled));
    }
    Ok(compiled)
}

#[cfg(test)]
thread_local! {
    static EXECUTION_WAIT_SIGNAL: std::cell::RefCell<Option<std::sync::mpsc::Sender<()>>> = const { std::cell::RefCell::new(None) };
    static AFTER_GUEST_CALL: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn execution_lock_for(source_id: &str) -> Result<SourceExecutionPermit> {
    #[cfg(test)]
    EXECUTION_WAIT_SIGNAL.with(|signal| {
        if let Some(sender) = signal.borrow_mut().take() {
            let _ = sender.send(());
        }
    });
    let lock = source_lock_for(source_id)?;
    let mut busy = lock
        .busy
        .lock()
        .map_err(|_| anyhow!("The per-source execution lock was poisoned"))?;
    while *busy {
        busy = lock
            .changed
            .wait(busy)
            .map_err(|_| anyhow!("The per-source execution lock was poisoned"))?;
    }
    *busy = true;
    drop(busy);
    Ok(SourceExecutionPermit { lock })
}

#[cfg(test)]
pub(super) fn is_source_locked(source_id: &str) -> bool {
    source_lock_for(source_id)
        .map(|lock| lock.is_busy())
        .unwrap_or(false)
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct PoolKey {
    source_id: String,
    package_dir: PathBuf,
    config_hash: [u8; 32],
    wasm_mtime_secs: u64,
    wasm_mtime_nanos: u32,
    wasm_len: u64,
}

struct PooledEntry {
    key: PoolKey,
    source: WasmSource,
}

/// Bounded LRU pool of live `WasmSource` instances so repeated calls to the same
/// source reuse warm WASM linear memory without re-instantiating or re-running `start()`.
/// Pool capacity is governed by [`MemoryGovernor::for_device`] (2 on KPW6, 4 on Scribe).
pub(super) struct WasmSourcePool {
    entries: Mutex<VecDeque<PooledEntry>>,
    max_instances_override: Option<usize>,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl Default for WasmSourcePool {
    fn default() -> Self {
        Self::new()
    }
}

impl WasmSourcePool {
    pub(super) fn new() -> Self {
        Self {
            entries: Mutex::new(VecDeque::with_capacity(current_wasm_pool_limit())),
            max_instances_override: None,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    #[cfg(test)]
    pub(super) fn for_device(is_scribe: bool) -> Self {
        let limit = wasm_pool_limit_for_device(is_scribe);
        Self {
            entries: Mutex::new(VecDeque::with_capacity(limit)),
            max_instances_override: Some(limit),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    #[inline]
    fn effective_limit(&self) -> usize {
        self.max_instances_override
            .unwrap_or_else(current_wasm_pool_limit)
            .max(1)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.lock().map_or(0, |guard| guard.len())
    }

    pub(super) fn stats(&self) -> (u64, u64) {
        (
            self.hits.load(Ordering::Relaxed),
            self.misses.load(Ordering::Relaxed),
        )
    }

    pub(super) fn invalidate(&self, source_id: &str) {
        if let Ok(mut guard) = self.entries.lock() {
            guard.retain(|entry| entry.key.source_id != source_id);
        }
    }

    pub(super) fn with_source<T>(
        &self,
        data_dir: &Path,
        config: &SourceConfig,
        client: Client,
        cookies: Option<Arc<SourceCookieJar>>,
        operation: impl FnOnce(&mut WasmSource) -> Result<T>,
    ) -> Result<T> {
        super::network::check_session()?;
        let _execution = execution_lock_for(&config.id)?;
        super::network::check_session()?;
        ensure!(config.enabled, "The source is disabled");

        let package = resolve_package_dir(data_dir, config);
        let wasm_path = find_wasm_path(&package)?;
        let pool_key = compute_pool_key(config, &package, &wasm_path)?;

        let checked_out = {
            let mut guard = self
                .entries
                .lock()
                .map_err(|_| anyhow!("The WASM source pool lock was poisoned"))?;
            if let Some(pos) = guard.iter().position(|e| e.key == pool_key) {
                guard.remove(pos).map(|e| e.source)
            } else {
                // Evict stale version of this source if present.
                guard.retain(|e| e.key.source_id != config.id);
                None
            }
        };

        let mut source = match checked_out {
            Some(mut existing) => {
                self.hits.fetch_add(1, Ordering::Relaxed);
                existing.store.data_mut().prepare_for_reused_call();
                existing
            }
            None => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                WasmSource::instantiate_unlocked(data_dir, config, client, cookies, None)?
            }
        };

        let result = operation(&mut source);
        source.store.data_mut().release_transient_html();
        let _ = source.store.data().persist_defaults();

        // Only return healthy instances to the pool; drop poisoned/trapped instances
        // so the next invocation starts with fresh WASM memory.
        if result.is_ok() {
            let limit = self.effective_limit();
            if let Ok(mut guard) = self.entries.lock() {
                guard.retain(|e| e.key.source_id != config.id);
                while guard.len() >= limit {
                    guard.pop_front();
                }
                guard.push_back(PooledEntry {
                    key: pool_key,
                    source,
                });
            }
        }
        result
    }
}

fn resolve_package_dir(data_dir: &Path, config: &SourceConfig) -> PathBuf {
    let package = config
        .options
        .get("package_dir")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir.join("sources").join(&config.id));
    if package.is_absolute() {
        package
    } else {
        data_dir.join(package)
    }
}

fn find_wasm_path(package: &Path) -> Result<PathBuf> {
    ["main.wasm", "source.wasm"]
        .into_iter()
        .map(|name| package.join(name))
        .find(|path| path.is_file())
        .ok_or_else(|| anyhow!("The installed source has no main.wasm; reinstall its .aix package"))
}

fn compute_pool_key(config: &SourceConfig, package: &Path, wasm_path: &Path) -> Result<PoolKey> {
    let meta = fs::metadata(wasm_path).context("Inspect the installed source module")?;
    let (wasm_mtime_secs, wasm_mtime_nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or((0, 0), |d| (d.as_secs(), d.subsec_nanos()));
    let mut hasher = Sha256::new();
    hasher.update(config.id.as_bytes());
    hasher.update(config.version.to_le_bytes());
    hasher.update(config.base_url.as_bytes());
    if let Ok(opts) = serde_json::to_vec(&config.options) {
        hasher.update(&opts);
    }
    let config_hash: [u8; 32] = hasher.finalize().into();
    Ok(PoolKey {
        source_id: config.id.clone(),
        package_dir: package.to_path_buf(),
        config_hash,
        wasm_mtime_secs,
        wasm_mtime_nanos,
        wasm_len: meta.len(),
    })
}

pub struct WasmSource {
    store: Store<Host>,
    instance: Instance,
    config: SourceConfig,
    package_dir: PathBuf,
    directory: PathBuf,
    listings: Vec<abi::Listing>,
    dynamic_listings_loaded: bool,
    // Keep the per-source permit for direct (non-pooled) WasmSource lifetimes.
    // Pooled instances acquire the permit in `WasmSourcePool::with_source`.
    _execution: Option<SourceExecutionPermit>,
}

impl Drop for WasmSource {
    fn drop(&mut self) {
        let _ = self.store.data().persist_defaults();
    }
}

impl WasmSource {
    pub fn new(data_dir: &Path, config: &SourceConfig, client: Client) -> Result<Self> {
        Self::new_with_cookies(data_dir, config, client, None)
    }

    pub fn new_with_cookies(
        data_dir: &Path,
        config: &SourceConfig,
        client: Client,
        cookies: Option<Arc<SourceCookieJar>>,
    ) -> Result<Self> {
        // Serialize concurrent invocations of the *same* source so its
        // preferences and metadata files stay consistent without blocking
        // other sources on a process-global mutex.
        super::network::check_session()?;
        let execution = execution_lock_for(&config.id)?;
        super::network::check_session()?;
        Self::instantiate_unlocked(data_dir, config, client, cookies, Some(execution))
    }

    fn instantiate_unlocked(
        data_dir: &Path,
        config: &SourceConfig,
        client: Client,
        cookies: Option<Arc<SourceCookieJar>>,
        execution: Option<SourceExecutionPermit>,
    ) -> Result<Self> {
        ensure!(config.enabled, "The source is disabled");
        let package = resolve_package_dir(data_dir, config);
        let wasm_path = find_wasm_path(&package)?;
        let manifest_path = package.join("source.json");
        let manifest: serde_json::Value = if manifest_path.exists() {
            let bytes = fs::read(manifest_path).context("Read the installed source manifest")?;
            ensure!(
                bytes.len() <= 1024 * 1024,
                "The source manifest exceeds 1 MiB"
            );
            serde_json::from_slice(&bytes).context("Decode the installed source manifest")?
        } else {
            serde_json::Value::Null
        };
        if let Some(id) = manifest
            .pointer("/info/id")
            .and_then(serde_json::Value::as_str)
        {
            ensure!(
                id == config.id,
                "The installed source identity differs from its configuration"
            );
        }
        let listings = manifest
            .get("listings")
            .and_then(serde_json::Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(|value| {
                        Some(abi::Listing {
                            id: value.get("id")?.as_str()?.to_owned(),
                            name: localized_name(value.get("name")),
                            kind: if value.get("kind").and_then(serde_json::Value::as_u64)
                                == Some(1)
                            {
                                abi::ListingKind::List
                            } else {
                                abi::ListingKind::Default
                            },
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let directory = super::settings::state_directory(data_dir, &config.id);
        let compiled = load_or_compile_module(&config.id, &wasm_path)?;
        let engine = &compiled.engine;
        let module = &compiled.module;
        let mut linker = Linker::<Host>::new(engine);
        let mut imports = std::collections::BTreeSet::new();
        for import in module.imports() {
            let module_name = import.module().to_owned();
            let name = import.name().to_owned();
            if !imports.insert((module_name.clone(), name.clone())) {
                continue;
            }
            let ExternType::Func(function_type) = import.ty() else {
                bail!(
                    "The source imports an unsupported non-function resource: {module_name}.{name}"
                );
            };
            let captured_module = module_name.clone();
            let captured_name = name.clone();
            linker
                .func_new(
                    &module_name,
                    &name,
                    function_type.clone(),
                    move |caller, params, results| {
                        wasm_host::dispatch(
                            caller,
                            &captured_module,
                            &captured_name,
                            params,
                            results,
                        )
                        .map_err(|error| wasmi::Error::new(format!("{error:#}")))
                    },
                )
                .with_context(|| format!("Link the source import {module_name}.{name}"))?;
        }
        let mut host = Host::new_with_cookies(client, &directory, config, cookies)?;
        host.seed_defaults(super::settings::encoded_defaults(data_dir, config)?);
        let mut store = Store::new(engine, host);
        store.limiter(|state| &mut state.limits);
        store.set_fuel(FUEL_PER_CALL)?;
        let instance = linker
            .instantiate(&mut store, module)
            .context("Instantiate the source module")?
            .start(&mut store)
            .context("Start the source module")?;
        if let Ok(start) = instance.get_typed_func::<(), ()>(&store, "start") {
            super::network::check_session()?;
            let initialized = start.call(&mut store, ());
            super::network::check_session()?;
            initialized.with_context(|| format!("Initialize source {}", config.name))?;
        }
        store.data().persist_defaults()?;
        Ok(Self {
            store,
            instance,
            config: config.clone(),
            package_dir: package,
            directory,
            listings,
            dynamic_listings_loaded: false,
            _execution: execution,
        })
    }

    pub fn has_process_page_image(&self) -> bool {
        self.instance
            .get_func(&self.store, "process_page_image")
            .is_some()
    }

    pub fn search(&mut self, query: &str, page: u32) -> Result<Vec<Book>> {
        self.search_page(query, page).map(|page| page.books)
    }

    pub fn search_page(&mut self, query: &str, page: u32) -> Result<SourcePage> {
        self.search_page_with_filters(query, page, &[])
    }

    pub fn search_page_with_filters(
        &mut self,
        query: &str,
        page: u32,
        filters: &[abi::FilterValue],
    ) -> Result<SourcePage> {
        ensure!(
            page > 0 && page <= i32::MAX as u32,
            "The source page number must be positive"
        );
        let result: abi::MangaPageResult = self.with_arguments(|source, arguments| {
            let query = source
                .store
                .data_mut()
                .put_buffer(query.as_bytes().to_vec())?;
            arguments.push(query);
            let encoded_filters = if filters.is_empty() {
                source.store.data_mut().put_encoded(&Vec::<()>::new())?
            } else {
                source.store.data_mut().put_encoded(&filters)?
            };
            arguments.push(encoded_filters);
            source.call_result(
                "get_search_manga_list",
                &[
                    Val::I32(query),
                    Val::I32(page as i32),
                    Val::I32(encoded_filters),
                ],
            )
        })?;
        Ok(SourcePage {
            books: self.collect_books(result.entries)?,
            has_next: result.has_next_page,
        })
    }

    /// Return dynamic filters from the optional `get_filters` WASM export,
    /// falling back to static `Payload/filters.json` when present.
    pub fn filters(&mut self) -> Result<Vec<SourceFilter>> {
        if self
            .instance
            .get_func(&self.store, "get_filters")
            .is_some()
        {
            if let Ok(dynamic) = self.call_result::<Vec<abi::DynamicFilter>>("get_filters", &[]) {
                return Ok(dynamic
                    .into_iter()
                    .take(128)
                    .map(|f| SourceFilter {
                        title: f.title.unwrap_or_else(|| f.id.clone()),
                        id: f.id,
                        kind: f.kind,
                        options: f.options,
                        option_ids: f.ids,
                    })
                    .collect());
            }
        }
        let path = self.package_dir.join("filters.json");
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let bytes = fs::read(&path).context("Read source filters.json")?;
        ensure!(bytes.len() <= 1024 * 1024, "filters.json exceeds 1 MiB");
        let doc: serde_json::Value =
            serde_json::from_slice(&bytes).context("Decode source filters.json")?;
        let items = doc
            .as_array()
            .or_else(|| doc.get("filters").and_then(serde_json::Value::as_array))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut out = Vec::new();
        for item in items.iter().take(128) {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let title = localized_name(obj.get("title").or_else(|| obj.get("name")));
            let id = obj
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| title.clone());
            let kind = obj
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("select")
                .to_owned();
            let options = obj
                .get("options")
                .and_then(serde_json::Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|v| localized_name(Some(v)))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let option_ids = obj
                .get("ids")
                .and_then(serde_json::Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            if !id.is_empty() || !title.is_empty() {
                out.push(SourceFilter {
                    id,
                    title,
                    kind,
                    options,
                    option_ids,
                });
            }
        }
        Ok(out)
    }

    /// Fetch home screen sections via the optional `get_home` WASM export.
    pub fn home(&mut self) -> Result<Vec<HomeSection>> {
        if self.instance.get_func(&self.store, "get_home").is_none() {
            return Ok(Vec::new());
        }
        let layout: abi::HomeLayout = self.call_result("get_home", &[])?;
        let mut sections = Vec::new();
        for comp in layout.components.into_iter().take(64) {
            let title = comp.title.unwrap_or_default();
            let subtitle = comp.subtitle.unwrap_or_default();
            match comp.value {
                abi::HomeComponentValue::BigScroller { entries, .. } => {
                    let books = self.collect_books(entries)?;
                    if !books.is_empty() {
                        sections.push(HomeSection {
                            title,
                            subtitle,
                            listing_id: None,
                            books,
                        });
                    }
                }
                abi::HomeComponentValue::Scroller { entries, listing }
                | abi::HomeComponentValue::MangaList {
                    entries, listing, ..
                } => {
                    let mangas: Vec<abi::Manga> = entries
                        .into_iter()
                        .filter_map(|link| match link.value {
                            Some(abi::HomeLinkValue::Manga(m)) => Some(m),
                            _ => None,
                        })
                        .collect();
                    let books = self.collect_books(mangas)?;
                    if !books.is_empty() {
                        sections.push(HomeSection {
                            title,
                            subtitle,
                            listing_id: listing.map(|l| l.id),
                            books,
                        });
                    }
                }
                abi::HomeComponentValue::MangaChapterList {
                    entries, listing, ..
                } => {
                    let mangas: Vec<abi::Manga> = entries.into_iter().map(|e| e.manga).collect();
                    let books = self.collect_books(mangas)?;
                    if !books.is_empty() {
                        sections.push(HomeSection {
                            title,
                            subtitle,
                            listing_id: listing.map(|l| l.id),
                            books,
                        });
                    }
                }
                _ => {}
            }
        }
        Ok(sections)
    }

    pub fn browse(&mut self, page: u32, listing: &str) -> Result<Vec<Book>> {
        self.browse_page(page, listing).map(|page| page.books)
    }

    pub fn browse_page(&mut self, page: u32, listing: &str) -> Result<SourcePage> {
        ensure!(
            page > 0 && page <= i32::MAX as u32,
            "The source page number must be positive"
        );
        self.load_listings()?;
        let selected = self
            .listings
            .iter()
            .find(|value| value.id == listing)
            .or_else(|| self.listings.first())
            .cloned();
        if let Some(selected) = selected {
            ensure!(
                self.instance
                    .get_func(&self.store, "get_manga_list")
                    .is_some(),
                "The source declares listings without exporting get_manga_list"
            );
            let result: abi::MangaPageResult = self.with_arguments(|source, arguments| {
                let listing = source.store.data_mut().put_encoded(&selected)?;
                arguments.push(listing);
                source.call_result(
                    "get_manga_list",
                    &[Val::I32(listing), Val::I32(page as i32)],
                )
            })?;
            Ok(SourcePage {
                books: self.collect_books(result.entries)?,
                has_next: result.has_next_page,
            })
        } else {
            self.search_page("", page)
        }
    }

    pub fn listings(&mut self) -> Result<Vec<(String, String)>> {
        self.load_listings()?;
        Ok(self
            .listings
            .iter()
            .map(|listing| (listing.id.clone(), listing.name.clone()))
            .collect())
    }

    fn load_listings(&mut self) -> Result<()> {
        if !self.dynamic_listings_loaded
            && self
                .instance
                .get_func(&self.store, "get_listings")
                .is_some()
        {
            let dynamic: Vec<abi::Listing> = self.call_result("get_listings", &[])?;
            ensure!(
                dynamic.len() <= 512,
                "The source returned too many catalog listings"
            );
            for listing in dynamic {
                if !self
                    .listings
                    .iter()
                    .any(|existing| existing.id == listing.id)
                {
                    self.listings.push(listing);
                }
            }
        }
        self.dynamic_listings_loaded = true;
        Ok(())
    }

    pub fn details(&mut self, book: &Book) -> Result<Book> {
        let manga = self.update_manga(book, true, false)?;
        Ok(self.book(&manga))
    }

    pub fn chapters(&mut self, book: &Book) -> Result<Vec<Chapter>> {
        let manga = self.update_manga(book, true, true)?;
        let chapters = manga
            .chapters
            .as_ref()
            .context("The source did not return a chapter list")?;
        let mut output = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            if chapter.locked {
                continue;
            }
            output.push(Chapter {
                id: compound_id(&book.id, &chapter.key),
                book_id: book.id.clone(),
                source_id: self.config.id.clone(),
                remote_id: chapter.key.clone(),
                number: chapter.chapter_number.map_or(0.0, f64::from),
                title: chapter.title.clone().unwrap_or_else(|| {
                    chapter
                        .chapter_number
                        .map_or_else(|| chapter.key.clone(), |value| format!("Chapter {value}"))
                }),
                date: chapter
                    .date_uploaded
                    .and_then(|timestamp| chrono::DateTime::from_timestamp(timestamp, 0))
                    .map_or_else(String::new, |date| date.format("%Y-%m-%d").to_string()),
                ..Chapter::default()
            });
        }
        Ok(output)
    }

    pub fn pages(&mut self, book: &Book, chapter: &Chapter) -> Result<Vec<Page>> {
        let manga = self.cached_manga(book)?;
        let chapter_model = manga
            .chapters
            .as_ref()
            .and_then(|chapters| chapters.iter().find(|value| value.key == chapter.remote_id))
            .cloned()
            .unwrap_or_else(|| abi::Chapter {
                key: chapter.remote_id.clone(),
                title: Some(chapter.title.clone()),
                chapter_number: Some(chapter.number as f32),
                ..abi::Chapter::default()
            });
        let pages: Vec<abi::Page> = self.with_arguments(|source, arguments| {
            let manga = source.store.data_mut().put_encoded(&manga)?;
            arguments.push(manga);
            let chapter_model = source.store.data_mut().put_encoded(&chapter_model)?;
            arguments.push(chapter_model);
            source.call_result("get_page_list", &[Val::I32(manga), Val::I32(chapter_model)])
        })?;
        ensure!(
            !pages.is_empty(),
            "The source returned no pages for this chapter"
        );
        ensure!(pages.len() <= 5_000, "The source returned too many pages");
        let mut output = Vec::with_capacity(pages.len());
        for (page_idx, page) in pages.into_iter().enumerate() {
            match page.content {
                abi::PageContent::Url(url, context) => {
                    output.push(self.image_request(&url, context.as_ref())?)
                }
                abi::PageContent::Zip(url, path) => output.push(self.zip_page(&url, &path)?),
                abi::PageContent::Text(_) => bail!(
                    "This source returned text content; the Kindle manga reader currently supports image pages"
                ),
                abi::PageContent::Image(rid) => {
                    let png_bytes = self.store.data_mut().take_canvas_image_png(rid)?;
                    let canvas_dir = self.directory.join("canvas-pages");
                    fs::create_dir_all(&canvas_dir).context("Create canvas page cache directory")?;
                    let digest = Sha256::digest(&png_bytes);
                    let path = canvas_dir.join(format!("{page_idx:04}-{digest:x}.png"));
                    if !path.is_file() {
                        super::settings::atomic_write_cached(&path, &png_bytes)
                            .context("Write canvas page image")?;
                    }
                    output.push(Page {
                        url: String::new(),
                        headers: BTreeMap::new(),
                        local_path: Some(path),
                    });
                }
            }
        }
        Ok(output)
    }

    pub fn image_request(
        &mut self,
        url: &str,
        context: Option<&BTreeMap<String, String>>,
    ) -> Result<Page> {
        let original =
            reqwest::Url::parse(url).context("The source returned an invalid image URL")?;
        ensure!(
            matches!(original.scheme(), "http" | "https"),
            "The source image URL must use HTTP or HTTPS"
        );
        if self
            .instance
            .get_func(&self.store, "get_image_request")
            .is_some()
        {
            let (request_url, headers) = self.with_arguments(|source, arguments| {
                let url_descriptor = source.store.data_mut().put_encoded(&url)?;
                arguments.push(url_descriptor);
                let context_descriptor = if let Some(context) = context {
                    let descriptor = source.store.data_mut().put_encoded(context)?;
                    arguments.push(descriptor);
                    descriptor
                } else {
                    -1
                };
                let id: i32 = source.call_result(
                    "get_image_request",
                    &[Val::I32(url_descriptor), Val::I32(context_descriptor)],
                )?;
                source.store.data_mut().take_image_request(id)
            })?;
            let target = reqwest::Url::parse(&request_url)
                .context("The source returned an invalid image request URL")?;
            ensure!(
                matches!(target.scheme(), "http" | "https"),
                "The source image request must use HTTP or HTTPS"
            );
            Ok(Page {
                url: target.to_string(),
                headers,
                local_path: None,
            })
        } else {
            Ok(Page {
                url: original.to_string(),
                ..Page::default()
            })
        }
    }

    pub fn cover_request(&mut self, url: &str) -> Result<Page> {
        self.image_request(url, None)
    }

    /// Run an Aidoku source's optional `process_page_image` export over raw
    /// fetched image bytes (e.g. to unshuffle tile-scrambled manga pages via
    /// the bounded `canvas.*` host API). Returns the original bytes unchanged
    /// when the source does not export `process_page_image`.
    pub fn process_page_image(
        &mut self,
        image_bytes: &[u8],
        context: Option<&BTreeMap<String, String>>,
    ) -> Result<Vec<u8>> {
        if self
            .instance
            .get_func(&self.store, "process_page_image")
            .is_none()
        {
            return Ok(image_bytes.to_vec());
        }
        let out_rid: i32 = self.with_arguments(|source, arguments| {
            let img_rid = source.store.data_mut().put_canvas_image_bytes(image_bytes)?;
            arguments.push(img_rid);
            let ctx_rid = if let Some(ctx) = context {
                let rid = source.store.data_mut().put_encoded(ctx)?;
                arguments.push(rid);
                rid
            } else {
                -1
            };
            source.call_result(
                "process_page_image",
                &[Val::I32(img_rid), Val::I32(ctx_rid)],
            )
        })?;
        self.store.data_mut().take_canvas_image_png(out_rid)
    }

    fn update_manga(&mut self, book: &Book, details: bool, chapters: bool) -> Result<abi::Manga> {
        let previous = self.read_cached_manga(&book.remote_id)?;
        let manga = match &previous {
            Some((cached, _)) => cached.clone(),
            None => Self::fallback_manga(book),
        };
        let updated: abi::Manga = self.with_arguments(|source, arguments| {
            let descriptor = source.store.data_mut().put_encoded(&manga)?;
            arguments.push(descriptor);
            source.call_result(
                "get_manga_update",
                &[
                    Val::I32(descriptor),
                    Val::I32(i32::from(details)),
                    Val::I32(i32::from(chapters)),
                ],
            )
        })?;
        ensure!(
            updated.key == book.remote_id,
            "The source changed the manga identity; source key migration is required"
        );
        self.cache_manga_with_previous(&updated, previous)
    }

    fn fallback_manga(book: &Book) -> abi::Manga {
        abi::Manga {
            key: book.remote_id.clone(),
            title: book.title.clone(),
            cover: Some(book.cover.clone()),
            authors: Some(vec![book.author.clone()]),
            description: Some(book.description.clone()),
            tags: Some(book.tags.clone()),
            ..abi::Manga::default()
        }
    }

    fn read_cached_manga(&self, key: &str) -> Result<Option<(abi::Manga, Vec<u8>)>> {
        self.read_cached_manga_at(&self.manga_path(key))
    }

    fn read_cached_manga_at(&self, path: &Path) -> Result<Option<(abi::Manga, Vec<u8>)>> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("Read cached source metadata"),
        };
        ensure!(
            bytes.len() <= MAX_BUFFER,
            "Cached source metadata exceeds its limit"
        );
        let manga = serde_json::from_slice(&bytes).context("Decode cached source metadata")?;
        Ok(Some((manga, bytes)))
    }

    fn cached_manga(&self, book: &Book) -> Result<abi::Manga> {
        Ok(self
            .read_cached_manga(&book.remote_id)?
            .map(|(manga, _)| manga)
            .unwrap_or_else(|| Self::fallback_manga(book)))
    }

    fn cache_manga(&self, manga: &abi::Manga) -> Result<abi::Manga> {
        let path = self.manga_path(&manga.key);
        let previous = self.read_cached_manga_at(&path)?;
        self.cache_manga_with_previous_at(manga, previous, &path)
    }

    fn cache_manga_with_previous(
        &self,
        manga: &abi::Manga,
        previous: Option<(abi::Manga, Vec<u8>)>,
    ) -> Result<abi::Manga> {
        let path = self.manga_path(&manga.key);
        self.cache_manga_with_previous_at(manga, previous, &path)
    }

    fn cache_manga_with_previous_at(
        &self,
        manga: &abi::Manga,
        previous: Option<(abi::Manga, Vec<u8>)>,
        path: &Path,
    ) -> Result<abi::Manga> {
        let mut manga = manga.clone();
        let previous_bytes = if let Some((previous, bytes)) = previous {
            // Catalog entries are often sparse. They must not erase the raw
            // chapter metadata needed by get_page_list after a later search.
            if manga.title.is_empty() {
                manga.title = previous.title;
            }
            if manga.cover.is_none() {
                manga.cover = previous.cover;
            }
            if manga.artists.is_none() {
                manga.artists = previous.artists;
            }
            if manga.authors.is_none() {
                manga.authors = previous.authors;
            }
            if manga.description.is_none() {
                manga.description = previous.description;
            }
            if manga.url.is_none() {
                manga.url = previous.url;
            }
            if manga.tags.is_none() {
                manga.tags = previous.tags;
            }
            if manga.chapters.is_none() {
                manga.chapters = previous.chapters;
            }
            if manga.next_update_time.is_none() {
                manga.next_update_time = previous.next_update_time;
            }
            if manga.status == abi::MangaStatus::Unknown {
                manga.status = previous.status;
            }
            Some(bytes)
        } else {
            None
        };
        let bytes = serde_json::to_vec(&manga).context("Encode cached source metadata")?;
        ensure!(
            bytes.len() <= MAX_BUFFER,
            "Source metadata exceeds its limit"
        );
        if previous_bytes.as_deref() != Some(bytes.as_slice()) {
            super::network::check_session()?;
            super::settings::atomic_write_cached(path, &bytes).context("Cache source metadata")?;
        }
        Ok(manga)
    }

    fn manga_path(&self, key: &str) -> PathBuf {
        self.directory
            .join(format!("manga-{:x}.json", Sha256::digest(key.as_bytes())))
    }

    fn collect_books(&self, entries: Vec<abi::Manga>) -> Result<Vec<Book>> {
        ensure!(
            entries.len() <= 1_000,
            "The source returned too many manga entries"
        );
        let mut books = Vec::with_capacity(entries.len());
        for manga in entries {
            ensure!(
                !manga.key.is_empty(),
                "The source returned a manga without an identity"
            );
            let manga = self.cache_manga(&manga)?;
            books.push(self.book(&manga));
        }
        Ok(books)
    }

    fn book(&self, manga: &abi::Manga) -> Book {
        Book {
            id: compound_id(&self.config.id, &manga.key),
            source_id: self.config.id.clone(),
            remote_id: manga.key.clone(),
            title: manga.title.clone(),
            author: manga
                .authors
                .as_ref()
                .or(manga.artists.as_ref())
                .map(|authors| authors.join(", "))
                .unwrap_or_default(),
            description: manga.description.clone().unwrap_or_default(),
            tags: manga.tags.clone().unwrap_or_default(),
            status: match manga.status {
                abi::MangaStatus::Ongoing => "ongoing",
                abi::MangaStatus::Completed => "completed",
                abi::MangaStatus::Cancelled => "cancelled",
                abi::MangaStatus::Hiatus => "hiatus",
                _ => "unknown",
            }
            .into(),
            cover: manga.cover.clone().unwrap_or_default(),
            chapter_count: manga
                .chapters
                .as_ref()
                .map_or(0, |chapters| chapters.len() as u32),
            category: "reading".into(),
            ..Book::default()
        }
    }

    fn with_arguments<T>(
        &mut self,
        operation: impl FnOnce(&mut Self, &mut Vec<i32>) -> Result<T>,
    ) -> Result<T> {
        let mut arguments = Vec::new();
        let result = operation(self, &mut arguments);
        // The current ABI borrows input descriptors for one export. Only the
        // wrapper knows which i32 values are resources rather than page/flags.
        for descriptor in arguments {
            self.store.data_mut().release_resource(descriptor);
        }
        result
    }

    fn call_result<T: DeserializeOwned>(&mut self, name: &str, params: &[Val]) -> Result<T> {
        super::network::check_session()?;
        self.store.set_fuel(FUEL_PER_CALL)?;
        self.store.data_mut().reset_deadline();
        let function = self
            .instance
            .get_func(&self.store, name)
            .ok_or_else(|| anyhow!("The source does not export {name}"))?;
        let mut results = [Val::I32(0)];
        let called = function.call(&mut self.store, params, &mut results);
        #[cfg(test)]
        AFTER_GUEST_CALL.with(|hook| {
            let callback = hook.borrow_mut().take();
            if let Some(callback) = callback {
                callback();
            }
        });
        let session = super::network::check_session();
        if let Err(error) = called {
            session?;
            return Err(error)
                .with_context(|| format!("Source {} failed in {name}", self.config.name));
        }
        let Some(pointer) = results[0].i32().filter(|pointer| *pointer > 0) else {
            session?;
            bail!(
                "Source {} returned invalid result {:?} from {name}",
                self.config.name,
                results[0]
            );
        };
        let decoded = session.as_ref().ok().map(|_| self.decode_result(pointer));
        // Even a result from the closed epoch still belongs to the guest.
        // Release it before reporting cancellation; input RIDs are scoped by
        // with_arguments and are released when this method returns an error.
        let released = self
            .instance
            .get_typed_func::<i32, ()>(&self.store, "free_result")
            .map_err(anyhow::Error::from)
            .and_then(|release| {
                release
                    .call(&mut self.store, pointer)
                    .map_err(anyhow::Error::from)
            });
        session?;
        super::network::check_session()?;
        let value = decoded
            .expect("An active source result was decoded")
            .with_context(|| format!("Decode the {name} result from {}", self.config.name))?;
        released.context("Release the source result buffer")?;
        self.store.data().persist_defaults()?;
        Ok(value)
    }

    fn decode_result<T: DeserializeOwned>(&self, pointer: i32) -> Result<T> {
        let memory = self
            .instance
            .get_memory(&self.store, "memory")
            .context("The source does not export memory")?;
        let mut header = [0; 8];
        memory
            .read(&self.store, pointer as usize, &mut header)
            .context("Read the source result header")?;
        let length = i32::from_le_bytes(header[..4].try_into().expect("Four-byte result length"));
        if length == -1 {
            let mut size = [0; 4];
            memory.read(&self.store, pointer as usize + 8, &mut size)?;
            let length = i32::from_le_bytes(size);
            ensure!(
                (12..=MAX_BUFFER as i32).contains(&length),
                "The source error message has an invalid length"
            );
            let mut bytes = vec![0; length as usize - 12];
            memory.read(&self.store, pointer as usize + 12, &mut bytes)?;
            bail!("{}", String::from_utf8_lossy(&bytes));
        }
        ensure!(
            (8..=MAX_BUFFER as i32).contains(&length),
            "The source result exceeds its memory boundary"
        );
        let mut bytes = vec![0; length as usize - 8];
        memory
            .read(&self.store, pointer as usize + 8, &mut bytes)
            .context("Read the source result data")?;
        postcard::from_bytes(&bytes).context("Decode the Aidoku Postcard ABI")
    }

    fn zip_page(&mut self, archive_url: &str, path: &str) -> Result<Page> {
        validate_zip_entry(path)?;
        let archive = self.image_request(archive_url, None)?;
        zip_archive_url(&archive.url)?;
        validate_zip_source(&self.config.id)?;
        ensure!(
            self.config.version > 0,
            "The ZIP source version must be positive"
        );
        let mut descriptor = reqwest::Url::parse("aidoku-zip://page/")?;
        descriptor
            .query_pairs_mut()
            .append_pair("archive", &archive.url)
            .append_pair("path", path)
            .append_pair("source", &self.config.id)
            .append_pair("version", &self.config.version.to_string());
        Ok(Page {
            url: descriptor.to_string(),
            headers: archive.headers,
            local_path: None,
        })
    }
}

#[derive(Debug, Clone)]
pub(super) struct ZipRequest {
    pub archive: Page,
    pub entry: String,
}

/// Decodes a lazy ZIP page without performing network or filesystem work.
pub(super) fn zip_request(page: &Page) -> Result<Option<ZipRequest>> {
    if !page
        .url
        .split_once(':')
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("aidoku-zip"))
    {
        return Ok(None);
    }
    let descriptor = reqwest::Url::parse(&page.url).context("Invalid ZIP page descriptor URL")?;
    ensure!(
        descriptor.scheme() == "aidoku-zip"
            && descriptor.host_str() == Some("page")
            && descriptor.path() == "/"
            && descriptor.username().is_empty()
            && descriptor.password().is_none()
            && descriptor.port().is_none()
            && descriptor.fragment().is_none()
            && page.local_path.is_none(),
        "Invalid ZIP page descriptor authority or path"
    );
    let mut fields = BTreeMap::new();
    for (key, value) in descriptor.query_pairs() {
        ensure!(
            matches!(key.as_ref(), "archive" | "path" | "source" | "version"),
            "Unknown ZIP page descriptor field"
        );
        ensure!(
            fields
                .insert(key.into_owned(), value.into_owned())
                .is_none(),
            "Duplicate ZIP page descriptor field"
        );
    }
    let archive_url = fields
        .get("archive")
        .context("The ZIP page descriptor has no archive URL")?;
    let archive_url = zip_archive_url(archive_url)?;
    let entry = fields
        .get("path")
        .context("The ZIP page descriptor has no entry path")?;
    validate_zip_entry(entry)?;
    let source = fields
        .get("source")
        .context("The ZIP page descriptor has no source id")?;
    validate_zip_source(source)?;
    let version = fields
        .get("version")
        .context("The ZIP page descriptor has no source version")?;
    ensure!(
        !version.is_empty()
            && version.bytes().all(|value| value.is_ascii_digit())
            && version.parse::<u32>().is_ok_and(|value| value > 0),
        "The ZIP page descriptor has an invalid source version"
    );
    Ok(Some(ZipRequest {
        archive: Page {
            url: archive_url.to_string(),
            headers: page.headers.clone(),
            local_path: None,
        },
        entry: entry.clone(),
    }))
}

fn zip_archive_url(value: &str) -> Result<reqwest::Url> {
    let url =
        reqwest::Url::parse(value).context("The ZIP page descriptor has an invalid archive URL")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "The ZIP page archive URL must use HTTP or HTTPS without credentials or a fragment"
    );
    Ok(url)
}

fn validate_zip_entry(entry: &str) -> Result<()> {
    ensure!(
        !entry.is_empty()
            && entry.len() <= 4_096
            && !entry.contains('\\')
            && !entry.contains(':')
            && !entry.contains('\0')
            && entry
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != ".."),
        "The source returned an unsafe ZIP page path"
    );
    Ok(())
}

fn validate_zip_source(source: &str) -> Result<()> {
    ensure!(
        !source.is_empty()
            && source.len() <= 160
            && source.as_bytes()[0].is_ascii_alphanumeric()
            && source
                .bytes()
                .all(|value| value.is_ascii_alphanumeric() || matches!(value, b'.' | b'-'))
            && !source.contains("..")
            && !source.ends_with('.'),
        "The ZIP page descriptor has an invalid source id"
    );
    Ok(())
}

fn localized_name(value: Option<&serde_json::Value>) -> String {
    value
        .and_then(|value| {
            value.as_str().map(str::to_owned).or_else(|| {
                value
                    .get("zh-CN")
                    .or_else(|| value.get("zh"))
                    .or_else(|| value.get("en"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
        })
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "wasm_tests.rs"]
mod tests;
