//! Markify's local mirror of the owner's Spotify library.
//!
//! - **Store:** SQLite (WAL) with tracks, albums, artists, playlists and their
//!   items, Liked Songs, saved albums, followed artists, play history and
//!   "Made for you" mixes. Schema migrations are versioned.
//! - **Sync:** [`Library::sync`] pulls from a [`LibrarySource`] (the Web API's
//!   library endpoints, page by page) incrementally and resumably. See
//!   [`sync`] for how.
//! - **Search:** [`Library::search`] is FTS5 with prefix matching, typo
//!   tolerance and library-aware ranking, grouped by kind. See [`search`].
//! - **Queries:** Home sections, Liked Songs, album / playlist / artist pages.
//!
//! No GPUI, no librespot: hand it a [`WebApiSource`] wrapping any
//! authenticated GET and it does the rest.
//!
//! ```no_run
//! use markify_library::*;
//! # struct Http;
//! # impl WebApi for Http { fn get(&self, _: &str) -> SourceResult<Vec<u8>> { unimplemented!() } }
//! # fn main() -> markify_library::Result<()> {
//! let mut lib = Library::open("/path/to/library.sqlite3")?;
//! let report = lib.sync(&WebApiSource(Http), &SyncOptions::default(), &mut |p| {
//!     println!("{:?} {}/{:?}", p.phase, p.done, p.total);
//! })?;
//! let results = lib.search("radiohed", &SearchOptions::default())?;
//! let home = lib.home(12)?;
//! # Ok(()) }
//! ```
//!
//! One `Library` per thread: open a second one on the same file for the UI
//! while sync runs on a background thread (WAL lets readers proceed during writes).

pub mod api;
mod db;
mod error;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod ingest;
mod model;
mod normalize;
pub mod player;
mod queries;
pub mod search;
mod source;
mod store;
pub mod sync;
pub mod time;
mod typed;

pub use db::SCHEMA_VERSION;
pub use error::{Error, Result};
pub use model::*;
pub use normalize::{edit_distance, fold};
pub use queries::{LibraryStats, Play};
pub use search::{Hit, MatchKind, SearchItem, SearchKind, SearchOptions, SearchResults};
pub use source::{LibrarySource, SourceError, SourceResult, WebApi, WebApiSource};
pub use store::{classify_playlist, is_personal_mix_id};
pub use sync::{SyncOptions, SyncPhase, SyncProgress, SyncReport};
pub use time::Millis;
pub use typed::{Page, PageAt, SourceCaps, TypedLibrarySource, WebShaped};

use rusqlite::Connection;
use std::path::Path;

/// The library store. Not `Sync`: use one per thread.
pub struct Library {
    pub(crate) conn: Connection,
}

impl Library {
    /// Open (or create) the library at `path`, migrating it to the current schema
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(dir);
            }
        }
        let mut conn = Connection::open(path)?;
        db::configure(&conn, true)?;

        db::migrate(&mut conn)?;
        Ok(Library { conn })
    }

    /// A throwaway library in memory (tests, previews)
    pub fn open_in_memory() -> Result<Self> {
        let mut conn = Connection::open_in_memory()?;
        db::configure(&conn, false)?;
        db::migrate(&mut conn)?;
        Ok(Library { conn })
    }

    /// The schema version of this database
    pub fn schema_version(&self) -> Result<i64> {
        db::schema_version(&self.conn)
    }

    /// Bring the store up to date with a Web-API-shaped `source` (e.g.
    /// [`WebApiSource`]). Same as [`Library::sync_typed`] with [`WebShaped`].
    pub fn sync(
        &mut self,
        source: &dyn LibrarySource,
        opts: &SyncOptions,
        progress: &mut dyn FnMut(&SyncProgress),
    ) -> Result<SyncReport> {
        self.sync_typed(&WebShaped(source), opts, progress)
    }

    /// Bring the store up to date with `source`. Commits page by page; if it
    /// fails or is cancelled, the next call resumes where this one stopped.
    pub fn sync_typed(
        &mut self,
        source: &dyn TypedLibrarySource,
        opts: &SyncOptions,
        progress: &mut dyn FnMut(&SyncProgress),
    ) -> Result<SyncReport> {
        let mut syncer = sync::Syncer::new(&self.conn, source, opts, progress);
        syncer.run()?;
        Ok(syncer.report)
    }

    /// Search the library. Fast enough to run on every keystroke.
    pub fn search(&self, query: &str, opts: &SearchOptions) -> Result<SearchResults> {
        search::search(&self.conn, query, opts)
    }

    /// Record a play the app made itself, so Home and ranking reflect it before
    /// the next sync. Returns false if the track isn't in the library.
    pub fn record_play(
        &self,
        track_uri: &str,
        at: Millis,
        context_uri: Option<&str>,
    ) -> Result<bool> {
        sync::record_play(&self.conn, track_uri, at, context_uri)
    }

    /// Rebuild the search index from scratch (repair; sync keeps it current)
    pub fn rebuild_search_index(&self) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        search::rebuild(&tx)?;
        // Boosts are relative to the last sync, like the ones sync computes
        let at = db::get_meta(&tx, "last_sync_at")?
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(time::now_ms);
        search::recompute_boosts(&tx, at)?;
        tx.commit()?;
        Ok(())
    }

    /// The signed-in owner's Spotify user id, once synced
    pub fn owner_id(&self) -> Result<Option<String>> {
        db::get_meta(&self.conn, "owner_id")
    }

    /// Forget everything (sign-out)
    pub fn clear(&self) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        sync::wipe(&tx)?;
        tx.commit()?;
        Ok(())
    }
}
