//! Persistent per-source RFC 6265 cookie jar and companion clearance importer.
//!
//! Stores per-source cookies (and optional imported browser User-Agent for
//! Cloudflare clearance cookies) in `<data_dir>/sources/state/<sha256(id)>/cookies.json`
//! using atomic file replacement.

use std::{
    collections::BTreeMap,
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail, ensure};
use reqwest::Url;
use serde::{Deserialize, Serialize};

use super::settings;

const MAX_COOKIES_PER_SOURCE: usize = 256;
const MAX_COOKIE_FILE_BYTES: usize = 256 * 1024;
const MAX_COOKIE_PAIR_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    /// Lowercase domain without leading dot (e.g. `example.com`).
    pub domain: String,
    /// When `true`, only exact host match is allowed (RFC 6265 §5.3 host-only-flag).
    pub host_only: bool,
    pub path: String,
    /// Unix timestamp in seconds; `None` indicates a session cookie.
    pub expires_at: Option<i64>,
    pub secure: bool,
    pub http_only: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedCookieStore {
    #[serde(default)]
    user_agent: Option<String>,
    #[serde(default)]
    cookies: Vec<StoredCookie>,
}

/// Process-safe persistent per-source RFC 6265 cookie jar shared across WASM
/// source requests (`net.send` / `net.send_all`) and image fetches (`PageFetcher`).
pub struct SourceCookieJar {
    data_dir: PathBuf,
    stores: Mutex<BTreeMap<String, PersistedCookieStore>>,
}

impl SourceCookieJar {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            stores: Mutex::new(BTreeMap::new()),
        }
    }

    fn cookies_path(&self, source_id: &str) -> PathBuf {
        settings::state_directory(&self.data_dir, source_id).join("cookies.json")
    }

    fn load_store(&self, source_id: &str) -> PersistedCookieStore {
        let path = self.cookies_path(source_id);
        let Ok(bytes) = fs::read(&path) else {
            return PersistedCookieStore::default();
        };
        if bytes.len() > MAX_COOKIE_FILE_BYTES {
            return PersistedCookieStore::default();
        }
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    fn persist_store(&self, source_id: &str, store: &PersistedCookieStore) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(store).context("Encode source cookies")?;
        ensure!(
            bytes.len() <= MAX_COOKIE_FILE_BYTES,
            "Source cookie jar exceeds its storage limit"
        );
        settings::atomic_write(&self.cookies_path(source_id), &bytes)
            .context("Persist source cookies")
    }

    /// Parse and store all `Set-Cookie` headers returned for `request_url`.
    pub fn store_response_cookies(
        &self,
        source_id: &str,
        request_url: &Url,
        set_cookie_headers: &[&str],
    ) -> Result<usize> {
        if set_cookie_headers.is_empty() || source_id.is_empty() {
            return Ok(0);
        }
        let now = unix_now_secs();
        let mut guard = self
            .stores
            .lock()
            .map_err(|_| anyhow::anyhow!("Source cookie jar lock poisoned"))?;
        let store = guard
            .entry(source_id.to_owned())
            .or_insert_with(|| self.load_store(source_id));

        let mut changed = false;
        let mut stored_count = 0usize;
        for raw in set_cookie_headers {
            if let Some(parsed) = parse_set_cookie(raw, request_url, now) {
                let expired = parsed.expires_at.is_some_and(|exp| exp <= now);
                upsert_or_remove_cookie(&mut store.cookies, parsed, expired);
                changed = true;
                if !expired {
                    stored_count += 1;
                }
            }
        }
        let before = store.cookies.len();
        store
            .cookies
            .retain(|c| c.expires_at.is_none_or(|exp| exp > now));
        if store.cookies.len() != before {
            changed = true;
        }
        if store.cookies.len() > MAX_COOKIES_PER_SOURCE {
            let excess = store.cookies.len() - MAX_COOKIES_PER_SOURCE;
            store.cookies.drain(0..excess);
            changed = true;
        }
        if changed {
            self.persist_store(source_id, store)?;
        }
        Ok(stored_count)
    }

    /// Build the RFC 6265 `Cookie` header value matching `url` for `source_id`.
    pub fn cookie_header_for(&self, source_id: &str, url: &Url) -> Option<String> {
        if source_id.is_empty() {
            return None;
        }
        let host = url.host_str()?.to_ascii_lowercase();
        let path = url.path();
        let is_https = url.scheme().eq_ignore_ascii_case("https");
        let now = unix_now_secs();

        let mut guard = self.stores.lock().ok()?;
        let store = guard
            .entry(source_id.to_owned())
            .or_insert_with(|| self.load_store(source_id));

        let mut matched: Vec<&StoredCookie> = store
            .cookies
            .iter()
            .filter(|c| {
                c.expires_at.is_none_or(|exp| exp > now)
                    && (!c.secure || is_https)
                    && domain_matches(&host, &c.domain, c.host_only)
                    && path_matches(path, &c.path)
            })
            .collect();

        if matched.is_empty() {
            return None;
        }
        // RFC 6265 §5.4: cookies with longer paths are listed first.
        matched.sort_by(|a, b| b.path.len().cmp(&a.path.len()));
        let header = matched
            .into_iter()
            .map(|c| format!("{}={}", c.name, c.value))
            .collect::<Vec<_>>()
            .join("; ");
        Some(header)
    }

    /// Return an imported browser User-Agent override for `source_id`, if set.
    pub fn user_agent_for(&self, source_id: &str) -> Option<String> {
        if source_id.is_empty() {
            return None;
        }
        let mut guard = self.stores.lock().ok()?;
        let store = guard
            .entry(source_id.to_owned())
            .or_insert_with(|| self.load_store(source_id));
        store.user_agent.clone()
    }

    /// Import a companion `Cookie` header string (e.g. `cf_clearance=...; session=...`)
    /// and optional browser `User-Agent` for `source_id`, scoped to `base_url_or_domain`.
    pub fn import_source_cookies(
        &self,
        source_id: &str,
        base_url_or_domain: &str,
        cookie_header: &str,
        user_agent: Option<&str>,
    ) -> Result<usize> {
        ensure!(!source_id.trim().is_empty(), "Source ID must not be empty");
        ensure!(
            cookie_header.len() <= MAX_COOKIE_FILE_BYTES,
            "Imported cookie header exceeds its size limit"
        );
        ensure!(
            !cookie_header.chars().any(|ch| ch.is_control()),
            "Imported cookie header contains invalid control characters"
        );
        if let Some(ua) = user_agent {
            ensure!(
                ua.len() <= 1024 && !ua.chars().any(|ch| ch.is_control()),
                "Imported User-Agent is invalid"
            );
        }

        let domain = normalize_import_domain(base_url_or_domain)?;
        let mut parsed_pairs = Vec::new();
        for part in cookie_header.split(';') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some((raw_name, raw_value)) = trimmed.split_once('=') else {
                bail!("Invalid cookie pair in imported header");
            };
            let name = raw_name.trim();
            let value = raw_value.trim();
            ensure!(
                !name.is_empty()
                    && name.len() + value.len() <= MAX_COOKIE_PAIR_BYTES
                    && !name.chars().any(|ch| ch.is_whitespace() || ch.is_control()),
                "Invalid cookie name or oversized value"
            );
            parsed_pairs.push((name.to_owned(), value.to_owned()));
        }
        ensure!(
            !parsed_pairs.is_empty() || user_agent.is_some_and(|u| !u.trim().is_empty()),
            "No valid cookies or User-Agent provided"
        );

        let mut guard = self
            .stores
            .lock()
            .map_err(|_| anyhow::anyhow!("Source cookie jar lock poisoned"))?;
        let store = guard
            .entry(source_id.to_owned())
            .or_insert_with(|| self.load_store(source_id));

        if let Some(ua) = user_agent.map(str::trim).filter(|u| !u.is_empty()) {
            store.user_agent = Some(ua.to_owned());
        }

        let mut count = 0usize;
        for (name, value) in parsed_pairs {
            let cookie = StoredCookie {
                name,
                value,
                domain: domain.clone(),
                host_only: false,
                path: "/".to_owned(),
                expires_at: None,
                secure: false,
                http_only: false,
            };
            upsert_or_remove_cookie(&mut store.cookies, cookie, false);
            count += 1;
        }
        if store.cookies.len() > MAX_COOKIES_PER_SOURCE {
            let excess = store.cookies.len() - MAX_COOKIES_PER_SOURCE;
            store.cookies.drain(0..excess);
        }
        self.persist_store(source_id, store)?;
        Ok(count)
    }

    /// Reload a source's cookies from disk (used after external import or test verification).
    pub fn reload_source(&self, source_id: &str) {
        if let Ok(mut guard) = self.stores.lock() {
            guard.remove(source_id);
        }
    }
}

/// Companion helper to persist imported clearance cookies directly to disk under `data_dir`.
pub fn import_source_cookies(
    data_dir: &Path,
    source_id: &str,
    base_url_or_domain: &str,
    cookie_header: &str,
    user_agent: Option<&str>,
) -> Result<usize> {
    let jar = SourceCookieJar::new(data_dir.to_path_buf());
    jar.import_source_cookies(source_id, base_url_or_domain, cookie_header, user_agent)
}

/// Merge an optional explicit `Cookie` header from the source with jar cookies,
/// preserving explicit source values when cookie names collide.
pub fn merge_cookie_headers(existing: Option<&str>, jar_header: &str) -> String {
    let Some(existing) = existing.map(str::trim).filter(|v| !v.is_empty()) else {
        return jar_header.to_owned();
    };
    let mut existing_names = std::collections::HashSet::new();
    for part in existing.split(';') {
        if let Some((name, _)) = part.trim().split_once('=') {
            existing_names.insert(name.trim().to_owned());
        }
    }
    let mut out = existing.to_owned();
    for part in jar_header.split(';') {
        let trimmed = part.trim();
        if let Some((name, _)) = trimmed.split_once('=')
            && !existing_names.contains(name.trim())
        {
            out.push_str("; ");
            out.push_str(trimmed);
        }
    }
    out
}

fn upsert_or_remove_cookie(cookies: &mut Vec<StoredCookie>, cookie: StoredCookie, expired: bool) {
    cookies.retain(|existing| {
        !(existing.name == cookie.name
            && existing.domain == cookie.domain
            && existing.path == cookie.path)
    });
    if !expired {
        cookies.push(cookie);
    }
}

fn normalize_import_domain(input: &str) -> Result<String> {
    let trimmed = input.trim();
    ensure!(
        !trimmed.is_empty(),
        "A source base URL or domain is required to scope imported cookies"
    );
    let host = if trimmed.contains("://") {
        let url = Url::parse(trimmed).context("Invalid source base URL for cookies")?;
        url.host_str()
            .context("Source base URL has no host")?
            .to_ascii_lowercase()
    } else {
        let bare = trimmed
            .trim_start_matches('.')
            .split('/')
            .next()
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        ensure!(
            !bare.is_empty()
                && bare.len() <= 255
                && bare
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')),
            "Invalid cookie domain"
        );
        bare
    };
    Ok(host)
}

fn parse_set_cookie(raw: &str, request_url: &Url, now: i64) -> Option<StoredCookie> {
    if raw.len() > MAX_COOKIE_PAIR_BYTES {
        return None;
    }
    let request_host = request_url.host_str()?.to_ascii_lowercase();
    let mut parts = raw.split(';');
    let first = parts.next()?.trim();
    let (raw_name, raw_value) = first.split_once('=')?;
    let name = raw_name.trim();
    let value = raw_value.trim();
    if name.is_empty() || name.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }

    let mut domain = request_host.clone();
    let mut host_only = true;
    let mut path = default_cookie_path(request_url.path());
    let mut expires_at: Option<i64> = None;
    let mut max_age_set = false;
    let mut secure = false;
    let mut http_only = false;

    for attr in parts {
        let attr = attr.trim();
        if attr.is_empty() {
            continue;
        }
        let (k, v) = match attr.split_once('=') {
            Some((k, v)) => (k.trim(), Some(v.trim())),
            None => (attr, None),
        };
        if k.eq_ignore_ascii_case("domain") {
            if let Some(val) = v {
                let candidate = val.trim_start_matches('.').to_ascii_lowercase();
                if !candidate.is_empty() && domain_matches(&request_host, &candidate, false) {
                    domain = candidate;
                    host_only = false;
                } else {
                    // RFC 6265 §5.3: reject Set-Cookie for unrelated domains.
                    return None;
                }
            }
        } else if k.eq_ignore_ascii_case("path") {
            if let Some(val) = v
                && val.starts_with('/')
            {
                path = val.to_owned();
            }
        } else if k.eq_ignore_ascii_case("max-age") {
            if let Some(val) = v
                && let Ok(delta) = val.parse::<i64>()
            {
                max_age_set = true;
                expires_at = Some(if delta <= 0 {
                    0
                } else {
                    now.saturating_add(delta)
                });
            }
        } else if k.eq_ignore_ascii_case("expires") && !max_age_set {
            if let Some(val) = v
                && let Some(ts) = parse_http_date(val)
            {
                expires_at = Some(ts);
            }
        } else if k.eq_ignore_ascii_case("secure") {
            secure = true;
        } else if k.eq_ignore_ascii_case("httponly") {
            http_only = true;
        }
    }

    Some(StoredCookie {
        name: name.to_owned(),
        value: value.to_owned(),
        domain,
        host_only,
        path,
        expires_at,
        secure,
        http_only,
    })
}

fn default_cookie_path(request_path: &str) -> String {
    if request_path.is_empty() || !request_path.starts_with('/') {
        return "/".to_owned();
    }
    if let Some(idx) = request_path.rfind('/') {
        if idx == 0 {
            "/".to_owned()
        } else {
            request_path[..idx].to_owned()
        }
    } else {
        "/".to_owned()
    }
}

fn domain_matches(request_host: &str, cookie_domain: &str, host_only: bool) -> bool {
    if request_host == cookie_domain {
        return true;
    }
    if host_only || request_host.parse::<IpAddr>().is_ok() {
        return false;
    }
    request_host.len() > cookie_domain.len()
        && request_host.ends_with(cookie_domain)
        && request_host.as_bytes()[request_host.len() - cookie_domain.len() - 1] == b'.'
}

fn path_matches(request_path: &str, cookie_path: &str) -> bool {
    let req_path = if request_path.is_empty() {
        "/"
    } else {
        request_path
    };
    if req_path == cookie_path {
        return true;
    }
    if req_path.starts_with(cookie_path) {
        return cookie_path.ends_with('/')
            || req_path.as_bytes().get(cookie_path.len()) == Some(&b'/');
    }
    false
}

fn parse_http_date(value: &str) -> Option<i64> {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(value) {
        return Some(dt.timestamp());
    }
    for fmt in [
        "%a, %d %b %Y %H:%M:%S GMT",
        "%a, %d-%b-%Y %H:%M:%S GMT",
        "%A, %d-%b-%y %H:%M:%S GMT",
        "%a %b %e %H:%M:%S %Y",
    ] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(value, fmt) {
            return Some(naive.and_utc().timestamp());
        }
    }
    None
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6265_cookie_jar_persists_matches_and_enforces_scope_and_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let jar = SourceCookieJar::new(dir.path().to_path_buf());
        let origin = Url::parse("https://manga.example.org/reader/ch1").unwrap();

        let stored = jar
            .store_response_cookies(
                "en.test",
                &origin,
                &[
                    "sid=abc123; Path=/reader; HttpOnly",
                    "cf_clearance=tok999; Domain=.example.org; Path=/; Secure; Max-Age=3600",
                    "evil=stolen; Domain=other.net; Path=/",
                    "gone=old; Max-Age=0",
                ],
            )
            .unwrap();
        assert_eq!(stored, 2);

        // Matching HTTPS path returns longest-path cookie first.
        let hdr = jar
            .cookie_header_for(
                "en.test",
                &Url::parse("https://manga.example.org/reader/ch2").unwrap(),
            )
            .unwrap();
        assert_eq!(hdr, "sid=abc123; cf_clearance=tok999");

        // Subdomain matches `.example.org` but not host-only `sid`.
        let sub_hdr = jar
            .cookie_header_for(
                "en.test",
                &Url::parse("https://cdn.example.org/img/1.jpg").unwrap(),
            )
            .unwrap();
        assert_eq!(sub_hdr, "cf_clearance=tok999");

        // Plain HTTP must NOT send `Secure` cookies.
        let http_hdr = jar.cookie_header_for(
            "en.test",
            &Url::parse("http://cdn.example.org/img/1.jpg").unwrap(),
        );
        assert!(http_hdr.is_none());

        // Reload from disk in a fresh SourceCookieJar instance to verify persistence.
        let reloaded = SourceCookieJar::new(dir.path().to_path_buf());
        assert_eq!(
            reloaded.cookie_header_for("en.test", &origin).as_deref(),
            Some("sid=abc123; cf_clearance=tok999")
        );
    }

    #[test]
    fn import_source_cookies_persists_clearance_and_user_agent() {
        let dir = tempfile::tempdir().unwrap();
        let count = import_source_cookies(
            dir.path(),
            "zh.cf-source",
            "https://comic.example.org/api",
            "cf_clearance=clear-xyz; __cf_bm=bm-123",
            Some("Mozilla/5.0 TestBrowser/131.0"),
        )
        .unwrap();
        assert_eq!(count, 2);

        let jar = SourceCookieJar::new(dir.path().to_path_buf());
        let hdr = jar
            .cookie_header_for(
                "zh.cf-source",
                &Url::parse("https://comic.example.org/chapter/1").unwrap(),
            )
            .unwrap();
        assert!(hdr.contains("cf_clearance=clear-xyz"));
        assert!(hdr.contains("__cf_bm=bm-123"));
        assert_eq!(
            jar.user_agent_for("zh.cf-source").as_deref(),
            Some("Mozilla/5.0 TestBrowser/131.0")
        );
    }
}
