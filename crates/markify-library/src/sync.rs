//! Incremental sync from a [`LibrarySource`] into the store.
//!
//! Phases run in this order, each committing page by page so the UI (reading
//! through its own connection) sees data arrive and an interrupted sync loses
//! at most one page:
//!
//! 1. **Profile** (`/me`): who the owner is (owned playlists). A different
//!    account than last time wipes the store first.
//! 2. **Playlists** (`/me/playlists`): the whole list (a few pages). New,
//!    renamed and removed playlists, sidebar order, `snapshot_id`s.
//! 3. **Liked Songs** (`/me/tracks`) and 4. **Saved albums** (`/me/albums`):
//!    newest first, stopping at the first item already stored with the same
//!    `added_at`. If the local count then exceeds Spotify's `total`, items
//!    were removed somewhere below: a bisection over `added_at` boundaries
//!    finds them with ~log₂(n/50) requests per removed run instead of a full
//!    re-read. A full scan (resumable by offset) runs on first sync, when the
//!    counts can't be reconciled, and every `full_rescan_after` as a safety net.
//! 5. **Followed artists** (`/me/following?type=artist`): cursor pages, all of
//!    them (cheap); unfollows are what's missing at the end.
//! 6. **Recently played**: plays after the newest stored one. Kept locally
//!    beyond Spotify's 50, so Home and ranking have a longer memory.
//! 7. **Made for you** (optional source call).
//! 8. **Playlist items** (`/playlists/{id}/items`): only playlists whose
//!    `snapshot_id` differs from the one their stored items came from. Pages
//!    go to a staging table first, so a long playlist resumes mid-way.
//! 9. **Cleanup**: drop tracks, albums and artists nothing refers to any
//!    more, then bring the search index and ranking boosts up to date.

use crate::api;
use crate::db::{clear_state, get_meta, get_state, set_meta, set_state};
use crate::error::{Error, Result};
use crate::model::PlaylistKind;
use crate::queries::normalize_context;
use crate::search;
use crate::source::{LibrarySource, SourceError, SourceResult};
use crate::store::{self, classify_playlist};
use crate::time::{now_ms, parse_timestamp, Millis};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What to sync and how
#[derive(Clone, Debug)]
pub struct SyncOptions {
    /// Page size for `/me/*` endpoints (Spotify's maximum is 50)
    pub page_size: u32,
    /// Page size for playlist items (Spotify's maximum is 100)
    pub playlist_page_size: u32,
    pub liked_songs: bool,
    pub saved_albums: bool,
    pub playlists: bool,
    pub followed_artists: bool,
    pub recently_played: bool,
    pub made_for_you: bool,
    /// Re-read Liked Songs and saved albums in full when the last full read
    /// is older than this (catches anything incremental sync can't see)
    pub full_rescan_after: Option<Duration>,
    /// Re-read everything in full now
    pub force_full: bool,
    /// Retries for rate limits, 5xx and network errors
    pub max_retries: u32,
    /// Cap on a single wait (`Retry-After` can be long)
    pub max_retry_wait: Duration,
    /// Set to stop the sync at the next page. Progress so far is kept.
    pub cancel: Option<Arc<AtomicBool>>,
    /// Pretend it's this time (tests)
    pub now: Option<Millis>,
}

impl Default for SyncOptions {
    fn default() -> Self {
        SyncOptions {
            page_size: 50,
            playlist_page_size: 100,
            liked_songs: true,
            saved_albums: true,
            playlists: true,
            followed_artists: true,
            recently_played: true,
            made_for_you: true,
            full_rescan_after: Some(Duration::from_secs(7 * 24 * 3600)),
            force_full: false,
            max_retries: 5,
            max_retry_wait: Duration::from_secs(60),
            cancel: None,
            now: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SyncPhase {
    Profile,
    Playlists,
    LikedSongs,
    SavedAlbums,
    FollowedArtists,
    RecentlyPlayed,
    MadeForYou,
    PlaylistItems,
    Cleanup,
    Done,
}

/// Sent to the progress callback after every page
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncProgress {
    pub phase: SyncPhase,
    /// Items (or playlists, in `PlaylistItems`) done in this phase
    pub done: u64,
    /// When known
    pub total: Option<u64>,
    /// E.g. the playlist being fetched
    pub detail: Option<String>,
}

/// What a sync did
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub liked_added: u32,
    pub liked_removed: u32,
    pub albums_added: u32,
    pub albums_removed: u32,
    pub playlists_total: u32,
    /// Playlists whose items were (re)fetched
    pub playlists_fetched: u32,
    /// Playlists skipped because their snapshot hadn't changed
    pub playlists_unchanged: u32,
    pub playlists_removed: u32,
    pub artists_followed: u32,
    pub artists_unfollowed: u32,
    pub plays_added: u32,
    /// Phases that had to read everything
    pub full_scans: Vec<SyncPhase>,
    /// Source calls made (including retries)
    pub requests: u32,
    /// Things skipped without failing the sync (e.g. a playlist Spotify won't serve)
    pub warnings: Vec<String>,
    pub elapsed: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Saved {
    Tracks,
    Albums,
}

impl Saved {
    fn table(self) -> &'static str {
        match self {
            Saved::Tracks => "tracks",
            Saved::Albums => "albums",
        }
    }
    fn at(self) -> &'static str {
        match self {
            Saved::Tracks => "liked_at",
            Saved::Albums => "saved_at",
        }
    }
    fn rank(self) -> &'static str {
        match self {
            Saved::Tracks => "liked_rank",
            Saved::Albums => "saved_rank",
        }
    }
    fn gen(self) -> &'static str {
        match self {
            Saved::Tracks => "liked_gen",
            Saved::Albums => "saved_gen",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Saved::Tracks => "liked",
            Saved::Albums => "albums",
        }
    }
    fn phase(self) -> SyncPhase {
        match self {
            Saved::Tracks => SyncPhase::LikedSongs,
            Saved::Albums => SyncPhase::SavedAlbums,
        }
    }
}

enum Payload {
    Track(api::Track),
    Album(api::Album),
}

struct SavedItem {
    uri: String,
    at: Millis,
    /// Index in Spotify's list
    pos: u32,
    payload: Payload,
}

struct SavedPage {
    items: Vec<SavedItem>,
    total: u32,
    /// Items in the response, including unusable ones (null tracks)
    raw_len: u32,
}

/// A full scan in progress (for resuming)
#[derive(Serialize, Deserialize)]
struct ScanState {
    gen: i64,
    next_offset: u32,
    last_uri: Option<String>,
    skipped: u32,
}

#[derive(Serialize, Deserialize)]
struct ArtistScan {
    gen: i64,
    after: Option<String>,
    rank: u32,
}

#[derive(Serialize, Deserialize)]
struct StageState {
    snapshot: String,
    next_offset: u32,
}

/// `remote[0..r)` are exactly the remote items newer than `t`
#[derive(Clone, Copy, Debug)]
struct Boundary {
    r: u32,
    t: Millis,
}

/// Above this many new items, incremental sync gives way to a (resumable) full scan
const INCREMENTAL_LIMIT: usize = 1000;
/// Plays kept locally
const MAX_PLAYS: i64 = 20_000;

pub(crate) struct Syncer<'a> {
    c: &'a Connection,
    src: &'a dyn LibrarySource,
    opts: &'a SyncOptions,
    progress: &'a mut dyn FnMut(&SyncProgress),
    pub report: SyncReport,
    now: Millis,
    me: String,
}

impl<'a> Syncer<'a> {
    pub(crate) fn new(
        c: &'a Connection,
        src: &'a dyn LibrarySource,
        opts: &'a SyncOptions,
        progress: &'a mut dyn FnMut(&SyncProgress),
    ) -> Self {
        Syncer {
            c,
            src,
            opts,
            progress,
            report: SyncReport::default(),
            now: opts.now.unwrap_or_else(now_ms),
            me: String::new(),
        }
    }

    pub(crate) fn run(&mut self) -> Result<()> {
        let start = Instant::now();
        self.profile()?;
        if self.opts.playlists {
            self.playlists()?;
            self.index()?;
        }
        if self.opts.liked_songs {
            self.saved(Saved::Tracks)?;
            self.index()?;
        }
        if self.opts.saved_albums {
            self.saved(Saved::Albums)?;
            self.complete_albums()?;
            self.index()?;
        }
        if self.opts.followed_artists {
            self.followed_artists()?;
            self.index()?;
        }
        if self.opts.recently_played {
            self.recently_played()?;
        }
        if self.opts.made_for_you {
            self.made_for_you()?;
        }
        if self.opts.playlists {
            self.playlist_items()?;
        }
        self.cleanup()?;
        self.index()?;
        set_meta(self.c, "last_sync_at", &self.now.to_string())?;
        // Fold the write-ahead log back into the database while nothing's waiting on it
        let _: (i64, i64, i64) = self
            .c
            .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        self.report.elapsed = start.elapsed();
        self.emit(SyncPhase::Done, 1, Some(1), None);
        Ok(())
    }

    // ---- Plumbing -------------------------------------------------------

    fn emit(&mut self, phase: SyncPhase, done: u64, total: Option<u64>, detail: Option<String>) {
        (self.progress)(&SyncProgress {
            phase,
            done,
            total,
            detail,
        });
    }

    fn check_cancel(&self) -> Result<()> {
        match &self.opts.cancel {
            Some(flag) if flag.load(Ordering::Relaxed) => Err(Error::Cancelled),
            _ => Ok(()),
        }
    }

    fn sleep(&self, d: Duration) -> Result<()> {
        let end = Instant::now() + d;
        loop {
            self.check_cancel()?;
            let now = Instant::now();
            if now >= end {
                return Ok(());
            }
            std::thread::sleep((end - now).min(Duration::from_millis(100)));
        }
    }

    /// A source call with retries for transient failures
    fn call<T>(
        &mut self,
        what: &str,
        mut f: impl FnMut(&dyn LibrarySource) -> SourceResult<T>,
    ) -> Result<T> {
        let mut attempt = 0u32;
        loop {
            self.check_cancel()?;
            self.report.requests += 1;
            match f(self.src) {
                Ok(v) => return Ok(v),
                Err(e) if e.is_transient() && attempt < self.opts.max_retries => {
                    let wait = match &e {
                        SourceError::RateLimited { retry_after } => *retry_after,
                        _ => Duration::from_millis(500u64 << attempt.min(6)),
                    }
                    .min(self.opts.max_retry_wait);
                    log::warn!("library sync: {what}: {e}; retrying in {wait:?}");
                    attempt += 1;
                    self.sleep(wait)?;
                }
                Err(error) => {
                    return Err(Error::Source {
                        what: what.to_string(),
                        error,
                    })
                }
            }
        }
    }

    fn next_gen(&self) -> Result<i64> {
        let gen = get_meta(self.c, "gen")?
            .and_then(|g| g.parse::<i64>().ok())
            .unwrap_or(0)
            + 1;
        set_meta(self.c, "gen", &gen.to_string())?;
        Ok(gen)
    }

    fn index(&mut self) -> Result<()> {
        let tx = self.c.unchecked_transaction()?;
        search::reindex(&tx)?;
        search::recompute_boosts(&tx, self.now)?;
        tx.commit()?;
        Ok(())
    }

    // ---- Profile --------------------------------------------------------

    fn profile(&mut self) -> Result<()> {
        self.emit(SyncPhase::Profile, 0, None, None);
        let me = self.call("/me", |s| s.me())?;
        let previous = get_meta(self.c, "owner_id")?;
        let tx = self.c.unchecked_transaction()?;
        if previous.as_deref().is_some_and(|p| p != me.id) {
            log::warn!("library sync: account changed, starting the library over");
            wipe(&tx)?;
        }
        set_meta(&tx, "owner_id", &me.id)?;
        set_meta(
            &tx,
            "owner_name",
            me.display_name.as_deref().unwrap_or(&me.id),
        )?;
        tx.commit()?;
        self.me = me.id;
        Ok(())
    }

    // ---- Playlists (the list) -------------------------------------------

    fn playlists(&mut self) -> Result<()> {
        let ps = self.opts.page_size;
        let mut all: Vec<api::SimplifiedPlaylist> = Vec::new();
        let mut offset = 0;
        loop {
            let page = self.call("/me/playlists", |s| s.playlists(offset, ps))?;
            let n = page.items.len() as u32;
            all.extend(page.items);
            offset += n;
            self.emit(
                SyncPhase::Playlists,
                offset as u64,
                Some(page.total as u64),
                None,
            );
            if n == 0 || offset >= page.total {
                break;
            }
        }
        let gen = self.next_gen()?;
        let tx = self.c.unchecked_transaction()?;
        let mut seen = HashSet::new();
        let mut rank = 0i64;
        for p in &all {
            if p.id.is_empty() || !seen.insert(p.id.clone()) {
                continue;
            }
            let kind = classify_playlist(p, &self.me);
            let id = store::upsert_playlist(&tx, p, kind, self.now)?;
            tx.prepare_cached(
                "UPDATE playlists SET library_rank = ?2, library_gen = ?3,
                    kind = CASE WHEN mfy_gen IS NOT NULL THEN 2 ELSE kind END
                 WHERE id = ?1",
            )?
            .execute((id, rank, gen))?;
            rank += 1;
        }
        let removed: Vec<i64> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM playlists WHERE library_rank IS NOT NULL AND (library_gen IS NULL OR library_gen != ?1)",
            )?;
            let rows = stmt.query_map([gen], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for id in &removed {
            tx.execute(
                "UPDATE playlists SET library_rank = NULL, library_gen = NULL WHERE id = ?1",
                [id],
            )?;
        }
        if get_meta(&tx, "baseline.playlists")?.is_none() {
            set_meta(&tx, "baseline.playlists", &self.now.to_string())?;
        }
        tx.commit()?;
        self.report.playlists_total = rank as u32;
        self.report.playlists_removed += removed.len() as u32;
        Ok(())
    }

    // ---- Liked Songs and saved albums ----------------------------------

    fn fetch_saved(&mut self, kind: Saved, offset: u32, limit: u32) -> Result<SavedPage> {
        match kind {
            Saved::Tracks => {
                let page = self.call("/me/tracks", |s| s.saved_tracks(offset, limit))?;
                let raw_len = page.items.len() as u32;
                let items = page
                    .items
                    .into_iter()
                    .enumerate()
                    .filter_map(|(j, st)| {
                        let at = parse_timestamp(&st.added_at)?;
                        let t = st.track.filter(|t| t.is_music())?;
                        Some(SavedItem {
                            uri: t.uri.clone().unwrap_or_default(),
                            at,
                            pos: offset + j as u32,
                            payload: Payload::Track(t),
                        })
                    })
                    .collect();
                Ok(SavedPage {
                    items,
                    total: page.total,
                    raw_len,
                })
            }
            Saved::Albums => {
                let page = self.call("/me/albums", |s| s.saved_albums(offset, limit))?;
                let raw_len = page.items.len() as u32;
                let items = page
                    .items
                    .into_iter()
                    .enumerate()
                    .filter_map(|(j, sa)| {
                        let at = parse_timestamp(&sa.added_at)?;
                        let al = sa
                            .album
                            .filter(|a| a.uri.as_deref().is_some_and(|u| !u.is_empty()))?;
                        Some(SavedItem {
                            uri: al.uri.clone().unwrap_or_default(),
                            at,
                            pos: offset + j as u32,
                            payload: Payload::Album(al),
                        })
                    })
                    .collect();
                Ok(SavedPage {
                    items,
                    total: page.total,
                    raw_len,
                })
            }
        }
    }

    /// Store one saved item. Returns true when it wasn't saved before.
    fn store_saved(
        &self,
        c: &Connection,
        kind: Saved,
        item: &SavedItem,
        rank: i64,
        gen: Option<i64>,
    ) -> Result<bool> {
        let id = match &item.payload {
            Payload::Track(t) => store::upsert_track(c, t, None)?,
            Payload::Album(al) => {
                let id = store::upsert_album(c, al)?;
                if let Some(id) = id {
                    let tracks = al.tracks.as_ref();
                    for t in tracks.map(|p| p.items.as_slice()).unwrap_or_default() {
                        store::upsert_track(c, t, Some((id, &al.name)))?;
                    }
                    let complete = tracks.is_some_and(|p| p.items.len() as u32 >= p.total);
                    c.prepare_cached("UPDATE albums SET tracks_complete = ?2 WHERE id = ?1 AND tracks_complete = 0")?
                        .execute((id, complete))?;
                }
                id
            }
        };
        let Some(id) = id else { return Ok(false) };
        let (table, at_col, rank_col, gen_col) = (kind.table(), kind.at(), kind.rank(), kind.gen());
        let was: Option<Millis> = c
            .prepare_cached(&format!("SELECT {at_col} FROM {table} WHERE id = ?1"))?
            .query_row([id], |r| r.get(0))?;
        c.prepare_cached(&format!(
            "UPDATE {table} SET {at_col} = ?2, {rank_col} = ?3, {gen_col} = COALESCE(?4, {gen_col}) WHERE id = ?1"
        ))?
        .execute((id, item.at, rank, gen))?;
        Ok(was.is_none())
    }

    fn unsave(&self, c: &Connection, kind: Saved, uri: &str) -> Result<usize> {
        let (table, at_col, rank_col, gen_col) = (kind.table(), kind.at(), kind.rank(), kind.gen());
        Ok(c.prepare_cached(&format!(
            "UPDATE {table} SET {at_col} = NULL, {rank_col} = NULL, {gen_col} = NULL WHERE uri = ?1 AND {at_col} IS NOT NULL"
        ))?
        .execute([uri])?)
    }

    fn local_count(&self, kind: Saved) -> Result<u32> {
        Ok(self.c.query_row(
            &format!(
                "SELECT COUNT(*) FROM {} WHERE {} IS NOT NULL",
                kind.table(),
                kind.at()
            ),
            [],
            |r| r.get(0),
        )?)
    }

    /// Local saved items newer than `t`
    fn newer(&self, kind: Saved, t: Millis) -> Result<u32> {
        let at = kind.at();
        Ok(self.c.query_row(
            &format!(
                "SELECT COUNT(*) FROM {} WHERE {at} IS NOT NULL AND {at} > ?1",
                kind.table()
            ),
            [t],
            |r| r.get(0),
        )?)
    }

    fn is_known(&self, kind: Saved, item: &SavedItem) -> Result<bool> {
        Ok(self
            .c
            .prepare_cached(&format!(
                "SELECT 1 FROM {} WHERE uri = ?1 AND {} = ?2",
                kind.table(),
                kind.at()
            ))?
            .exists((&item.uri, item.at))?)
    }

    fn count_added(&mut self, kind: Saved, n: u32) {
        match kind {
            Saved::Tracks => self.report.liked_added += n,
            Saved::Albums => self.report.albums_added += n,
        }
    }

    fn count_removed(&mut self, kind: Saved, n: u32) {
        match kind {
            Saved::Tracks => self.report.liked_removed += n,
            Saved::Albums => self.report.albums_removed += n,
        }
    }

    fn saved(&mut self, kind: Saved) -> Result<()> {
        let scan_key = format!("{}.scan", kind.key());
        let last_full: Option<Millis> =
            get_meta(self.c, &format!("{}.last_full_scan", kind.key()))?
                .and_then(|v| v.parse().ok());
        let stale = self
            .opts
            .full_rescan_after
            .is_some_and(|d| last_full.is_none_or(|t| self.now - t > d.as_millis() as i64));
        if self.opts.force_full
            || stale
            || self.local_count(kind)? == 0
            || get_state::<ScanState>(self.c, &scan_key)?.is_some()
        {
            return self.full_scan(kind);
        }

        // Newest first, until the first item we already have
        let ps = self.opts.page_size;
        let mut new: Vec<SavedItem> = Vec::new();
        let mut offset = 0;
        let total;
        loop {
            let page = self.fetch_saved(kind, offset, ps)?;
            let mut reached_known = false;
            for item in page.items {
                if self.is_known(kind, &item)? {
                    reached_known = true;
                    break;
                }
                new.push(item);
            }
            self.emit(kind.phase(), new.len() as u64, None, None);
            offset += page.raw_len;
            if reached_known || page.raw_len == 0 || offset >= page.total {
                total = page.total;
                break;
            }
            if new.len() > INCREMENTAL_LIMIT {
                return self.full_scan(kind);
            }
        }
        if !new.is_empty() {
            let tx = self.c.unchecked_transaction()?;
            let min_rank: i64 = tx.query_row(
                &format!(
                    "SELECT COALESCE(MIN({}), 0) FROM {} WHERE {} IS NOT NULL",
                    kind.rank(),
                    kind.table(),
                    kind.at()
                ),
                [],
                |r| r.get(0),
            )?;
            let n = new.len() as i64;
            let mut added = 0;
            for (i, item) in new.iter().enumerate() {
                if self.store_saved(&tx, kind, item, min_rank - n + i as i64, None)? {
                    added += 1;
                }
            }
            tx.commit()?;
            self.count_added(kind, added);
        }
        let skipped: u32 = get_meta(self.c, &format!("{}.skipped", kind.key()))?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let total = total.saturating_sub(skipped);
        if self.local_count(kind)? > total {
            self.reconcile(kind, total)?;
        }
        let local = self.local_count(kind)?;
        if local != total {
            log::info!(
                "library sync: {} has {local} locally, Spotify says {total}: full scan",
                kind.key()
            );
            return self.full_scan(kind);
        }
        Ok(())
    }

    /// Read the whole collection, oldest offsets last. Resumable: progress is
    /// saved after every page, and a resumed scan re-finds its place by the
    /// last item it stored (or starts over if the list moved too much).
    fn full_scan(&mut self, kind: Saved) -> Result<()> {
        let key = format!("{}.scan", kind.key());
        let ps = self.opts.page_size;
        let mut st = match get_state::<ScanState>(self.c, &key)? {
            Some(st) => st,
            None => ScanState {
                gen: self.next_gen()?,
                next_offset: 0,
                last_uri: None,
                skipped: 0,
            },
        };
        self.report.full_scans.push(kind.phase());
        let mut offset = st.next_offset;
        if offset > 0 {
            let back = offset.saturating_sub(ps);
            let page = self.fetch_saved(kind, back, ps)?;
            let found = st
                .last_uri
                .as_ref()
                .and_then(|u| page.items.iter().find(|it| &it.uri == u));
            match found {
                Some(it) => offset = it.pos + 1,
                None => {
                    log::info!(
                        "library sync: {} moved while paused; scanning from the top",
                        kind.key()
                    );
                    offset = 0;
                    st.skipped = 0;
                }
            }
        }
        let mut total;
        loop {
            let page = self.fetch_saved(kind, offset, ps)?;
            total = page.total;
            let tx = self.c.unchecked_transaction()?;
            let mut added = 0;
            for item in &page.items {
                if self.store_saved(&tx, kind, item, item.pos as i64, Some(st.gen))? {
                    added += 1;
                }
            }
            st.skipped += page.raw_len - page.items.len() as u32;
            offset += page.raw_len;
            st.next_offset = offset;
            if let Some(last) = page.items.last() {
                st.last_uri = Some(last.uri.clone());
            }
            set_state(&tx, &key, &st)?;
            tx.commit()?;
            self.count_added(kind, added);
            self.emit(kind.phase(), offset as u64, Some(total as u64), None);
            if page.raw_len == 0 || offset >= page.total {
                break;
            }
        }
        let tx = self.c.unchecked_transaction()?;
        let (table, at_col, rank_col, gen_col) = (kind.table(), kind.at(), kind.rank(), kind.gen());
        let seen: u32 = tx.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE {at_col} IS NOT NULL AND {gen_col} = ?1"),
            [st.gen],
            |r| r.get(0),
        )?;
        if seen + st.skipped >= total {
            let removed = tx.execute(
                &format!(
                    "UPDATE {table} SET {at_col} = NULL, {rank_col} = NULL, {gen_col} = NULL
                     WHERE {at_col} IS NOT NULL AND ({gen_col} IS NULL OR {gen_col} != ?1)"
                ),
                [st.gen],
            )?;
            self.count_removed(kind, removed as u32);
        } else {
            // The list changed under us; removing what we didn't see could drop real items
            self.report.warnings.push(format!(
                "{}: saw {seen} of {total} during a full read; kept the rest",
                kind.key()
            ));
        }
        clear_state(&tx, &key)?;
        set_meta(
            &tx,
            &format!("{}.last_full_scan", kind.key()),
            &self.now.to_string(),
        )?;
        // Items Spotify counts but we can't store (`"track": null`), so counts still compare
        set_meta(
            &tx,
            &format!("{}.skipped", kind.key()),
            &st.skipped.to_string(),
        )?;
        tx.commit()?;
        // A resumed read keeps what it stored before the pause, including items
        // removed since; find those the cheap way
        let expected = total.saturating_sub(st.skipped);
        if self.local_count(kind)? > expected {
            self.reconcile(kind, expected)?;
        }
        let local = self.local_count(kind)?;
        if local != expected {
            self.report.warnings.push(format!(
                "{}: {local} stored after a full read, Spotify says {expected}",
                kind.key()
            ));
        }
        Ok(())
    }

    /// Find removed items without reading everything. With `D(t)` = local
    /// items newer than `t` minus remote items newer than `t` (= removals
    /// newer than `t`), bisect the remote list: probe a page in the middle,
    /// take a point where `added_at` strictly drops as an exact boundary, and
    /// only descend into halves whose `D` grows. Small ranges are compared
    /// item by item.
    fn reconcile(&mut self, kind: Saved, total: u32) -> Result<()> {
        let ps = self.opts.page_size.max(1);
        // Never spend more than a full read would; if bisecting each removal
        // (~log2(pages) probes plus a leaf) is likely to cost more, don't start
        let pages = total.div_ceil(ps).max(1);
        let removed = self.local_count(kind)?.saturating_sub(total);
        let per_removal = pages.ilog2() + 2;
        if removed.saturating_mul(per_removal) > pages {
            return Ok(());
        }
        let budget = pages;
        let start = self.report.requests;
        let mut stack = vec![(
            Boundary {
                r: 0,
                t: Millis::MAX,
            },
            Boundary {
                r: total,
                t: Millis::MIN,
            },
        )];
        while let Some((a, b)) = stack.pop() {
            if self.report.requests - start > budget {
                log::info!("library sync: {} reconcile over budget", kind.key());
                return Ok(());
            }
            let da = self.newer(kind, a.t)? as i64 - a.r as i64;
            let db = self.newer(kind, b.t)? as i64 - b.r as i64;
            if db <= da {
                continue;
            }
            if b.r - a.r <= 2 * ps {
                self.reconcile_leaf(kind, a, b)?;
                continue;
            }
            let mid = a.r + (b.r - a.r) / 2;
            let page = self.fetch_saved(kind, mid, ps)?;
            let mut split = None;
            for w in page.items.windows(2) {
                if w[1].at < w[0].at {
                    if w[1].pos > a.r && w[1].pos < b.r {
                        split = Some(Boundary {
                            r: w[1].pos,
                            t: w[1].at,
                        });
                    }
                    break;
                }
            }
            match split {
                Some(m) => {
                    stack.push((m, b));
                    stack.push((a, m));
                }
                None => self.reconcile_leaf(kind, a, b)?,
            }
        }
        Ok(())
    }

    fn reconcile_leaf(&mut self, kind: Saved, a: Boundary, b: Boundary) -> Result<()> {
        let ps = self.opts.page_size;
        let mut remote: Vec<SavedItem> = Vec::new();
        let mut off = a.r;
        while off < b.r {
            let page = self.fetch_saved(kind, off, ps.min(b.r - off))?;
            if page.raw_len == 0 {
                break;
            }
            remote.extend(page.items.into_iter().filter(|it| it.pos < b.r));
            off += page.raw_len;
        }
        if remote.iter().any(|it| it.at <= b.t || it.at > a.t) {
            log::info!("library sync: {} changed during reconcile", kind.key());
            return Ok(());
        }
        let local: Vec<String> = {
            let at = kind.at();
            let mut stmt = self.c.prepare(&format!(
                "SELECT uri FROM {} WHERE {at} IS NOT NULL AND {at} > ?1 AND {at} <= ?2",
                kind.table()
            ))?;
            let rows = stmt.query_map((b.t, a.t), |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let remote_uris: HashSet<&str> = remote.iter().map(|it| it.uri.as_str()).collect();
        let tx = self.c.unchecked_transaction()?;
        let mut removed = 0;
        for uri in local.iter().filter(|u| !remote_uris.contains(u.as_str())) {
            removed += self.unsave(&tx, kind, uri)? as u32;
        }
        let mut added = 0;
        for item in &remote {
            if self.store_saved(&tx, kind, item, item.pos as i64, None)? {
                added += 1;
            }
        }
        tx.commit()?;
        self.count_removed(kind, removed);
        self.count_added(kind, added);
        Ok(())
    }

    /// Saved albums longer than the first page of tracks get the rest here
    fn complete_albums(&mut self) -> Result<()> {
        let todo: Vec<(i64, String, String)> = {
            let mut stmt = self
                .c
                .prepare("SELECT id, uri, name FROM albums WHERE saved_at IS NOT NULL AND tracks_complete = 0")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let ps = self.opts.page_size;
        for (id, uri, name) in todo {
            let spotify_id = uri.rsplit(':').next().unwrap_or_default().to_string();
            let mut offset = 0;
            let mut tracks = Vec::new();
            loop {
                let page = match self.call("/albums/{id}/tracks", |s| {
                    s.album_tracks(&spotify_id, offset, ps)
                }) {
                    Ok(p) => p,
                    Err(Error::Source {
                        error: SourceError::NotFound | SourceError::Unsupported,
                        ..
                    }) => break,
                    Err(e) => return Err(e),
                };
                let n = page.items.len() as u32;
                tracks.extend(page.items);
                offset += n;
                if n == 0 || offset >= page.total {
                    break;
                }
            }
            let tx = self.c.unchecked_transaction()?;
            for t in &tracks {
                store::upsert_track(&tx, t, Some((id, &name)))?;
            }
            tx.execute("UPDATE albums SET tracks_complete = 1 WHERE id = ?1", [id])?;
            tx.commit()?;
        }
        Ok(())
    }

    // ---- Followed artists ------------------------------------------------

    fn followed_artists(&mut self) -> Result<()> {
        let key = "artists.scan";
        let ps = self.opts.page_size;
        let mut st = match get_state::<ArtistScan>(self.c, key)? {
            Some(st) => st,
            None => ArtistScan {
                gen: self.next_gen()?,
                after: None,
                rank: 0,
            },
        };
        let mut total = None;
        loop {
            let after = st.after.clone();
            let page = self.call("/me/following", |s| {
                s.followed_artists(after.as_deref(), ps)
            })?;
            total = page.total.or(total);
            let tx = self.c.unchecked_transaction()?;
            let mut followed = 0;
            for a in &page.items {
                let Some(id) = store::upsert_artist(&tx, a)? else {
                    continue;
                };
                let was: bool = tx.query_row(
                    "SELECT followed_rank IS NOT NULL FROM artists WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )?;
                tx.prepare_cached(
                    "UPDATE artists SET followed_rank = ?2, followed_gen = ?3,
                        followed_seen_at = COALESCE(followed_seen_at, ?4) WHERE id = ?1",
                )?
                .execute((id, st.rank, st.gen, self.now))?;
                st.rank += 1;
                if !was {
                    followed += 1;
                }
            }
            let next_after = page.cursors.as_ref().and_then(|c| c.after.clone());
            let done = page.items.is_empty() || page.next.is_none() || next_after.is_none();
            st.after = next_after;
            set_state(&tx, key, &st)?;
            tx.commit()?;
            self.report.artists_followed += followed;
            self.emit(
                SyncPhase::FollowedArtists,
                st.rank as u64,
                total.map(u64::from),
                None,
            );
            if done {
                break;
            }
        }
        let tx = self.c.unchecked_transaction()?;
        let seen: u32 = tx.query_row(
            "SELECT COUNT(*) FROM artists WHERE followed_rank IS NOT NULL AND followed_gen = ?1",
            [st.gen],
            |r| r.get(0),
        )?;
        if total.is_none_or(|t| seen >= t) {
            let n = tx.execute(
                "UPDATE artists SET followed_rank = NULL, followed_gen = NULL, followed_seen_at = NULL
                 WHERE followed_rank IS NOT NULL AND (followed_gen IS NULL OR followed_gen != ?1)",
                [st.gen],
            )?;
            self.report.artists_unfollowed += n as u32;
        }
        if get_meta(&tx, "baseline.artists")?.is_none() {
            set_meta(&tx, "baseline.artists", &self.now.to_string())?;
        }
        clear_state(&tx, key)?;
        tx.commit()?;
        Ok(())
    }

    // ---- Recently played ---------------------------------------------------

    fn recently_played(&mut self) -> Result<()> {
        for _ in 0..10 {
            let after: Option<Millis> = self.c.query_row(
                "SELECT MAX(played_at) FROM plays WHERE source = 'spotify'",
                [],
                |r| r.get(0),
            )?;
            let page = self.call("/me/player/recently-played", |s| {
                s.recently_played(after, 50)
            })?;
            let tx = self.c.unchecked_transaction()?;
            let mut added = 0;
            for h in &page.items {
                let (Some(t), Some(at)) = (&h.track, parse_timestamp(&h.played_at)) else {
                    continue;
                };
                if after.is_some_and(|a| at <= a) {
                    continue;
                }
                let Some(track_id) = store::upsert_track(&tx, t, None)? else {
                    continue;
                };
                // A play the app already recorded itself
                tx.prepare_cached(
                    "DELETE FROM plays WHERE source = 'local' AND track_id = ?1 AND played_at BETWEEN ?2 - 900000 AND ?2 + 900000",
                )?
                .execute((track_id, at))?;
                let ctx = h.context.as_ref().filter(|c| !c.uri.is_empty());
                added += tx
                    .prepare_cached(
                        "INSERT OR IGNORE INTO plays(played_at, track_id, context_uri, context_type, source)
                         VALUES (?1, ?2, ?3, ?4, 'spotify')",
                    )?
                    .execute((at, track_id, ctx.map(|c| normalize_context(&c.uri)), ctx.map(|c| c.kind.clone())))?
                    as u32;
            }
            tx.execute(
                "DELETE FROM plays WHERE played_at < (SELECT played_at FROM plays ORDER BY played_at DESC LIMIT 1 OFFSET ?1)",
                [MAX_PLAYS - 1],
            )?;
            tx.commit()?;
            self.report.plays_added += added;
            self.emit(
                SyncPhase::RecentlyPlayed,
                self.report.plays_added as u64,
                None,
                None,
            );
            if added == 0 || page.items.len() < 50 {
                break;
            }
        }
        Ok(())
    }

    // ---- Made for you ------------------------------------------------------

    fn made_for_you(&mut self) -> Result<()> {
        let list = match self.call("made for you", |s| s.made_for_you()) {
            Ok(list) => list,
            Err(Error::Source {
                error: SourceError::Unsupported,
                ..
            }) => {
                self.report.requests -= 1;
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let gen = self.next_gen()?;
        let tx = self.c.unchecked_transaction()?;
        for p in list.iter().filter(|p| !p.id.is_empty()) {
            let id = store::upsert_playlist(&tx, p, PlaylistKind::Personalized, self.now)?;
            tx.execute("UPDATE playlists SET mfy_gen = ?2 WHERE id = ?1", (id, gen))?;
        }
        tx.execute(
            "UPDATE playlists SET mfy_gen = NULL WHERE mfy_gen IS NOT NULL AND mfy_gen != ?1",
            [gen],
        )?;
        tx.commit()?;
        self.emit(
            SyncPhase::MadeForYou,
            list.len() as u64,
            Some(list.len() as u64),
            None,
        );
        Ok(())
    }

    // ---- Playlist items ------------------------------------------------------

    fn playlist_items(&mut self) -> Result<()> {
        type Target = (i64, String, String, String, bool);
        let targets: Vec<Target> = {
            let mut stmt = self.c.prepare(
                "SELECT id, spotify_id, snapshot_id, name, items_snapshot_id IS NULL FROM playlists
                 WHERE (library_rank IS NOT NULL OR mfy_gen IS NOT NULL)
                   AND (items_snapshot_id IS NULL OR items_snapshot_id != snapshot_id)
                 ORDER BY library_rank IS NULL, library_rank",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let active: u32 = self.c.query_row(
            "SELECT COUNT(*) FROM playlists WHERE library_rank IS NOT NULL OR mfy_gen IS NOT NULL",
            [],
            |r| r.get(0),
        )?;
        self.report.playlists_unchanged = active - targets.len() as u32;
        let n = targets.len() as u64;
        for (i, (id, spotify_id, snapshot, name, first)) in targets.into_iter().enumerate() {
            self.emit(
                SyncPhase::PlaylistItems,
                i as u64,
                Some(n),
                Some(name.clone()),
            );
            self.playlist(id, &spotify_id, &snapshot, &name, first)?;
            if i % 25 == 24 {
                self.index()?;
            }
        }
        self.emit(SyncPhase::PlaylistItems, n, Some(n), None);
        Ok(())
    }

    fn playlist(
        &mut self,
        id: i64,
        spotify_id: &str,
        snapshot: &str,
        name: &str,
        first: bool,
    ) -> Result<()> {
        let key = format!("pl.{id}");
        let pps = self.opts.playlist_page_size;
        let mut offset = match get_state::<StageState>(self.c, &key)? {
            Some(s) if s.snapshot == snapshot => s.next_offset,
            _ => {
                self.c.execute(
                    "DELETE FROM playlist_items_staging WHERE playlist_id = ?1",
                    [id],
                )?;
                0
            }
        };
        let mut total;
        loop {
            let page = match self.call("/playlists/{id}/items", |s| {
                s.playlist_items(spotify_id, offset, pps)
            }) {
                Ok(p) => p,
                Err(Error::Source {
                    error: error @ (SourceError::NotFound | SourceError::Forbidden),
                    ..
                }) => {
                    // Spotify won't serve this one (e.g. some of its own mixes). Don't retry until it changes.
                    self.report
                        .warnings
                        .push(format!("playlist \"{name}\": {error}"));
                    let tx = self.c.unchecked_transaction()?;
                    tx.execute(
                        "UPDATE playlists SET items_snapshot_id = ?2, items_error = ?3 WHERE id = ?1",
                        (id, snapshot, error.to_string()),
                    )?;
                    tx.execute(
                        "DELETE FROM playlist_items_staging WHERE playlist_id = ?1",
                        [id],
                    )?;
                    clear_state(&tx, &key)?;
                    tx.commit()?;
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            total = page.total;
            let n = page.items.len() as u32;
            let tx = self.c.unchecked_transaction()?;
            for (j, item) in page.items.iter().enumerate() {
                let Some(t) = item.content() else { continue };
                let Some(track_id) = store::upsert_track(&tx, t, None)? else {
                    continue;
                };
                tx.prepare_cached(
                    "INSERT OR REPLACE INTO playlist_items_staging(playlist_id, position, track_id, added_at, added_by)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?
                .execute((
                    id,
                    offset + j as u32,
                    track_id,
                    item.added_at.as_deref().and_then(parse_timestamp),
                    item.added_by.as_ref().map(|u| u.id.clone()).filter(|s| !s.is_empty()),
                ))?;
            }
            offset += n;
            set_state(
                &tx,
                &key,
                &StageState {
                    snapshot: snapshot.to_string(),
                    next_offset: offset,
                },
            )?;
            tx.commit()?;
            if n == 0 || offset >= page.total {
                break;
            }
        }
        let tx = self.c.unchecked_transaction()?;
        tx.execute("DELETE FROM playlist_items WHERE playlist_id = ?1", [id])?;
        tx.execute(
            "INSERT INTO playlist_items(playlist_id, position, track_id, added_at, added_by)
             SELECT playlist_id, position, track_id, added_at, added_by FROM playlist_items_staging WHERE playlist_id = ?1",
            [id],
        )?;
        tx.execute(
            "DELETE FROM playlist_items_staging WHERE playlist_id = ?1",
            [id],
        )?;
        let newest: Option<Millis> = tx.query_row(
            "SELECT MAX(added_at) FROM playlist_items WHERE playlist_id = ?1",
            [id],
            |r| r.get(0),
        )?;
        let modified = if first {
            newest
        } else {
            Some(newest.unwrap_or(self.now).max(self.now))
        };
        tx.execute(
            "UPDATE playlists SET items_snapshot_id = ?2, items_error = NULL, modified_at = ?3, total_tracks = ?4 WHERE id = ?1",
            (id, snapshot, modified, total),
        )?;
        clear_state(&tx, &key)?;
        tx.commit()?;
        self.report.playlists_fetched += 1;
        Ok(())
    }

    // ---- Cleanup -------------------------------------------------------------

    fn cleanup(&mut self) -> Result<()> {
        self.emit(SyncPhase::Cleanup, 0, None, None);
        let tx = self.c.unchecked_transaction()?;
        gc(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

/// Drop everything nothing refers to any more
pub(crate) fn gc(c: &Connection) -> Result<()> {
    c.execute_batch(
        "DELETE FROM playlists WHERE library_rank IS NULL AND mfy_gen IS NULL;
         DELETE FROM tracks WHERE liked_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM playlist_items pi WHERE pi.track_id = tracks.id)
            AND NOT EXISTS (SELECT 1 FROM playlist_items_staging s WHERE s.track_id = tracks.id)
            AND NOT EXISTS (SELECT 1 FROM plays p WHERE p.track_id = tracks.id)
            AND NOT EXISTS (SELECT 1 FROM albums a WHERE a.id = tracks.album_id AND a.saved_at IS NOT NULL);
         DELETE FROM albums WHERE saved_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM tracks t WHERE t.album_id = albums.id);
         DELETE FROM artists WHERE followed_rank IS NULL
            AND NOT EXISTS (SELECT 1 FROM track_artists ta WHERE ta.artist_id = artists.id)
            AND NOT EXISTS (SELECT 1 FROM album_artists aa WHERE aa.artist_id = artists.id);
         DELETE FROM sync_state WHERE key LIKE 'pl.%'
            AND CAST(substr(key, 4) AS INTEGER) NOT IN (SELECT id FROM playlists);",
    )?;
    search::drop_orphans(c)?;
    Ok(())
}

/// Forget the whole library (another account signed in)
pub(crate) fn wipe(c: &Connection) -> Result<()> {
    c.execute_batch(
        "DELETE FROM plays;
         DELETE FROM playlist_items;
         DELETE FROM playlist_items_staging;
         DELETE FROM playlists;
         DELETE FROM track_artists;
         DELETE FROM album_artists;
         DELETE FROM tracks;
         DELETE FROM albums;
         DELETE FROM artists;
         DELETE FROM sync_state;
         DELETE FROM meta;
         DELETE FROM search_dirty;
         DELETE FROM search_docs;
         DELETE FROM search_terms;",
    )?;
    Ok(())
}

/// When the app plays something itself, record it right away (Spotify's own
/// history catches up at the next sync, and replaces this entry)
pub(crate) fn record_play(
    c: &Connection,
    track_uri: &str,
    at: Millis,
    context_uri: Option<&str>,
) -> Result<bool> {
    let id: Option<i64> = c
        .query_row("SELECT id FROM tracks WHERE uri = ?1", [track_uri], |r| {
            r.get(0)
        })
        .optional()?;
    let Some(id) = id else { return Ok(false) };
    let tx = c.unchecked_transaction()?;
    let ctx = context_uri.map(normalize_context);
    let kind = ctx
        .as_deref()
        .and_then(|u| u.split(':').nth(1))
        .map(str::to_string);
    let n = tx.execute(
        "INSERT OR IGNORE INTO plays(played_at, track_id, context_uri, context_type, source) VALUES (?1, ?2, ?3, ?4, 'local')",
        (at, id, &ctx, kind),
    )?;
    search::refresh_boosts_for_play(&tx, at, id, ctx.as_deref())?;
    tx.commit()?;
    Ok(n > 0)
}
