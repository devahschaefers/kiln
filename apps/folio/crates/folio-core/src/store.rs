//! What Folio remembers between runs, in one SQLite file (kiln-sqlite): the documents opened
//! (the start screen's recents, with a small picture of the first page), where the reader was in
//! each (page, offset, zoom, open panel), bookmarks, and settings.
//!
//! A document is known by its content and its path together (spec §3): the same file moved or
//! renamed keeps its place (its content matches and the old path is gone), a copy elsewhere
//! starts from the original's place, and a file edited where it is keeps its place too (the path
//! matches; the page is clamped later if it shrank).

use kiln_sqlite::rusqlite::{self, params, Connection, OptionalExtension};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const LATEST: i64 = 3;
const SCHEMA_V1: &str = "
CREATE TABLE docs (
    id INTEGER PRIMARY KEY,
    hash TEXT NOT NULL,
    path BLOB NOT NULL,
    title TEXT NOT NULL,
    pages INTEGER NOT NULL DEFAULT 0,
    opened_at INTEGER NOT NULL,
    page INTEGER,
    frac REAL NOT NULL DEFAULT 0,
    sx REAL NOT NULL DEFAULT 0,
    mode TEXT NOT NULL DEFAULT 'width',
    zoom REAL NOT NULL DEFAULT 1,
    panel TEXT,
    thumb BLOB,
    thumb_w INTEGER NOT NULL DEFAULT 0,
    thumb_h INTEGER NOT NULL DEFAULT 0,
    UNIQUE (hash, path)
);
CREATE INDEX docs_path ON docs (path);
CREATE INDEX docs_opened ON docs (opened_at);
CREATE TABLE bookmarks (
    doc INTEGER NOT NULL REFERENCES docs (id) ON DELETE CASCADE,
    page INTEGER NOT NULL,
    label TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (doc, page)
);
CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";
/// The first-page pictures get their own table: in `docs` every place save and every open
/// rewrote the row's 200 KB picture into the WAL, which filled it to a checkpoint (an fsync, on
/// the main thread) every few opens
const SCHEMA_V2: &str = "
CREATE TABLE thumbs (
    doc INTEGER PRIMARY KEY REFERENCES docs (id) ON DELETE CASCADE,
    w INTEGER NOT NULL,
    h INTEGER NOT NULL,
    bgra BLOB NOT NULL
);
INSERT INTO thumbs (doc, w, h, bgra) SELECT id, thumb_w, thumb_h, thumb FROM docs WHERE thumb IS NOT NULL;
ALTER TABLE docs DROP COLUMN thumb;
ALTER TABLE docs DROP COLUMN thumb_w;
ALTER TABLE docs DROP COLUMN thumb_h;
";
/// One entry per path: a file overwritten with another known file's bytes, or moved onto a
/// known path, used to leave two (VERIFY-M2 L-1). The newest of any duplicates stays.
const SCHEMA_V3: &str = "
DELETE FROM docs WHERE id NOT IN (
    SELECT id FROM (SELECT id, ROW_NUMBER() OVER (PARTITION BY path ORDER BY opened_at DESC, id DESC) AS n FROM docs)
    WHERE n = 1
);
DROP INDEX docs_path;
CREATE UNIQUE INDEX docs_path ON docs (path);
";
/// Documents remembered at most (the oldest without bookmarks are forgotten)
const KEEP_DOCS: i64 = 500;
/// Documents that keep their first-page picture
const KEEP_THUMBS: i64 = 48;
/// How much of each end of a file its content key reads
const KEY_SPAN: u64 = 64 * 1024;

pub type DocKey = i64;

/// Where the reader was in a document
#[derive(Clone, Debug, PartialEq)]
pub struct DocState {
    pub page: u32,
    /// How far down the page the view's top was, as a fraction of its height
    pub frac: f64,
    pub sx: f64,
    /// `width`, `page` or `free` (the zoom then applies)
    pub mode: String,
    pub zoom: f64,
    /// The open side panel (`thumbs`, `outline`, `bookmarks`), if any
    pub panel: Option<String>,
    /// How the pages are laid out: `<continuous|paged> <single|two|cover> <quarter turns>`
    /// (empty: the defaults, continuous single pages upright)
    pub view: String,
}

/// A small BGRA picture
#[derive(Clone, Debug, PartialEq)]
pub struct Thumb {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recent {
    pub key: DocKey,
    pub path: PathBuf,
    pub title: String,
    pub pages: u32,
    /// ms since the epoch
    pub opened_at: i64,
    pub thumb: Option<Thumb>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub page: u32,
    pub label: String,
}

pub struct Store {
    c: Connection,
}

fn path_bytes(p: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        p.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        p.to_string_lossy().into_owned().into_bytes()
    }
}

fn path_of(b: Vec<u8>) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(b))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(&b).into_owned())
    }
}

/// A key for a file's content that doesn't read all of it: its length and its first and last
/// 64 KiB, hashed (FNV-1a, 64 bits). Two PDFs that differ only in the middle and not in length
/// collide, which is rare (a PDF's end holds its cross-reference table and trailer, which move
/// with nearly any edit) and costs no more than a restored place in the wrong file.
pub fn content_key(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    eat(&len.to_le_bytes());
    let mut buf = vec![0u8; KEY_SPAN.min(len) as usize];
    f.read_exact(&mut buf)?;
    eat(&buf);
    if len > KEY_SPAN {
        let start = (len - KEY_SPAN).max(KEY_SPAN);
        let mut tail = vec![0u8; (len - start) as usize];
        f.seek(SeekFrom::Start(start))?;
        f.read_exact(&mut tail)?;
        eat(&tail);
    }
    Ok(format!("{h:016x}-{len}"))
}

/// Each document's reading mode (VIEW in DocState)
const SCHEMA_V4: &str = "ALTER TABLE docs ADD COLUMN view TEXT NOT NULL DEFAULT '';";

fn migrations() -> [(i64, kiln_sqlite::Step<rusqlite::Error>); 4] {
    [
        (1, kiln_sqlite::Step::Sql(SCHEMA_V1)),
        (2, kiln_sqlite::Step::Sql(SCHEMA_V2)),
        (3, kiln_sqlite::Step::Sql(SCHEMA_V3)),
        (4, kiln_sqlite::Step::Sql(SCHEMA_V4)),
    ]
}

/// Why the store couldn't be opened
#[derive(Debug)]
pub enum OpenError {
    /// Another process holds it locked: try again later, and leave the file alone
    Busy(String),
    /// A newer Folio wrote it: leave it alone
    TooNew(String),
    /// Not a store Folio can read (damaged, not SQLite, …): set it aside and start afresh
    Bad(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Busy(e) => write!(f, "locked by another process ({e})"),
            OpenError::TooNew(e) => write!(f, "made by a newer Folio ({e})"),
            OpenError::Bad(e) => write!(f, "unreadable ({e})"),
        }
    }
}

impl std::error::Error for OpenError {}

fn sql_open_error(e: rusqlite::Error) -> OpenError {
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
    match e.sqlite_error_code() {
        Some(DatabaseBusy | DatabaseLocked) => OpenError::Busy(e.to_string()),
        _ => OpenError::Bad(e.to_string()),
    }
}

/// How an opening went
pub struct Opened {
    pub store: Store,
    /// The unreadable store found there, moved aside to this path (a new one took its place)
    pub set_aside: Option<PathBuf>,
}

impl Store {
    /// Open (or create) the store at `path`. Its connection is meant for one thread that only
    /// does this (`writer`): it waits for locks, and checkpoints as SQLite usually does.
    pub fn open(path: &Path) -> Result<Store, OpenError> {
        let (c, _) = kiln_sqlite::open(path, &kiln_sqlite::Options::default()).map_err(sql_open_error)?;
        Store::with(c)
    }

    /// Open the store at `path`; if what is there can't be read, move it aside (with its WAL)
    /// and start a new one. A locked store or a newer Folio's is left alone (an error).
    pub fn open_or_recover(path: &Path, now_ms: i64) -> Result<Opened, OpenError> {
        match Store::open(path) {
            Ok(store) => Ok(Opened { store, set_aside: None }),
            Err(OpenError::Bad(e)) => {
                let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "folio".into());
                let aside = path.with_file_name(format!("{stem}-unreadable-{now_ms}.sqlite"));
                std::fs::rename(path, &aside).map_err(|r| OpenError::Bad(format!("{e}; and couldn't move it aside: {r}")))?;
                for ext in ["-wal", "-shm"] {
                    let mut from = path.as_os_str().to_owned();
                    from.push(ext);
                    let mut to = aside.as_os_str().to_owned();
                    to.push(ext);
                    let _ = std::fs::rename(&from, &to);
                }
                Ok(Opened { store: Store::open(path)?, set_aside: Some(aside) })
            }
            Err(e) => Err(e),
        }
    }

    /// Move the WAL's pages into the database, as far as no reader is in the way
    pub fn checkpoint(&self) -> rusqlite::Result<()> {
        self.c.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))
    }

    /// The WAL's size in pages (a test's look at what writes cost)
    #[cfg(test)]
    fn wal_pages(&self) -> i64 {
        self.c.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| r.get(1)).unwrap_or(-1)
    }

    pub fn in_memory() -> Result<Store, OpenError> {
        Store::with(kiln_sqlite::open_in_memory(&kiln_sqlite::Options::default()).map_err(sql_open_error)?)
    }

    fn with(mut c: Connection) -> Result<Store, OpenError> {
        let steps = migrations();
        let m = kiln_sqlite::Migrations::new(kiln_sqlite::Marker::UserVersion, LATEST, &steps);
        kiln_sqlite::migrate(&mut c, &m).map_err(|e| match e {
            kiln_sqlite::MigrateError::TooNew { .. } => OpenError::TooNew(e.to_string()),
            kiln_sqlite::MigrateError::Sql(e) => sql_open_error(e),
            e => OpenError::Bad(e.to_string()),
        })?;
        Ok(Store { c })
    }

    /// The document at `path` with content `hash` is being opened: its key, and where the reader
    /// was in it (none for a document never seen). `exists` says whether a path is still there
    /// (a moved file's old path isn't).
    pub fn open_doc(
        &mut self,
        hash: &str,
        path: &Path,
        title: &str,
        now_ms: i64,
        exists: impl Fn(&Path) -> bool,
    ) -> rusqlite::Result<(DocKey, Option<DocState>)> {
        let pb = path_bytes(path);
        let tx = self.c.transaction()?;
        let exact: Option<DocKey> =
            tx.query_row("SELECT id FROM docs WHERE hash = ?1 AND path = ?2", params![hash, pb], |r| r.get(0)).optional()?;
        let key = match exact {
            Some(k) => k,
            None => {
                let same: Vec<(DocKey, Vec<u8>)> = {
                    let mut q = tx.prepare("SELECT id, path FROM docs WHERE hash = ?1 ORDER BY opened_at DESC")?;
                    let rows = q.query_map([hash], |r| Ok((r.get(0)?, r.get(1)?)))?;
                    rows.collect::<Result<_, _>>()?
                };
                let moved = same.iter().find(|(_, p)| !exists(&path_of(p.clone()))).map(|(k, _)| *k);
                let by_path: Option<DocKey> = tx.query_row("SELECT id FROM docs WHERE path = ?1", [&pb], |r| r.get(0)).optional()?;
                if let Some(k) = moved {
                    // Moved or renamed: the same document. Onto a known path, it replaces the
                    // entry there (that file is gone: these bytes are what is there now).
                    if let Some(old) = by_path {
                        tx.execute("DELETE FROM docs WHERE id = ?1", [old])?;
                    }
                    tx.execute("UPDATE docs SET path = ?2 WHERE id = ?1", params![k, pb])?;
                    k
                } else if let Some(k) = by_path {
                    // Edited where it is, or overwritten (even with another known file's bytes):
                    // one entry per path, keeping its place; its picture is stale
                    tx.execute("UPDATE docs SET hash = ?2 WHERE id = ?1", params![k, hash])?;
                    tx.execute("DELETE FROM thumbs WHERE doc = ?1", [k])?;
                    k
                } else if let Some(&(from, _)) = same.first() {
                    // A copy: starts where the original is
                    tx.execute(
                        "INSERT INTO docs (hash, path, title, pages, opened_at, page, frac, sx, mode, zoom, panel, view)
                         SELECT hash, ?2, title, pages, opened_at, page, frac, sx, mode, zoom, panel, view
                         FROM docs WHERE id = ?1",
                        params![from, pb],
                    )?;
                    let k = tx.last_insert_rowid();
                    tx.execute("INSERT INTO thumbs (doc, w, h, bgra) SELECT ?2, w, h, bgra FROM thumbs WHERE doc = ?1", params![from, k])?;
                    k
                } else {
                    tx.execute(
                        "INSERT INTO docs (hash, path, title, opened_at) VALUES (?1, ?2, ?3, ?4)",
                        params![hash, pb, title, now_ms],
                    )?;
                    tx.last_insert_rowid()
                }
            }
        };
        tx.execute("UPDATE docs SET opened_at = ?2, title = ?3 WHERE id = ?1", params![key, now_ms, title])?;
        let state = tx
            .query_row("SELECT page, frac, sx, mode, zoom, panel, view FROM docs WHERE id = ?1", [key], |r| {
                let page: Option<u32> = r.get(0)?;
                Ok(page.map(|page| -> rusqlite::Result<DocState> {
                    Ok(DocState { page, frac: r.get(1)?, sx: r.get(2)?, mode: r.get(3)?, zoom: r.get(4)?, panel: r.get(5)?, view: r.get(6)? })
                }))
            })?
            .transpose()?;
        tx.execute(
            "DELETE FROM docs WHERE id NOT IN (SELECT id FROM docs ORDER BY opened_at DESC LIMIT ?1)
             AND id NOT IN (SELECT doc FROM bookmarks)",
            [KEEP_DOCS],
        )?;
        tx.execute(
            "DELETE FROM thumbs WHERE doc NOT IN (SELECT id FROM docs ORDER BY opened_at DESC LIMIT ?1)",
            [KEEP_THUMBS],
        )?;
        tx.commit()?;
        Ok((key, state))
    }

    pub fn save_state(&self, key: DocKey, s: &DocState) -> rusqlite::Result<()> {
        self.c.execute(
            "UPDATE docs SET page = ?2, frac = ?3, sx = ?4, mode = ?5, zoom = ?6, panel = ?7, view = ?8 WHERE id = ?1",
            params![key, s.page, s.frac, s.sx, s.mode, s.zoom, s.panel, s.view],
        )?;
        Ok(())
    }

    pub fn set_pages(&self, key: DocKey, pages: u32) -> rusqlite::Result<()> {
        self.c.execute("UPDATE docs SET pages = ?2 WHERE id = ?1", params![key, pages])?;
        Ok(())
    }

    pub fn has_thumb(&self, key: DocKey) -> rusqlite::Result<bool> {
        self.c.query_row("SELECT 1 FROM thumbs WHERE doc = ?1", [key], |_| Ok(())).optional().map(|b| b.is_some())
    }

    pub fn set_thumb(&self, key: DocKey, t: &Thumb) -> rusqlite::Result<()> {
        self.c.execute(
            "INSERT INTO thumbs (doc, w, h, bgra) SELECT id, ?2, ?3, ?4 FROM docs WHERE id = ?1
             ON CONFLICT (doc) DO UPDATE SET w = excluded.w, h = excluded.h, bgra = excluded.bgra",
            params![key, t.w, t.h, t.bgra],
        )?;
        Ok(())
    }

    /// The documents opened most recently, newest first
    pub fn recents(&self, limit: usize) -> rusqlite::Result<Vec<Recent>> {
        let mut q = self.c.prepare(
            "SELECT d.id, d.path, d.title, d.pages, d.opened_at, t.bgra, t.w, t.h FROM docs d LEFT JOIN thumbs t ON t.doc = d.id
             ORDER BY d.opened_at DESC, d.id DESC LIMIT ?1",
        )?;
        let rows = q.query_map([limit as i64], |r| {
            let bgra: Option<Vec<u8>> = r.get(5)?;
            let (w, h): (u32, u32) = (r.get::<_, Option<u32>>(6)?.unwrap_or(0), r.get::<_, Option<u32>>(7)?.unwrap_or(0));
            let thumb = bgra.filter(|b| w > 0 && h > 0 && b.len() == (w * h * 4) as usize).map(|bgra| Thumb { w, h, bgra });
            Ok(Recent { key: r.get(0)?, path: path_of(r.get(1)?), title: r.get(2)?, pages: r.get(3)?, opened_at: r.get(4)?, thumb })
        })?;
        rows.collect()
    }

    /// Off the recents list (and its place and bookmarks forgotten)
    pub fn forget(&self, key: DocKey) -> rusqlite::Result<()> {
        self.c.execute("DELETE FROM docs WHERE id = ?1", [key])?;
        Ok(())
    }

    pub fn bookmarks(&self, key: DocKey) -> rusqlite::Result<Vec<Bookmark>> {
        let mut q = self.c.prepare("SELECT page, label FROM bookmarks WHERE doc = ?1 ORDER BY page")?;
        let rows = q.query_map([key], |r| Ok(Bookmark { page: r.get(0)?, label: r.get(1)? }))?;
        rows.collect()
    }

    /// Bookmark the page, or un-bookmark it if it is one; true if it is one now
    pub fn toggle_bookmark(&self, key: DocKey, page: u32, label: &str, now_ms: i64) -> rusqlite::Result<bool> {
        let gone = self.c.execute("DELETE FROM bookmarks WHERE doc = ?1 AND page = ?2", params![key, page])?;
        if gone > 0 {
            return Ok(false);
        }
        self.c.execute(
            "INSERT INTO bookmarks (doc, page, label, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![key, page, label, now_ms],
        )?;
        Ok(true)
    }

    /// Bookmark the page (`on`) or remove its bookmark; either is a no-op if already so
    pub fn set_bookmark(&self, key: DocKey, page: u32, label: &str, on: bool, now_ms: i64) -> rusqlite::Result<()> {
        if on {
            self.c.execute(
                "INSERT INTO bookmarks (doc, page, label, created_at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (doc, page) DO NOTHING",
                params![key, page, label, now_ms],
            )?;
        } else {
            self.c.execute("DELETE FROM bookmarks WHERE doc = ?1 AND page = ?2", params![key, page])?;
        }
        Ok(())
    }

    /// Every setting
    pub fn settings(&self) -> rusqlite::Result<std::collections::HashMap<String, String>> {
        let mut q = self.c.prepare("SELECT key, value FROM settings")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// How long a statement waits for another connection's lock
    pub fn set_busy_timeout(&self, d: std::time::Duration) {
        let _ = self.c.busy_timeout(d);
    }

    pub fn setting(&self, name: &str) -> Option<String> {
        self.c.query_row("SELECT value FROM settings WHERE key = ?1", [name], |r| r.get(0)).optional().ok().flatten()
    }

    pub fn set_setting(&self, name: &str, value: &str) -> rusqlite::Result<()> {
        self.c.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![name, value],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(page: u32) -> DocState {
        DocState { page, frac: 0.25, sx: 12., mode: "free".into(), zoom: 1.5, panel: Some("outline".into()), view: "paged two 1".into() }
    }

    fn yes(_: &Path) -> bool {
        true
    }

    fn no(_: &Path) -> bool {
        false
    }

    #[test]
    fn a_document_reopened_gets_its_place_back() {
        let mut s = Store::in_memory().unwrap();
        let (k, st) = s.open_doc("h1", Path::new("/a/paper.pdf"), "paper.pdf", 10, yes).unwrap();
        assert_eq!(st, None);
        s.save_state(k, &state(41)).unwrap();
        let (k2, st) = s.open_doc("h1", Path::new("/a/paper.pdf"), "paper.pdf", 20, yes).unwrap();
        assert_eq!(k2, k);
        assert_eq!(st, Some(state(41)));
    }

    #[test]
    fn a_moved_file_keeps_its_place_and_its_one_entry() {
        let mut s = Store::in_memory().unwrap();
        let (k, _) = s.open_doc("h1", Path::new("/a/paper.pdf"), "paper.pdf", 10, yes).unwrap();
        s.save_state(k, &state(7)).unwrap();
        // /a/paper.pdf is gone; the same content turns up at /b/renamed.pdf
        let (k2, st) = s.open_doc("h1", Path::new("/b/renamed.pdf"), "renamed.pdf", 20, no).unwrap();
        assert_eq!(k2, k);
        assert_eq!(st, Some(state(7)));
        let r = s.recents(10).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].path, PathBuf::from("/b/renamed.pdf"));
        assert_eq!(r[0].title, "renamed.pdf");
    }

    #[test]
    fn a_copy_starts_where_the_original_is_and_is_its_own_entry() {
        let mut s = Store::in_memory().unwrap();
        let (k, _) = s.open_doc("h1", Path::new("/a/paper.pdf"), "paper.pdf", 10, yes).unwrap();
        s.save_state(k, &state(7)).unwrap();
        let (k2, st) = s.open_doc("h1", Path::new("/b/copy.pdf"), "copy.pdf", 20, yes).unwrap();
        assert_ne!(k2, k);
        assert_eq!(st, Some(state(7)));
        s.save_state(k2, &state(9)).unwrap();
        let (_, st) = s.open_doc("h1", Path::new("/a/paper.pdf"), "paper.pdf", 30, yes).unwrap();
        assert_eq!(st, Some(state(7)));
    }

    #[test]
    fn a_file_edited_in_place_keeps_its_place() {
        let mut s = Store::in_memory().unwrap();
        let (k, _) = s.open_doc("h1", Path::new("/a/paper.pdf"), "paper.pdf", 10, yes).unwrap();
        s.save_state(k, &state(3)).unwrap();
        let (k2, st) = s.open_doc("h2", Path::new("/a/paper.pdf"), "paper.pdf", 20, yes).unwrap();
        assert_eq!(k2, k);
        assert_eq!(st, Some(state(3)));
        assert_eq!(s.recents(10).unwrap().len(), 1);
    }

    #[test]
    fn a_file_overwritten_with_another_known_files_bytes_stays_one_entry() {
        // VERIFY-M2 L-1 (a): d.pdf (spec, page 150) is overwritten with paper's bytes
        let mut s = Store::in_memory().unwrap();
        let (paper, _) = s.open_doc("paper", Path::new("/p/paper.pdf"), "paper.pdf", 10, yes).unwrap();
        s.save_state(paper, &state(30)).unwrap();
        let (d, _) = s.open_doc("spec", Path::new("/p/d.pdf"), "d.pdf", 20, yes).unwrap();
        s.save_state(d, &state(150)).unwrap();
        s.set_thumb(d, &Thumb { w: 1, h: 1, bgra: vec![0; 4] }).unwrap();
        let (k, st) = s.open_doc("paper", Path::new("/p/d.pdf"), "d.pdf", 30, yes).unwrap();
        assert_eq!(k, d, "the path's own entry");
        assert_eq!(st.map(|s| s.page), Some(150), "its place (clamped to the new length later)");
        assert!(!s.has_thumb(d).unwrap(), "the old content's picture is gone");
        let r = s.recents(10).unwrap();
        assert_eq!(r.iter().filter(|r| r.path == Path::new("/p/d.pdf")).count(), 1);
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn a_file_moved_onto_a_known_path_replaces_that_entry() {
        // VERIFY-M2 L-1 (b): mv new.pdf old.pdf
        let mut s = Store::in_memory().unwrap();
        let (old, _) = s.open_doc("h-old", Path::new("/p/old.pdf"), "old.pdf", 10, yes).unwrap();
        s.save_state(old, &state(4)).unwrap();
        let (new, _) = s.open_doc("h-new", Path::new("/p/new.pdf"), "new.pdf", 20, yes).unwrap();
        s.save_state(new, &state(9)).unwrap();
        let gone = |p: &Path| p != Path::new("/p/new.pdf");
        let (k, st) = s.open_doc("h-new", Path::new("/p/old.pdf"), "old.pdf", 30, gone).unwrap();
        assert_eq!(k, new);
        assert_eq!(st.map(|s| s.page), Some(9));
        let r = s.recents(10).unwrap();
        assert_eq!(r.len(), 1, "no stale card: {r:?}");
        assert_eq!(r[0].path, Path::new("/p/old.pdf"));
    }

    #[test]
    fn a_second_version_store_loses_its_duplicate_paths() {
        let db = kiln_sqlite::testing::TempDb::new("store.sqlite");
        {
            let c = rusqlite::Connection::open(&db.path).unwrap();
            c.execute_batch(SCHEMA_V1).unwrap();
            c.execute_batch(SCHEMA_V2).unwrap();
            c.execute_batch(
                "PRAGMA user_version = 2;
                 INSERT INTO docs (hash, path, title, opened_at, page) VALUES ('a', CAST('/d.pdf' AS BLOB), 'd.pdf', 5, 1);
                 INSERT INTO docs (hash, path, title, opened_at, page) VALUES ('b', CAST('/d.pdf' AS BLOB), 'd.pdf', 9, 2);",
            )
            .unwrap();
        }
        let mut s = Store::open(&db.path).unwrap();
        assert_eq!(s.recents(10).unwrap().len(), 1);
        let (_, st) = s.open_doc("b", Path::new("/d.pdf"), "d.pdf", 10, yes).unwrap();
        assert_eq!(st.map(|s| s.page), Some(2), "the newest stays");
    }

    #[test]
    fn an_unreadable_store_is_set_aside_and_a_new_one_made() {
        let db = kiln_sqlite::testing::TempDb::new("folio.sqlite");
        let junk: Vec<u8> = (0..8192u32).map(|i| (i * 7 % 256) as u8).collect();
        std::fs::write(&db.path, &junk).unwrap();
        let o = Store::open_or_recover(&db.path, 1234).unwrap();
        let aside = o.set_aside.expect("set aside");
        assert_eq!(aside.file_name().unwrap(), "folio-unreadable-1234.sqlite");
        assert_eq!(std::fs::read(&aside).unwrap(), junk, "kept as it was");
        let mut s = o.store;
        s.open_doc("h", Path::new("/a.pdf"), "a.pdf", 1, yes).unwrap();
        assert_eq!(s.recents(10).unwrap().len(), 1);
        // A healthy store is just opened
        drop(s);
        assert!(Store::open_or_recover(&db.path, 5).unwrap().set_aside.is_none());
    }

    #[test]
    fn a_newer_folios_store_or_a_locked_one_is_left_alone() {
        let db = kiln_sqlite::testing::TempDb::new("folio.sqlite");
        {
            let c = rusqlite::Connection::open(&db.path).unwrap();
            c.execute_batch("PRAGMA user_version = 99; CREATE TABLE x (y);").unwrap();
        }
        assert!(matches!(Store::open_or_recover(&db.path, 1), Err(OpenError::TooNew(_))));
        let locked = kiln_sqlite::testing::TempDb::new("locked.sqlite");
        drop(Store::open(&locked.path).unwrap());
        let holder = rusqlite::Connection::open(&locked.path).unwrap();
        holder.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; CREATE TABLE z (a);").unwrap();
        // A store that can't even be read for its lock is busy, not bad: never set aside
        let r = Store::open_or_recover(&locked.path, 2);
        assert!(matches!(r, Err(OpenError::Busy(_))), "{:?}", r.err());
        assert!(locked.path.exists());
    }

    #[test]
    fn recents_are_newest_first_with_their_pictures() {
        let mut s = Store::in_memory().unwrap();
        let (a, _) = s.open_doc("ha", Path::new("/a.pdf"), "a.pdf", 10, yes).unwrap();
        let (b, _) = s.open_doc("hb", Path::new("/b.pdf"), "b.pdf", 20, yes).unwrap();
        s.set_pages(a, 12).unwrap();
        let t = Thumb { w: 2, h: 3, bgra: vec![7; 24] };
        assert!(!s.has_thumb(a).unwrap());
        s.set_thumb(a, &t).unwrap();
        assert!(s.has_thumb(a).unwrap());
        let r = s.recents(10).unwrap();
        assert_eq!(r.iter().map(|r| r.key).collect::<Vec<_>>(), vec![b, a]);
        assert_eq!(r[1].pages, 12);
        assert_eq!(r[1].thumb, Some(t));
        assert_eq!(r[0].thumb, None);
        // Opening a again puts it first
        s.open_doc("ha", Path::new("/a.pdf"), "a.pdf", 30, yes).unwrap();
        assert_eq!(s.recents(1).unwrap()[0].key, a);
        s.forget(a).unwrap();
        assert_eq!(s.recents(10).unwrap().len(), 1);
    }

    #[test]
    fn bookmarks_toggle_and_go_with_their_document() {
        let mut s = Store::in_memory().unwrap();
        let (k, _) = s.open_doc("h", Path::new("/a.pdf"), "a.pdf", 10, yes).unwrap();
        assert!(s.toggle_bookmark(k, 9, "Results", 11).unwrap());
        assert!(s.toggle_bookmark(k, 2, "Page 3", 12).unwrap());
        assert_eq!(
            s.bookmarks(k).unwrap(),
            vec![Bookmark { page: 2, label: "Page 3".into() }, Bookmark { page: 9, label: "Results".into() }]
        );
        assert!(!s.toggle_bookmark(k, 9, "", 13).unwrap());
        assert_eq!(s.bookmarks(k).unwrap().len(), 1);
        s.forget(k).unwrap();
        assert!(s.bookmarks(k).unwrap().is_empty());
    }

    #[test]
    fn settings_round_trip() {
        let s = Store::in_memory().unwrap();
        assert_eq!(s.setting("night"), None);
        s.set_setting("night", "1").unwrap();
        s.set_setting("night", "0").unwrap();
        assert_eq!(s.setting("night").as_deref(), Some("0"));
    }

    #[test]
    fn old_documents_are_forgotten_but_not_bookmarked_ones() {
        let mut s = Store::in_memory().unwrap();
        let (first, _) = s.open_doc("h0", Path::new("/0.pdf"), "0.pdf", 0, yes).unwrap();
        s.toggle_bookmark(first, 1, "kept", 0).unwrap();
        let (second, _) = s.open_doc("h1", Path::new("/1.pdf"), "1.pdf", 1, yes).unwrap();
        for i in 2..(KEEP_DOCS + 2) {
            s.open_doc(&format!("h{i}"), Path::new(&format!("/{i}.pdf")), "x", i, yes).unwrap();
        }
        let all = s.recents(10_000).unwrap();
        assert!(all.iter().any(|r| r.key == first));
        assert!(!all.iter().any(|r| r.key == second));
    }

    #[test]
    fn a_file_on_disk_survives_reopening_the_store() {
        let db = kiln_sqlite::testing::TempDb::new("store.sqlite");
        {
            let mut s = Store::open(&db.path).unwrap();
            let (k, _) = s.open_doc("h", Path::new("/a.pdf"), "a.pdf", 1, yes).unwrap();
            s.save_state(k, &state(5)).unwrap();
        }
        let mut s = Store::open(&db.path).unwrap();
        let (_, st) = s.open_doc("h", Path::new("/a.pdf"), "a.pdf", 2, yes).unwrap();
        assert_eq!(st, Some(state(5)));
    }

    #[test]
    fn saving_a_place_does_not_rewrite_the_picture() {
        let db = kiln_sqlite::testing::TempDb::new("store.sqlite");
        let mut s = Store::open(&db.path).unwrap();
        let (k, _) = s.open_doc("h", Path::new("/a.pdf"), "a.pdf", 1, yes).unwrap();
        s.set_thumb(k, &Thumb { w: 192, h: 272, bgra: vec![9; 192 * 272 * 4] }).unwrap();
        // Everything so far into the database: the WAL starts over with the next write
        s.checkpoint().unwrap();
        for i in 0..20 {
            s.save_state(k, &state(i)).unwrap();
            s.open_doc("h", Path::new("/a.pdf"), "a.pdf", 2 + i as i64, yes).unwrap();
        }
        // With the picture in the row this was over 2,000 pages (51 per write)
        let pages = s.wal_pages();
        assert!((0..200).contains(&pages), "{pages} WAL pages for 40 small writes");
    }

    #[test]
    fn a_first_version_store_keeps_its_pictures() {
        let db = kiln_sqlite::testing::TempDb::new("store.sqlite");
        {
            let c = rusqlite::Connection::open(&db.path).unwrap();
            c.execute_batch(SCHEMA_V1).unwrap();
            c.execute_batch(
                "PRAGMA user_version = 1;
                 INSERT INTO docs (hash, path, title, opened_at, page, thumb, thumb_w, thumb_h)
                 VALUES ('h', CAST('/a.pdf' AS BLOB), 'a.pdf', 5, 4, x'0102030405060708', 1, 2);",
            )
            .unwrap();
        }
        let mut s = Store::open(&db.path).unwrap();
        let r = s.recents(10).unwrap();
        assert_eq!(r[0].thumb, Some(Thumb { w: 1, h: 2, bgra: vec![1, 2, 3, 4, 5, 6, 7, 8] }));
        let (_, st) = s.open_doc("h", Path::new("/a.pdf"), "a.pdf", 6, yes).unwrap();
        assert_eq!(st.map(|s| s.page), Some(4));
    }

    #[test]
    fn the_content_key_follows_the_bytes_not_the_name() {
        let dir = std::env::temp_dir().join(format!("folio-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let (a, b, c) = (dir.join("a.pdf"), dir.join("b.pdf"), dir.join("c.pdf"));
        std::fs::write(&a, &big).unwrap();
        std::fs::write(&b, &big).unwrap();
        let mut edited = big.clone();
        *edited.last_mut().unwrap() ^= 1;
        std::fs::write(&c, &edited).unwrap();
        assert_eq!(content_key(&a).unwrap(), content_key(&b).unwrap());
        assert_ne!(content_key(&a).unwrap(), content_key(&c).unwrap());
        std::fs::write(&a, b"%PDF-1.4 tiny").unwrap();
        assert!(content_key(&a).unwrap().ends_with("-13"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
