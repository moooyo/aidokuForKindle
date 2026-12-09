//! Source access is blocking and must be called from the application's worker pool.

mod abi;
pub mod cookies;
mod fetch;
mod http_body;
pub mod local_test_server;
pub mod network;
pub mod repository;
mod settings;
mod transfer;
pub mod wasm;
mod wasm_host;
mod wasm_html;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::blocking::Client;
use sha2::{Digest, Sha256};

use crate::{
    cache::CacheManager,
    domain::{Book, Chapter, Page, SourceConfig},
};
pub use cookies::{SourceCookieJar, import_source_cookies};
pub use repository::{Repository, RepositorySource};
pub use settings::SourceSetting;
pub use transfer::{
    DownloadLimits, FetchPriority, NetworkControl, NetworkInterrupted, is_network_interrupted,
};
pub use wasm::{
    HomeSection, SourceFilter, configure_wasm_memory_budget, current_wasm_pool_limit,
    wasm_pool_limit_for_device,
};

/// Realistic mobile browser User-Agent used by default for source metadata,
/// WASM source requests, and image downloads.
pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36";

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SourcePage {
    pub books: Vec<Book>,
    pub has_next: bool,
}

#[derive(Clone)]
pub struct SourceManager {
    data_dir: PathBuf,
    configurations: BTreeMap<String, SourceConfig>,
    client: Client,
    public_client: Client,
    wasm_client: Client,
    fetcher: fetch::PageFetcher,
    cookies: Arc<SourceCookieJar>,
    wasm_pool: Arc<wasm::WasmSourcePool>,
}

#[derive(Clone)]
struct HttpClients {
    source: Client,
    public: Client,
    image: Client,
    wasm: Client,
}

static HTTP_CLIENTS: Mutex<Option<HttpClients>> = Mutex::new(None);

impl SourceManager {
    pub fn new(data_dir: impl AsRef<Path>, configurations: &[SourceConfig]) -> Result<Self> {
        Self::new_with_download_limits(data_dir, configurations, DownloadLimits::default())
    }

    pub fn new_with_download_limits(
        data_dir: impl AsRef<Path>,
        configurations: &[SourceConfig],
        limits: DownloadLimits,
    ) -> Result<Self> {
        fs::create_dir_all(data_dir.as_ref().join("sources"))
            .context("Create the source directory")?;
        let data_dir = data_dir
            .as_ref()
            .canonicalize()
            .context("Resolve the application data directory")?;
        let clients = shared_http_clients()?;
        let cookies = Arc::new(SourceCookieJar::new(data_dir.clone()));
        let fetcher = fetch::PageFetcher::open(
            &data_dir,
            configurations,
            clients.image.clone(),
            Arc::clone(&cookies),
            limits,
        )?;
        Ok(Self {
            data_dir,
            configurations: configurations
                .iter()
                .map(|config| (config.id.clone(), config.clone()))
                .collect(),
            client: clients.source,
            public_client: clients.public,
            wasm_client: clients.wasm,
            fetcher,
            cookies,
            wasm_pool: Arc::new(wasm::WasmSourcePool::new()),
        })
    }

    pub fn cache(&self) -> &CacheManager {
        self.fetcher.cache()
    }

    pub fn cookie_jar(&self) -> &Arc<SourceCookieJar> {
        &self.cookies
    }

    /// Import companion clearance cookies (e.g. `cf_clearance`) and optional
    /// browser User-Agent for `source_id`, persisting them under `data_dir`.
    pub fn import_source_cookies(
        &self,
        source_id: &str,
        cookie_header: &str,
        user_agent: Option<&str>,
    ) -> Result<usize> {
        let base_url = self
            .configurations
            .get(source_id)
            .map(|cfg| cfg.base_url.as_str())
            .filter(|url| !url.is_empty())
            .unwrap_or("https://localhost");
        self.cookies
            .import_source_cookies(source_id, base_url, cookie_header, user_agent)
    }

    /// Return `(hits, misses)` for this manager's live `WasmSource` pool.
    pub fn wasm_pool_stats(&self) -> (u64, u64) {
        self.wasm_pool.stats()
    }

    pub fn network_control(&self) -> NetworkControl {
        self.fetcher.network_control()
    }

    pub fn network_epoch(&self) -> u64 {
        self.fetcher.epoch()
    }

    pub fn is_network_current(&self) -> bool {
        self.fetcher.is_network_current()
    }

    pub fn suspend_network(&self) -> u64 {
        self.network_control().suspend()
    }

    pub fn resume_network(&self) -> u64 {
        self.network_control().resume()
    }

    pub fn fetch_page(
        &self,
        page: &Page,
        priority: FetchPriority,
        pin_owner: Option<&str>,
    ) -> Result<PathBuf> {
        self.fetcher.fetch(page, priority, pin_owner)
    }

    pub fn fetch_page_for_source(
        &self,
        source_id: &str,
        page: &Page,
        priority: FetchPriority,
        pin_owner: Option<&str>,
    ) -> Result<PathBuf> {
        let raw_path = self
            .fetcher
            .fetch_for_source(page, priority, pin_owner, Some(source_id))?;
        self.maybe_process_page_image(source_id, &raw_path)
    }

    fn maybe_process_page_image(&self, source_id: &str, raw_path: &Path) -> Result<PathBuf> {
        let Some(config) = self.configurations.get(source_id) else {
            return Ok(raw_path.to_path_buf());
        };
        if !config.enabled || !config.kind.eq_ignore_ascii_case("wasm") {
            return Ok(raw_path.to_path_buf());
        }
        let has_hook = self
            .with_network_session(|| {
                self.with_wasm(config, |source| Ok(source.has_process_page_image()))
            })
            .unwrap_or(false);
        if !has_hook {
            return Ok(raw_path.to_path_buf());
        }

        let raw_bytes = fs::read(raw_path).context("Read fetched page image for processing")?;
        let mut digest = Sha256::new();
        digest.update(source_id.as_bytes());
        digest.update(config.version.to_le_bytes());
        digest.update(&raw_bytes);
        let processed_dir = settings::state_directory(&self.data_dir, source_id).join("processed-pages");
        let processed_path = processed_dir.join(format!("{:x}.png", digest.finalize()));
        if processed_path.is_file() {
            return Ok(processed_path);
        }

        let processed_bytes = self.with_network_session(|| {
            self.with_wasm(config, |source| source.process_page_image(&raw_bytes, None))
        })?;
        fs::create_dir_all(&processed_dir).context("Create processed page cache directory")?;
        settings::atomic_write_cached(&processed_path, &processed_bytes)
            .context("Write processed page image")?;
        Ok(processed_path)
    }

    /// Run a WASM source's optional `process_page_image` hook directly over raw image bytes.
    pub fn process_page_image(
        &self,
        source_id: &str,
        image_bytes: &[u8],
        context: Option<&BTreeMap<String, String>>,
    ) -> Result<Vec<u8>> {
        self.with_network_session(|| {
            let config = self.configuration(source_id)?;
            if config.kind.eq_ignore_ascii_case("wasm") {
                self.with_wasm(config, |source| {
                    source.process_page_image(image_bytes, context)
                })
            } else {
                Ok(image_bytes.to_vec())
            }
        })
    }

    /// Compatibility entry point. The returned canonical cache path is the
    /// artifact location; destination is no longer populated with a duplicate.
    pub fn download_page(&self, page: &Page, _destination: impl AsRef<Path>) -> Result<PathBuf> {
        self.fetch_page(page, FetchPriority::Interactive, None)
    }

    pub fn search(&self, source_id: &str, query: &str, page: u32) -> Result<Vec<Book>> {
        self.search_page(source_id, query, page)
            .map(|page| page.books)
    }

    fn metadata_client(&self, config: &SourceConfig) -> &Client {
        if config.kind.eq_ignore_ascii_case("mangadex")
            && config.token.is_empty()
            && config.username.is_empty()
            && config.password.is_empty()
        {
            &self.public_client
        } else {
            &self.client
        }
    }

    pub fn search_page(&self, source_id: &str, query: &str, page: u32) -> Result<SourcePage> {
        self.with_network_session(|| {
            let config = self.configuration(source_id)?;
            if config.kind.eq_ignore_ascii_case("wasm") {
                self.with_wasm(config, |source| source.search_page(query, page))
            } else {
                network::search_page(self.metadata_client(config), config, query, page)
            }
        })
    }

    pub fn browse(&self, source_id: &str, page: u32, sort: &str) -> Result<Vec<Book>> {
        self.browse_page(source_id, page, sort)
            .map(|page| page.books)
    }

    pub fn browse_page(&self, source_id: &str, page: u32, sort: &str) -> Result<SourcePage> {
        self.with_network_session(|| {
            let config = self.configuration(source_id)?;
            if config.kind.eq_ignore_ascii_case("wasm") {
                self.with_wasm(config, |source| source.browse_page(page, sort))
            } else {
                network::browse_page(self.metadata_client(config), config, page, sort)
            }
        })
    }

    pub fn details(&self, book: &Book) -> Result<Book> {
        if book.source_id == "local" {
            return Ok(book.clone());
        }
        self.with_network_session(|| {
            let config = self.configuration(&book.source_id)?;
            if config.kind.eq_ignore_ascii_case("wasm") {
                self.with_wasm(config, |source| source.details(book))
            } else {
                network::details(self.metadata_client(config), config, book)
            }
        })
    }

    pub fn chapters(&self, book: &Book) -> Result<Vec<Chapter>> {
        self.with_network_session(|| {
            let config = self.configuration(&book.source_id)?;
            if config.kind.eq_ignore_ascii_case("wasm") {
                self.with_wasm(config, |source| source.chapters(book))
            } else {
                network::chapters(self.metadata_client(config), config, book)
            }
        })
    }

    pub fn pages(&self, book: &Book, chapter: &Chapter) -> Result<Vec<Page>> {
        ensure!(
            chapter.source_id == book.source_id && chapter.book_id == book.id,
            "The chapter does not belong to this manga"
        );
        self.with_network_session(|| {
            let config = self.configuration(&book.source_id)?;
            if config.kind.eq_ignore_ascii_case("wasm") {
                self.with_wasm(config, |source| source.pages(book, chapter))
            } else {
                network::pages(self.metadata_client(config), config, book, chapter)
            }
        })
    }

    pub fn listings(&self, source_id: &str) -> Result<Vec<(String, String)>> {
        self.with_network_session(|| self.listings_current(source_id))
    }

    fn listings_current(&self, source_id: &str) -> Result<Vec<(String, String)>> {
        let config = self.configuration(source_id)?;
        if config.kind.eq_ignore_ascii_case("wasm") {
            self.with_wasm(config, |source| source.listings())
        } else {
            Ok(vec![
                ("popular".into(), "Popular".into()),
                ("latest".into(), "Latest".into()),
                (
                    if config.kind == "mangadex" {
                        "new"
                    } else {
                        "title"
                    }
                    .into(),
                    if config.kind == "mangadex" {
                        "New"
                    } else {
                        "Title"
                    }
                    .into(),
                ),
            ])
        }
    }

    pub fn filters(&self, source_id: &str) -> Result<Vec<SourceFilter>> {
        self.with_network_session(|| {
            let config = self.configuration(source_id)?;
            if config.kind.eq_ignore_ascii_case("wasm") {
                self.with_wasm(config, |source| source.filters())
            } else {
                Ok(Vec::new())
            }
        })
    }

    pub fn home(&self, source_id: &str) -> Result<Vec<HomeSection>> {
        self.with_network_session(|| {
            let config = self.configuration(source_id)?;
            if config.kind.eq_ignore_ascii_case("wasm") {
                self.with_wasm(config, |source| source.home())
            } else {
                Ok(Vec::new())
            }
        })
    }

    pub fn fetch_repository(&self, url: &str) -> Result<Repository> {
        self.with_network_session(|| Repository::fetch(&self.public_client, url))
    }

    pub fn install_repository_source(&self, source: &RepositorySource) -> Result<SourceConfig> {
        self.with_network_session(|| source.install(&self.public_client, &self.data_dir))
    }

    pub fn image_request(&self, source_id: &str, url: &str) -> Result<Page> {
        self.with_network_session(|| self.image_request_current(source_id, url))
    }

    fn image_request_current(&self, source_id: &str, url: &str) -> Result<Page> {
        let config = self.configuration(source_id)?;
        if config.kind.eq_ignore_ascii_case("wasm") {
            self.with_wasm(config, |source| source.image_request(url, None))
        } else {
            Ok(Page {
                url: url.into(),
                headers: network::image_headers_for(&self.client, config, url)?,
                local_path: None,
            })
        }
    }

    pub fn cover_page(&self, book: &Book) -> Result<Page> {
        ensure!(!book.cover.is_empty(), "This manga has no cover image");
        if book.source_id == "local" {
            return Ok(Page {
                local_path: Some(PathBuf::from(&book.cover)),
                ..Page::default()
            });
        }
        self.with_network_session(|| {
            let config = self.configuration(&book.source_id)?;
            if config.kind.eq_ignore_ascii_case("wasm") {
                self.with_wasm(config, |source| source.cover_request(&book.cover))
            } else {
                Ok(Page {
                    url: book.cover.clone(),
                    headers: network::image_headers_for(&self.client, config, &book.cover)?,
                    local_path: None,
                })
            }
        })
    }

    pub fn source_settings(&self, source_id: &str) -> Result<Vec<SourceSetting>> {
        settings::load(&self.data_dir, self.configuration(source_id)?)
    }

    pub fn with_source_option(
        &self,
        source_id: &str,
        key: &str,
        value: serde_json::Value,
    ) -> Result<SourceConfig> {
        let _execution = wasm::execution_lock_for(source_id)?;
        self.wasm_pool.invalidate(source_id);
        settings::with_option(&self.data_dir, self.configuration(source_id)?, key, value)
    }

    pub fn configuration(&self, source_id: &str) -> Result<&SourceConfig> {
        let config = self
            .configurations
            .get(source_id)
            .with_context(|| format!("Source {source_id} is not installed"))?;
        ensure!(config.enabled, "The source is disabled");
        if config.kind == "local" {
            bail!("Local comics are read from the imported library cache");
        }
        Ok(config)
    }

    fn with_wasm<T>(
        &self,
        config: &SourceConfig,
        operation: impl FnOnce(&mut wasm::WasmSource) -> Result<T>,
    ) -> Result<T> {
        self.wasm_pool
            .with_source(
                &self.data_dir,
                config,
                self.wasm_client.clone(),
                Some(Arc::clone(&self.cookies)),
                operation,
            )
            .with_context(|| format!("Run source {}", config.name))
    }

    fn with_network_session<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        network::with_session(&self.network_control(), self.network_epoch(), work)
    }
}

fn shared_http_clients() -> Result<HttpClients> {
    let mut shared = HTTP_CLIENTS
        .lock()
        .map_err(|_| anyhow!("The shared HTTP client pool is unavailable"))?;
    if let Some(clients) = shared.as_ref() {
        return Ok(clients.clone());
    }
    let client_builder = || {
        reqwest::blocking::ClientBuilder::from(
            reqwest::Client::builder()
                .user_agent(DEFAULT_USER_AGENT)
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(Duration::from_secs(30)),
        )
        .timeout(Duration::from_secs(30))
    };
    let client = client_builder()
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                attempt.error("The source exceeded its redirect limit")
            } else if attempt
                .previous()
                .first()
                .is_some_and(|previous| previous.origin() != attempt.url().origin())
            {
                // reqwest does not remove custom authentication headers such
                // as X-API-Key when a server redirects to another origin.
                attempt.error(
                    "The source redirected to another origin; configure its final server URL",
                )
            } else {
                attempt.follow()
            }
        }))
        .build()
        .context("Create the authenticated source HTTP client")?;
    let public_client = client_builder()
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .context("Create the public source repository client")?;
    // Blocking RequestBuilder::timeout also becomes its per-read wait limit.
    // Configure the async body's independent idle limit before wrapping it so
    // the 120-second request deadline does not weaken the 30-second idle cap.
    let image_client = client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("Create the image download client")?;
    // WASM sources handle redirects manually in `wasm_host` so Set-Cookie is
    // captured per hop and sensitive headers are stripped on cross-origin jumps.
    let wasm_client = client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("Create the WASM source HTTP client")?;
    let clients = HttpClients {
        source: client,
        public: public_client,
        image: image_client,
        wasm: wasm_client,
    };
    *shared = Some(clients.clone());
    Ok(clients)
}

#[cfg(test)]
mod fetch_tests;

#[cfg(test)]
mod lifecycle_tests;

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    use super::*;

    fn serve_once(
        listener: TcpListener,
        response: Vec<u8>,
    ) -> (mpsc::Receiver<String>, thread::JoinHandle<()>) {
        listener.set_nonblocking(true).unwrap();
        let (sender, receiver) = mpsc::channel();
        let thread = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut connection = loop {
                match listener.accept() {
                    Ok((connection, _)) => break connection,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("Fixture server could not accept a request: {error}"),
                }
            };
            connection
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let count = connection.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
            }
            sender
                .send(String::from_utf8_lossy(&request).into_owned())
                .unwrap();
            connection.write_all(&response).unwrap();
        });
        (receiver, thread)
    }

    #[test]
    fn authenticated_api_redirects_cannot_expose_custom_api_keys() {
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin_url = format!("http://{}/api/v1/series", origin.local_addr().unwrap());
        let response = format!("HTTP/1.1 302 Found\r\nLocation: http://{}/stolen\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", target.local_addr().unwrap()).into_bytes();
        let (request, server) = serve_once(origin, response);
        let temporary = tempfile::tempdir().unwrap();
        let manager = SourceManager::new(temporary.path(), &[]).unwrap();
        let error = manager
            .client
            .get(origin_url)
            .header("X-API-Key", "private-api-key")
            .send()
            .unwrap_err();
        assert!(error.is_redirect());
        assert!(
            request
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .contains("private-api-key")
        );
        server.join().unwrap();
        assert!(
            matches!(target.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
        );
    }

    #[test]
    fn image_redirects_remove_all_source_secrets_and_cache_valid_images() {
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        let target_url = format!("http://{}/page.png", target.local_addr().unwrap());
        let mut png = std::io::Cursor::new(Vec::new());
        image::GrayImage::from_pixel(2, 3, image::Luma([255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let png = png.into_inner();
        let mut response = format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", png.len()).into_bytes();
        response.extend_from_slice(&png);
        let (target_request, target_server) = serve_once(target, response);
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin_url = format!("http://{}/protected.png", origin.local_addr().unwrap());
        let response = format!("HTTP/1.1 302 Found\r\nLocation: {target_url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes();
        let (origin_request, origin_server) = serve_once(origin, response);
        let temporary = tempfile::tempdir().unwrap();
        let manager = SourceManager::new(temporary.path(), &[]).unwrap();
        let page = Page {
            url: origin_url,
            headers: BTreeMap::from([
                ("X-API-Key".into(), "private-api-key".into()),
                ("X-Source-Secret".into(), "private-source-secret".into()),
                ("Authorization".into(), "Bearer private-token".into()),
                ("Accept".into(), "image/*".into()),
            ]),
            local_path: None,
        };
        let saved = manager
            .download_page(&page, temporary.path().join("page.png"))
            .unwrap();
        assert_eq!(fs::read(saved).unwrap(), png);
        let first = origin_request.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(first.contains("private-api-key") && first.contains("private-source-secret"));
        let second = target_request
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .to_ascii_lowercase();
        assert!(second.starts_with("get /page.png"));
        assert!(
            !second.contains("private-")
                && !second.contains("authorization")
                && !second.contains("x-source-secret")
        );
        origin_server.join().unwrap();
        target_server.join().unwrap();
    }

    #[test]
    fn pooled_wasm_source_reuses_live_instance_without_rerunning_start() {
        let dir = tempfile::tempdir().unwrap();
        let payload = dir.path().join("sources/en.pooled");
        fs::create_dir_all(&payload).unwrap();
        fs::write(
            payload.join("source.json"),
            br#"{"info":{"id":"en.pooled","name":"Pooled","version":1}}"#,
        )
        .unwrap();

        let empty_page = postcard::to_allocvec(&abi::MangaPageResult::default()).unwrap();
        let result_len = (8 + empty_page.len()) as i32;
        let mut header_bytes = Vec::new();
        header_bytes.extend_from_slice(&result_len.to_le_bytes());
        header_bytes.extend_from_slice(&result_len.to_le_bytes());
        header_bytes.extend_from_slice(&empty_page);
        let escaped: String = header_bytes
            .iter()
            .map(|b| format!("\\{b:02x}"))
            .collect();

        // Guest increments a global `$starts` inside `start()` and writes it into
        // `defaults.set("starts", ...)` only if `start()` is invoked, OR traps if
        // `start()` is called a second time on the same live linear memory.
        // Here we store a counter in linear memory + verify `start()` sets defaults
        // once while `get_search_manga_list` tracks call count across pooled calls.
        let wat = format!(
            r#"(module
            (memory (export "memory") 1)
            (global $start_calls (mut i32) (i32.const 0))
            (data (i32.const 1024) "{escaped}")
            (func (export "start")
                global.get $start_calls
                i32.const 1
                i32.add
                global.set $start_calls
                ;; Trap if start() is ever invoked more than once on this instance.
                global.get $start_calls
                i32.const 1
                i32.gt_s
                if
                    unreachable
                end)
            (func (export "free_result") (param i32))
            (func (export "get_search_manga_list") (param i32 i32 i32) (result i32)
                i32.const 1024)
            (func (export "get_manga_update") (param i32 i32 i32) (result i32)
                i32.const 0)
            (func (export "get_page_list") (param i32 i32) (result i32)
                i32.const 0))"#
        );
        fs::write(payload.join("main.wasm"), wat::parse_str(wat).unwrap()).unwrap();

        let config = SourceConfig {
            id: "en.pooled".into(),
            name: "Pooled".into(),
            kind: "wasm".into(),
            version: 1,
            enabled: true,
            options: [("package_dir".into(), serde_json::json!(payload))].into(),
            ..SourceConfig::default()
        };
        let manager = SourceManager::new(dir.path(), &[config]).unwrap();

        assert_eq!(manager.wasm_pool_stats(), (0, 0));
        assert!(manager.search_page("en.pooled", "a", 1).unwrap().books.is_empty());
        assert_eq!(manager.wasm_pool_stats(), (0, 1));
        assert!(manager.search_page("en.pooled", "b", 1).unwrap().books.is_empty());
        assert!(manager.search_page("en.pooled", "c", 1).unwrap().books.is_empty());
        assert_eq!(manager.wasm_pool_stats(), (2, 1));
    }

    #[test]
    fn fetch_page_for_source_runs_wasm_process_page_image_unscrambler() {
        // Build a 4x2 scrambled PNG: left half = 200, right half = 40.
        let mut scrambled = image::RgbaImage::new(4, 2);
        for y in 0..2 {
            for x in 0..2 {
                scrambled.put_pixel(x, y, image::Rgba([200, 200, 200, 255]));
            }
            for x in 2..4 {
                scrambled.put_pixel(x, y, image::Rgba([40, 40, 40, 255]));
            }
        }
        let mut png_buf = std::io::Cursor::new(Vec::new());
        scrambled
            .write_to(&mut png_buf, image::ImageFormat::Png)
            .unwrap();
        let png_bytes = png_buf.into_inner();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let page_url = format!("http://{}/scrambled.png", listener.local_addr().unwrap());
        let mut response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            png_bytes.len()
        )
        .into_bytes();
        response.extend_from_slice(&png_bytes);
        let (_req, server) = serve_once(listener, response);

        let dir = tempfile::tempdir().unwrap();
        let payload = dir.path().join("sources/en.unscramble");
        fs::create_dir_all(&payload).unwrap();
        fs::write(
            payload.join("source.json"),
            br#"{"info":{"id":"en.unscramble","name":"Unscramble","version":1}}"#,
        )
        .unwrap();

        // Guest `process_page_image(img_rid, _ctx_rid)` swaps left (0..2) and right (2..4)
        // halves onto a fresh 4x2 canvas and returns the Postcard-encoded output image RID!
        let wat = r#"(module
            (import "canvas" "new_context" (func $new_ctx (param f32 f32) (result i32)))
            (import "canvas" "copy_image" (func $copy (param i32 i32 f32 f32 f32 f32 f32 f32 f32 f32) (result i32)))
            (import "canvas" "get_image" (func $get_img (param i32) (result i32)))
            (memory (export "memory") 1)
            (func (export "free_result") (param i32))
            (func (export "get_search_manga_list") (param i32 i32 i32) (result i32) i32.const 0)
            (func (export "get_manga_update") (param i32 i32 i32) (result i32) i32.const 0)
            (func (export "get_page_list") (param i32 i32) (result i32) i32.const 0)
            (func (export "process_page_image") (param $img i32) (param $ctx_arg i32) (result i32)
                (local $ctx i32)
                (local $out_img i32)
                f32.const 4.0 f32.const 2.0 call $new_ctx local.set $ctx
                ;; Right half -> left half
                local.get $ctx local.get $img
                f32.const 2.0 f32.const 0.0 f32.const 2.0 f32.const 2.0
                f32.const 0.0 f32.const 0.0 f32.const 2.0 f32.const 2.0
                call $copy drop
                ;; Left half -> right half
                local.get $ctx local.get $img
                f32.const 0.0 f32.const 0.0 f32.const 2.0 f32.const 2.0
                f32.const 2.0 f32.const 0.0 f32.const 2.0 f32.const 2.0
                call $copy drop
                local.get $ctx call $get_img local.set $out_img
                ;; Write Aidoku result envelope at offset 256: [len=9, cap=9, zigzag(out_img)]
                i32.const 256 i32.const 9 i32.store
                i32.const 260 i32.const 9 i32.store
                ;; Postcard varint zigzag encoding for small positive i32: (n << 1)
                i32.const 264 local.get $out_img i32.const 1 i32.shl i32.store8
                i32.const 256))"#;
        fs::write(payload.join("main.wasm"), wat::parse_str(wat).unwrap()).unwrap();

        let config = SourceConfig {
            id: "en.unscramble".into(),
            name: "Unscramble".into(),
            kind: "wasm".into(),
            version: 1,
            enabled: true,
            options: [("package_dir".into(), serde_json::json!(payload))].into(),
            ..SourceConfig::default()
        };
        let manager = SourceManager::new(dir.path(), &[config]).unwrap();
        let page = Page {
            url: page_url,
            ..Page::default()
        };
        let processed_path = manager
            .fetch_page_for_source("en.unscramble", &page, FetchPriority::Interactive, None)
            .unwrap();
        let decoded = image::open(&processed_path).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), (4, 2));
        // Left pixel must now be 40 (previously right), right pixel must now be 200 (previously left).
        assert_eq!(decoded.get_pixel(0, 0).0[0], 40);
        assert_eq!(decoded.get_pixel(3, 0).0[0], 200);
        server.join().unwrap();
    }
}
