//! Fast validated sidecar cache for startup loading language and night mode.
//!
//! Avoids opening SQLite before the initial loading scene while staying
//! strictly bound to `library.sqlite3`'s file size and modification timestamp.

use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, UNIX_EPOCH},
};

const FILENAME: &str = "startup-style";
const MAX_BYTES: usize = 128;
static SAVE_NUMBER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupStyle {
    pub language: String,
    pub dark_mode: bool,
}

impl Default for StartupStyle {
    fn default() -> Self {
        Self {
            language: "zh-CN".to_owned(),
            dark_mode: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DatabaseStamp {
    size: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
}

fn normalize_language(value: &str) -> &'static str {
    match value {
        "zh-TW" => "zh-TW",
        "en" => "en",
        "ja" => "ja",
        _ => "zh-CN",
    }
}

fn directory_for(data_dir: &Path, demo: bool) -> PathBuf {
    if demo {
        data_dir.join("demo")
    } else {
        data_dir.to_owned()
    }
}

fn has_active_sidecar(database: &Path, suffix: &str) -> bool {
    let mut name = database.as_os_str().to_os_string();
    name.push(suffix);
    match fs::metadata(PathBuf::from(name)) {
        Ok(meta) => meta.len() > 0,
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

fn database_stamp(database: &Path) -> Option<DatabaseStamp> {
    let meta = fs::metadata(database).ok()?;
    if !meta.is_file() {
        return None;
    }
    if has_active_sidecar(database, "-journal") {
        return None;
    }
    // Kindle forces journal_mode=DELETE on fuse.fsp; avoid an extra FUSE stat
    // for a -wal file on Kindle while still checking it on non-Kindle hosts.
    #[cfg(not(all(target_os = "linux", feature = "kindle")))]
    if has_active_sidecar(database, "-wal") {
        return None;
    }
    let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(DatabaseStamp {
        size: meta.len(),
        mtime_secs: mtime.as_secs(),
        mtime_nanos: mtime.subsec_nanos(),
    })
}

fn read_cached(path: &Path, expected: DatabaseStamp) -> Option<StartupStyle> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    #[cfg(not(unix))]
    if !fs::symlink_metadata(path).ok()?.file_type().is_file() {
        return None;
    }
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_BYTES as u64 {
        return None;
    }
    let mut raw = String::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_string(&mut raw)
        .ok()?;
    if raw.len() > MAX_BYTES {
        return None;
    }
    let mut parts = raw.trim().split_ascii_whitespace();
    if parts.next()? != "v1" {
        return None;
    }
    let language = match parts.next()? {
        value @ ("zh-CN" | "zh-TW" | "en" | "ja") => value.to_owned(),
        _ => return None,
    };
    let dark_mode = match parts.next()? {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    let size = parts.next()?.parse::<u64>().ok()?;
    let mtime_secs = parts.next()?.parse::<u64>().ok()?;
    let mtime_nanos = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    if (size, mtime_secs, mtime_nanos)
        != (expected.size, expected.mtime_secs, expected.mtime_nanos)
    {
        return None;
    }
    Some(StartupStyle {
        language,
        dark_mode,
    })
}

fn write_cached(directory: &Path, style: &StartupStyle, stamp: DatabaseStamp) {
    let language = normalize_language(&style.language);
    let dark = u8::from(style.dark_mode);
    let content = format!(
        "v1 {language} {dark} {} {} {}\n",
        stamp.size, stamp.mtime_secs, stamp.mtime_nanos
    );
    let target = directory.join(FILENAME);
    let sequence = SAVE_NUMBER.fetch_add(1, Ordering::Relaxed);
    let pending = directory.join(format!(
        ".{FILENAME}.{}.{sequence}.pending",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let Ok(mut file) = options.open(&pending) else {
        return;
    };
    if file.write_all(content.as_bytes()).is_err() {
        let _ = fs::remove_file(&pending);
        return;
    }
    drop(file);
    if fs::rename(&pending, &target).is_err() {
        let _ = fs::remove_file(&pending);
    }
}

fn query_sqlite(database: &Path) -> Option<StartupStyle> {
    use rusqlite::{Connection, OpenFlags};

    // Reading one optional row must not create a database, migrate it, or
    // wait behind another connection before the first loading frame.
    let connection = Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    connection.busy_timeout(Duration::ZERO).ok()?;
    let document = connection
        .query_row(
            "SELECT document FROM preferences WHERE key='application' AND length(document)<=65536",
            [],
            |row| row.get::<_, String>(0),
        )
        .ok()?;
    let value = serde_json::from_str::<serde_json::Value>(&document).ok()?;
    let language = value
        .get("language")
        .and_then(serde_json::Value::as_str)
        .map(normalize_language)
        .unwrap_or("zh-CN");
    let dark_mode = value
        .get("night_mode")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    Some(StartupStyle {
        language: language.to_owned(),
        dark_mode,
    })
}

/// Report whether the validated sidecar matches the current `library.sqlite3`
/// stamp without opening SQLite or creating files.
pub fn cached_hit(data_dir: &Path, demo: bool) -> bool {
    let directory = directory_for(data_dir, demo);
    let database = directory.join("library.sqlite3");
    let Some(stamp) = database_stamp(&database) else {
        return false;
    };
    read_cached(&directory.join(FILENAME), stamp).is_some()
}

/// Read the loading-screen language and night mode without opening SQLite when
/// the validated sidecar matches the current `library.sqlite3` stamp.
pub fn load(data_dir: &Path, demo: bool) -> StartupStyle {
    let directory = directory_for(data_dir, demo);
    let database = directory.join("library.sqlite3");
    let stamp = database_stamp(&database);
    if let Some(stamp) = stamp
        && let Some(cached) = read_cached(&directory.join(FILENAME), stamp)
    {
        return cached;
    }
    let style = query_sqlite(&database).unwrap_or_default();
    // Refresh the sidecar only if the database already exists and did not
    // change while we queried it.
    if let Some(before) = stamp
        && let Some(after) = database_stamp(&database)
        && before == after
    {
        write_cached(&directory, &style, after);
    }
    style
}

/// Update the validated sidecar after committing application preferences.
pub fn save(data_dir: &Path, language: &str, dark_mode: bool) {
    let database = data_dir.join("library.sqlite3");
    let Some(stamp) = database_stamp(&database) else {
        return;
    };
    let style = StartupStyle {
        language: normalize_language(language).to_owned(),
        dark_mode,
    };
    write_cached(data_dir, &style, stamp);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_cache_matches_database_stamp_and_invalidates_on_db_change() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.sqlite3");
        // Missing database never creates a sidecar or database file.
        assert!(!cached_hit(dir.path(), false));
        assert_eq!(load(dir.path(), false), StartupStyle::default());
        assert!(!db.exists());
        assert!(!dir.path().join(FILENAME).exists());

        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE preferences(key TEXT PRIMARY KEY, document TEXT NOT NULL)")
            .unwrap();
        conn.execute(
            "INSERT INTO preferences(key,document) VALUES('application',?1)",
            [r#"{"language":"ja","night_mode":true}"#],
        )
        .unwrap();
        drop(conn);

        assert!(!cached_hit(dir.path(), false));
        let first = load(dir.path(), false);
        assert_eq!(
            first,
            StartupStyle {
                language: "ja".into(),
                dark_mode: true
            }
        );
        assert!(cached_hit(dir.path(), false));
        assert!(!cached_hit(dir.path(), true));
        let stamp = database_stamp(&db).unwrap();
        assert_eq!(read_cached(&dir.path().join(FILENAME), stamp), Some(first));

        // Active journal/wal sidecar invalidates cache hit.
        let journal = dir.path().join("library.sqlite3-journal");
        fs::write(&journal, b"pending").unwrap();
        assert!(!cached_hit(dir.path(), false));
        fs::remove_file(&journal).unwrap();
        assert!(cached_hit(dir.path(), false));

        // External DB mutation changes stamp and forces SQLite reload.
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE preferences SET document = ?1 WHERE key = 'application'",
            [r#"{"language":"en","night_mode":false,"extra":"forces_size_change_1234567890"}"#],
        )
        .unwrap();
        conn.execute_batch("CREATE TABLE bump(id INTEGER PRIMARY KEY); INSERT INTO bump VALUES(1);")
            .unwrap();
        drop(conn);
        // Ensure stamp definitely differs even on coarse filesystem timestamps.
        let stale = DatabaseStamp {
            size: stamp.size.saturating_sub(1),
            ..stamp
        };
        write_cached(
            dir.path(),
            &StartupStyle {
                language: "ja".into(),
                dark_mode: true,
            },
            stale,
        );

        let second = load(dir.path(), false);
        assert_eq!(
            second,
            StartupStyle {
                language: "en".into(),
                dark_mode: false
            }
        );
        assert_eq!(load(dir.path(), true), StartupStyle::default());
    }
}
