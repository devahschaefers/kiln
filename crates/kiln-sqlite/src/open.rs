//! Opening a connection with the pragmas an app asks for.

use rusqlite::Connection;
use std::path::Path;
use std::time::{Duration, Instant};

/// `PRAGMA synchronous`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Synchronous {
    Off,
    Normal,
    Full,
}

/// How the connection gets to WAL
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wal {
    /// Leave the journal mode alone
    Off,
    /// `PRAGMA journal_mode = WAL` once; a `SQLITE_BUSY` is an error. Fine
    /// when nothing else opens the file at the same time.
    Set,
    /// Read the mode first (a file already in WAL needs nothing); else
    /// switch, retrying `SQLITE_BUSY` with short growing pauses for as long
    /// as the busy timeout would wait. Switching needs an exclusive lock, and
    /// SQLite answers `SQLITE_BUSY` at once instead of calling the busy
    /// handler, so several connections opening a new file need this.
    Retry,
}

/// The pragmas a connection gets. Each field is one pragma; `None` (or
/// `false`) leaves SQLite's own setting alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// Wait this long for another connection's lock. Default 5 s.
    pub busy_timeout: Duration,
    /// Default [`Wal::Retry`]. File-backed connections only.
    pub wal: Wal,
    /// Default `Some(Normal)`: durable enough in WAL (a power cut can lose
    /// the last commits, never corrupt). SQLite's own is FULL.
    /// File-backed connections only.
    pub synchronous: Option<Synchronous>,
    /// `PRAGMA wal_autocheckpoint`, in pages. Default `None` (SQLite: 1000).
    /// File-backed connections only.
    pub wal_autocheckpoint: Option<u32>,
    /// `PRAGMA journal_size_limit`, in bytes: the WAL is truncated back to
    /// this after a checkpoint. Default 64 MiB. File-backed connections only.
    pub journal_size_limit: Option<i64>,
    /// `PRAGMA foreign_keys`. Default on.
    pub foreign_keys: bool,
    /// `PRAGMA temp_store = MEMORY`. Default off.
    pub temp_store_memory: bool,
    /// `PRAGMA cache_size = -n`: the page cache in KiB. Default `None`
    /// (SQLite: 2000 KiB).
    pub cache_kib: Option<i64>,
    /// Prepared statements kept per connection. Default `None` (rusqlite: 16).
    pub statement_cache: Option<usize>,
    /// `PRAGMA query_only = 1`: a reader that can't write. Default off.
    pub query_only: bool,
    /// [`open`] creates the folder first, if it can (a failure is left for
    /// opening the file to report). Default on.
    pub create_parent_dir: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            busy_timeout: Duration::from_secs(5),
            wal: Wal::Retry,
            synchronous: Some(Synchronous::Normal),
            wal_autocheckpoint: None,
            journal_size_limit: Some(64 * 1024 * 1024),
            foreign_keys: true,
            temp_store_memory: false,
            cache_kib: None,
            statement_cache: None,
            query_only: false,
            create_parent_dir: true,
        }
    }
}

/// What [`configure`] found
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configured {
    /// The journal mode after asking for WAL (`None` with [`Wal::Off`] or
    /// in memory). Not WAL means the file system refused it; the app may
    /// want to say so.
    pub journal_mode: Option<String>,
}

impl Configured {
    /// The connection is in WAL mode
    pub fn is_wal(&self) -> bool {
        self.journal_mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("wal"))
    }
}

/// Open (or create) the database at `path` and [`configure`] it
pub fn open(path: &Path, o: &Options) -> rusqlite::Result<(Connection, Configured)> {
    if o.create_parent_dir {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    let c = Connection::open(path)?;
    let done = configure(&c, o, true)?;
    Ok((c, done))
}

/// A database in memory, [`configure`]d without the file-only pragmas
pub fn open_in_memory(o: &Options) -> rusqlite::Result<Connection> {
    let c = Connection::open_in_memory()?;
    configure(&c, o, false)?;
    Ok(c)
}

/// Apply `o` to a connection the app opened itself. `file_backed: false`
/// skips WAL, `synchronous`, `wal_autocheckpoint` and `journal_size_limit`.
///
/// Order: the busy timeout first (switching to WAL may wait on a lock),
/// then the journal, then the per-connection settings.
pub fn configure(c: &Connection, o: &Options, file_backed: bool) -> rusqlite::Result<Configured> {
    c.busy_timeout(o.busy_timeout)?;
    let mut journal_mode = None;
    if file_backed {
        journal_mode = match o.wal {
            Wal::Off => None,
            Wal::Set => Some(c.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))?),
            Wal::Retry => Some(enable_wal(c, o.busy_timeout)?),
        };
        let mut batch = String::new();
        if let Some(s) = o.synchronous {
            let s = match s {
                Synchronous::Off => "OFF",
                Synchronous::Normal => "NORMAL",
                Synchronous::Full => "FULL",
            };
            batch += &format!("PRAGMA synchronous = {s};\n");
        }
        if let Some(n) = o.wal_autocheckpoint {
            batch += &format!("PRAGMA wal_autocheckpoint = {n};\n");
        }
        if let Some(n) = o.journal_size_limit {
            batch += &format!("PRAGMA journal_size_limit = {n};\n");
        }
        if !batch.is_empty() {
            c.execute_batch(&batch)?;
        }
    }
    let mut batch = format!("PRAGMA foreign_keys = {};\n", if o.foreign_keys { "ON" } else { "OFF" });
    if o.temp_store_memory {
        batch += "PRAGMA temp_store = MEMORY;\n";
    }
    if let Some(kib) = o.cache_kib {
        batch += &format!("PRAGMA cache_size = -{kib};\n");
    }
    if o.query_only {
        batch += "PRAGMA query_only = 1;\n";
    }
    c.execute_batch(&batch)?;
    if let Some(n) = o.statement_cache {
        c.set_prepared_statement_cache_capacity(n);
    }
    Ok(Configured { journal_mode })
}

/// [`Wal::Retry`]
fn enable_wal(c: &Connection, wait: Duration) -> rusqlite::Result<String> {
    let mode: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    if mode.eq_ignore_ascii_case("wal") {
        return Ok(mode);
    }
    let deadline = Instant::now() + wait;
    let mut pause = Duration::from_millis(1);
    loop {
        match c.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0)) {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy && Instant::now() < deadline =>
            {
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDb;

    fn pragma(c: &Connection, name: &str) -> String {
        c.query_row(&format!("PRAGMA {name}"), [], |r| r.get::<_, rusqlite::types::Value>(0))
            .map(|v| format!("{v:?}"))
            .unwrap()
    }

    #[test]
    fn defaults() {
        let db = TempDb::new("a/b/x.sqlite3");
        let (c, done) = open(&db.path, &Options::default()).unwrap();
        assert!(done.is_wal());
        assert_eq!(pragma(&c, "synchronous"), "Integer(1)");
        assert_eq!(pragma(&c, "journal_size_limit"), "Integer(67108864)");
        assert_eq!(pragma(&c, "foreign_keys"), "Integer(1)");
        assert_eq!(pragma(&c, "busy_timeout"), "Integer(5000)");
        assert_eq!(pragma(&c, "query_only"), "Integer(0)");
    }

    #[test]
    fn every_field_takes() {
        let db = TempDb::new("x.sqlite3");
        let o = Options {
            busy_timeout: Duration::from_millis(1500),
            wal: Wal::Set,
            synchronous: Some(Synchronous::Full),
            wal_autocheckpoint: Some(8000),
            journal_size_limit: Some(1024),
            foreign_keys: false,
            temp_store_memory: true,
            cache_kib: Some(32000),
            statement_cache: Some(128),
            query_only: true,
            create_parent_dir: false,
        };
        let (c, done) = open(&db.path, &o).unwrap();
        assert_eq!(done.journal_mode.as_deref(), Some("wal"));
        for (p, want) in [
            ("busy_timeout", "Integer(1500)"),
            ("synchronous", "Integer(2)"),
            ("wal_autocheckpoint", "Integer(8000)"),
            ("journal_size_limit", "Integer(1024)"),
            ("foreign_keys", "Integer(0)"),
            ("temp_store", "Integer(2)"),
            ("cache_size", "Integer(-32000)"),
            ("query_only", "Integer(1)"),
        ] {
            assert_eq!(pragma(&c, p), want, "{p}");
        }
    }

    #[test]
    fn untouched_means_sqlites_own() {
        let db = TempDb::new("x.sqlite3");
        let o = Options {
            wal: Wal::Off,
            synchronous: None,
            journal_size_limit: None,
            create_parent_dir: false,
            ..Options::default()
        };
        let (c, done) = open(&db.path, &o).unwrap();
        assert_eq!(done.journal_mode, None);
        assert_eq!(pragma(&c, "journal_mode"), "Text(\"delete\")");
        assert_eq!(pragma(&c, "synchronous"), "Integer(2)");
        assert_eq!(pragma(&c, "journal_size_limit"), "Integer(-1)");
        assert_eq!(pragma(&c, "wal_autocheckpoint"), "Integer(1000)");
        assert_eq!(pragma(&c, "temp_store"), "Integer(0)");
    }

    #[test]
    fn in_memory_skips_the_file_pragmas() {
        let c = open_in_memory(&Options { temp_store_memory: true, ..Options::default() }).unwrap();
        assert_eq!(pragma(&c, "journal_mode"), "Text(\"memory\")");
        assert_eq!(pragma(&c, "synchronous"), "Integer(2)");
        assert_eq!(pragma(&c, "temp_store"), "Integer(2)");
        assert_eq!(pragma(&c, "foreign_keys"), "Integer(1)");
    }
}
