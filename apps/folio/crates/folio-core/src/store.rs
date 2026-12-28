//! What Folio remembers between runs, in one SQLite file (kiln-sqlite): the documents opened
//! (the start screen's recents, with a small picture of the first page), where the reader was in
//! each (page, offset, zoom, open panel), bookmarks, settings, and the Ask panel's chats.
//!
//! A document is known by its content and its path together (spec §3): the same file moved or
//! renamed keeps its place (its content matches and the old path is gone), a copy elsewhere
//! starts from the original's place, and a file edited where it is keeps its place too (the path
//! matches; the page is clamped later if it shrank).

use crate::ai::openai::{Context as Passage, Turn};
use kiln_sqlite::rusqlite::{self, params, Connection, OptionalExtension};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const LATEST: i64 = 6;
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

/// A chat's id: chosen by the app (microseconds when it began), so a turn can be kept before
/// the store has answered anything
pub type ChatId = i64;

/// A question and its answer as kept
#[derive(Clone, Debug, PartialEq)]
pub struct ChatTurn {
    pub turn: Turn,
    /// The reader stopped it part way
    pub stopped: bool,
    pub model: String,
}

/// A chat, as found again
#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub id: ChatId,
    pub doc: Option<DocKey>,
    pub title: String,
    /// Its document's path now (where it was, if the document's entry is gone)
    pub path: PathBuf,
    pub turns: Vec<ChatTurn>,
    /// The number the next turn kept gets (a failed question leaves a gap)
    pub next: u32,
}

/// A chat in the list of chats
#[derive(Clone, Debug, PartialEq)]
pub struct ChatHit {
    pub id: ChatId,
    pub doc: Option<DocKey>,
    /// Its document's title and path
    pub title: String,
    pub path: PathBuf,
    /// ms since the epoch
    pub updated_at: i64,
    pub turns: u32,
    /// Its first question
    pub first: String,
    /// Where the query was found, when it wasn't in the first question: a line of text around
    /// it, and the match in that (byte range)
    pub snippet: Option<(String, std::ops::Range<usize>)>,
}

/// A signature kept to sign with again
#[derive(Clone, Debug, PartialEq)]
pub struct SavedSignature {
    pub id: i64,
    pub kind: String,
    pub meta: String,
    pub png: Option<Vec<u8>>,
    pub w: f32,
    pub h: f32,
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

/// Each document's reading mode (`view` in DocState). Added when `LATEST` was still 3, so a
/// store made by that build has the column but says version 3, and one made before it says 3
/// without the column (its places and lookups then failed): added only where it's missing.
fn schema_v4(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<bool> {
    let has: bool = tx.query_row("SELECT COUNT(*) > 0 FROM pragma_table_info('docs') WHERE name = 'view'", [], |r| r.get(0))?;
    if !has {
        tx.execute_batch("ALTER TABLE docs ADD COLUMN view TEXT NOT NULL DEFAULT '';")?;
    }
    Ok(false)
}

/// The Ask panel's chats, kept to be found again. A chat keeps its document's title and path
/// of its own, so it outlives the document's entry (forgotten from the recents, or the oldest
/// past `KEEP_DOCS`); the newest of each wins.
const SCHEMA_V5: &str = "
CREATE TABLE chats (
    id INTEGER PRIMARY KEY,
    doc INTEGER REFERENCES docs (id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    path BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX chats_updated ON chats (updated_at);
CREATE INDEX chats_doc ON chats (doc);
CREATE TABLE chat_turns (
    chat INTEGER NOT NULL REFERENCES chats (id) ON DELETE CASCADE,
    n INTEGER NOT NULL,
    question TEXT NOT NULL,
    selection TEXT,
    page_a INTEGER NOT NULL DEFAULT 0,
    page_b INTEGER NOT NULL DEFAULT 0,
    nearby TEXT NOT NULL DEFAULT '',
    answer TEXT NOT NULL,
    stopped INTEGER NOT NULL DEFAULT 0,
    model TEXT NOT NULL DEFAULT '',
    at INTEGER NOT NULL,
    PRIMARY KEY (chat, n)
);
";

/// The reader's saved signatures (docs/EDITING.md), to sign any document with: newest used
/// first, at most `KEEP_SIGNATURES`. `kind` is how it was made (drawn, typed, image); `meta`
/// its paths as Folio describes them; `png` its picture, if it is one; `w` x `h` its natural
/// size in points.
const SCHEMA_V6: &str = "
CREATE TABLE signatures (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    meta TEXT NOT NULL,
    png BLOB,
    w REAL NOT NULL,
    h REAL NOT NULL,
    created_at INTEGER NOT NULL,
    used_at INTEGER NOT NULL
);
CREATE INDEX signatures_used ON signatures (used_at);
";

/// Saved signatures kept (the least recently used go past this)
pub const KEEP_SIGNATURES: usize = 24;

fn migrations() -> [(i64, kiln_sqlite::Step<rusqlite::Error>); 6] {
    [
        (1, kiln_sqlite::Step::Sql(SCHEMA_V1)),
        (2, kiln_sqlite::Step::Sql(SCHEMA_V2)),
        (3, kiln_sqlite::Step::Sql(SCHEMA_V3)),
        (4, kiln_sqlite::Step::Rust(schema_v4)),
        (5, kiln_sqlite::Step::Sql(SCHEMA_V5)),
        (6, kiln_sqlite::Step::Sql(SCHEMA_V6)),
    ]
}

/// The version of the store this build writes
pub fn data_version() -> u32 {
    LATEST as u32
}

/// The oldest version of the store this build can bring up to date
pub fn oldest_data_version() -> u32 {
    kiln_sqlite::oldest_upgradable(&migrations()) as u32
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
             AND id NOT IN (SELECT doc FROM bookmarks) AND id NOT IN (SELECT doc FROM chats WHERE doc IS NOT NULL)",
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

    /// Keep a chat's turn `n` (again, if it was kept before: a retried question replaces it).
    /// The chat is made with its first turn; its document is the one it was asked about.
    #[allow(clippy::too_many_arguments)]
    pub fn save_chat_turn(&mut self, chat: ChatId, doc: Option<DocKey>, title: &str, path: &Path, n: u32, t: &ChatTurn, now_ms: i64) -> rusqlite::Result<()> {
        let tx = self.c.transaction()?;
        // A document since forgotten isn't pointed at
        let doc = match doc {
            Some(d) => tx.query_row("SELECT id FROM docs WHERE id = ?1", [d], |r| r.get::<_, DocKey>(0)).optional()?,
            None => None,
        };
        tx.execute(
            "INSERT INTO chats (id, doc, title, path, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT (id) DO UPDATE SET doc = COALESCE(excluded.doc, chats.doc), title = excluded.title,
             path = excluded.path, updated_at = excluded.updated_at",
            params![chat, doc, title, path_bytes(path), now_ms],
        )?;
        let c = t.turn.context.as_ref();
        tx.execute(
            "INSERT OR REPLACE INTO chat_turns (chat, n, question, selection, page_a, page_b, nearby, answer, stopped, model, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                chat,
                n,
                t.turn.question,
                c.map(|c| c.selection.as_str()),
                c.map_or(0, |c| c.pages.0 as i64),
                c.map_or(0, |c| c.pages.1 as i64),
                c.map_or("", |c| c.nearby.as_str()),
                t.turn.answer,
                t.stopped,
                t.model,
                now_ms
            ],
        )?;
        tx.commit()
    }

    /// The saved signatures, most recently used first
    pub fn signatures(&self) -> rusqlite::Result<Vec<SavedSignature>> {
        let mut q = self.c.prepare("SELECT id, kind, meta, png, w, h FROM signatures ORDER BY used_at DESC, id DESC")?;
        let rows = q.query_map([], |r| {
            Ok(SavedSignature { id: r.get(0)?, kind: r.get(1)?, meta: r.get(2)?, png: r.get(3)?, w: r.get::<_, f64>(4)? as f32, h: r.get::<_, f64>(5)? as f32 })
        })?;
        rows.collect()
    }

    /// Keep a new signature (the least recently used beyond `KEEP_SIGNATURES` go); its id
    pub fn add_signature(&mut self, kind: &str, meta: &str, png: Option<&[u8]>, w: f32, h: f32, now_ms: i64) -> rusqlite::Result<i64> {
        let tx = self.c.transaction()?;
        tx.execute(
            "INSERT INTO signatures (kind, meta, png, w, h, created_at, used_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![kind, meta, png, f64::from(w), f64::from(h), now_ms],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "DELETE FROM signatures WHERE id NOT IN (SELECT id FROM signatures ORDER BY used_at DESC, id DESC LIMIT ?1)",
            [KEEP_SIGNATURES as i64],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// A signature was placed: it goes to the front
    pub fn use_signature(&self, id: i64, now_ms: i64) -> rusqlite::Result<()> {
        self.c.execute("UPDATE signatures SET used_at = ?2 WHERE id = ?1", params![id, now_ms]).map(|_| ())
    }

    pub fn delete_signature(&self, id: i64) -> rusqlite::Result<()> {
        self.c.execute("DELETE FROM signatures WHERE id = ?1", [id]).map(|_| ())
    }

    /// A chat and its turns, in order
    pub fn chat(&self, id: ChatId) -> rusqlite::Result<Option<Chat>> {
        let head = self
            .c
            .query_row(
                "SELECT c.doc, COALESCE(d.title, c.title), COALESCE(d.path, c.path) FROM chats c LEFT JOIN docs d ON d.id = c.doc WHERE c.id = ?1",
                [id],
                |r| Ok((r.get::<_, Option<DocKey>>(0)?, r.get::<_, String>(1)?, path_of(r.get(2)?))),
            )
            .optional()?;
        let Some((doc, title, path)) = head else { return Ok(None) };
        let mut q = self.c.prepare(
            "SELECT question, selection, page_a, page_b, nearby, answer, stopped, model FROM chat_turns WHERE chat = ?1 ORDER BY n",
        )?;
        let turns = q
            .query_map([id], |r| {
                let selection: Option<String> = r.get(1)?;
                let (a, b): (i64, i64) = (r.get(2)?, r.get(3)?);
                let context = selection.map(|selection| Passage { selection, pages: (a.max(1) as usize, b.max(a).max(1) as usize), nearby: r.get(4).unwrap_or_default() });
                Ok(ChatTurn { turn: Turn { question: r.get(0)?, context, answer: r.get(5)? }, stopped: r.get(6)?, model: r.get(7)? })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let next: u32 = self.c.query_row("SELECT COALESCE(MAX(n) + 1, 0) FROM chat_turns WHERE chat = ?1", [id], |r| r.get(0))?;
        Ok(Some(Chat { id, doc, title, path, turns, next }))
    }

    /// The chats whose questions, passages, answers or document's title hold every word of
    /// `query` (any case, for Latin letters), newest first; all of them for an empty query
    pub fn search_chats(&self, query: &str, limit: usize) -> rusqlite::Result<Vec<ChatHit>> {
        let words: Vec<&str> = query.split_whitespace().take(8).collect();
        let mut sql = String::from(
            "SELECT c.id, c.doc, COALESCE(d.title, c.title), COALESCE(d.path, c.path), c.updated_at FROM chats c LEFT JOIN docs d ON d.id = c.doc WHERE 1",
        );
        let mut args: Vec<String> = Vec::new();
        for w in &words {
            args.push(format!("%{}%", w.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")));
            let i = args.len();
            sql.push_str(&format!(
                " AND (COALESCE(d.title, c.title) LIKE ?{i} ESCAPE '\\' OR EXISTS (SELECT 1 FROM chat_turns t WHERE t.chat = c.id AND \
                 (t.question LIKE ?{i} ESCAPE '\\' OR t.answer LIKE ?{i} ESCAPE '\\' OR t.selection LIKE ?{i} ESCAPE '\\')))"
            ));
        }
        sql.push_str(&format!(" ORDER BY c.updated_at DESC, c.id DESC LIMIT {}", limit.min(500)));
        let mut q = self.c.prepare(&sql)?;
        let heads = q
            .query_map(rusqlite::params_from_iter(args.iter()), |r| {
                Ok((r.get::<_, ChatId>(0)?, r.get::<_, Option<DocKey>>(1)?, r.get::<_, String>(2)?, path_of(r.get(3)?), r.get::<_, i64>(4)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut turns = self.c.prepare("SELECT question, answer, COALESCE(selection, '') FROM chat_turns WHERE chat = ?1 ORDER BY n")?;
        let mut out = Vec::with_capacity(heads.len());
        for (id, doc, title, path, updated_at) in heads {
            let ts: Vec<(String, String, String)> = turns.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
            let first = ts.first().map(|t| t.0.clone()).unwrap_or_default();
            // Where the first word is, unless the first question shows it already
            let snippet = words.first().filter(|w| find_folded(&first, w).is_none()).and_then(|w| {
                ts.iter().flat_map(|(q, a, s)| [q, s, a]).find_map(|text| snippet(text, w))
            });
            out.push(ChatHit { id, doc, title, path, updated_at, turns: ts.len() as u32, first, snippet });
        }
        Ok(out)
    }

    pub fn delete_chat(&self, id: ChatId) -> rusqlite::Result<()> {
        self.c.execute("DELETE FROM chats WHERE id = ?1", [id])?;
        Ok(())
    }
}

/// Where `needle` is in `hay`, any case: its byte range in `hay`
pub fn find_folded(hay: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    let fold = |s: &str| -> Vec<(usize, char)> { s.char_indices().flat_map(|(i, c)| c.to_lowercase().map(move |l| (i, l))).collect() };
    let h = fold(hay);
    let n: Vec<char> = fold(needle).into_iter().map(|(_, c)| c).collect();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    let at = (0..=h.len() - n.len()).find(|&s| h[s..s + n.len()].iter().map(|x| x.1).eq(n.iter().copied()))?;
    let start = h[at].0;
    let last = h[at + n.len() - 1].0;
    let end = last + hay[last..].chars().next().map_or(0, char::len_utf8);
    Some(start..end)
}

/// A line of `text` around `word` (Markdown's and TeX's marks and line breaks taken out), and
/// the word's range in it
fn snippet(text: &str, word: &str) -> Option<(String, std::ops::Range<usize>)> {
    const BEFORE: usize = 36;
    const LINE: usize = 140;
    let plain: String = {
        let mut out = String::with_capacity(text.len());
        let mut space = false;
        for c in text.chars() {
            if c.is_whitespace() {
                space = !out.is_empty();
                continue;
            }
            if matches!(c, '*' | '#' | '`' | '>' | '|' | '$' | '\\') {
                continue;
            }
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
        out
    };
    let m = find_folded(&plain, word)?;
    let chars_before = plain[..m.start].chars().count();
    let mut from = plain.char_indices().nth(chars_before.saturating_sub(BEFORE)).map_or(0, |x| x.0);
    // From a word's start, not mid-word
    if from > 0 {
        if let Some(sp) = plain[from..m.start].find(' ') {
            from += sp + 1;
        }
    }
    let to = plain[from..].char_indices().nth(LINE).map_or(plain.len(), |x| from + x.0).max(m.end);
    let lead = if from > 0 { "\u{2026}" } else { "" };
    let tail = if to < plain.len() { "\u{2026}" } else { "" };
    let line = format!("{lead}{}{tail}", &plain[from..to]);
    let at = lead.len() + m.start - from;
    Some((line, at..at + (m.end - m.start)))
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

    /// A third-version store from before the reading mode's column (its places and lookups
    /// failed), and one from the build that added it but still said 3: both open, and work
    #[test]
    fn a_third_version_store_gets_the_view_column_once() {
        for with_view in [false, true] {
            let db = kiln_sqlite::testing::TempDb::new("store.sqlite");
            {
                let c = rusqlite::Connection::open(&db.path).unwrap();
                c.execute_batch(SCHEMA_V1).unwrap();
                c.execute_batch(SCHEMA_V2).unwrap();
                c.execute_batch(SCHEMA_V3).unwrap();
                if with_view {
                    c.execute_batch("ALTER TABLE docs ADD COLUMN view TEXT NOT NULL DEFAULT '';").unwrap();
                }
                c.execute_batch("PRAGMA user_version = 3; INSERT INTO docs (hash, path, title, opened_at, page) VALUES ('h', CAST('/a.pdf' AS BLOB), 'a.pdf', 5, 4);")
                    .unwrap();
            }
            let mut s = Store::open(&db.path).unwrap();
            let (k, st) = s.open_doc("h", Path::new("/a.pdf"), "a.pdf", 6, yes).unwrap();
            assert_eq!(st.map(|s| s.page), Some(4), "with_view {with_view}");
            s.save_state(k, &state(9)).unwrap();
            drop(s);
            let mut s = Store::open(&db.path).unwrap();
            assert_eq!(s.open_doc("h", Path::new("/a.pdf"), "a.pdf", 7, yes).unwrap().1, Some(state(9)));
            // On to the latest: the chats are there
            assert_eq!(user_version(&s), LATEST);
            s.save_chat_turn(1, Some(k), "a.pdf", Path::new("/a.pdf"), 0, &turn("q", "a", None), 8).unwrap();
            assert_eq!(s.chat(1).unwrap().unwrap().turns.len(), 1);
            s.add_signature("drawn", "{}", None, 90., 40., 9).unwrap();
            assert_eq!(s.signatures().unwrap().len(), 1);
        }
    }

    fn user_version(s: &Store) -> i64 {
        s.c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap()
    }

    /// Every table's schema and rows, in order: what a store holds
    fn dump(c: &rusqlite::Connection) -> Vec<String> {
        let tables: Vec<(String, String)> = {
            let mut q = c.prepare("SELECT name, sql FROM sqlite_master WHERE type = 'table' ORDER BY name").unwrap();
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap()
        };
        let mut out = Vec::new();
        for (name, sql) in tables {
            out.push(sql);
            let mut q = c.prepare(&format!("SELECT * FROM \"{name}\" ORDER BY rowid")).unwrap();
            let n = q.column_count();
            let rows = q
                .query_map([], |r| Ok((0..n).map(|i| format!("{:?}", r.get_ref(i).unwrap())).collect::<Vec<_>>().join("|")))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            out.extend(rows);
        }
        let mut idx = c.prepare("SELECT sql FROM sqlite_master WHERE type = 'index' AND sql IS NOT NULL ORDER BY name").unwrap();
        out.extend(idx.query_map([], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap));
        out
    }

    /// A fourth-version store (the reading mode's column, no chats yet) gets the chats
    #[test]
    fn a_fourth_version_store_gets_the_chats() {
        let db = kiln_sqlite::testing::TempDb::new("store.sqlite");
        {
            let c = rusqlite::Connection::open(&db.path).unwrap();
            for sql in [SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, "ALTER TABLE docs ADD COLUMN view TEXT NOT NULL DEFAULT '';"] {
                c.execute_batch(sql).unwrap();
            }
            c.execute_batch(
                "PRAGMA user_version = 4; INSERT INTO docs (hash, path, title, opened_at, page) VALUES ('h', CAST('/a.pdf' AS BLOB), 'a.pdf', 5, 4);
                 INSERT INTO settings (key, value) VALUES ('ai.provider', 'chatgpt');",
            )
            .unwrap();
        }
        let mut s = Store::open(&db.path).unwrap();
        assert_eq!(user_version(&s), LATEST);
        assert_eq!(s.setting("ai.provider").as_deref(), Some("chatgpt"));
        let (k, st) = s.open_doc("h", Path::new("/a.pdf"), "a.pdf", 6, yes).unwrap();
        assert_eq!(st.map(|s| s.page), Some(4));
        s.save_chat_turn(1, Some(k), "a.pdf", Path::new("/a.pdf"), 0, &turn("q", "a", None), 8).unwrap();
        assert_eq!(s.search_chats("", 10).unwrap().len(), 1);
        // And on to the signatures
        assert!(s.signatures().unwrap().is_empty());
        s.add_signature("typed", "{}", None, 90., 40., 9).unwrap();
    }

    /// A fifth-version store (the chats; what the owner's Folio has today) gets the signatures
    /// table, and nothing it holds changes: every other table, row and index is as it was
    #[test]
    fn a_fifth_version_store_gets_the_signatures_and_loses_nothing() {
        let db = kiln_sqlite::testing::TempDb::new("store.sqlite");
        let k = {
            let c = rusqlite::Connection::open(&db.path).unwrap();
            for sql in [SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, "ALTER TABLE docs ADD COLUMN view TEXT NOT NULL DEFAULT '';", SCHEMA_V5] {
                c.execute_batch(sql).unwrap();
            }
            c.execute_batch(
                "PRAGMA user_version = 5;
                 INSERT INTO docs (hash, path, title, opened_at, page, view) VALUES ('h', CAST('/p/a.pdf' AS BLOB), 'A Paper', 5, 4, 'paged');
                 INSERT INTO bookmarks (doc, page, label, created_at) VALUES (1, 3, 'three', 6);
                 INSERT INTO settings (key, value) VALUES ('ai.provider', 'chatgpt');
                 INSERT INTO chats (id, doc, title, path, created_at, updated_at) VALUES (42, 1, 'A Paper', CAST('/p/a.pdf' AS BLOB), 7, 7);
                 INSERT INTO chat_turns (chat, n, question, answer, at) VALUES (42, 0, 'What?', 'This.', 7);",
            )
            .unwrap();
            1
        };
        let mut before = dump(&rusqlite::Connection::open(&db.path).unwrap());
        let mut s = Store::open(&db.path).unwrap();
        assert_eq!(user_version(&s), LATEST);
        let mut after = dump(&s.c);
        // The new table and its index, nothing else
        after.retain(|l| !l.contains("signatures"));
        before.sort();
        after.sort();
        assert_eq!(after, before);
        assert_eq!(s.bookmarks(k).unwrap().len(), 1);
        assert_eq!(s.chat(42).unwrap().unwrap().turns.len(), 1);
        assert_eq!(s.open_doc("h", Path::new("/p/a.pdf"), "A Paper", 8, yes).unwrap().1.map(|s| s.page), Some(4));
        assert!(s.signatures().unwrap().is_empty());
        s.add_signature("drawn", "{\"w\":1}", None, 100., 40., 9).unwrap();
        drop(s);
        // Reopened at the latest version: as it was left
        let s = Store::open(&db.path).unwrap();
        assert_eq!(s.signatures().unwrap().len(), 1);
    }

    #[test]
    fn signatures_are_kept_newest_used_first_and_pruned() {
        let mut s = Store::in_memory().unwrap();
        let a = s.add_signature("typed", "a", None, 90., 40., 1).unwrap();
        let b = s.add_signature("image", "b", Some(&[9, 9]), 60., 40., 2).unwrap();
        assert_eq!(s.signatures().unwrap().iter().map(|x| x.id).collect::<Vec<_>>(), [b, a]);
        s.use_signature(a, 3).unwrap();
        let list = s.signatures().unwrap();
        assert_eq!(list[0], SavedSignature { id: a, kind: "typed".into(), meta: "a".into(), png: None, w: 90., h: 40. });
        assert_eq!(list[1].png.as_deref(), Some(&[9u8, 9][..]));
        s.delete_signature(a).unwrap();
        assert_eq!(s.signatures().unwrap().len(), 1);
        for i in 0..KEEP_SIGNATURES as i64 + 5 {
            s.add_signature("drawn", "x", None, 1., 1., 10 + i).unwrap();
        }
        let list = s.signatures().unwrap();
        assert_eq!(list.len(), KEEP_SIGNATURES);
        assert!(list.iter().all(|x| x.id != b), "the least recently used went");
    }

    /// A store at the latest version (a build with the chats wrote it) opens as it is: not a
    /// thing in it changes, and everything in it is read back
    #[test]
    fn a_latest_version_store_opens_untouched() {
        let db = kiln_sqlite::testing::TempDb::new("store.sqlite");
        let k = {
            let mut s = Store::open(&db.path).unwrap();
            let (k, _) = s.open_doc("h", Path::new("/p/a.pdf"), "A Paper", 10, yes).unwrap();
            s.save_state(k, &state(7)).unwrap();
            s.set_bookmark(k, 3, "three", true, 11).unwrap();
            s.set_setting("ai.provider", "chatgpt").unwrap();
            s.set_setting("ai.plan", "plus").unwrap();
            s.save_chat_turn(42, Some(k), "A Paper", Path::new("/p/a.pdf"), 0, &turn("What?", "This.", Some("a passage")), 12).unwrap();
            s.add_signature("typed", "{}", Some(&[1, 2, 3]), 90., 40., 13).unwrap();
            s.checkpoint().unwrap();
            k
        };
        let before = dump(&rusqlite::Connection::open(&db.path).unwrap());
        {
            let c = rusqlite::Connection::open(&db.path).unwrap();
            assert_eq!(c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), LATEST);
        }
        let mut s = Store::open(&db.path).unwrap();
        assert_eq!(dump(&s.c), before, "opening changed nothing");
        assert_eq!(user_version(&s), LATEST);
        assert_eq!(s.signatures().unwrap().len(), 1);
        assert_eq!(s.setting("ai.provider").as_deref(), Some("chatgpt"));
        assert_eq!(s.setting("ai.plan").as_deref(), Some("plus"));
        assert_eq!(s.recents(10).unwrap().len(), 1);
        assert_eq!(s.bookmarks(k).unwrap().len(), 1);
        assert_eq!(s.chat(42).unwrap().unwrap().turns, vec![turn("What?", "This.", Some("a passage"))]);
        assert_eq!(s.open_doc("h", Path::new("/p/a.pdf"), "A Paper", 20, yes).unwrap().1, Some(state(7)));
    }

    fn turn(q: &str, a: &str, sel: Option<&str>) -> ChatTurn {
        let context = sel.map(|s| Passage { selection: s.into(), pages: (3, 4), nearby: format!("before {s} after") });
        ChatTurn { turn: Turn { question: q.into(), context, answer: a.into() }, stopped: false, model: "m".into() }
    }

    #[test]
    fn a_chat_is_kept_turn_by_turn_and_found_again() {
        let mut s = Store::in_memory().unwrap();
        let (k, _) = s.open_doc("h", Path::new("/p/kalman.pdf"), "Kalman Filters", 10, yes).unwrap();
        let t0 = turn("What is the innovation?", "The **innovation** is $Y_n - C\\hat X$.", Some("the innovation sequence"));
        s.save_chat_turn(100, Some(k), "Kalman Filters", Path::new("/p/kalman.pdf"), 0, &t0, 20).unwrap();
        let mut t1 = turn("Where does A come from?", "From the state-transition model on p. 2.", None);
        t1.stopped = true;
        s.save_chat_turn(100, Some(k), "Kalman Filters", Path::new("/p/kalman.pdf"), 1, &t1, 30).unwrap();
        // A retried question replaces its turn
        let t1b = turn("Where does A come from?", "The state-transition model, page 2.", None);
        s.save_chat_turn(100, Some(k), "Kalman Filters", Path::new("/p/kalman.pdf"), 1, &t1b, 40).unwrap();
        let c = s.chat(100).unwrap().unwrap();
        assert_eq!((c.doc, c.title.as_str(), c.path.as_path()), (Some(k), "Kalman Filters", Path::new("/p/kalman.pdf")));
        assert_eq!(c.turns, vec![t0, t1b]);
        assert_eq!(c.next, 2);
        assert_eq!(s.chat(5).unwrap(), None);

        let other = turn("Summarise section 3", "It covers smoothing.", None);
        s.save_chat_turn(200, None, "Notes", Path::new("/p/notes.pdf"), 0, &other, 50).unwrap();
        let all = s.search_chats("", 10).unwrap();
        assert_eq!(all.iter().map(|h| h.id).collect::<Vec<_>>(), [200, 100], "newest first");
        assert_eq!((all[1].turns, all[1].first.as_str(), all[1].updated_at), (2, "What is the innovation?", 40));
        assert_eq!(all[1].snippet, None);

        // Any case, every word, in the answers, passages and titles too
        let ids = |q: &str| s.search_chats(q, 10).unwrap().iter().map(|h| h.id).collect::<Vec<_>>();
        assert_eq!(ids("INNOVATION"), [100]);
        assert_eq!(ids("transition model"), [100]);
        assert_eq!(ids("transition smoothing"), Vec::<ChatId>::new());
        assert_eq!(ids("sequence"), [100]);
        assert_eq!(ids("kalman"), [100]);
        assert_eq!(ids("notes section"), [200]);
        assert_eq!(ids("100%"), Vec::<ChatId>::new(), "a % is a percent sign, not any text");
        assert_eq!(ids("a_b"), Vec::<ChatId>::new());
        // Found past the first question: a line around it, the word marked
        let h = &s.search_chats("smoothing", 10).unwrap()[0];
        let (line, at) = h.snippet.clone().unwrap();
        assert_eq!(&line[at], "smoothing");
        let h = &s.search_chats("transition", 10).unwrap()[0];
        let (line, at) = h.snippet.clone().unwrap();
        assert_eq!(&line[at.clone()], "transition", "{line}");
        assert!(!line.contains("**"));
        let h = &s.search_chats("Y_n", 10).unwrap()[0];
        let (line, _) = h.snippet.clone().unwrap();
        assert!(!line.contains('$') && !line.contains('\\'), "{line}");

        s.delete_chat(200).unwrap();
        assert_eq!(ids(""), [100]);
    }

    /// The document forgotten (off the recents, or past `KEEP_DOCS`), its chats stay, with
    /// where the file was; chats keep their documents from being pruned meanwhile
    #[test]
    fn a_chat_outlives_its_documents_entry() {
        let mut s = Store::in_memory().unwrap();
        let (k, _) = s.open_doc("h", Path::new("/p/a.pdf"), "A Paper", 10, yes).unwrap();
        s.save_chat_turn(1, Some(k), "A Paper", Path::new("/p/a.pdf"), 0, &turn("q", "a", None), 20).unwrap();
        for i in 0..(KEEP_DOCS + 5) {
            s.open_doc(&format!("x{i}"), Path::new(&format!("/x/{i}.pdf")), "x", 30 + i, yes).unwrap();
        }
        assert_eq!(s.chat(1).unwrap().unwrap().doc, Some(k), "kept while it has a chat");
        s.forget(k).unwrap();
        let c = s.chat(1).unwrap().unwrap();
        assert_eq!((c.doc, c.title.as_str(), c.path.as_path()), (None, "A Paper", Path::new("/p/a.pdf")));
        // Saving to a document gone doesn't fail
        s.save_chat_turn(1, Some(k), "A Paper", Path::new("/p/a.pdf"), 1, &turn("q2", "a2", None), 40).unwrap();
        assert_eq!(s.chat(1).unwrap().unwrap().turns.len(), 2);
    }

    #[test]
    fn a_word_is_found_in_any_case() {
        assert_eq!(find_folded("Straße und STRASSE", "strasse"), Some(12..19));
        assert_eq!(find_folded("İstanbul", "i"), Some(0..2));
        assert_eq!(find_folded("abc", ""), None);
        assert_eq!(find_folded("ab", "abc"), None);
        let (line, at) = snippet(&format!("{} the word here {}", "lead ".repeat(30), "tail ".repeat(60)), "WORD").unwrap();
        assert!(line.starts_with('\u{2026}') && line.ends_with('\u{2026}'), "{line}");
        assert_eq!(&line[at], "word");
    }
}
