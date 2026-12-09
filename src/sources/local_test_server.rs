//! Self-hosted local Komga v1-compatible HTTP comic source server for
//! deterministic end-to-end verification of `SourceManager` metadata discovery,
//! pagination, search, authentication headers, HTTP image downloading (PNG and
//! JPEG), disk caching, and pixel decoding on both `test-env` and physical
//! Kindle devices without external internet/WAF dependencies.

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use anyhow::{Context, Result};
use image::{ColorType, ImageEncoder, codecs::jpeg::JpegEncoder, codecs::png::PngEncoder};
use serde_json::{Value, json};

use crate::domain::SourceConfig;

#[derive(Clone)]
struct SeriesFixture {
    id: &'static str,
    title: &'static str,
    author: &'static str,
    summary: &'static str,
    genres: &'static [&'static str],
    chapters: &'static [ChapterFixture],
}

#[derive(Clone)]
struct ChapterFixture {
    id: &'static str,
    title: &'static str,
    number: f64,
    release_date: &'static str,
    page_count: usize,
}

const SERIES_FIXTURES: &[SeriesFixture] = &[
    SeriesFixture {
        id: "local-series-1",
        title: "Kindle Test Manga Vol. 1",
        author: "KDK Fixture Studio",
        summary: "Self-hosted Komga v1 test series verifying PNG and JPEG comic page fetching.",
        genres: &["Adventure", "Sci-Fi"],
        chapters: &[
            ChapterFixture {
                id: "local-ch-101",
                title: "Chapter 1: First Contact",
                number: 1.0,
                release_date: "2026-12-01",
                page_count: 3,
            },
            ChapterFixture {
                id: "local-ch-102",
                title: "Chapter 2: Ink Horizon",
                number: 2.0,
                release_date: "2026-12-08",
                page_count: 3,
            },
        ],
    },
    SeriesFixture {
        id: "local-series-2",
        title: "Ink & Steel Chronicles",
        author: "E-Ink Test Guild",
        summary: "Secondary series for search filtering and multi-title Komga listing checks.",
        genres: &["Action", "Mecha"],
        chapters: &[ChapterFixture {
            id: "local-ch-201",
            title: "Chapter 1: Prologue",
            number: 1.0,
            release_date: "2026-12-05",
            page_count: 2,
        }],
    },
];

struct RenderedAssets {
    cover_png: Vec<u8>,
    page_png: Vec<u8>,
    page_jpeg: Vec<u8>,
}

/// Generate a high-contrast manga-style 8-bit grayscale raster (panel borders,
/// gutter, diagonal speed lines, and tone gradient) so decoders see realistic
/// non-blank grayscale content (`min < 30`, `max > 230`).
fn synthesize_manga_gray(width: u32, height: u32, seed: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut pixels = vec![248u8; w * h];
    let margin = (w.min(h) / 16).max(8);
    let border = 4usize;
    let mid_y = h / 2;
    let gutter = 10usize;

    for y in 0..h {
        for x in 0..w {
            let in_top = x >= margin
                && x < w - margin
                && y >= margin
                && y < mid_y.saturating_sub(gutter / 2);
            let in_bottom = x >= margin
                && x < w - margin
                && y >= mid_y + gutter / 2
                && y < h - margin;

            let mut v = 248u8;
            if in_top {
                let on_edge = x < margin + border
                    || x >= w - margin - border
                    || y < margin + border
                    || y >= mid_y.saturating_sub(gutter / 2) - border;
                if on_edge {
                    v = 12;
                } else {
                    // Horizontal tone gradient + crisp diagonal speedlines.
                    let grad = ((x - margin) * 180 / (w - 2 * margin).max(1)) as u8;
                    let diag = ((x + y + seed as usize * 17) % 29) < 3;
                    v = if diag { 28 } else { 64u8.saturating_add(grad) };
                }
            } else if in_bottom {
                let top_y = mid_y + gutter / 2;
                let on_edge = x < margin + border
                    || x >= w - margin - border
                    || y < top_y + border
                    || y >= h - margin - border;
                if on_edge {
                    v = 12;
                } else {
                    // Halftone screen pattern + bold speech bubble ellipse.
                    let dx = (x as isize - (w as isize / 2)).abs();
                    let dy = (y as isize - ((top_y + h - margin) as isize / 2)).abs();
                    if dx * dx * 4 + dy * dy * 9 < ((w as isize / 4) * (w as isize / 4) * 4) {
                        v = 250;
                    } else if ((x / 6) + (y / 6) + seed as usize) % 2 == 0 {
                        v = 96;
                    } else {
                        v = 208;
                    }
                }
            }
            pixels[y * w + x] = v;
        }
    }
    pixels
}

fn encode_gray_png(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(pixels, width, height, ColorType::L8.into())
        .context("encode local test comic PNG")?;
    Ok(out)
}

fn encode_gray_jpeg(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut out, 85);
    enc.encode(pixels, width, height, ColorType::L8.into())
        .context("encode local test comic JPEG")?;
    Ok(out)
}

fn build_assets() -> Result<RenderedAssets> {
    let cover_px = synthesize_manga_gray(160, 240, 1);
    let page1_px = synthesize_manga_gray(480, 640, 2);
    let page2_px = synthesize_manga_gray(480, 640, 3);
    Ok(RenderedAssets {
        cover_png: encode_gray_png(160, 240, &cover_px)?,
        page_png: encode_gray_png(480, 640, &page1_px)?,
        page_jpeg: encode_gray_jpeg(480, 640, &page2_px)?,
    })
}

/// Running loopback Komga v1 test HTTP server. Shuts down cleanly on `Drop`.
pub struct LocalTestComicServer {
    addr: SocketAddr,
    api_key: Option<String>,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl LocalTestComicServer {
    /// Start an ephemeral `127.0.0.1:0` Komga v1 test server.
    pub fn start(required_api_key: Option<&str>) -> Result<Self> {
        let listener =
            TcpListener::bind("127.0.0.1:0").context("bind local test comic server on loopback")?;
        let addr = listener.local_addr()?;
        let assets = Arc::new(build_assets()?);
        let api_key = required_api_key.map(str::to_owned);
        let api_key_clone = api_key.clone();
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_clone = Arc::clone(&shutdown);

        let handle = thread::Builder::new()
            .name("aidoku-local-test-source".into())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if shutdown_clone.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(stream) = incoming else {
                        continue;
                    };
                    let _ = handle_connection(stream, &assets, api_key_clone.as_deref());
                }
            })
            .context("spawn local test comic server thread")?;

        Ok(Self {
            addr,
            api_key,
            shutdown,
            handle: Some(handle),
        })
    }

    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Build a [`SourceConfig`] pointing at this self-hosted Komga test server.
    pub fn source_config(&self) -> SourceConfig {
        SourceConfig {
            id: "local-test".into(),
            name: "Local Test Komga".into(),
            kind: "komga".into(),
            base_url: self.base_url(),
            username: String::new(),
            password: String::new(),
            token: self.api_key.clone().unwrap_or_default(),
            version: 1,
            languages: vec!["en".into(), "zh".into()],
            enabled: true,
            options: BTreeMap::new(),
        }
    }
}

impl Drop for LocalTestComicServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    assets: &RenderedAssets,
    required_api_key: Option<&str>,
) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/");

    let mut content_length = 0usize;
    let mut provided_api_key: Option<String> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("x-api-key") {
                provided_api_key = Some(v.trim().to_owned());
            }
        }
    }

    let mut body = vec![0u8; content_length.min(1024 * 1024)];
    if content_length > 0 && content_length <= body.len() {
        reader.read_exact(&mut body)?;
    }

    if let Some(expected) = required_api_key
        && provided_api_key.as_deref() != Some(expected)
    {
        return write_http_response(
            &mut stream,
            401,
            "Unauthorized",
            "application/json",
            br#"{"error":"missing or invalid X-API-Key"}"#,
        );
    }

    match (method, path) {
        ("POST", "/api/v1/series/list") => {
            let req_json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let query = req_json["fullTextSearch"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let items: Vec<Value> = SERIES_FIXTURES
                .iter()
                .filter(|s| {
                    query.is_empty()
                        || s.title.to_ascii_lowercase().contains(&query)
                        || s.author.to_ascii_lowercase().contains(&query)
                        || s.summary.to_ascii_lowercase().contains(&query)
                })
                .map(|s| {
                    json!({
                        "id": s.id,
                        "name": s.title,
                        "booksCount": s.chapters.len(),
                        "metadata": {
                            "title": s.title,
                            "summary": s.summary,
                            "status": "ONGOING",
                            "genres": s.genres,
                            "tags": ["local-test", "kindle"]
                        },
                        "booksMetadata": {
                            "authors": [{ "name": s.author, "role": "writer" }]
                        }
                    })
                })
                .collect();
            let payload = serde_json::to_vec(&json!({
                "content": items,
                "last": true,
                "totalPages": 1,
                "totalElements": items.len(),
            }))?;
            write_http_response(&mut stream, 200, "OK", "application/json", &payload)
        }
        ("POST", "/api/v1/books/list") => {
            let req_json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let requested_series = extract_series_id(&req_json);
            let mut chapters = Vec::new();
            for series in SERIES_FIXTURES {
                if requested_series.as_deref().is_some_and(|id| id != series.id) {
                    continue;
                }
                for ch in series.chapters {
                    chapters.push(json!({
                        "id": ch.id,
                        "name": ch.title,
                        "createdDate": ch.release_date,
                        "metadata": {
                            "title": ch.title,
                            "numberSort": ch.number,
                            "releaseDate": ch.release_date
                        },
                        "media": {
                            "mediaProfile": "DIVINA",
                            "pagesCount": ch.page_count
                        },
                        "readProgress": { "completed": false }
                    }));
                }
            }
            let payload = serde_json::to_vec(&json!({
                "content": chapters,
                "last": true,
                "totalPages": 1,
                "totalElements": chapters.len(),
            }))?;
            write_http_response(&mut stream, 200, "OK", "application/json", &payload)
        }
        ("GET", p) if p.starts_with("/api/v1/series/") && p.ends_with("/thumbnail") => {
            write_http_response(&mut stream, 200, "OK", "image/png", &assets.cover_png)
        }
        ("GET", p) if p.starts_with("/api/v1/books/") && p.ends_with("/pages") => {
            let book_id = p
                .trim_start_matches("/api/v1/books/")
                .trim_end_matches("/pages");
            let count = find_chapter(book_id).map_or(3, |ch| ch.page_count);
            let pages: Vec<Value> = (1..=count)
                .map(|n| {
                    let media_type = if n % 2 == 0 {
                        "image/jpeg"
                    } else {
                        "image/png"
                    };
                    json!({
                        "number": n,
                        "fileName": format!("page-{n:02}.{}", if n % 2 == 0 { "jpg" } else { "png" }),
                        "mediaType": media_type,
                        "width": 480,
                        "height": 640
                    })
                })
                .collect();
            let payload = serde_json::to_vec(&pages)?;
            write_http_response(&mut stream, 200, "OK", "application/json", &payload)
        }
        ("GET", p) if p.starts_with("/api/v1/books/") && p.contains("/pages/") => {
            let page_num: usize = p
                .rsplit('/')
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(1);
            if page_num % 2 == 0 {
                write_http_response(&mut stream, 200, "OK", "image/jpeg", &assets.page_jpeg)
            } else {
                write_http_response(&mut stream, 200, "OK", "image/png", &assets.page_png)
            }
        }
        _ => write_http_response(
            &mut stream,
            404,
            "Not Found",
            "application/json",
            br#"{"error":"not found"}"#,
        ),
    }
}

fn find_chapter(book_id: &str) -> Option<&'static ChapterFixture> {
    SERIES_FIXTURES
        .iter()
        .flat_map(|s| s.chapters.iter())
        .find(|ch| ch.id == book_id)
}

fn extract_series_id(req_json: &Value) -> Option<String> {
    let all_of = req_json["condition"]["allOf"].as_array()?;
    for cond in all_of {
        if let Some(val) = cond["seriesId"]["value"].as_str() {
            return Some(val.to_owned());
        }
    }
    None
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
) -> Result<()> {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::{FetchPriority, SourceManager};

    #[test]
    fn local_test_source_end_to_end_metadata_and_png_jpeg_download_and_decode() {
        let server = LocalTestComicServer::start(Some("kdk-test-key")).expect("start local server");
        let cfg = server.source_config();
        let tmp = tempfile::tempdir().expect("tempdir");
        let manager = SourceManager::new(tmp.path(), std::slice::from_ref(&cfg))
            .expect("create SourceManager");

        // 1. Browse popular returns both test series.
        let popular = manager
            .browse_page(&cfg.id, 1, "popular")
            .expect("browse popular");
        assert_eq!(popular.books.len(), 2);
        assert_eq!(popular.books[0].title, "Kindle Test Manga Vol. 1");

        // 2. Search filters series by keyword.
        let searched = manager
            .search_page(&cfg.id, "Ink & Steel", 1)
            .expect("search series");
        assert_eq!(searched.books.len(), 1);
        assert_eq!(searched.books[0].title, "Ink & Steel Chronicles");

        // 3. Details -> Chapters -> Pages.
        let detailed = manager.details(&popular.books[0]).expect("book details");
        let chapters = manager.chapters(&detailed).expect("chapters");
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0].title, "Chapter 1: First Contact");

        let pages = manager.pages(&detailed, &chapters[0]).expect("pages");
        assert_eq!(pages.len(), 3);

        // 4. Download BOTH page 0 (PNG) and page 1 (JPEG) over real HTTP and verify decoding.
        for (idx, page) in pages.iter().take(2).enumerate() {
            let local_path = manager
                .fetch_page_for_source(&cfg.id, page, FetchPriority::Interactive, None)
                .unwrap_or_else(|e| panic!("fetch page {idx} failed: {e:#}"));
            let bytes = std::fs::read(&local_path).expect("read cached page");
            assert!(bytes.len() > 1024, "page {idx} should have non-trivial image payload");
            let decoded = image::load_from_memory(&bytes)
                .unwrap_or_else(|e| panic!("decode fetched page {idx} failed: {e}"))
                .to_luma8();
            assert_eq!(decoded.dimensions(), (480, 640));
            let min_luma = decoded.pixels().map(|p| p[0]).min().unwrap_or(255);
            let max_luma = decoded.pixels().map(|p| p[0]).max().unwrap_or(0);
            assert!(
                min_luma < 40 && max_luma > 215,
                "page {idx} decoded luma range [{min_luma}, {max_luma}] must contain high-contrast manga art"
            );
        }

        // 5. Missing/wrong API key must fail cleanly with HTTP 401.
        let mut bad_cfg = cfg.clone();
        bad_cfg.token = "wrong-key".into();
        let bad_mgr = SourceManager::new(tmp.path(), &[bad_cfg]).expect("bad SourceManager");
        let err = bad_mgr
            .browse_page("local-test", 1, "popular")
            .expect_err("wrong X-API-Key must be rejected");
        let err_msg = format!("{err:#}");
        assert!(
            err_msg.contains("401") || err_msg.contains("authentication failed"),
            "expected HTTP 401 / auth failure error, got: {err_msg}"
        );
    }
}
