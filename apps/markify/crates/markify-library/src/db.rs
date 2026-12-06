//! Opening the database and migrating its schema.
//!
//! Migrations are numbered SQL batches; `schema_migrations` records which ran
//! and when. Pending ones run together in one write transaction. A database from a newer build
//! is refused rather than guessed at.

use crate::error::{Error, Result};
use crate::time::now_ms;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

/// Version 1: the whole store.
///
/// Notes on the indexes, by the query they serve:
/// - Liked Songs paging: one partial index per sort order, each `WHERE liked_at IS NOT NULL`
/// - saved albums by date: partial index on `saved_at`
/// - album pages: `tracks(album_id, disc_number, track_number)` (also used by GC)
/// - playlist pages: `playlist_items` primary key `(playlist_id, position)`
/// - artist pages: `track_artists(artist_id, track_id)`, `album_artists(artist_id)`
/// - jump back in / boosts: `plays` keyed by `played_at`, plus `(track_id)` and `(context_uri)`
/// - home playlists: `playlists(modified_at)`, `playlists(library_rank)`
const V1: &str = r#"
CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE sync_state(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;

CREATE TABLE artists(
    id INTEGER PRIMARY KEY,
    uri TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    images TEXT,
    genres TEXT,
    followers INTEGER,
    followed_rank INTEGER,
    followed_seen_at INTEGER,
    followed_gen INTEGER
);
CREATE INDEX artists_followed ON artists(followed_rank) WHERE followed_rank IS NOT NULL;

CREATE TABLE albums(
    id INTEGER PRIMARY KEY,
    uri TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    artists_json TEXT NOT NULL DEFAULT '[]',
    album_type TEXT,
    release_date TEXT,
    total_tracks INTEGER NOT NULL DEFAULT 0,
    images TEXT,
    label TEXT,
    name_sort TEXT NOT NULL,
    artist_sort TEXT NOT NULL DEFAULT '',
    saved_at INTEGER,
    saved_rank INTEGER,
    saved_gen INTEGER,
    tracks_complete INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX albums_saved ON albums(saved_at DESC, saved_rank) WHERE saved_at IS NOT NULL;

CREATE TABLE album_artists(
    album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    artist_id INTEGER NOT NULL REFERENCES artists(id),
    PRIMARY KEY(album_id, position)
) WITHOUT ROWID;
CREATE INDEX album_artists_artist ON album_artists(artist_id);

CREATE TABLE tracks(
    id INTEGER PRIMARY KEY,
    uri TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    artists_json TEXT NOT NULL DEFAULT '[]',
    album_id INTEGER REFERENCES albums(id),
    duration_ms INTEGER NOT NULL DEFAULT 0,
    explicit INTEGER NOT NULL DEFAULT 0,
    track_number INTEGER NOT NULL DEFAULT 0,
    disc_number INTEGER NOT NULL DEFAULT 1,
    playable INTEGER NOT NULL DEFAULT 1,
    is_local INTEGER NOT NULL DEFAULT 0,
    popularity INTEGER,
    linked_from_uri TEXT,
    name_sort TEXT NOT NULL,
    artist_sort TEXT NOT NULL,
    album_sort TEXT NOT NULL,
    liked_at INTEGER,
    liked_rank INTEGER,
    liked_gen INTEGER
);
CREATE INDEX tracks_album ON tracks(album_id, disc_number, track_number);
CREATE INDEX tracks_linked_from ON tracks(linked_from_uri) WHERE linked_from_uri IS NOT NULL;
CREATE INDEX tracks_liked_date ON tracks(liked_at DESC, liked_rank) WHERE liked_at IS NOT NULL;
CREATE INDEX tracks_liked_title ON tracks(name_sort, artist_sort, id) WHERE liked_at IS NOT NULL;
CREATE INDEX tracks_liked_artist ON tracks(artist_sort, album_sort, disc_number, track_number, id) WHERE liked_at IS NOT NULL;
CREATE INDEX tracks_liked_album ON tracks(album_sort, disc_number, track_number, id) WHERE liked_at IS NOT NULL;

CREATE TABLE track_artists(
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    artist_id INTEGER NOT NULL REFERENCES artists(id),
    PRIMARY KEY(track_id, position)
) WITHOUT ROWID;
CREATE INDEX track_artists_artist ON track_artists(artist_id, track_id);

CREATE TABLE playlists(
    id INTEGER PRIMARY KEY,
    uri TEXT NOT NULL UNIQUE,
    spotify_id TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    owner_id TEXT NOT NULL DEFAULT '',
    owner_name TEXT NOT NULL DEFAULT '',
    collaborative INTEGER NOT NULL DEFAULT 0,
    public INTEGER,
    images TEXT,
    total_tracks INTEGER NOT NULL DEFAULT 0,
    kind INTEGER NOT NULL,
    library_rank INTEGER,
    library_gen INTEGER,
    mfy_gen INTEGER,
    snapshot_id TEXT NOT NULL DEFAULT '',
    items_snapshot_id TEXT,
    items_error TEXT,
    first_seen_at INTEGER NOT NULL,
    modified_at INTEGER
);
CREATE INDEX playlists_library ON playlists(library_rank) WHERE library_rank IS NOT NULL;
CREATE INDEX playlists_modified ON playlists(modified_at DESC);
CREATE INDEX playlists_kind ON playlists(kind, modified_at DESC);

CREATE TABLE playlist_items(
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    track_id INTEGER NOT NULL REFERENCES tracks(id),
    added_at INTEGER,
    added_by TEXT,
    PRIMARY KEY(playlist_id, position)
) WITHOUT ROWID;
CREATE INDEX playlist_items_track ON playlist_items(track_id);

-- Pages of a playlist fetched so far, kept across an interrupted sync
CREATE TABLE playlist_items_staging(
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    track_id INTEGER NOT NULL REFERENCES tracks(id),
    added_at INTEGER,
    added_by TEXT,
    PRIMARY KEY(playlist_id, position)
) WITHOUT ROWID;
CREATE INDEX playlist_items_staging_track ON playlist_items_staging(track_id);

CREATE TABLE plays(
    played_at INTEGER PRIMARY KEY,
    track_id INTEGER NOT NULL REFERENCES tracks(id),
    context_uri TEXT,
    context_type TEXT,
    source TEXT NOT NULL DEFAULT 'spotify'
);
CREATE INDEX plays_track ON plays(track_id, played_at);
CREATE INDEX plays_context ON plays(context_uri, played_at);

-- Search. One document per track, album, artist and playlist; all text is
-- pre-folded (see normalize::fold) so the index, the query and the ranking agree.
CREATE TABLE search_docs(
    id INTEGER PRIMARY KEY,
    kind INTEGER NOT NULL,
    item_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    extra TEXT NOT NULL,
    compact TEXT NOT NULL,
    boost REAL NOT NULL DEFAULT 0,
    UNIQUE(kind, item_id)
);
CREATE TABLE search_dirty(kind INTEGER NOT NULL, item_id INTEGER NOT NULL, PRIMARY KEY(kind, item_id)) WITHOUT ROWID;
CREATE VIRTUAL TABLE search_fts USING fts5(
    name, extra, compact,
    content='search_docs', content_rowid='id',
    tokenize='unicode61 remove_diacritics 2',
    prefix='1 2 3'
);
CREATE TRIGGER search_docs_ai AFTER INSERT ON search_docs BEGIN
    INSERT INTO search_fts(rowid, name, extra, compact) VALUES (new.id, new.name, new.extra, new.compact);
END;
CREATE TRIGGER search_docs_ad AFTER DELETE ON search_docs BEGIN
    INSERT INTO search_fts(search_fts, rowid, name, extra, compact) VALUES ('delete', old.id, old.name, old.extra, old.compact);
END;
CREATE TRIGGER search_docs_au AFTER UPDATE OF name, extra, compact ON search_docs BEGIN
    INSERT INTO search_fts(search_fts, rowid, name, extra, compact) VALUES ('delete', old.id, old.name, old.extra, old.compact);
    INSERT INTO search_fts(rowid, name, extra, compact) VALUES (new.id, new.name, new.extra, new.compact);
END;

-- Every distinct indexed word, and a trigram index over them for typo tolerance
CREATE VIRTUAL TABLE search_vocab USING fts5vocab(search_fts, 'row');
CREATE TABLE search_terms(id INTEGER PRIMARY KEY, term TEXT NOT NULL UNIQUE);
CREATE VIRTUAL TABLE search_terms_fts USING fts5(term, content='search_terms', content_rowid='id', tokenize='trigram');
CREATE TRIGGER search_terms_ai AFTER INSERT ON search_terms BEGIN
    INSERT INTO search_terms_fts(rowid, term) VALUES (new.id, new.term);
END;
CREATE TRIGGER search_terms_ad AFTER DELETE ON search_terms BEGIN
    INSERT INTO search_terms_fts(search_terms_fts, rowid, term) VALUES ('delete', old.id, old.term);
END;
"#;

/// Version 2: for sources other than the Web API (Spotify's own client
/// endpoints): playlist folders from the rootlist, and when a playlist's
/// items were last fetched (to refresh mixes whose revision the source
/// doesn't report).
const V2: &str = r#"
ALTER TABLE playlists ADD COLUMN folders TEXT;
ALTER TABLE playlists ADD COLUMN items_fetched_at INTEGER;
"#;

const MIGRATIONS: &[(i64, &str)] = &[(1, V1), (2, V2)];

/// The newest schema this build knows
pub const SCHEMA_VERSION: i64 = 2;

/// Switch to WAL (persistent: a file already in WAL mode needs nothing).
///
/// The switch needs an exclusive lock. When other connections are opening
/// the same new file, SQLite answers `SQLITE_BUSY` at once instead of calling
/// the busy handler (waiting could deadlock), so retry here with a short,
/// growing pause, for as long as the busy timeout would have waited.
fn enable_wal(conn: &Connection) -> Result<String> {
    let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    if mode.eq_ignore_ascii_case("wal") {
        return Ok(mode);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut pause = std::time::Duration::from_millis(1);
    loop {
        match conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0)) {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(pause);
                pause = (pause * 2).min(std::time::Duration::from_millis(50));
            }
            other => return Ok(other?),
        }
    }
}

pub(crate) fn configure(conn: &Connection, file_backed: bool) -> Result<()> {
    // First: switching to WAL and migrating both need locks that another
    // connection (another thread opening the same new file) may hold briefly
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    if file_backed {
        // WAL: the UI reads while sync writes
        let mode = enable_wal(conn)?;
        if !mode.eq_ignore_ascii_case("wal") {
            log::warn!("library: journal_mode is {mode}, not WAL");
        }
        // NORMAL is durable enough in WAL mode (a power cut can lose the last
        // commits, never corrupt). Checkpoints are the expensive part on slow
        // disks: let the log grow to ~32 MB during a sync, truncate it after.
        conn.execute_batch(
            "PRAGMA synchronous = NORMAL;
             PRAGMA wal_autocheckpoint = 8000;
             PRAGMA journal_size_limit = 67108864;",
        )?;
    }
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -32000;",
    )?;
    conn.set_prepared_statement_cache_capacity(128);

    Ok(())
}

/// The applied schema version, without taking a write lock (0 for a new file)
fn applied_version(conn: &Connection) -> Result<i64> {
    let exists = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
            [],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !exists {
        return Ok(0);
    }
    schema_version(conn)
}

/// Bring the schema up to date. Safe when several connections open the same
/// new file at once: the version is re-read under a write lock (`BEGIN
/// IMMEDIATE`), so exactly one of them migrates and the rest see its result.
/// An up-to-date database is only read, so opening one never waits on a
/// running sync's write transaction.
pub(crate) fn migrate(conn: &mut Connection) -> Result<()> {
    let seen = applied_version(conn)?;
    if seen > SCHEMA_VERSION {
        return Err(Error::SchemaTooNew {
            found: seen,
            supported: SCHEMA_VERSION,
        });
    }
    if seen == SCHEMA_VERSION {
        return Ok(());
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL)",
    )?;
    let current = schema_version(&tx)?;
    if current > SCHEMA_VERSION {
        return Err(Error::SchemaTooNew {
            found: current,
            supported: SCHEMA_VERSION,
        });
    }
    for &(version, sql) in MIGRATIONS.iter().filter(|(v, _)| *v > current) {
        tx.execute_batch(sql)?;
        tx.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (?1, ?2)",
            (version, now_ms()),
        )?;
        log::info!("library: migrated to schema {version}");
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn schema_version(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |r| r.get(0),
    )?)
}

pub(crate) fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

pub(crate) fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (key, value),
    )?;
    Ok(())
}

pub(crate) fn get_state<T: serde::de::DeserializeOwned>(
    conn: &Connection,
    key: &str,
) -> Result<Option<T>> {
    let v: Option<String> = conn
        .query_row("SELECT value FROM sync_state WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(match v {
        Some(v) => serde_json::from_str(&v).ok(),
        None => None,
    })
}

pub(crate) fn set_state<T: serde::Serialize>(
    conn: &Connection,
    key: &str,
    value: &T,
) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_state(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (key, serde_json::to_string(value)?),
    )?;
    Ok(())
}

pub(crate) fn clear_state(conn: &Connection, key: &str) -> Result<()> {
    conn.execute("DELETE FROM sync_state WHERE key = ?1", [key])?;
    Ok(())
}
