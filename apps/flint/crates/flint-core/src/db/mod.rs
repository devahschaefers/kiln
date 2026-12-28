//! Local mail store. SQLite is the source of truth
//! for everything the app knows: synced mail, locally-authored mail, the
//! outbox of operations still owed to Gmail, and user settings. Dates are unix ms.
//!
//! Connections: one writer behind a mutex, plus a small pool of read
//! connections (WAL lets them read while the writer commits), so a list query
//! never waits on a sync write batch.
//!
//! Bodies and search work as described in db.ts: bodies are TEXT under codec
//! 'none' or zstd BLOBs, and `messages_fts` (contentless FTS5) is maintained
//! by hand by every function that inserts, rewrites, or deletes a row.

mod attachments;
mod imap;
mod messages;
mod ops;

pub use imap::*;
pub use messages::*;
pub use ops::*;

use crate::clock::Clock;
use crate::secrets::SecretBox;
use crate::storage::bodies::{decode_body, StoredBody};
use crate::types::{AccountId, WireAccount};
use anyhow::{bail, Context, Result};
use kiln_sqlite::{column_names, has_table};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub(crate) const FTS_DDL: &str = "
CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
  subject, body,
  content='', contentless_delete=1,
  tokenize='unicode61 remove_diacritics 2'
);";

const SCHEMA_ACCOUNTS: &str = "
CREATE TABLE IF NOT EXISTS config (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS accounts (
  id TEXT PRIMARY KEY,
  email TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  color TEXT NOT NULL,
  provider TEXT NOT NULL DEFAULT 'gmail',
  refresh_token TEXT,
  history_id TEXT,
  backfill_page_token TEXT,
  backfill_done INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL
);
";

/// Indexes on `messages`, then the tables that hang off it
const SCHEMA_AFTER_MESSAGES: &str = "
CREATE INDEX IF NOT EXISTS idx_messages_list ON messages(account_id, folder, date DESC);
CREATE INDEX IF NOT EXISTS idx_messages_date ON messages(account_id, date DESC);
CREATE INDEX IF NOT EXISTS idx_messages_thread_key ON messages(account_id, thread_key, date DESC);
CREATE INDEX IF NOT EXISTS idx_messages_body_missing ON messages(account_id, date DESC)
  WHERE body_state = 'missing';
CREATE INDEX IF NOT EXISTS idx_messages_att_unknown ON messages(account_id, date DESC)
  WHERE att_count IS NULL AND gmail_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS attachments (
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL,
  part_id TEXT NOT NULL,
  filename TEXT NOT NULL DEFAULT '',
  mime_type TEXT NOT NULL DEFAULT 'application/octet-stream',
  size INTEGER NOT NULL DEFAULT 0,
  content_id TEXT,
  disposition TEXT,
  inline INTEGER NOT NULL DEFAULT 0,
  fetch_id TEXT,
  encoding TEXT,
  PRIMARY KEY (message_id, idx)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS outgoing_files (
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL,
  filename TEXT NOT NULL,
  mime_type TEXT NOT NULL DEFAULT 'application/octet-stream',
  size INTEGER NOT NULL DEFAULT 0,
  path TEXT NOT NULL,
  content_id TEXT,
  PRIMARY KEY (message_id, idx)
) WITHOUT ROWID;
-- Local messages whose file list Flint wrote (possibly empty): a draft
-- listed here has exactly its outgoing_files, one that isn't came from
-- elsewhere and its files are Gmail's
CREATE TABLE IF NOT EXISTS outgoing_known (
  message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE
);
-- Bcc recipients, for the few messages that have any (the user's own)
CREATE TABLE IF NOT EXISTS message_bcc (
  message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
  bcc_json TEXT NOT NULL
);
-- What the user typed in a draft or an unsent message, as they typed it
CREATE TABLE IF NOT EXISTS draft_source (
  message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
  source TEXT NOT NULL
);
";

/// `messages` (metadata only; bodies are in `bodies`) under `table`, so the
/// v6 rebuild can create it beside the old one. AUTOINCREMENT: an id is never
/// handed out twice, so anything keyed by message id (FTS rowids, caches in
/// the app) can't mistake a new message for a deleted one.
fn messages_ddl(table: &str) -> String {
    format!(
        "
CREATE TABLE IF NOT EXISTS {table} (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  gmail_id TEXT,
  gmail_draft_id TEXT,
  thread_id TEXT,
  message_id_hdr TEXT,
  in_reply_to TEXT,
  refs TEXT NOT NULL DEFAULT '[]',
  from_name TEXT,
  from_addr TEXT NOT NULL DEFAULT '',
  to_json TEXT NOT NULL DEFAULT '[]',
  cc_json TEXT NOT NULL DEFAULT '[]',
  reply_to_json TEXT,
  subject TEXT NOT NULL DEFAULT '',
  date INTEGER NOT NULL,
  snippet TEXT NOT NULL DEFAULT '',
  folder TEXT NOT NULL,
  seen INTEGER NOT NULL DEFAULT 0,
  flagged INTEGER NOT NULL DEFAULT 0,
  answered INTEGER NOT NULL DEFAULT 0,
  category TEXT NOT NULL DEFAULT 'people',
  important INTEGER NOT NULL DEFAULT 0,
  state TEXT NOT NULL DEFAULT 'synced',
  send_after INTEGER,
  send_error TEXT,
  body_state TEXT NOT NULL DEFAULT 'full',
  att_count INTEGER,
  thread_key TEXT GENERATED ALWAYS AS (COALESCE(thread_id, message_id_hdr)) VIRTUAL,
  UNIQUE(account_id, gmail_id),
  UNIQUE(account_id, message_id_hdr)
);
"
    )
}

/// `messages` as v5 had it, bodies inline: what the v2 step rebuilds a v1
/// store into, so the steps after it (written against this shape) apply
const MESSAGES_V5_DDL: &str = "
CREATE TABLE IF NOT EXISTS messages (
  id INTEGER PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  gmail_id TEXT,
  gmail_draft_id TEXT,
  thread_id TEXT,
  message_id_hdr TEXT,
  in_reply_to TEXT,
  refs TEXT NOT NULL DEFAULT '[]',
  from_name TEXT,
  from_addr TEXT NOT NULL DEFAULT '',
  to_json TEXT NOT NULL DEFAULT '[]',
  cc_json TEXT NOT NULL DEFAULT '[]',
  reply_to_json TEXT,
  subject TEXT NOT NULL DEFAULT '',
  date INTEGER NOT NULL,
  snippet TEXT NOT NULL DEFAULT '',
  body_text TEXT NOT NULL DEFAULT '',
  body_html TEXT,
  folder TEXT NOT NULL,
  seen INTEGER NOT NULL DEFAULT 0,
  flagged INTEGER NOT NULL DEFAULT 0,
  answered INTEGER NOT NULL DEFAULT 0,
  category TEXT NOT NULL DEFAULT 'people',
  important INTEGER NOT NULL DEFAULT 0,
  state TEXT NOT NULL DEFAULT 'synced',
  send_after INTEGER,
  send_error TEXT,
  body_codec TEXT NOT NULL DEFAULT 'none',
  body_state TEXT NOT NULL DEFAULT 'full',
  att_count INTEGER,
  thread_key TEXT GENERATED ALWAYS AS (COALESCE(thread_id, message_id_hdr)) VIRTUAL,
  UNIQUE(account_id, gmail_id),
  UNIQUE(account_id, message_id_hdr)
);
";

/// Bodies live apart from the metadata rows, so a list (which scans
/// `messages`) never reads them: a body is touched only when it is shown,
/// indexed, compacted or prefetched. One row per message, written with it,
/// keyed by the message's id (its row id: no separate index needed).
const BODIES_DDL: &str = "
CREATE TABLE IF NOT EXISTS bodies (
  message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
  body_text TEXT NOT NULL DEFAULT '',
  body_html TEXT,
  body_codec TEXT NOT NULL DEFAULT 'none'
);
CREATE INDEX IF NOT EXISTS idx_bodies_codec ON bodies(body_codec);
";

/// The CREATE ... IF NOT EXISTS block describing the current shape (db.ts SCHEMA)
fn schema() -> String {
    format!(
        "{SCHEMA_ACCOUNTS}{}{SCHEMA_AFTER_MESSAGES}{BODIES_DDL}{FTS_DDL}{}{}",
        messages_ddl("messages"),
        // The ops table (kiln_outbox's, text unchanged)
        ops::OPS.ddl(),
        imap::IMAP_DDL
    )
}

// `outgoing_files` and `outgoing_known` (files attached to local drafts and
// sends) came without a version step: they are only new tables, made by the schema block on open, and
// a build from before it opens the store as before and never looks at it.
// `message_bcc` and `draft_source` came the same way, and so did `outgoing_files.content_id`,
// a nullable column added on open ([`add_content_id`]).

/// `outgoing_files.content_id`, for stores made before it
fn add_content_id(c: &Connection) -> Result<()> {
    if !column_names(c, "outgoing_files")?.iter().any(|c| c == "content_id") {
        c.execute_batch("ALTER TABLE outgoing_files ADD COLUMN content_id TEXT")?;
    }
    Ok(())
}

/// PRAGMA user_version this build writes
pub const SCHEMA_VERSION: i64 = 6;

/// Contentless-delete FTS5 tables need this SQLite or newer
const MIN_SQLITE: [u32; 3] = [3, 43, 0];

/// Free-page share of the file above which it is rewritten at startup
const VACUUM_FREE_FRACTION: f64 = 0.25;
/// ...as long as there is at least this much to reclaim
const VACUUM_FREE_MIN_BYTES: i64 = 8 * 1024 * 1024;

/// Idle read connections kept around
const MAX_IDLE_READERS: usize = 4;
/// Another connection may hold the write lock; wait for it rather than fail
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Throws when the linked SQLite is too old for the schema
pub fn assert_sqlite_version(version: &str) -> Result<()> {
    let parts: Vec<u32> = version.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    for (i, min) in MIN_SQLITE.iter().enumerate() {
        let have = parts.get(i).copied().unwrap_or(0);
        if have > *min {
            return Ok(());
        }
        if have < *min {
            bail!(
                "SQLite {}.{}.{} or newer is required (FTS5 contentless_delete); linked {version}",
                MIN_SQLITE[0],
                MIN_SQLITE[1],
                MIN_SQLITE[2]
            );
        }
    }
    Ok(())
}

fn migrate_v2(c: &Connection) -> Result<()> {
    if !has_table(c, "messages")? {
        return Ok(());
    }
    let mut stmt = c.prepare("PRAGMA table_info(messages)")?;
    let cols: Vec<String> = stmt.query_map([], |r| r.get("name"))?.collect::<rusqlite::Result<_>>()?;
    if cols.iter().any(|c| c == "state") {
        return Ok(());
    }
    c.execute_batch(
        "ALTER TABLE messages RENAME TO messages_v1;
         DROP INDEX IF EXISTS idx_messages_list;
         DROP INDEX IF EXISTS idx_messages_date;
         DROP INDEX IF EXISTS idx_messages_thread;
         CREATE INDEX idx_v1_hdr ON messages_v1(account_id, message_id_hdr, id);",
    )?;
    // The shape v2–v5 steps work on (bodies inline); v6 moves them out
    c.execute_batch(MESSAGES_V5_DDL)?;
    c.execute_batch(&schema())?;
    c.execute_batch(
        "INSERT INTO messages (
           account_id, gmail_id, thread_id, message_id_hdr, in_reply_to, refs,
           from_name, from_addr, to_json, cc_json, reply_to_json,
           subject, date, snippet, body_text, body_html,
           folder, seen, flagged, answered, category, important, state
         )
         SELECT
           account_id, gmail_id, thread_id,
           CASE WHEN id = (
             SELECT MIN(id) FROM messages_v1 m2
             WHERE m2.account_id = m1.account_id AND m2.message_id_hdr = m1.message_id_hdr
           ) THEN message_id_hdr ELSE NULL END,
           in_reply_to, refs,
           from_name, from_addr, to_json, cc_json, reply_to_json,
           subject, date, snippet, body_text, body_html,
           folder, seen, flagged, answered, category, important, 'synced'
         FROM messages_v1 m1;
         DROP TABLE messages_v1;",
    )?;
    Ok(())
}

fn migrate_v3(c: &Connection) -> Result<()> {
    if !has_table(c, "messages")? {
        return Ok(());
    }
    let cols = column_names(c, "messages")?;
    // Bodies already moved out (v6) and indexed: a marker written back by an
    // older build must not re-add the columns or rebuild the index from them
    if !cols.iter().any(|c| c == "body_text") {
        return Ok(());
    }
    if !cols.iter().any(|c| c == "body_codec") {
        c.execute_batch("ALTER TABLE messages ADD COLUMN body_codec TEXT NOT NULL DEFAULT 'none'")?;
    }
    if !cols.iter().any(|c| c == "body_state") {
        c.execute_batch("ALTER TABLE messages ADD COLUMN body_state TEXT NOT NULL DEFAULT 'full'")?;
    }
    c.execute_batch(FTS_DDL)?;
    c.execute_batch(
        "DELETE FROM messages_fts;
         INSERT INTO messages_fts (rowid, subject, body)
         SELECT id, subject, body_text FROM messages WHERE body_codec = 'none';",
    )?;
    // An older build writing user_version 2 back makes this step re-run over
    // rows the compactor has since compressed; decode those to index them
    let mut stmt =
        c.prepare("SELECT id, subject, body_text, body_codec FROM messages WHERE body_codec != 'none'")?;
    let rows: Vec<(i64, String, Option<StoredBody>, String)> = stmt
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, StoredBody::from_ref(r.get_ref(2)?), r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut insert = c.prepare("INSERT INTO messages_fts (rowid, subject, body) VALUES (?, ?, ?)")?;
    for (id, subject, body, codec) in rows {
        let text = decode_body(body.as_ref(), &codec)?.unwrap_or_default();
        insert.execute(params![id, subject, text])?;
    }
    Ok(())
}

fn migrate_v4(c: &Connection) -> Result<()> {
    if !has_table(c, "messages")? {
        return Ok(());
    }
    if !column_names(c, "messages")?.iter().any(|c| c == "thread_key") {
        c.execute_batch(
            "ALTER TABLE messages ADD COLUMN thread_key TEXT GENERATED ALWAYS AS (COALESCE(thread_id, message_id_hdr)) VIRTUAL",
        )?;
    }
    Ok(())
}

/// v5: attachment metadata. `att_count` on each message (NULL: not known
/// yet, else how many of its attachments are offered as files) and the
/// `attachments` table (from the schema block). Adding a nullable column
/// rewrites nothing, so this is instant however big the store is; mail synced
/// before it is filled in the background (`SyncEngine::start_attachment_fill`).
fn migrate_v5(c: &Connection) -> Result<()> {
    if !has_table(c, "messages")? {
        return Ok(());
    }
    if !column_names(c, "messages")?.iter().any(|c| c == "att_count") {
        c.execute_batch("ALTER TABLE messages ADD COLUMN att_count INTEGER")?;
    }
    Ok(())
}

/// v6: one rebuild of `messages`. Bodies move into `bodies`: every list
/// query scans `messages`, and with the bodies inline (ahead of folder,
/// seen, flagged...) each scan walked every body's overflow pages, nearly the
/// whole file per list. The new table also gets AUTOINCREMENT (see
/// [`messages_ddl`]) and loses `idx_messages_thread`, which no query used.
/// Message ids are copied as they are, so FTS rowids and attachments still
/// match. Runs with foreign keys off (see `Db::open`), or dropping the old
/// table would cascade into `attachments` and `bodies`.
fn migrate_v6(c: &Connection) -> Result<bool> {
    if !has_table(c, "messages")? {
        return Ok(false);
    }
    let old = column_names(c, "messages")?;
    let table_sql: String =
        c.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'messages'", [], |r| r.get(0))?;
    if !old.iter().any(|c| c == "body_text") && table_sql.contains("AUTOINCREMENT") {
        return Ok(false);
    }
    c.execute_batch(BODIES_DDL)?;
    if old.iter().any(|c| c == "body_text") {
        c.execute_batch(
            "INSERT OR REPLACE INTO bodies (message_id, body_text, body_html, body_codec)
             SELECT id, body_text, body_html, body_codec FROM messages",
        )?;
    }
    c.execute_batch(&messages_ddl("messages_v6"))?;
    // Stored columns the two shapes share (table_info leaves out the generated thread_key)
    let mut stmt = c.prepare("PRAGMA table_info(messages_v6)")?;
    let new: Vec<String> = stmt.query_map([], |r| r.get("name"))?.collect::<rusqlite::Result<_>>()?;
    let shared: Vec<&str> = new.iter().filter(|n| old.contains(n)).map(String::as_str).collect();
    let cols = shared.join(", ");
    c.execute_batch(&format!(
        "INSERT INTO messages_v6 ({cols}) SELECT {cols} FROM messages;
         DROP TABLE messages;
         ALTER TABLE messages_v6 RENAME TO messages;"
    ))?;
    Ok(true)
}

/// Run one migration step; true when it rewrote rows (worth a VACUUM after)
fn run_migration(v: i64, c: &Connection) -> Result<bool> {
    match v {
        2 => migrate_v2(c).map(|_| true),
        3 => migrate_v3(c).map(|_| true),
        4 => migrate_v4(c).map(|_| false),
        5 => migrate_v5(c).map(|_| false),
        6 => migrate_v6(c),
        _ => Ok(false),
    }
}

type Migration = kiln_sqlite::Step<anyhow::Error>;

/// v2 to v6 (v1 had no marker; a new file runs them all, each a no-op
/// without its tables, then `schema()`)
fn migrations() -> [(i64, Migration); 5] {
    [
        (2, Migration::Rust(|c| run_migration(2, c))),
        (3, Migration::Rust(|c| run_migration(3, c))),
        (4, Migration::Rust(|c| run_migration(4, c))),
        (5, Migration::Rust(|c| run_migration(5, c))),
        (6, Migration::Rust(|c| run_migration(6, c))),
    ]
}

/// The version of the store this build writes
pub fn data_version() -> u32 {
    SCHEMA_VERSION as u32
}

/// The oldest version of the store this build can bring up to date
pub fn oldest_data_version() -> u32 {
    kiln_sqlite::oldest_upgradable(&migrations()) as u32
}

fn pragma_i64(c: &Connection, name: &str) -> Result<i64> {
    Ok(c.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))?)
}

fn mb(bytes: i64) -> String {
    format!("{:.1}", bytes as f64 / 1_048_576.0)
}

/// Reclaim free pages: always after a migration, otherwise when a quarter
/// of the file (and at least 8 MB) is free. Runs before any reader exists.
fn maybe_vacuum(c: &Connection, after_migration: bool) -> Result<()> {
    let page_size = pragma_i64(c, "page_size")?;
    let before = pragma_i64(c, "page_count")? * page_size;
    let free = pragma_i64(c, "freelist_count")? * page_size;
    let worth_it =
        free >= VACUUM_FREE_MIN_BYTES && free as f64 / (before.max(1) as f64) >= VACUUM_FREE_FRACTION;
    if !after_migration && !worth_it {
        return Ok(());
    }
    if free == 0 {
        log::info!("[db] vacuum skipped: no free pages");
        return Ok(());
    }
    let started = Instant::now();
    c.execute_batch("VACUUM")?;
    let after = pragma_i64(c, "page_count")? * page_size;
    log::info!(
        "[db] vacuum: {} MB ({} MB free) → {} MB in {} ms",
        mb(before),
        mb(free),
        mb(after),
        started.elapsed().as_millis()
    );
    Ok(())
}

/// The writer's pragmas, every one spelled out. `synchronous` stays
/// SQLite's own (FULL): mail is not to be lost to a power cut.
fn writer_options() -> kiln_sqlite::Options {
    kiln_sqlite::Options {
        busy_timeout: BUSY_TIMEOUT,
        // Once; the writer opens before any reader exists
        wal: kiln_sqlite::Wal::Set,
        synchronous: None,
        wal_autocheckpoint: None,
        // Big write bursts (migrations, the compactor) grow the WAL; this
        // truncates it back after each checkpoint
        journal_size_limit: Some(67108864),
        foreign_keys: true,
        temp_store_memory: false,
        cache_kib: None,
        statement_cache: None,
        query_only: false,
        // Store::open_with makes the folder (and reports a failure)
        create_parent_dir: false,
    }
}

/// A reader: the busy timeout and foreign keys, read-only; the journal is
/// the writer's business
fn reader_options() -> kiln_sqlite::Options {
    kiln_sqlite::Options {
        wal: kiln_sqlite::Wal::Off,
        journal_size_limit: None,
        query_only: true,
        ..writer_options()
    }
}

/// The store: one writer, pooled readers, the clock, and the token sealer
pub struct Db {
    path: PathBuf,
    writer: Mutex<Connection>,
    readers: Mutex<Vec<Connection>>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) secrets: Arc<dyn SecretBox>,
}

impl Db {
    /// Open (or create) the store and bring it to the current schema
    pub fn open(path: &Path, clock: Arc<dyn Clock>, secrets: Arc<dyn SecretBox>) -> Result<Db> {
        let mut c = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        kiln_sqlite::configure(&c, &writer_options(), true)?;
        let version: String = c.query_row("SELECT sqlite_version()", [], |r| r.get(0))?;
        assert_sqlite_version(&version)?;
        let ddl = schema();
        let steps = migrations();
        let m = kiln_sqlite::Migrations {
            // The writer is the only connection while this runs
            behavior: rusqlite::TransactionBehavior::Deferred,
            // The current shape, made sure of on every open
            ensure: Some(&ddl),
            ensure_every_open: true,
            // Steps that rebuild a table drop the old one; with foreign keys
            // on, that drop would cascade into its children. Off for the
            // upgrade (it can't change inside a transaction), checked before
            // commit.
            fk_off_with_orphan_check: true,
            // v1 never set user_version, so "existing store" is judged by its tables
            is_existing: Some(|c| has_table(c, "messages")),
            ..kiln_sqlite::Migrations::new(kiln_sqlite::Marker::UserVersion, SCHEMA_VERSION, &steps)
        };
        let started = Instant::now();
        let done = match kiln_sqlite::migrate(&mut c, &m) {
            Ok(done) => done,
            // A newer build's store may hold rows or tables this one would
            // misread or rewrite: refuse it rather than open it
            Err(kiln_sqlite::MigrateError::TooNew { found, .. }) => bail!(
                "{} was written by a newer Flint (store version {found}; this build reads up to {SCHEMA_VERSION})",
                path.display()
            ),
            Err(kiln_sqlite::MigrateError::Orphans { from, before, after }) => {
                bail!("migration v{from} → v{SCHEMA_VERSION} left {after} rows without their parent ({before} before); not applied")
            }
            Err(kiln_sqlite::MigrateError::Sql(e)) => return Err(e.into()),
            Err(kiln_sqlite::MigrateError::Step(e)) => return Err(e),
        };
        add_content_id(&c)?;
        let upgrading = done.upgraded;
        let rewrote = done.rewrote;
        if upgrading {
            log::info!("[db] migrated v{} → v{SCHEMA_VERSION} in {} ms", done.from, started.elapsed().as_millis());
        }
        // Only a migration that rewrote rows leaves free pages worth a VACUUM
        // (a whole-file rewrite: seconds on a large store)
        maybe_vacuum(&c, upgrading && rewrote)?;
        Ok(Db {
            path: path.to_path_buf(),
            writer: Mutex::new(c),
            readers: Mutex::new(Vec::new()),
            clock,
            secrets,
        })
    }

    pub(crate) fn now(&self) -> i64 {
        self.clock.now_ms()
    }

    fn writer(&self) -> MutexGuard<'_, Connection> {
        self.writer.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Run `f` on the writer connection (no transaction; callers open one when needed)
    pub(crate) fn write<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut c = self.writer();
        f(&mut c)
    }

    /// Run `f` in one write transaction
    pub(crate) fn write_tx<T>(&self, f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut c = self.writer();
        let tx = c.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    fn open_reader(&self) -> Result<Connection> {
        let c = Connection::open(&self.path)?;
        kiln_sqlite::configure(&c, &reader_options(), true)?;
        crate::search::sql::add_functions(&c)?;
        Ok(c)
    }

    /// Run `f` on a read connection: never waits for the writer's lock
    pub(crate) fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let pooled = self.readers.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let c = match pooled {
            Some(c) => c,
            None => self.open_reader()?,
        };
        let out = f(&c);
        let mut pool = self.readers.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() < MAX_IDLE_READERS {
            pool.push(c);
        }
        out
    }

    // ---------- config ----------

    pub fn get_config(&self, key: &str) -> Result<Option<String>> {
        self.read(|c| {
            Ok(c.query_row("SELECT value FROM config WHERE key = ?", [key], |r| r.get(0)).optional()?)
        })
    }

    pub fn set_config(&self, key: &str, value: &str) -> Result<()> {
        self.write(|c| {
            c.execute(
                "INSERT INTO config (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
            Ok(())
        })
    }

    /// User-facing settings (the `setting:` slice of config, prefix stripped)
    pub fn get_settings(&self) -> Result<HashMap<String, String>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT key, value FROM config WHERE key LIKE ?")?;
            let rows = stmt
                .query_map([format!("{SETTINGS_PREFIX}%")], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
            Ok(rows
                .into_iter()
                .map(|(k, v)| (k[SETTINGS_PREFIX.len()..].to_string(), v))
                .collect())
        })
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.set_config(&format!("{SETTINGS_PREFIX}{key}"), value)
    }

    // ---------- accounts ----------

    pub fn create_account(&self, id: &AccountId, email: &str, name: &str, color: &str) -> Result<()> {
        let now = self.now();
        self.write(|c| {
            c.execute(
                "INSERT INTO accounts (id, email, name, color, created_at) VALUES (?, ?, ?, ?, ?)",
                params![id, email, name, color, now],
            )?;
            Ok(())
        })
    }

    pub fn list_accounts(&self) -> Result<Vec<WireAccount>> {
        self.read(|c| {
            let mut stmt = c.prepare(&format!("SELECT {ACCOUNT_COLS} FROM accounts ORDER BY created_at"))?;
            let rows = stmt.query_map([], account_row)?.collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }

    pub fn get_account(&self, id: &AccountId) -> Result<Option<WireAccount>> {
        self.read(|c| {
            Ok(c.query_row(&format!("SELECT {ACCOUNT_COLS} FROM accounts WHERE id = ?"), [id], account_row)
                .optional()?)
        })
    }

    pub fn get_account_by_email(&self, email: &str) -> Result<Option<WireAccount>> {
        self.read(|c| {
            Ok(c.query_row(&format!("SELECT {ACCOUNT_COLS} FROM accounts WHERE email = ?"), [email], account_row)
                .optional()?)
        })
    }

    pub fn delete_account(&self, id: &AccountId) -> Result<()> {
        self.write_tx(|tx| {
            // The FTS index is not a real table, so the cascade does not reach it
            tx.execute(
                "DELETE FROM messages_fts WHERE rowid IN (SELECT id FROM messages WHERE account_id = ?)",
                [id],
            )?;
            tx.execute("DELETE FROM accounts WHERE id = ?", [id])?;
            Ok(())
        })
    }

    /// Stored sealed (`enc:` / `plain:`, see secrets.rs)
    pub fn save_refresh_token(&self, account_id: &AccountId, token: &str) -> Result<()> {
        let stored = self.secrets.seal(token);
        self.write(|c| {
            c.execute("UPDATE accounts SET refresh_token = ? WHERE id = ?", params![stored, account_id])?;
            Ok(())
        })
    }

    pub fn get_refresh_token(&self, account_id: &AccountId) -> Result<Option<String>> {
        let stored: Option<String> = self.read(|c| {
            Ok(c.query_row("SELECT refresh_token FROM accounts WHERE id = ?", [account_id], |r| r.get(0))
                .optional()?
                .flatten())
        })?;
        match stored.filter(|s| !s.is_empty()) {
            Some(s) => Ok(Some(self.secrets.unseal(&s)?)),
            None => Ok(None),
        }
    }

    pub fn get_history_id(&self, account_id: &AccountId) -> Result<Option<String>> {
        self.read(|c| {
            Ok(c.query_row("SELECT history_id FROM accounts WHERE id = ?", [account_id], |r| r.get(0))
                .optional()?
                .flatten())
        })
    }

    pub fn set_history_id(&self, account_id: &AccountId, history_id: &str) -> Result<()> {
        self.write(|c| {
            c.execute("UPDATE accounts SET history_id = ? WHERE id = ?", params![history_id, account_id])?;
            Ok(())
        })
    }

    pub fn get_backfill_state(&self, account_id: &AccountId) -> Result<Option<BackfillState>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT backfill_page_token, backfill_done FROM accounts WHERE id = ?",
                [account_id],
                |r| Ok(BackfillState { page_token: r.get(0)?, done: r.get::<_, i64>(1)? == 1 }),
            )
            .optional()?)
        })
    }

    pub fn set_backfill_state(&self, account_id: &AccountId, page_token: Option<&str>, done: bool) -> Result<()> {
        self.write(|c| {
            c.execute(
                "UPDATE accounts SET backfill_page_token = ?, backfill_done = ? WHERE id = ?",
                params![page_token, done as i64, account_id],
            )?;
            Ok(())
        })
    }
}

const SETTINGS_PREFIX: &str = "setting:";

/// "#4E9BF5" → 0x4E9BF5; anything unreadable is a neutral grey
fn parse_hex_color(s: &str) -> u32 {
    s.strip_prefix('#').and_then(|h| u32::from_str_radix(h, 16).ok()).filter(|c| *c <= 0xFF_FFFF).unwrap_or(0x3A3A3A)
}

const ACCOUNT_COLS: &str = "id, email, name, color, backfill_done, provider";

fn account_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<WireAccount> {
    Ok(WireAccount {
        id: r.get(0)?,
        email: r.get(1)?,
        name: r.get(2)?,
        color: parse_hex_color(r.get_ref(3)?.as_str()?),
        backfill_done: r.get(4)?,
        provider: r.get(5)?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackfillState {
    pub page_token: Option<String>,
    pub done: bool,
}
