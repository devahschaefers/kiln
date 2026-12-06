//! Incremental sync from a [`TypedLibrarySource`] into the store.
//!
//! Phases run in this order, each committing page by page so the UI (reading
//! through its own connection) sees data arrive and an interrupted sync loses
//! at most one page:
//!
//! 1. **Profile**: who the owner is (owned playlists). A different account
//!    than last time wipes the store first.
//! 2. **Made for you** (optional source call): the personalized mixes. A
//!    source with a real feed makes it the authority on which of Spotify's
//!    playlists are personalized (no guessing from names).
//! 3. **Playlists**: the whole list. New, renamed and removed playlists,
//!    sidebar order, folders, revisions.
//! 4. **Liked Songs** and 5. **Saved albums**, by what the source can do:
//!    - *changes since a sync token* ([`SourceCaps::saved_changes`]): one
//!      read of what was added and removed;
//!    - *newest first with offsets and totals* (the Web API): read from the
//!      top until the first entry already stored with the same `added_at`.
//!      If the local count then exceeds the total, entries were removed
//!      somewhere below: a bisection over `added_at` boundaries finds them
//!      with ~log₂(n/50) requests per removed run instead of a full re-read;
//!    - otherwise (cursor pages of URIs: Spotify's client endpoints), a full
//!      read of the URIs, which is cheap; entries not seen are removed.
//!
//!    Objects are looked up by URI only when a page doesn't carry them and
//!    the store doesn't already have them. A full read (resumable by offset
//!    or cursor) also runs on first sync, when counts can't be reconciled,
//!    and every `full_rescan_after` as a safety net (refreshing metadata too).
//! 6. **Followed artists**: a full read (there are few); unfollows are what's missing at the end.
//! 7. **Recently played**: plays after the newest stored one. Kept locally
//!    beyond Spotify's 50, so Home and ranking have a longer memory.
//! 8. **Playlist items**: only playlists whose revision differs from the one
//!    their stored items came from (or, when the source reports no revision,
//!    every `unknown_revision_refresh`). Pages go to a staging table first,
//!    so a long playlist resumes mid-way.
//! 9. **Cleanup**: drop tracks, albums and artists nothing refers to any
//!    more, then bring the search index and ranking boosts up to date.

use crate::db::{clear_state, get_meta, get_state, set_meta, set_state};
use crate::error::{Error, Result};
use crate::ingest::{Album, Artist, Playlist, PlaylistItem, RecentPlay, Saved, SavedSet, Track};
use crate::queries::normalize_context;
use crate::search;
use crate::source::{SourceError, SourceResult};
use crate::store::{self, classify_playlist};
use crate::time::{now_ms, Millis};
use crate::typed::{Page, PageAt, SourceCaps, TypedLibrarySource};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What to sync and how
#[derive(Clone, Debug)]
pub struct SyncOptions {
    /// Page size asked of the source (the Web API's maximum is 50; sources may return more)
    pub page_size: u32,
    /// Page size for playlist items (the Web API's maximum is 100)
    pub playlist_page_size: u32,
    pub liked_songs: bool,
    pub saved_albums: bool,
    pub playlists: bool,
    pub followed_artists: bool,
    pub recently_played: bool,
    pub made_for_you: bool,
    /// Re-read Liked Songs and saved albums in full (and refresh their
    /// metadata) when the last full read is older than this (catches anything
    /// incremental sync can't see)
    pub full_rescan_after: Option<Duration>,
    /// Re-read playlists whose source reports no revision (some "Made for
    /// you" feeds) this often
    pub unknown_revision_refresh: Duration,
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
            unknown_revision_refresh: Duration::from_secs(12 * 3600),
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
    /// Playlists skipped because their revision hadn't changed
    pub playlists_unchanged: u32,
    pub playlists_removed: u32,
    pub artists_followed: u32,
    pub artists_unfollowed: u32,
    pub plays_added: u32,
    /// Phases that had to read everything
    pub full_scans: Vec<SyncPhase>,
    /// Phases that applied changes since a sync token
    pub delta_reads: Vec<SyncPhase>,
    /// Source calls made (including retries and lookups)
    pub requests: u32,
    /// Objects looked up by URI (`tracks` / `albums` / `artists` calls)
    pub looked_up: u32,
    /// Things skipped without failing the sync (e.g. a playlist Spotify won't serve)
    pub warnings: Vec<String>,
    pub elapsed: Duration,
}

impl SavedSet {
    fn table(self) -> &'static str {
        match self {
            SavedSet::LikedSongs => "tracks",
            SavedSet::SavedAlbums => "albums",
            SavedSet::FollowedArtists => "artists",
        }
    }
    fn at(self) -> &'static str {
        match self {
            SavedSet::LikedSongs => "liked_at",
            SavedSet::SavedAlbums => "saved_at",
            SavedSet::FollowedArtists => "followed_seen_at",
        }
    }
    fn rank(self) -> &'static str {
        match self {
            SavedSet::LikedSongs => "liked_rank",
            SavedSet::SavedAlbums => "saved_rank",
            SavedSet::FollowedArtists => "followed_rank",
        }
    }
    fn gen(self) -> &'static str {
        match self {
            SavedSet::LikedSongs => "liked_gen",
            SavedSet::SavedAlbums => "saved_gen",
            SavedSet::FollowedArtists => "followed_gen",
        }
    }
    fn phase(self) -> SyncPhase {
        match self {
            SavedSet::LikedSongs => SyncPhase::LikedSongs,
            SavedSet::SavedAlbums => SyncPhase::SavedAlbums,
            SavedSet::FollowedArtists => SyncPhase::FollowedArtists,
        }
    }
    /// Matches a row by its URI (tracks also by the URI they were relinked from)
    fn uri_match(self) -> &'static str {
        match self {
            SavedSet::LikedSongs => "(uri = ?1 OR linked_from_uri = ?1)",
            _ => "uri = ?1",
        }
    }
    /// Stored fully enough that sync needn't look it up: any track; albums
    /// with all their tracks; artists seen as full objects (not just credits)
    fn known_sql(self) -> &'static str {
        match self {
            SavedSet::LikedSongs => "SELECT 1 FROM tracks WHERE uri = ?1 OR linked_from_uri = ?1",
            SavedSet::SavedAlbums => "SELECT 1 FROM albums WHERE uri = ?1 AND tracks_complete = 1",
            SavedSet::FollowedArtists => {
                "SELECT 1 FROM artists WHERE uri = ?1 AND genres IS NOT NULL"
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Obj {
    Track(Track),
    Album(Album),
    Artist(Artist),
}

struct SavedItem {
    uri: String,
    at: Option<Millis>,
    /// Index in the source's list
    pos: u32,
    removed: bool,
    obj: Option<Obj>,
}

impl SavedItem {
    fn at(&self) -> Millis {
        self.at.unwrap_or(0)
    }
}

struct SavedPage {
    /// Usable entries (with a URI)
    items: Vec<SavedItem>,
    /// Entries in the response, including unusable ones
    raw_len: u32,
    /// Removal markers left out of a read that isn't a changes read
    tombstones: u32,
    total: Option<u32>,
    next: Option<String>,
    sync_token: Option<String>,
}

/// `changes`: a read of changes since a sync token keeps removal entries;
/// any other read drops them (a collection page may carry tombstones)
fn saved_page<T>(p: Page<Saved<T>>, base: u32, wrap: fn(T) -> Obj, changes: bool) -> SavedPage {
    let raw_len = p.items.len() as u32;
    let tombstones = if changes {
        0
    } else {
        p.items.iter().filter(|s| s.removed).count() as u32
    };
    let items = p
        .items
        .into_iter()
        .enumerate()
        .filter(|(_, s)| !s.uri.is_empty() && (changes || !s.removed))
        .map(|(j, s)| SavedItem {
            uri: s.uri,
            at: s.added_at,
            pos: base + j as u32,
            removed: s.removed,
            obj: s.item.map(wrap),
        })
        .collect();
    SavedPage {
        items,
        raw_len,
        tombstones,
        total: p.total,
        next: p.next,
        sync_token: p.sync_token,
    }
}

/// A full read in progress (for resuming)
#[derive(Serialize, Deserialize)]
struct ScanState {
    gen: i64,
    next_offset: u32,
    /// Cursor sources: where to continue
    #[serde(default)]
    cursor: Option<String>,
    last_uri: Option<String>,
    skipped: u32,
    #[serde(default)]
    token: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct StageState {
    snapshot: String,
    next_offset: u32,
    #[serde(default)]
    cursor: Option<String>,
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

/// How long a playlist that kept failing with server errors waits before
/// it's asked for again
const SERVER_ERROR_BACKOFF: Duration = Duration::from_secs(3600);

fn backoff_key(playlist_id: i64) -> String {
    format!("pl.{playlist_id}.backoff")
}

fn is_track_uri(uri: &str) -> bool {
    uri.starts_with("spotify:track:") || uri.starts_with("spotify:local:")
}

/// Where the next page of a list starts
fn page_at<'c>(offsets: bool, offset: u32, cursor: &'c Option<String>) -> PageAt<'c> {
    if offsets {
        PageAt::Offset(offset)
    } else {
        match cursor {
            Some(c) => PageAt::Cursor(c),
            None => PageAt::Start,
        }
    }
}

pub(crate) struct Syncer<'a> {
    c: &'a Connection,
    src: &'a dyn TypedLibrarySource,
    caps: SourceCaps,
    opts: &'a SyncOptions,
    progress: &'a mut dyn FnMut(&SyncProgress),
    pub report: SyncReport,
    now: Millis,
    me: String,
    /// Lookups the source doesn't offer (asked once per sync)
    no_lookup: HashSet<SavedSet>,
}

impl<'a> Syncer<'a> {
    pub(crate) fn new(
        c: &'a Connection,
        src: &'a dyn TypedLibrarySource,
        opts: &'a SyncOptions,
        progress: &'a mut dyn FnMut(&SyncProgress),
    ) -> Self {
        Syncer {
            c,
            src,
            caps: src.caps(),
            opts,
            progress,
            report: SyncReport::default(),
            now: opts.now.unwrap_or_else(now_ms),
            me: String::new(),
            no_lookup: HashSet::new(),
        }
    }

    pub(crate) fn run(&mut self) -> Result<()> {
        let start = Instant::now();
        self.profile()?;
        if self.opts.made_for_you {
            self.made_for_you()?;
        }
        if self.opts.playlists {
            self.playlists()?;
            self.index()?;
        }
        if self.opts.liked_songs {
            self.saved(SavedSet::LikedSongs)?;
            self.index()?;
        }
        if self.opts.saved_albums {
            self.saved(SavedSet::SavedAlbums)?;
            self.complete_albums()?;
            self.index()?;
        }
        if self.opts.followed_artists {
            self.full_scan(
                SavedSet::FollowedArtists,
                self.refresh_due(SavedSet::FollowedArtists)?,
            )?;
            if get_meta(self.c, "baseline.artists")?.is_none() {
                set_meta(self.c, "baseline.artists", &self.now.to_string())?;
            }
            self.index()?;
        }
        if self.opts.recently_played {
            self.recently_played()?;
        }
        if self.opts.playlists {
            self.playlist_items()?;
        }
        self.album_artists()?;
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
        mut f: impl FnMut(&dyn TypedLibrarySource) -> SourceResult<T>,
    ) -> Result<T> {
        let mut attempt = 0u32;
        loop {
            self.check_cancel()?;
            self.report.requests += 1;
            match f(self.src) {
                Ok(v) => return Ok(v),
                Err(SourceError::Unsupported) => {
                    // Not a request: the source answered without asking anyone
                    self.report.requests -= 1;
                    return Err(Error::Source {
                        what: what.to_string(),
                        error: SourceError::Unsupported,
                    });
                }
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

    // ---- Lookups by URI --------------------------------------------------

    fn is_stored(&self, kind: SavedSet, uri: &str) -> Result<bool> {
        Ok(self.c.prepare_cached(kind.known_sql())?.exists([uri])?)
    }

    /// Objects for `uris` from the source, keyed by URI (and by the URI a
    /// track was relinked from). Empty when the source has no such lookup.
    fn lookup(&mut self, kind: SavedSet, uris: &[String]) -> Result<HashMap<String, Obj>> {
        let mut out = HashMap::new();
        if uris.is_empty() || self.no_lookup.contains(&kind) {
            return Ok(out);
        }
        for chunk in uris.chunks(self.caps.lookup_batch.max(1)) {
            let found: Result<Vec<(Vec<String>, Obj)>> = match kind {
                SavedSet::LikedSongs => self.call("tracks", |s| s.tracks(chunk)).map(|v| {
                    v.into_iter()
                        .map(|t| {
                            let keys = std::iter::once(t.uri.clone())
                                .chain(t.linked_from.clone())
                                .collect();
                            (keys, Obj::Track(t))
                        })
                        .collect()
                }),
                SavedSet::SavedAlbums => self.call("albums", |s| s.albums(chunk)).map(|v| {
                    v.into_iter()
                        .map(|a| (vec![a.uri.clone()], Obj::Album(a)))
                        .collect()
                }),
                SavedSet::FollowedArtists => self.call("artists", |s| s.artists(chunk)).map(|v| {
                    v.into_iter()
                        .map(|a| (vec![a.uri.clone()], Obj::Artist(a)))
                        .collect()
                }),
            };
            match found {
                Ok(found) => {
                    self.report.looked_up += found.len() as u32;
                    for (keys, obj) in found {
                        for k in keys {
                            out.insert(k, obj.clone());
                        }
                    }
                }
                Err(Error::Source {
                    error: SourceError::Unsupported,
                    ..
                }) => {
                    self.no_lookup.insert(kind);
                    self.report.warnings.push(format!(
                        "{}: the source can't look objects up by URI; entries it didn't include were skipped",
                        kind.key()
                    ));
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }

    /// Fill in objects the page didn't carry and the store doesn't have
    /// (all of them when `refresh`)
    fn resolve(&mut self, kind: SavedSet, items: &mut [SavedItem], refresh: bool) -> Result<()> {
        let mut want = Vec::new();
        let mut seen = HashSet::new();
        for i in items.iter() {
            if i.obj.is_none()
                && !i.removed
                && seen.insert(i.uri.as_str())
                && (refresh || !self.is_stored(kind, &i.uri)?)
            {
                want.push(i.uri.clone());
            }
        }
        let found = self.lookup(kind, &want)?;
        for i in items.iter_mut().filter(|i| i.obj.is_none()) {
            i.obj = found.get(&i.uri).cloned();
        }
        Ok(())
    }

    /// The same for tracks referred to by URI (playlist items, plays)
    fn resolve_tracks(
        &mut self,
        uris: impl Iterator<Item = String>,
    ) -> Result<HashMap<String, Track>> {
        let mut want = Vec::new();
        let mut seen = HashSet::new();
        for u in uris {
            if is_track_uri(&u)
                && !seen.contains(&u)
                && !self.is_stored(SavedSet::LikedSongs, &u)?
            {
                seen.insert(u.clone());
                want.push(u);
            }
        }
        Ok(self
            .lookup(SavedSet::LikedSongs, &want)?
            .into_iter()
            .filter_map(|(k, o)| match o {
                Obj::Track(t) => Some((k, t)),
                _ => None,
            })
            .collect())
    }

    fn track_id(c: &Connection, uri: &str) -> Result<Option<i64>> {
        Ok(c.prepare_cached(
            "SELECT id FROM tracks WHERE uri = ?1 OR linked_from_uri = ?1 LIMIT 1",
        )?
        .query_row([uri], |r| r.get(0))
        .optional()?)
    }

    // ---- Profile --------------------------------------------------------

    fn profile(&mut self) -> Result<()> {
        self.emit(SyncPhase::Profile, 0, None, None);
        let me = self.call("profile", |s| s.me())?;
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
            if me.name.is_empty() { &me.id } else { &me.name },
        )?;
        tx.commit()?;
        self.me = me.id;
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
                set_meta(self.c, "mfy.feed", "0")?;
                return Ok(());
            }
            // The feed is the most fragile source; keep what we had
            Err(Error::Source { what, error }) if error != SourceError::Unauthorized => {
                self.report.warnings.push(format!("{what}: {error}"));
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let gen = self.next_gen()?;
        let tx = self.c.unchecked_transaction()?;
        for p in list.iter().filter(|p| !p.uri.is_empty()) {
            let p = Playlist {
                personalized: Some(p.personalized.unwrap_or(true)),
                ..p.clone()
            };
            let kind = classify_playlist(&p, &self.me, false);
            let id = store::upsert_playlist(&tx, &p, kind, self.now)?;
            tx.execute("UPDATE playlists SET mfy_gen = ?2 WHERE id = ?1", (id, gen))?;
        }
        tx.execute(
            "UPDATE playlists SET mfy_gen = NULL WHERE mfy_gen IS NOT NULL AND mfy_gen != ?1",
            [gen],
        )?;
        set_meta(&tx, "mfy.feed", "1")?;
        tx.commit()?;
        self.emit(
            SyncPhase::MadeForYou,
            list.len() as u64,
            Some(list.len() as u64),
            None,
        );
        Ok(())
    }

    // ---- Playlists (the list) -------------------------------------------

    fn playlists(&mut self) -> Result<()> {
        let ps = self.opts.page_size;
        let mut all: Vec<Playlist> = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let at = page_at(false, 0, &cursor);
            let page = self.call("playlists", |s| s.playlists(at, ps))?;
            all.extend(page.items);
            self.emit(
                SyncPhase::Playlists,
                all.len() as u64,
                page.total.map(u64::from),
                None,
            );
            match page.next {
                Some(next) if Some(&next) != cursor.as_ref() => cursor = Some(next),
                _ => break,
            }
        }
        let feed = get_meta(self.c, "mfy.feed")?.as_deref() == Some("1");
        let gen = self.next_gen()?;
        let tx = self.c.unchecked_transaction()?;
        let mut seen = HashSet::new();
        let mut rank = 0i64;
        for p in &all {
            if p.uri.is_empty() || !seen.insert(p.uri.clone()) {
                continue;
            }
            let kind = classify_playlist(p, &self.me, !feed);
            let id = store::upsert_playlist(&tx, p, kind, self.now)?;
            tx.prepare_cached(
                "UPDATE playlists SET library_rank = ?2, library_gen = ?3,
                    kind = CASE WHEN mfy_gen IS NOT NULL AND kind != 0 THEN 2 ELSE kind END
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

    // ---- Saved collections ------------------------------------------------

    /// One page of a saved collection. `changes`: this is (a continuation of)
    /// a changes read, whose removal entries matter.
    fn fetch_saved(
        &mut self,
        kind: SavedSet,
        at: PageAt<'_>,
        base: u32,
        changes: bool,
    ) -> Result<SavedPage> {
        let limit = self.opts.page_size;
        Ok(match kind {
            SavedSet::LikedSongs => saved_page(
                self.call("liked songs", |s| s.liked_tracks(at, limit))?,
                base,
                Obj::Track,
                changes,
            ),
            SavedSet::SavedAlbums => saved_page(
                self.call("saved albums", |s| s.saved_albums(at, limit))?,
                base,
                Obj::Album,
                changes,
            ),
            SavedSet::FollowedArtists => saved_page(
                self.call("followed artists", |s| s.followed_artists(at, limit))?,
                base,
                Obj::Artist,
                changes,
            ),
        })
    }

    /// Liked Songs and saved albums page by offset (when the source can);
    /// followed artists always by cursor
    fn offsets(&self, kind: SavedSet) -> bool {
        kind != SavedSet::FollowedArtists && self.caps.saved_offsets
    }

    /// Store one saved entry. `Some(true)` when it wasn't saved before,
    /// `None` when it couldn't be stored (no object and not in the store).
    fn store_saved(
        &self,
        c: &Connection,
        kind: SavedSet,
        item: &SavedItem,
        rank: i64,
        gen: Option<i64>,
    ) -> Result<Option<bool>> {
        let id = match &item.obj {
            Some(Obj::Track(t)) => store::upsert_track(c, t, None)?,
            Some(Obj::Album(a)) => store::upsert_album(c, a)?,
            Some(Obj::Artist(a)) => store::upsert_artist(c, a)?,
            None => c
                .prepare_cached(&format!(
                    "SELECT id FROM {} WHERE {} LIMIT 1",
                    kind.table(),
                    kind.uri_match()
                ))?
                .query_row([&item.uri], |r| r.get(0))
                .optional()?,
        };
        let Some(id) = id else { return Ok(None) };
        let (table, at_col, rank_col, gen_col) = (kind.table(), kind.at(), kind.rank(), kind.gen());
        let was: Option<Millis> = c
            .prepare_cached(&format!("SELECT {at_col} FROM {table} WHERE id = ?1"))?
            .query_row([id], |r| r.get(0))?;
        let at = match kind {
            // Follow dates are optional (the Web API has none): keep the first sighting
            SavedSet::FollowedArtists => item.at.or(was).unwrap_or(self.now),
            _ => item.at(),
        };
        c.prepare_cached(&format!(
            "UPDATE {table} SET {at_col} = ?2, {rank_col} = ?3, {gen_col} = COALESCE(?4, {gen_col}) WHERE id = ?1"
        ))?
        .execute((id, at, rank, gen))?;
        Ok(Some(was.is_none()))
    }

    fn unsave(&self, c: &Connection, kind: SavedSet, uri: &str) -> Result<usize> {
        let (table, at_col, rank_col, gen_col) = (kind.table(), kind.at(), kind.rank(), kind.gen());
        Ok(c.prepare_cached(&format!(
            "UPDATE {table} SET {at_col} = NULL, {rank_col} = NULL, {gen_col} = NULL WHERE {} AND {at_col} IS NOT NULL",
            kind.uri_match()
        ))?
        .execute([uri])?)
    }

    fn local_count(&self, kind: SavedSet) -> Result<u32> {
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
    fn newer(&self, kind: SavedSet, t: Millis) -> Result<u32> {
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

    /// The stop marker: already stored with the same date
    fn is_known(&self, kind: SavedSet, item: &SavedItem) -> Result<bool> {
        Ok(self
            .c
            .prepare_cached(&format!(
                "SELECT 1 FROM {} WHERE {} AND {} = ?2",
                kind.table(),
                kind.uri_match(),
                kind.at()
            ))?
            .exists((&item.uri, item.at()))?)
    }

    fn count_added(&mut self, kind: SavedSet, n: u32) {
        match kind {
            SavedSet::LikedSongs => self.report.liked_added += n,
            SavedSet::SavedAlbums => self.report.albums_added += n,
            SavedSet::FollowedArtists => self.report.artists_followed += n,
        }
    }

    fn count_removed(&mut self, kind: SavedSet, n: u32) {
        match kind {
            SavedSet::LikedSongs => self.report.liked_removed += n,
            SavedSet::SavedAlbums => self.report.albums_removed += n,
            SavedSet::FollowedArtists => self.report.artists_unfollowed += n,
        }
    }

    /// The last full read is older than `full_rescan_after` (or there wasn't one)
    fn refresh_due(&self, kind: SavedSet) -> Result<bool> {
        if self.opts.force_full {
            return Ok(true);
        }
        let last_full: Option<Millis> =
            get_meta(self.c, &format!("{}.last_full_scan", kind.key()))?
                .and_then(|v| v.parse().ok());
        Ok(self
            .opts
            .full_rescan_after
            .is_some_and(|d| last_full.is_none_or(|t| self.now - t > d.as_millis() as i64)))
    }

    fn saved(&mut self, kind: SavedSet) -> Result<()> {
        let scan_key = format!("{}.scan", kind.key());
        let refresh = self.refresh_due(kind)?;
        let scanning = get_state::<ScanState>(self.c, &scan_key)?.is_some();
        let empty = self.local_count(kind)? == 0;
        if refresh || empty || scanning {
            return self.full_scan(kind, refresh);
        }
        if self.caps.saved_changes {
            if let Some(token) = get_meta(self.c, &format!("{}.sync_token", kind.key()))? {
                if self.changes(kind, &token)? {
                    return Ok(());
                }
            }
        }
        if !self.caps.saved_newest_first {
            // URIs only, a few large pages: reading them all is the simple, exact way
            return self.full_scan(kind, false);
        }

        // Newest first, until the first item we already have
        let offsets = self.offsets(kind);
        let mut new: Vec<SavedItem> = Vec::new();
        let mut offset = 0;
        let mut cursor: Option<String> = None;
        let total;
        loop {
            let page = self.fetch_saved(kind, page_at(offsets, offset, &cursor), offset, false)?;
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
            if reached_known || page.raw_len == 0 || page.next.is_none() {
                total = page.total;
                break;
            }
            if new.len() > INCREMENTAL_LIMIT {
                return self.full_scan(kind, false);
            }
            cursor = page.next;
        }
        if !new.is_empty() {
            self.resolve(kind, &mut new, false)?;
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
                if self.store_saved(&tx, kind, item, min_rank - n + i as i64, None)? == Some(true) {
                    added += 1;
                }
            }
            tx.commit()?;
            self.count_added(kind, added);
        }
        // Without a total nothing says whether something was removed below
        let Some(total) = total else {
            return self.full_scan(kind, false);
        };
        let skipped: u32 = get_meta(self.c, &format!("{}.skipped", kind.key()))?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let total = total.saturating_sub(skipped);
        if self.local_count(kind)? > total && offsets {
            self.reconcile(kind, total)?;
        }
        let local = self.local_count(kind)?;
        if local != total {
            log::info!(
                "library sync: {} has {local} locally, Spotify says {total}: full scan",
                kind.key()
            );
            return self.full_scan(kind, false);
        }
        Ok(())
    }

    /// Apply what changed since `token`. False when the source can't (the
    /// token expired, or no delta support): the caller reads everything.
    fn changes(&mut self, kind: SavedSet, token: &str) -> Result<bool> {
        let mut entries: Vec<SavedItem> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut new_token: Option<String> = None;
        loop {
            let at = match &cursor {
                None => PageAt::ChangesSince(token),
                Some(c) => PageAt::Cursor(c),
            };
            let page = match self.fetch_saved(kind, at, 0, true) {
                Ok(p) => p,
                Err(Error::Source { error, .. })
                    if cursor.is_none()
                        && matches!(
                            error,
                            SourceError::Unsupported
                                | SourceError::NotFound
                                | SourceError::Http {
                                    status: 400..=499,
                                    ..
                                }
                        ) =>
                {
                    log::info!(
                        "library sync: {} changes: {error}; reading in full",
                        kind.key()
                    );
                    return Ok(false);
                }
                Err(e) => return Err(e),
            };
            entries.extend(page.items);
            new_token = page.sync_token.or(new_token);
            match page.next {
                Some(next) if page.raw_len > 0 => cursor = Some(next),
                _ => break,
            }
        }
        self.resolve(kind, &mut entries, false)?;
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
        let n = entries.len() as i64;
        let (mut added, mut removed) = (0, 0);
        // In order: a later entry for the same URI wins
        for (i, item) in entries.iter().enumerate() {
            if item.removed {
                removed += self.unsave(&tx, kind, &item.uri)? as u32;
            } else if self.store_saved(&tx, kind, item, min_rank - n + i as i64, None)?
                == Some(true)
            {
                added += 1;
            }
        }
        if let Some(t) = &new_token {
            set_meta(&tx, &format!("{}.sync_token", kind.key()), t)?;
        }
        tx.commit()?;
        self.count_added(kind, added);
        self.count_removed(kind, removed);
        self.report.delta_reads.push(kind.phase());
        let done = self.local_count(kind)?;
        self.emit(kind.phase(), done as u64, Some(done as u64), None);
        Ok(true)
    }

    /// Read the whole collection. Resumable: progress is saved after every
    /// page. Offset sources re-find their place by the last item stored (or
    /// start over if the list moved too much); cursor sources continue from
    /// the saved cursor (or start over if it no longer works). Entries not
    /// seen by a complete read are removed.
    fn full_scan(&mut self, kind: SavedSet, refresh: bool) -> Result<()> {
        let key = format!("{}.scan", kind.key());
        let offsets = self.offsets(kind);
        let resumed = get_state::<ScanState>(self.c, &key)?;
        let was_resumed = resumed.is_some();
        let mut st = match resumed {
            Some(st) => st,
            None => ScanState {
                gen: self.next_gen()?,
                next_offset: 0,
                cursor: None,
                last_uri: None,
                skipped: 0,
                token: None,
            },
        };
        // Followed artists are always read in full; only report the collections that usually aren't
        if kind != SavedSet::FollowedArtists {
            self.report.full_scans.push(kind.phase());
        }
        let mut offset = st.next_offset;
        let mut cursor = if offsets { None } else { st.cursor.clone() };
        if offsets && offset > 0 {
            let back = offset.saturating_sub(self.opts.page_size);
            let page = self.fetch_saved(kind, PageAt::Offset(back), back, false)?;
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
                    // What was seen before the pause doesn't count (some of it may be gone)
                    st.gen = self.next_gen()?;
                }
            }
        } else if !offsets && cursor.is_none() {
            offset = 0;
            st.skipped = 0;
            if was_resumed {
                st.gen = self.next_gen()?;
            }
        }
        let mut total;
        loop {
            let page =
                match self.fetch_saved(kind, page_at(offsets, offset, &cursor), offset, false) {
                    Ok(p) => p,
                    // An interrupted read's cursor that no longer works: start over
                    Err(Error::Source { error, .. })
                        if cursor.is_some()
                            && !error.is_transient()
                            && error != SourceError::Unauthorized =>
                    {
                        log::info!(
                            "library sync: {}: resuming failed ({error}); from the top",
                            kind.key()
                        );
                        cursor = None;
                        offset = 0;
                        st.skipped = 0;
                        // A new generation: entries read before the restart
                        // must be seen again to count (some may have been removed since)
                        st.gen = self.next_gen()?;
                        continue;
                    }
                    Err(e) => return Err(e),
                };
            total = page.total;
            let raw_len = page.raw_len;
            let mut items = page.items;
            let usable = items.len() as u32;
            self.resolve(kind, &mut items, refresh)?;
            let tx = self.c.unchecked_transaction()?;
            let mut added = 0;
            for item in &items {
                match self.store_saved(&tx, kind, item, item.pos as i64, Some(st.gen))? {
                    Some(true) => added += 1,
                    Some(false) => {}
                    None => st.skipped += 1,
                }
            }
            st.skipped += raw_len - usable - page.tombstones;
            offset += raw_len;
            st.next_offset = offset;
            st.cursor = page.next.clone();
            if let Some(last) = items.last() {
                st.last_uri = Some(last.uri.clone());
            }
            st.token = page.sync_token.or(st.token.take());
            set_state(&tx, &key, &st)?;
            tx.commit()?;
            self.count_added(kind, added);
            self.emit(kind.phase(), offset as u64, total.map(u64::from), None);
            match page.next {
                Some(next) if raw_len > 0 => cursor = Some(next),
                _ => break,
            }
        }
        let tx = self.c.unchecked_transaction()?;
        let (table, at_col, rank_col, gen_col) = (kind.table(), kind.at(), kind.rank(), kind.gen());
        let seen: u32 = tx.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE {at_col} IS NOT NULL AND {gen_col} = ?1"),
            [st.gen],
            |r| r.get(0),
        )?;
        if total.is_none_or(|t| seen + st.skipped >= t) {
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
                "{}: saw {seen} of {} during a full read; kept the rest",
                kind.key(),
                total.unwrap_or_default()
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
        if let Some(t) = &st.token {
            set_meta(&tx, &format!("{}.sync_token", kind.key()), t)?;
        }
        tx.commit()?;
        // A resumed read keeps what it stored before the pause, including items
        // removed since; find those the cheap way
        if let Some(total) = total.filter(|_| offsets) {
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
        }
        Ok(())
    }

    /// Find removed items without reading everything (offset sources). With
    /// `D(t)` = local items newer than `t` minus remote items newer than `t`
    /// (= removals newer than `t`), bisect the remote list: probe a page in
    /// the middle, take a point where `added_at` strictly drops as an exact
    /// boundary, and only descend into halves whose `D` grows. Small ranges
    /// are compared item by item.
    fn reconcile(&mut self, kind: SavedSet, total: u32) -> Result<()> {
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
            let page = self.fetch_saved(kind, PageAt::Offset(mid), mid, false)?;
            let mut split = None;
            for w in page.items.windows(2) {
                if w[1].at() < w[0].at() {
                    if w[1].pos > a.r && w[1].pos < b.r {
                        split = Some(Boundary {
                            r: w[1].pos,
                            t: w[1].at(),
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

    fn reconcile_leaf(&mut self, kind: SavedSet, a: Boundary, b: Boundary) -> Result<()> {
        let mut remote: Vec<SavedItem> = Vec::new();
        let mut off = a.r;
        while off < b.r {
            let page = self.fetch_saved(kind, PageAt::Offset(off), off, false)?;
            if page.raw_len == 0 {
                break;
            }
            remote.extend(page.items.into_iter().filter(|it| it.pos < b.r));
            off += page.raw_len;
        }
        if remote.iter().any(|it| it.at() <= b.t || it.at() > a.t) {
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
        self.resolve(kind, &mut remote, false)?;
        let remote_uris: HashSet<&str> = remote
            .iter()
            .flat_map(|it| {
                let linked = match &it.obj {
                    Some(Obj::Track(t)) => Some(t.uri.as_str()),
                    _ => None,
                };
                std::iter::once(it.uri.as_str()).chain(linked)
            })
            .collect();
        let tx = self.c.unchecked_transaction()?;
        let mut removed = 0;
        for uri in local.iter().filter(|u| !remote_uris.contains(u.as_str())) {
            removed += self.unsave(&tx, kind, uri)? as u32;
        }
        let mut added = 0;
        for item in &remote {
            if self.store_saved(&tx, kind, item, item.pos as i64, None)? == Some(true) {
                added += 1;
            }
        }
        tx.commit()?;
        self.count_removed(kind, removed);
        self.count_added(kind, added);
        Ok(())
    }

    /// Saved albums whose tracks didn't all come with them get the rest here
    fn complete_albums(&mut self) -> Result<()> {
        let todo: Vec<(i64, String, String)> = {
            let mut stmt = self
                .c
                .prepare("SELECT id, uri, name FROM albums WHERE saved_at IS NOT NULL AND tracks_complete = 0")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let ps = self.opts.page_size;
        let offsets = self.caps.item_offsets;
        'albums: for (id, uri, name) in todo {
            let mut offset = 0;
            let mut cursor: Option<String> = None;
            let mut tracks = Vec::new();
            loop {
                let at = page_at(offsets, offset, &cursor);
                let page = match self.call("album tracks", |s| s.album_tracks(&uri, at, ps)) {
                    Ok(p) => p,
                    Err(Error::Source {
                        error: SourceError::NotFound,
                        ..
                    }) => break,
                    // The source can't: albums stay as complete as their lookups made them
                    Err(Error::Source {
                        error: SourceError::Unsupported,
                        ..
                    }) => break 'albums,
                    Err(e) => return Err(e),
                };
                let n = page.items.len() as u32;
                tracks.extend(page.items);
                offset += n;
                match page.next {
                    Some(next) if n > 0 => cursor = Some(next),
                    _ => break,
                }
            }
            let tx = self.c.unchecked_transaction()?;
            for t in tracks.iter().filter(|t| !t.uri.is_empty()) {
                store::upsert_track(&tx, t, Some((id, &name)))?;
            }
            tx.execute("UPDATE albums SET tracks_complete = 1 WHERE id = ?1", [id])?;
            tx.commit()?;
        }
        Ok(())
    }

    // ---- Recently played ---------------------------------------------------

    fn recently_played(&mut self) -> Result<()> {
        const LIMIT: u32 = 50;
        for _ in 0..10 {
            let after: Option<Millis> = self.c.query_row(
                "SELECT MAX(played_at) FROM plays WHERE source = 'spotify'",
                [],
                |r| r.get(0),
            )?;
            let plays: Vec<RecentPlay> =
                self.call("recently played", |s| s.recently_played(after, LIMIT))?;
            let got = plays.len();
            let fresh: Vec<RecentPlay> = plays
                .into_iter()
                .filter(|p| !p.track_uri.is_empty() && after.is_none_or(|a| p.played_at > a))
                .collect();
            let found = self.resolve_tracks(
                fresh
                    .iter()
                    .filter(|p| p.track.is_none())
                    .map(|p| p.track_uri.clone()),
            )?;
            let tx = self.c.unchecked_transaction()?;
            let mut added = 0;
            for p in &fresh {
                let track = p.track.as_ref().or_else(|| found.get(&p.track_uri));
                let track_id = match track {
                    Some(t) => store::upsert_track(&tx, t, None)?,
                    None => Self::track_id(&tx, &p.track_uri)?,
                };
                let Some(track_id) = track_id else { continue };
                // A play the app already recorded itself
                tx.prepare_cached(
                    "DELETE FROM plays WHERE source = 'local' AND track_id = ?1 AND played_at BETWEEN ?2 - 900000 AND ?2 + 900000",
                )?
                .execute((track_id, p.played_at))?;
                let ctx = p
                    .context_uri
                    .as_deref()
                    .filter(|u| !u.is_empty())
                    .map(normalize_context);
                let ctx_kind = ctx
                    .as_deref()
                    .and_then(|u| u.split(':').nth(1))
                    .map(str::to_string);
                added += tx
                    .prepare_cached(
                        "INSERT OR IGNORE INTO plays(played_at, track_id, context_uri, context_type, source)
                         VALUES (?1, ?2, ?3, ?4, 'spotify')",
                    )?
                    .execute((p.played_at, track_id, &ctx, ctx_kind))? as u32;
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
            if added == 0 || got < LIMIT as usize {
                break;
            }
        }
        Ok(())
    }

    // ---- Playlist items ------------------------------------------------------

    fn playlist_items(&mut self) -> Result<()> {
        type Target = (i64, String, String, String, bool);
        let stale_before = self.now - self.opts.unknown_revision_refresh.as_millis() as i64;
        let targets: Vec<Target> = {
            let mut stmt = self.c.prepare(
                "SELECT id, uri, snapshot_id, name, items_snapshot_id IS NULL FROM playlists
                 WHERE (library_rank IS NOT NULL OR mfy_gen IS NOT NULL)
                   AND ((snapshot_id != '' AND (items_snapshot_id IS NULL OR items_snapshot_id != snapshot_id))
                     OR (snapshot_id = '' AND (items_snapshot_id IS NULL OR items_fetched_at IS NULL
                                               OR items_fetched_at <= ?1)))
                 ORDER BY library_rank IS NULL, library_rank",
            )?;
            let rows = stmt.query_map([stale_before], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let active: u32 = self.c.query_row(
            "SELECT COUNT(*) FROM playlists WHERE library_rank IS NOT NULL OR mfy_gen IS NOT NULL",
            [],
            |r| r.get(0),
        )?;
        // Ones that failed with server errors lately wait their turn
        let mut waiting = 0u32;
        let mut ready = Vec::with_capacity(targets.len());
        for t in targets {
            match get_state::<Millis>(self.c, &backoff_key(t.0))? {
                Some(until) if until > self.now => waiting += 1,
                _ => ready.push(t),
            }
        }
        let targets = ready;
        self.report.playlists_unchanged = active - targets.len() as u32 - waiting;
        let n = targets.len() as u64;
        for (i, (id, uri, snapshot, name, first)) in targets.into_iter().enumerate() {
            self.emit(
                SyncPhase::PlaylistItems,
                i as u64,
                Some(n),
                Some(name.clone()),
            );
            self.playlist(id, &uri, &snapshot, &name, first)?;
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
        uri: &str,
        snapshot: &str,
        name: &str,
        first: bool,
    ) -> Result<()> {
        let key = format!("pl.{id}");
        let pps = self.opts.playlist_page_size;
        let offsets = self.caps.item_offsets;
        let restart = |c: &Connection| -> Result<()> {
            c.execute(
                "DELETE FROM playlist_items_staging WHERE playlist_id = ?1",
                [id],
            )?;
            Ok(())
        };
        let (mut offset, mut cursor) = match get_state::<StageState>(self.c, &key)? {
            // Resume only a known revision (an unknown one may have changed since)
            Some(s)
                if s.snapshot == snapshot
                    && !snapshot.is_empty()
                    && (offsets || s.cursor.is_some()) =>
            {
                (s.next_offset, s.cursor)
            }
            _ => {
                restart(self.c)?;
                (0, None)
            }
        };
        let mut total = None;
        loop {
            let at = page_at(offsets, offset, &cursor);
            let page = match self.call("playlist items", |s| s.playlist_items(uri, at, pps)) {
                Ok(p) => p,
                Err(Error::Source {
                    error: error @ (SourceError::NotFound | SourceError::Forbidden),
                    ..
                }) if offset == 0 => {
                    // Spotify won't serve this one (e.g. some of its own mixes). Don't retry until it changes.
                    self.report
                        .warnings
                        .push(format!("playlist \"{name}\": {error}"));
                    let tx = self.c.unchecked_transaction()?;
                    tx.execute(
                        "UPDATE playlists SET items_snapshot_id = ?2, items_error = ?3, items_fetched_at = ?4 WHERE id = ?1",
                        (id, snapshot, error.to_string(), self.now),
                    )?;
                    restart(&tx)?;
                    clear_state(&tx, &key)?;
                    tx.commit()?;
                    return Ok(());
                }
                // A resumed read's cursor that no longer works: start over
                Err(Error::Source { error, .. })
                    if cursor.is_some()
                        && !error.is_transient()
                        && error != SourceError::Unauthorized =>
                {
                    restart(self.c)?;
                    offset = 0;
                    cursor = None;
                    continue;
                }
                // Spotify keeps failing on this one (`call` already retried
                // with backoff): keep its old items, mark it incomplete, try
                // again after a while, and let the rest of the sync run
                Err(Error::Source {
                    error:
                        error @ SourceError::Http {
                            status: 500..=599, ..
                        },
                    ..
                }) => {
                    self.report
                        .warnings
                        .push(format!("playlist \"{name}\": {error}; trying again later"));
                    let tx = self.c.unchecked_transaction()?;
                    tx.execute(
                        "UPDATE playlists SET items_error = ?2, items_fetched_at = ?3 WHERE id = ?1",
                        (id, error.to_string(), self.now),
                    )?;
                    restart(&tx)?;
                    clear_state(&tx, &key)?;
                    set_state(
                        &tx,
                        &backoff_key(id),
                        &(self.now + SERVER_ERROR_BACKOFF.as_millis() as Millis),
                    )?;
                    tx.commit()?;
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            total = page.total.or(total);
            let n = page.items.len() as u32;
            let items: Vec<PlaylistItem> = page.items;
            let found = self.resolve_tracks(
                items
                    .iter()
                    .filter(|i| i.track.is_none())
                    .map(|i| i.uri.clone()),
            )?;
            let tx = self.c.unchecked_transaction()?;
            for (j, item) in items.iter().enumerate() {
                let track = item.track.as_ref().or_else(|| found.get(&item.uri));
                let track_id = match track {
                    Some(t) => store::upsert_track(&tx, t, None)?,
                    None if is_track_uri(&item.uri) => Self::track_id(&tx, &item.uri)?,
                    None => None,
                };
                let Some(track_id) = track_id else { continue };
                tx.prepare_cached(
                    "INSERT OR REPLACE INTO playlist_items_staging(playlist_id, position, track_id, added_at, added_by)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?
                .execute((
                    id,
                    offset + j as u32,
                    track_id,
                    item.added_at,
                    item.added_by.as_deref().filter(|s| !s.is_empty()),
                ))?;
            }
            offset += n;
            set_state(
                &tx,
                &key,
                &StageState {
                    snapshot: snapshot.to_string(),
                    next_offset: offset,
                    cursor: page.next.clone(),
                },
            )?;
            tx.commit()?;
            match page.next {
                Some(next) if n > 0 => cursor = Some(next),
                _ => break,
            }
        }
        let tx = self.c.unchecked_transaction()?;
        let changed: bool = tx.query_row(
            "SELECT (SELECT COUNT(*) FROM playlist_items WHERE playlist_id = ?1)
                 != (SELECT COUNT(*) FROM playlist_items_staging WHERE playlist_id = ?1)
             OR EXISTS (SELECT position, track_id FROM playlist_items_staging WHERE playlist_id = ?1
                        EXCEPT SELECT position, track_id FROM playlist_items WHERE playlist_id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        tx.execute("DELETE FROM playlist_items WHERE playlist_id = ?1", [id])?;
        tx.execute(
            "INSERT INTO playlist_items(playlist_id, position, track_id, added_at, added_by)
             SELECT playlist_id, position, track_id, added_at, added_by FROM playlist_items_staging WHERE playlist_id = ?1",
            [id],
        )?;
        restart(&tx)?;
        let newest: Option<Millis> = tx.query_row(
            "SELECT MAX(added_at) FROM playlist_items WHERE playlist_id = ?1",
            [id],
            |r| r.get(0),
        )?;
        let old_modified: Option<Millis> = tx.query_row(
            "SELECT modified_at FROM playlists WHERE id = ?1",
            [id],
            |r| r.get(0),
        )?;
        // A new revision is a change; a timed re-read of an unknown revision only if the items moved
        let modified = if first {
            newest
        } else if !snapshot.is_empty() || changed {
            Some(newest.unwrap_or(self.now).max(self.now))
        } else {
            old_modified.or(newest)
        };
        clear_state(&tx, &backoff_key(id))?;
        tx.execute(
            "UPDATE playlists SET items_snapshot_id = ?2, items_error = NULL, modified_at = ?3, total_tracks = ?4,
                items_fetched_at = ?5 WHERE id = ?1",
            (id, snapshot, modified, total.unwrap_or(offset), self.now),
        )?;
        clear_state(&tx, &key)?;
        tx.commit()?;
        self.report.playlists_fetched += 1;
        Ok(())
    }

    // ---- Album artists ---------------------------------------------------------

    /// Albums stored from a track's reference before references carried the
    /// album's artists have none (on the owner's mirror, most albums they
    /// haven't saved). Nothing else looks those tracks up again: plays and
    /// playlist items only look up tracks the store doesn't have, and only
    /// Liked Songs get a periodic full refresh. So look one track of each
    /// such album up (its album reference names the album's artists): a
    /// track lookup is batched (1,800 albums is 3 source calls, 9 metadata
    /// requests on the live source), where an album lookup would also fetch
    /// every track. Each album is asked about once: a watermark on the row id
    /// remembers how far this got, and new rows come with their artists.
    fn album_artists(&mut self) -> Result<()> {
        const CAP: u32 = 3000;
        const WATERMARK: &str = "album_artists.checked_id";
        let after: i64 = get_meta(self.c, WATERMARK)?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        // (row id, album URI, one of its tracks)
        let mut todo: Vec<(i64, String, String)> = Vec::new();
        {
            let mut st = self.c.prepare(
                "SELECT al.id, al.uri, (SELECT t.uri FROM tracks t WHERE t.album_id = al.id
                        AND t.uri LIKE 'spotify:track:%' ORDER BY t.id LIMIT 1)
                 FROM albums al
                 WHERE al.id > ?1 AND al.artists_json = '[]' AND al.uri LIKE 'spotify:album:%'
                 ORDER BY al.id LIMIT ?2",
            )?;
            let rows = st.query_map((after, CAP), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?))
            })?;
            for row in rows {
                let (id, album, track) = row?;
                // An album with no track of its own is dropped at cleanup
                // (or is a saved album, which carries its artists)
                todo.push((id, album, track.unwrap_or_default()));
            }
        }
        if todo.is_empty() {
            return Ok(());
        }
        let (mut filled, mut checked) = (0u32, 0usize);
        // A batch at a time, each committed with the watermark, so a failed
        // batch costs only itself: the next sync starts there
        for batch in todo.chunks(self.caps.lookup_batch.max(1)) {
            let want: Vec<String> = batch
                .iter()
                .filter(|(_, _, t)| !t.is_empty())
                .map(|(_, _, t)| t.clone())
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            let found = match self.lookup(SavedSet::LikedSongs, &want) {
                Ok(found) => found,
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                // Not worth failing a sync over: the next one tries again
                Err(e) => {
                    self.report.warnings.push(format!("album artists: {e}"));
                    break;
                }
            };
            let tx = self.c.unchecked_transaction()?;
            for (id, album, track) in batch {
                // Only from the album itself: a relinked track can answer
                // from another album, whose artists aren't this one's
                let artists = match found.get(track) {
                    Some(Obj::Track(t)) => t
                        .album
                        .as_ref()
                        .filter(|a| a.uri == *album)
                        .map(|a| a.artists.as_slice()),
                    _ => None,
                };
                if let Some(artists) = artists {
                    filled += store::fill_album_artists(&tx, *id, artists)? as u32;
                }
            }
            let last = batch.last().map(|(id, _, _)| *id).unwrap_or(after);
            set_meta(&tx, WATERMARK, &last.to_string())?;
            tx.commit()?;
            checked += batch.len();
        }
        log::info!(
            "library sync: filled in the artists of {filled} of {checked} albums checked ({} wanted)",
            todo.len()
        );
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{synthetic, FakeClient, FakeSpotify, SyntheticSpec};
    use crate::{HomeItem, Library};

    const NOW: Millis = 1_764_892_800_000;

    fn opts(now: Millis) -> SyncOptions {
        SyncOptions {
            now: Some(now),
            full_rescan_after: None,
            max_retry_wait: Duration::ZERO,
            ..Default::default()
        }
    }

    fn empty_albums(c: &Connection) -> i64 {
        c.query_row(
            "SELECT COUNT(*) FROM albums WHERE artists_json = '[]'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    /// Lookups the fake client served, and how many URIs they asked for
    fn track_lookups(api: &FakeSpotify) -> (usize, usize) {
        let asked: Vec<usize> = api
            .requests()
            .iter()
            .filter_map(|r| r.strip_prefix("client:metadata tracks ")?.parse().ok())
            .collect();
        (asked.len(), asked.iter().sum())
    }

    #[test]
    fn albums_seen_only_on_tracks_carry_their_artists() {
        let api = FakeSpotify::new(synthetic(&SyntheticSpec {
            tracks: 600,
            saved_albums: 10,
            playlists: 8,
            plays: 40,
            seed: 7,
            now: NOW,
            ..Default::default()
        }));
        let mut lib = Library::open_in_memory().unwrap();
        lib.sync_typed(&FakeClient(&api), &opts(NOW), &mut |_| {})
            .unwrap();
        let unsaved: i64 = lib
            .conn
            .query_row("SELECT COUNT(*) FROM albums WHERE saved_at IS NULL", [], |r| r.get(0))
            .unwrap();
        assert!(unsaved > 20, "the fixture has albums nobody saved ({unsaved})");
        assert_eq!(empty_albums(&lib.conn), 0);
    }

    #[test]
    fn old_mirrors_get_their_empty_album_artists_backfilled_once() {
        let api = FakeSpotify::new(synthetic(&SyntheticSpec {
            tracks: 600,
            saved_albums: 10,
            playlists: 8,
            plays: 40,
            seed: 8,
            now: NOW,
            ..Default::default()
        }));
        let mut lib = Library::open_in_memory().unwrap();
        lib.sync_typed(&FakeClient(&api), &opts(NOW), &mut |_| {})
            .unwrap();
        // What a mirror synced before album references carried artists
        // holds: every album nobody saved has none
        let saved_before: Vec<(String, String)> = lib
            .conn
            .prepare("SELECT uri, artists_json FROM albums WHERE saved_at IS NOT NULL ORDER BY uri")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        lib.conn
            .execute_batch(
                "DELETE FROM album_artists WHERE album_id IN (SELECT id FROM albums WHERE saved_at IS NULL);
                 UPDATE albums SET artists_json = '[]', artist_sort = '' WHERE saved_at IS NULL;
                 DELETE FROM meta WHERE key = 'album_artists.checked_id';",
            )
            .unwrap();
        let empty = empty_albums(&lib.conn);
        assert!(empty > 20, "{empty}");

        api.clear_log();
        let r = lib
            .sync_typed(&FakeClient(&api), &opts(NOW + 60_000), &mut |_| {})
            .unwrap();
        assert_eq!(empty_albums(&lib.conn), 0, "{:?}", r.warnings);
        // One track per album, in batched lookups
        let (lookups, asked) = track_lookups(&api);
        assert_eq!(asked as i64, empty);
        assert_eq!(lookups, (empty as usize).div_ceil(lib_batch()));
        // Saved albums kept exactly what they had
        let saved_after: Vec<(String, String)> = lib
            .conn
            .prepare("SELECT uri, artists_json FROM albums WHERE saved_at IS NOT NULL ORDER BY uri")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(saved_after, saved_before);
        // Credits and the search index follow
        let credited: i64 = lib
            .conn
            .query_row(
                "SELECT COUNT(DISTINCT album_id) FROM album_artists",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let albums: i64 = lib
            .conn
            .query_row("SELECT COUNT(*) FROM albums", [], |r| r.get(0))
            .unwrap();
        assert_eq!(credited, albums);

        // Asked once: the next sync looks nothing up, even for an album
        // whose lookup didn't answer
        lib.conn
            .execute(
                "UPDATE albums SET artists_json = '[]' WHERE id = (SELECT MIN(id) FROM albums WHERE saved_at IS NULL)",
                [],
            )
            .unwrap();
        api.clear_log();
        lib.sync_typed(&FakeClient(&api), &opts(NOW + 120_000), &mut |_| {})
            .unwrap();
        assert_eq!(track_lookups(&api).0, 0);
    }

    #[test]
    fn the_backfill_ignores_an_answer_from_another_album() {
        let api = FakeSpotify::new(synthetic(&SyntheticSpec {
            tracks: 300,
            saved_albums: 5,
            playlists: 4,
            plays: 20,
            seed: 11,
            now: NOW,
            ..Default::default()
        }));
        let mut lib = Library::open_in_memory().unwrap();
        lib.sync_typed(&FakeClient(&api), &opts(NOW), &mut |_| {})
            .unwrap();
        lib.conn
            .execute_batch(
                "DELETE FROM album_artists WHERE album_id IN (SELECT id FROM albums WHERE saved_at IS NULL);
                 UPDATE albums SET artists_json = '[]', artist_sort = '' WHERE saved_at IS NULL;
                 DELETE FROM meta WHERE key = 'album_artists.checked_id';",
            )
            .unwrap();
        // The first unsaved album's track (the one the backfill asks about)
        // now answers as a song from a saved album: Spotify relinked it
        let (album_id, asked): (i64, String) = lib
            .conn
            .query_row(
                "SELECT al.id, (SELECT t.uri FROM tracks t WHERE t.album_id = al.id
                        AND t.uri LIKE 'spotify:track:%' ORDER BY t.id LIMIT 1)
                 FROM albums al WHERE al.saved_at IS NULL AND al.uri LIKE 'spotify:album:%'
                 ORDER BY al.id LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let served: String = lib
            .conn
            .query_row(
                "SELECT t.uri FROM tracks t JOIN albums al ON al.id = t.album_id
                 WHERE al.saved_at IS NOT NULL LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let id = |u: &str| u.strip_prefix("spotify:track:").unwrap().to_string();
        api.lib().relinked.insert(id(&asked), id(&served));
        lib.sync_typed(&FakeClient(&api), &opts(NOW + 60_000), &mut |_| {})
            .unwrap();
        let artists: String = lib
            .conn
            .query_row("SELECT artists_json FROM albums WHERE id = ?1", [album_id], |r| r.get(0))
            .unwrap();
        assert_eq!(artists, "[]", "not the other album's artists");
        // The rest were filled
        assert_eq!(empty_albums(&lib.conn), 1);
    }

    #[test]
    fn home_falls_back_to_the_played_songs_artists() {
        let api = FakeSpotify::new(synthetic(&SyntheticSpec {
            tracks: 200,
            saved_albums: 3,
            playlists: 4,
            plays: 5,
            seed: 9,
            now: NOW,
            ..Default::default()
        }));
        let mut lib = Library::open_in_memory().unwrap();
        lib.sync_typed(&FakeClient(&api), &opts(NOW), &mut |_| {})
            .unwrap();
        // An unsaved album whose artists nobody has named (and that the
        // backfill already asked about)
        let (track_uri, album_uri, track_artists): (String, String, String) = lib
            .conn
            .query_row(
                "SELECT t.uri, al.uri, t.artists_json FROM tracks t JOIN albums al ON al.id = t.album_id
                 WHERE al.saved_at IS NULL AND t.uri LIKE 'spotify:track:%' ORDER BY t.id LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        lib.conn
            .execute("UPDATE albums SET artists_json = '[]' WHERE uri = ?1", [&album_uri])
            .unwrap();
        assert!(lib.record_play(&track_uri, NOW + 1, Some(&album_uri)).unwrap());
        let first = lib.jump_back_in(4).unwrap().remove(0);
        let HomeItem::Album(a) = first.item else {
            panic!("{:?}", first.item)
        };
        assert_eq!(a.uri, album_uri);
        assert!(!a.artists.is_empty());
        assert_eq!(a.artists, store::parse_artists(&track_artists));
    }

    fn lib_batch() -> usize {
        SourceCaps::default().lookup_batch
    }
}
