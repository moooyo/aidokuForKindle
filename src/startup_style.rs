//! Fast validated sidecar cache for startup loading language and night mode.
//!
//! Avoids opening SQLite before the initial loading scene while staying
//! strictly bound to `library.sqlite3`'s file size and modification timestamp.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub use kindle_hw::startup_style::StartupStyle;
use kindle_hw::startup_style::{
    DEFAULT_SIDECAR_FILENAME, cached_style_for_db, database_stamp, normalize_language,
    persist_style_for_db, read_cached_style, write_cached_style,
};

// Kindle forces journal_mode=DELETE on fuse.fsp; avoid an extra FUSE stat
// for a -wal file on Kindle while still checking it on non-Kindle hosts.
const CHECK_WAL: bool = !cfg!(all(target_os = "linux", feature = "kindle"));

fn directory_for(data_dir: &Path, demo: bool) -> PathBuf {
    if demo {
        data_dir.join("demo")
    } else {
        data_dir.to_owned()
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
    cached_style_for_db(
        &directory.join(DEFAULT_SIDECAR_FILENAME),
        &database,
        CHECK_WAL,
    )
    .is_some()
}

/// Read the loading-screen language and night mode without opening SQLite when
/// the validated sidecar matches the current `library.sqlite3` stamp.
pub fn load(data_dir: &Path, demo: bool) -> StartupStyle {
    let directory = directory_for(data_dir, demo);
    let database = directory.join("library.sqlite3");
    let sidecar = directory.join(DEFAULT_SIDECAR_FILENAME);
    let stamp = database_stamp(&database, CHECK_WAL);
    if let Some(stamp) = stamp
        && let Some(cached) = read_cached_style(&sidecar, stamp)
    {
        return cached;
    }
    let style = query_sqlite(&database).unwrap_or_default();
    // Refresh the sidecar only if the database already exists and did not
    // change while we queried it.
    if let Some(before) = stamp
        && let Some(after) = database_stamp(&database, CHECK_WAL)
        && before == after
    {
        let _ = write_cached_style(&sidecar, &style, after);
    }
    style
}

/// Update the validated sidecar after committing application preferences.
pub fn save(data_dir: &Path, language: &str, dark_mode: bool) {
    let database = data_dir.join("library.sqlite3");
    let style = StartupStyle {
        language: normalize_language(language).to_owned(),
        dark_mode,
    };
    let _ = persist_style_for_db(
        &data_dir.join(DEFAULT_SIDECAR_FILENAME),
        &database,
        &style,
        CHECK_WAL,
    );
}

#[cfg(test)]
mod tests {
    use std::fs;

    use kindle_hw::startup_style::DatabaseStamp;

    use super::*;

    #[test]
    fn sidecar_cache_matches_database_stamp_and_invalidates_on_db_change() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.sqlite3");
        let sidecar = dir.path().join(DEFAULT_SIDECAR_FILENAME);
        // Missing database never creates a sidecar or database file.
        assert!(!cached_hit(dir.path(), false));
        assert_eq!(load(dir.path(), false), StartupStyle::default());
        assert!(!db.exists());
        assert!(!sidecar.exists());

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
        let stamp = database_stamp(&db, CHECK_WAL).unwrap();
        assert_eq!(read_cached_style(&sidecar, stamp), Some(first));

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
        write_cached_style(
            &sidecar,
            &StartupStyle {
                language: "ja".into(),
                dark_mode: true,
            },
            stale,
        )
        .unwrap();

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
