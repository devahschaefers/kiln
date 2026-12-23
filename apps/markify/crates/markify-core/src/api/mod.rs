//! Spotify's data, read-only, the way the official clients get it.
//!
//! * The owner's library: spclient's collection pager (Liked Songs, saved
//!   albums, followed artists, each with when it was added), the playlist
//!   service (the owner's playlists and their items), and the batched
//!   metadata lookup for tracks, albums and artists. All protobuf, all
//!   stable for years (librespot relies on them).
//! * Recently played: spclient's recently-played service.
//! * Catalog search and the personalized "Made for you" playlists: the web
//!   player's GraphQL API ([`pathfinder`]).
//!
//! Why not the public Web API (`api.spotify.com/v1`): a token from the
//! session works there, but it belongs to librespot's client id, which every
//! librespot-based app shares, and Spotify answers it with `429` and
//! `Retry-After: 59` around the clock. Spotify's own client endpoints have
//! no such limit for a logged-in user, and the Web API no longer returns
//! Spotify's algorithmic playlists anyway.
//!
//! Reads only, but for the owner's own asks: the transports GET, or POST a
//! query to a fixed list of read endpoints ([`spclient::ReadEndpoint`]) and
//! only persisted GraphQL *queries* (never mutations). The one write path
//! is [`writes`]: Liked Songs (`/collection/v2/write`) and the owner's
//! playlists (`/playlist/v2/...`), sent only when the owner changes
//! something in the UI.

pub mod collection;
pub mod covers;
mod create;
pub mod http;
pub mod metadata;
pub mod pathfinder;
pub mod playlists;
pub(crate) mod proto;
pub mod spclient;
pub mod writes;

pub use metadata::{ArtistMeta, Metadata};
pub use covers::Cover;
pub use pathfinder::Pathfinder;
pub use playlists::{PlaylistContents, PlaylistItemRef, RootEntry};
pub use spclient::Spclient;

use crate::model::*;
use crate::session::Session;
use crate::source::{PlaylistEdit, PlaylistRow, Source};
use crate::token::{SessionTokens, TokenSource};
use anyhow::{anyhow, Result};
use collection::{CollectionItem, CollectionPage, SET_ARTISTS, SET_COLLECTION};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Spotify doesn't know this
#[derive(Debug)]
pub struct NotFound(pub String);

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not found: {}", self.0)
    }
}

impl std::error::Error for NotFound {}

/// The playlist changed between reading it and changing it (HTTP 409):
/// nothing was changed
#[derive(Debug)]
pub struct Conflict;

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("it changed on Spotify meanwhile")
    }
}

impl std::error::Error for Conflict {}

/// Spotify asked us to wait longer than is worth blocking for
#[derive(Debug)]
pub struct RateLimited {
    pub retry_after: Duration,
}

impl std::fmt::Display for RateLimited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "rate limited by Spotify; try again in {}s", self.retry_after.as_secs())
    }
}

impl std::error::Error for RateLimited {}

/// Something in the owner's library, with when they added it
#[derive(Clone, Debug, PartialEq)]
pub struct Saved<T> {
    /// Seconds since 1970 (0 when unknown)
    pub added_at: i64,
    pub item: T,
}

/// A track in a playlist, with when and by whom it was added
#[derive(Clone, Debug, PartialEq)]
pub struct PlaylistEntry {
    pub track: Track,
    /// Seconds since 1970 (0 when unknown)
    pub added_at: i64,
    /// Username of whoever added it
    pub added_by: String,
}

/// Something the owner played recently: an album, playlist, artist or
/// their Liked Songs
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentContext {
    pub uri: String,
    /// Milliseconds since 1970
    pub played_at_ms: i64,
    /// The track last played in it
    pub last_track_uri: Option<String>,
}

/// Recently played contexts (`/recently-played/v3/...`, JSON), music only
pub fn parse_recent(body: &[u8]) -> Result<Vec<RecentContext>> {
    let v: serde_json::Value = serde_json::from_slice(body).map_err(|e| anyhow!("recently played: {e}"))?;
    Ok(v["playContexts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let uri = c["uri"].as_str()?.to_string();
            let last = c["lastPlayedTrackUri"].as_str().map(str::to_string);
            // Music only: no shows or episodes
            if uri.starts_with("spotify:show:") || uri.starts_with("spotify:episode:") {
                return None;
            }
            if last.as_deref().is_some_and(|l| !l.starts_with("spotify:track:")) {
                return None;
            }
            Some(RecentContext { uri, played_at_ms: c["lastPlayedTime"].as_i64().unwrap_or(0), last_track_uri: last })
        })
        .collect())
}

/// The owner's Spotify, live. Cheap to clone. Every call blocks (call off
/// the UI thread); every call is read-only.
#[derive(Clone)]
pub struct Live {
    session: Session,
    sp: Spclient,
    meta: Metadata,
    pathfinder: Pathfinder,
    me: Arc<Mutex<Option<User>>>,
    covers: Arc<covers::CoverCache>,
    /// The Liked Songs items last paged through, and when: a library load
    /// asks for the preview and the URIs back to back, one paging serves
    /// both. A write here forgets them.
    liked: Arc<Mutex<Option<LikedPage>>>,
    /// A playlist that was made but isn't in the library yet
    unlisted: Arc<create::Unlisted>,
}

/// One paging of Liked Songs and when it was taken
type LikedPage = (std::time::Instant, Vec<CollectionItem>);

/// How long one paging of Liked Songs answers for
const LIKED_FRESH: Duration = Duration::from_secs(60);

impl Live {
    /// Log in with the cached credentials
    pub fn connect() -> Result<Live> {
        Ok(Live::new(Session::connect_default()?))
    }

    pub fn new(session: Session) -> Live {
        let tokens: Arc<dyn TokenSource> = Arc::new(SessionTokens::new(session.clone()));
        let sp = Spclient::new(session.clone());
        Live {
            meta: Metadata::new(sp.clone()),
            pathfinder: Pathfinder::new(sp.clone(), tokens),
            sp,
            session,
            me: Arc::new(Mutex::new(None)),
            covers: Arc::new(covers::CoverCache::new(Some(covers::CoverCache::default_path()))),
            liked: Arc::new(Mutex::new(None)),
            unlisted: Arc::default(),
        }
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Sign-out: end the session for good and write nothing more to disk.
    /// Calls still on their way fail.
    pub fn close(&self) {
        self.covers.close();
        self.session.shutdown();
    }

    /// A playlist's cover for playlists without a picture of their own
    /// (Spotify's mosaic of its first album covers; see [`covers`]). Ask
    /// only for playlists on screen: an uncached cover costs a playlist
    /// request and a metadata batch. Cached for a day, also on disk.
    pub fn playlist_cover(&self, uri: &str) -> Result<covers::Cover> {
        if let Some(c) = self.covers.get(uri) {
            return Ok(c);
        }
        let cover = covers::fetch(&self.sp, &self.meta, uri)?;
        // An empty playlist gets a cover as soon as it has tracks: don't
        // remember "none" for a day
        if cover != covers::Cover::default() {
            self.covers.put(uri, &cover);
        }
        Ok(cover)
    }

    pub fn spclient(&self) -> &Spclient {
        &self.sp
    }

    pub fn metadata(&self) -> &Metadata {
        &self.meta
    }

    pub fn pathfinder(&self) -> &Pathfinder {
        &self.pathfinder
    }

    // --- The library, typed and paged (for a local mirror) ---------------

    /// One raw page of a collection set ([`collection::SET_COLLECTION`] or
    /// [`collection::SET_ARTISTS`]); `token` is the last page's
    /// `next_page_token` (empty for the first)
    pub fn collection_page(&self, set: &str, token: &str) -> Result<CollectionPage> {
        self.sp.collection_page(set, token, collection::PAGE_SIZE)
    }

    fn collection_items(&self, kind: &str) -> Result<Vec<CollectionItem>> {
        if kind == "track" {
            if let Some((at, items)) = self.liked.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                if at.elapsed() < LIKED_FRESH {
                    return Ok(items.clone());
                }
            }
        }
        let set = if kind == "artist" { SET_ARTISTS } else { SET_COLLECTION };
        let prefixes: &[&str] = match kind {
            "track" => &["spotify:track:", "spotify:local:"],
            "album" => &["spotify:album:"],
            _ => &["spotify:artist:"],
        };
        let mut items: Vec<CollectionItem> =
            self.sp.collection(set)?.into_iter().filter(|i| prefixes.iter().any(|p| i.uri.starts_with(p))).collect();
        // Newest first, as the official clients show them
        items.sort_by_key(|i| std::cmp::Reverse(i.added_at));
        if kind == "track" {
            *self.liked.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), items.clone()));
        }
        Ok(items)
    }

    /// Every liked song's URI (no metadata)
    pub fn liked_uris(&self) -> Result<std::collections::HashSet<String>> {
        Ok(self.collection_items("track")?.into_iter().map(|i| i.uri).collect())
    }

    /// Send a library write ([`writes`]); Liked Songs are read afresh after
    fn write(&self, req: writes::WriteRequest) -> Result<()> {
        let result = self.sp.library_write(&req).map(|_| ());
        *self.liked.lock().unwrap_or_else(|e| e.into_inner()) = None;
        result
    }

    /// Read a playlist afresh and change it against that revision; once
    /// more if it moved on in between (then nothing was changed)
    fn write_rows(&self, playlist: &str, request: impl Fn(Vec<u8>, &[String]) -> Result<Option<writes::WriteRequest>>) -> Result<()> {
        let attempt = || {
            let contents = self.sp.playlist_contents(playlist)?;
            let items: Vec<String> = contents.items.iter().map(|i| i.uri.clone()).collect();
            match request(writes::unhex(&contents.revision)?, &items)? {
                Some(req) => self.write(req),
                None => Ok(()),
            }
        };
        match attempt() {
            Err(e) if e.is::<Conflict>() => attempt(),
            done => done,
        }
    }

    /// Whether the owner may add to and take from a playlist they hold:
    /// theirs, or collaborative
    fn mark_editable(&self, p: &mut Playlist, owner_id: &str) -> Result<()> {
        p.owned = owner_id == self.me()?.id;
        p.editable = p.editable || p.owned;
        Ok(())
    }

    fn saved<T>(items: &[CollectionItem], found: Vec<T>, uri: impl Fn(&T) -> &str) -> Vec<Saved<T>> {
        let added: std::collections::HashMap<&str, i64> = items.iter().map(|i| (i.uri.as_str(), i.added_at)).collect();
        found.into_iter().map(|item| Saved { added_at: added.get(uri(&item)).copied().unwrap_or(0), item }).collect()
    }

    /// Liked Songs, newest first, with when each was liked
    pub fn liked_songs(&self) -> Result<Vec<Saved<Track>>> {
        let items = self.collection_items("track")?;
        let uris: Vec<String> = items.iter().map(|i| i.uri.clone()).collect();
        let tracks = self.meta.tracks(&uris)?;
        Ok(Self::saved(&items, tracks, |t| t.uri.as_str()))
    }

    /// How many liked songs there are, and the newest `limit` of them;
    /// fetches metadata for those only
    pub fn liked_preview(&self, limit: usize) -> Result<(usize, Vec<Track>)> {
        let items = self.collection_items("track")?;
        let uris: Vec<String> = items.iter().take(limit).map(|i| i.uri.clone()).collect();
        Ok((items.len(), self.meta.tracks(&uris)?))
    }

    /// The raw color-lyrics/v2 JSON for a track (`None` when Spotify has no
    /// lyrics for it), for markify-lyrics
    pub fn color_lyrics(&self, track: &str) -> Result<Option<Vec<u8>>> {
        let id = track.rsplit(':').next().unwrap_or(track);
        let id = librespot_core::SpotifyId::from_base62(id).map_err(|e| anyhow::anyhow!("{track}: {e}"))?;
        let s = self.session.librespot();
        match self.session.block_on(s.spclient().get_lyrics(&id)) {
            Ok(bytes) => Ok(Some(bytes.to_vec())),
            Err(e) if e.kind == librespot_core::error::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(anyhow::anyhow!("lyrics: {e}")),
        }
    }

    /// Saved albums (without tracks), newest first
    pub fn saved_albums_dated(&self) -> Result<Vec<Saved<Album>>> {
        let items = self.collection_items("album")?;
        let uris: Vec<String> = items.iter().map(|i| i.uri.clone()).collect();
        let albums = self.meta.albums(&uris)?;
        Ok(Self::saved(&items, albums, |a| a.uri.as_str()))
    }

    /// Followed artists, newest first
    pub fn followed_artists_dated(&self) -> Result<Vec<Saved<Artist>>> {
        let items = self.collection_items("artist")?;
        let uris: Vec<String> = items.iter().map(|i| i.uri.clone()).collect();
        let artists = self.meta.artists(&uris)?.into_iter().map(|a| a.artist).collect();
        Ok(Self::saved(&items, artists, |a| a.uri.as_str()))
    }

    /// The owner's playlists with their revisions (a revision changes when
    /// the playlist does) and folders
    pub fn rootlist(&self) -> Result<Vec<RootEntry>> {
        let me = self.me()?;
        let mut entries = self.sp.rootlist()?;
        self.unlisted.seen(entries.iter().map(|e| e.playlist.uri.as_str()));
        for e in &mut entries {
            if e.owner_id == me.id {
                e.playlist.owner = me.name.clone();
                e.playlist.editable = true;
                e.playlist.owned = true;
            }
        }
        Ok(entries)
    }

    /// A playlist's tracks with when and by whom each was added (music
    /// only: podcast episodes in a playlist are left out)
    pub fn playlist_entries(&self, uri: &str) -> Result<(PlaylistContents, Vec<PlaylistEntry>)> {
        let contents = self.sp.playlist_contents(uri)?;
        let uris: Vec<String> = contents
            .items
            .iter()
            .filter(|i| i.uri.starts_with("spotify:track:") || i.uri.starts_with("spotify:local:"))
            .map(|i| i.uri.clone())
            .collect();
        let tracks = self.meta.tracks(&uris)?;
        let by_uri: std::collections::HashMap<&str, &Track> = tracks.iter().map(|t| (t.uri.as_str(), t)).collect();
        let entries = contents
            .items
            .iter()
            .filter_map(|i| {
                Some(PlaylistEntry {
                    track: (*by_uri.get(i.uri.as_str())?).clone(),
                    added_at: i.added_at,
                    added_by: i.added_by.clone(),
                })
            })
            .collect();
        Ok((contents, entries))
    }

    /// Albums, playlists and artists played recently, newest first
    pub fn recent_contexts(&self) -> Result<Vec<RecentContext>> {
        let user = self.session.username();
        let body = self.sp.get(
            &format!("/recently-played/v3/user/{user}/recently-played?format=json&offset=0&limit=50&filter=default"),
            true,
        )?;
        parse_recent(&body)
    }

    /// The owner's personalized playlists (Daily Mixes, Discover Weekly,
    /// Release Radar, other mixes), without their tracks
    pub fn made_for_you(&self) -> Result<Vec<Playlist>> {
        self.pathfinder.made_for_you()
    }
}

/// Step timings for one page load, logged at debug level
struct Lap {
    what: String,
    start: std::time::Instant,
    last: std::time::Instant,
    steps: Vec<(&'static str, Duration)>,
}

impl Lap {
    fn new(what: &str) -> Lap {
        let now = std::time::Instant::now();
        Lap { what: what.to_string(), start: now, last: now, steps: Vec::new() }
    }

    fn mark(&mut self, step: &'static str) {
        let now = std::time::Instant::now();
        self.steps.push((step, now - self.last));
        self.last = now;
    }

    fn done(&self) {
        let steps: Vec<String> =
            self.steps.iter().map(|(s, d)| format!("{s} {:.0} ms", d.as_secs_f64() * 1e3)).collect();
        log::debug!(
            "[timing] {}: {} = {:.0} ms",
            self.what,
            steps.join(", "),
            self.start.elapsed().as_secs_f64() * 1e3
        );
    }
}

/// Songs an artist page lists
const TOP_TRACKS: usize = 10;
/// Releases of each kind an artist page shows
const RELEASES: usize = 60;

/// The releases an artist page shows: up to [`RELEASES`] albums,
/// compilations and singles, in one list (one metadata lookup)
fn release_uris(meta: &ArtistMeta) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    [&meta.albums, &meta.compilations, &meta.singles]
        .into_iter()
        .flat_map(|group| group.iter().take(RELEASES))
        .filter(|u| seen.insert(u.as_str()))
        .cloned()
        .collect()
}

/// The page from the artist's metadata and the looked-up releases: albums,
/// then compilations, then singles, each newest first
fn artist_page(meta: ArtistMeta, top_tracks: Vec<Track>, releases: Vec<Album>) -> ArtistPage {
    let by_uri: std::collections::HashMap<&str, &Album> = releases.iter().map(|a| (a.uri.as_str(), a)).collect();
    let group = |uris: &[String]| -> Vec<Album> {
        let mut albums: Vec<Album> =
            uris.iter().take(RELEASES).filter_map(|u| by_uri.get(u.as_str()).map(|a| (*a).clone())).collect();
        albums.sort_by_key(|a| std::cmp::Reverse(a.year));
        albums
    };
    let mut albums = group(&meta.albums);
    albums.extend(group(&meta.compilations));
    let singles = group(&meta.singles);
    ArtistPage { artist: meta.artist, top_tracks, albums, singles }
}

/// The display name from spclient's profile view
fn profile_name(body: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    v["name"].as_str().filter(|n| !n.is_empty()).map(str::to_string)
}

impl Source for Live {
    fn me(&self) -> Result<User> {
        if let Some(me) = self.me.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return Ok(me);
        }
        let mut user = self.session.user();
        let profile = self.sp.get(
            &format!("/user-profile-view/v3/profile/{}?playlist_limit=0&artist_limit=0&episode_limit=0", user.id),
            true,
        );
        match profile {
            Ok(body) => {
                if let Some(name) = profile_name(&body) {
                    user.name = name;
                }
            }
            Err(e) => log::warn!("[api] profile: {e:#}"),
        }
        *self.me.lock().unwrap_or_else(|e| e.into_inner()) = Some(user.clone());
        Ok(user)
    }

    fn playlists(&self) -> Result<Vec<Playlist>> {
        Ok(self.rootlist()?.into_iter().map(|e| e.playlist).collect())
    }

    fn saved_albums(&self) -> Result<Vec<Album>> {
        Ok(self.saved_albums_dated()?.into_iter().map(|s| s.item).collect())
    }

    fn followed_artists(&self) -> Result<Vec<Artist>> {
        Ok(self.followed_artists_dated()?.into_iter().map(|s| s.item).collect())
    }

    /// The track last played in each recent context, newest first
    fn recently_played(&self) -> Result<Vec<Track>> {
        Ok(self.recently_played_from()?.into_iter().map(|(t, _)| t).collect())
    }

    fn recently_played_from(&self) -> Result<Vec<(Track, Option<String>)>> {
        let mut played: Vec<(String, String)> = Vec::new();
        for c in self.recent_contexts()? {
            if let Some(t) = c.last_track_uri {
                if !played.iter().any(|(u, _)| *u == t) {
                    played.push((t, c.uri));
                }
            }
        }
        let uris: Vec<String> = played.iter().map(|(u, _)| u.clone()).collect();
        let from: std::collections::HashMap<String, String> = played.into_iter().collect();
        let tracks = self.meta.tracks(&uris)?;
        Ok(tracks
            .into_iter()
            .map(|t| {
                let context = from.get(&t.uri).cloned();
                (t, context)
            })
            .collect())
    }

    fn playlist(&self, uri: &str) -> Result<Playlist> {
        if uri_kind(uri) == UriKind::Collection {
            let tracks: Vec<Track> = self.liked_songs()?.into_iter().map(|s| s.item).collect();
            return Ok(Playlist {
                uri: LIKED_SONGS.into(),
                name: "Liked Songs".into(),
                owner: self.me()?.name,
                description: String::new(),
                art: Art::None,
                track_count: tracks.len() as u32,
                tracks,
                ..Default::default()
            });
        }
        let (contents, entries) = self.playlist_entries(uri)?;
        let mut playlist = contents.playlist;
        if contents.owner_id == self.me()?.id {
            playlist.owner = self.me()?.name;
        }
        self.mark_editable(&mut playlist, &contents.owner_id)?;
        playlist.tracks = entries.into_iter().map(|e| e.track).collect();
        if playlist.art.is_none() {
            playlist.art = playlists::mosaic(&playlist.tracks);
        }
        Ok(playlist)
    }

    fn album(&self, uri: &str) -> Result<Album> {
        self.meta.album(uri)
    }

    /// The artist's metadata first (it lists their releases), then their
    /// top tracks and every release at once: two round trips
    fn artist(&self, uri: &str) -> Result<ArtistPage> {
        let mut lap = Lap::new(uri);
        let meta =
            self.meta.artists(&[uri.to_string()])?.into_iter().next().ok_or_else(|| NotFound(uri.to_string()))?;
        lap.mark("artist meta");
        let top: Vec<String> = meta.top_tracks.iter().take(TOP_TRACKS).cloned().collect();
        let releases = release_uris(&meta);
        let (top_tracks, albums) = std::thread::scope(|scope| {
            let tracks = scope.spawn(|| self.meta.tracks(&top));
            let albums = self.meta.albums(&releases);
            (tracks.join().unwrap_or_else(|_| Err(anyhow!("top tracks lookup panicked"))), albums)
        });
        lap.mark("top tracks + releases");
        lap.done();
        Ok(artist_page(meta, top_tracks?, albums?))
    }

    fn related_artists(&self, uri: &str) -> Result<Vec<Artist>> {
        self.pathfinder.related_artists(uri)
    }

    fn search(&self, query: &str) -> Result<SearchResults> {
        self.pathfinder.search(query, 20)
    }

    fn made_for_you(&self) -> Result<Vec<Playlist>> {
        Live::made_for_you(self)
    }

    fn liked_preview(&self, limit: usize) -> Result<(usize, Vec<Track>)> {
        Live::liked_preview(self, limit)
    }

    fn liked_uris(&self) -> Result<std::collections::HashSet<String>> {
        Live::liked_uris(self)
    }

    fn save_tracks(&self, tracks: &[Track]) -> Result<()> {
        let uris: Vec<String> = tracks.iter().map(|t| t.uri.clone()).collect();
        self.write(writes::collection_write(&self.session.username(), &uris, false, writes::now_secs(), &writes::update_id()))
    }

    fn remove_saved_tracks(&self, uris: &[String]) -> Result<()> {
        self.write(writes::collection_write(&self.session.username(), uris, true, writes::now_secs(), &writes::update_id()))
    }

    fn add_to_playlist(&self, playlist: &str, tracks: &[Track]) -> Result<()> {
        let uris: Vec<String> = tracks.iter().map(|t| t.uri.clone()).collect();
        self.write(writes::playlist_add(playlist, &uris, writes::now_secs() * 1000))
    }

    /// Find the rows in the playlist as it stands, and take them out
    fn remove_from_playlist(&self, playlist: &str, rows: &[PlaylistRow]) -> Result<()> {
        self.write_rows(playlist, |revision, items| {
            let at = writes::rows_at(rows, items)?;
            Ok(Some(writes::playlist_remove(playlist, revision, &at, writes::now_secs() * 1000)))
        })
    }

    fn move_in_playlist(&self, playlist: &str, rows: &[PlaylistRow], before: Option<&PlaylistRow>) -> Result<()> {
        self.write_rows(playlist, |revision, items| {
            let order = PlaylistRow::moved_order(rows, before, items.iter().map(String::as_str))?;
            let ops = writes::move_ops(&order);
            Ok((!ops.is_empty()).then(|| writes::playlist_move(playlist, revision, &ops, writes::now_secs() * 1000)))
        })
    }

    /// Made first, then put in the library: Spotify's apps do it in these
    /// two steps too ([`create`])
    fn create_playlist(&self, name: &str, description: &str) -> Result<Playlist> {
        let me = self.me()?;
        let uri = self.unlisted.create(self, name, description)?;
        Ok(Playlist {
            uri,
            name: name.into(),
            owner: me.name,
            description: description.into(),
            editable: true,
            owned: true,
            ..Default::default()
        })
    }

    fn edit_playlist(&self, playlist: &str, edit: &PlaylistEdit) -> Result<()> {
        self.write(writes::playlist_edit(playlist, edit, writes::now_secs() * 1000))
    }

    fn set_playlist_cover(&self, playlist: &str, jpeg: &[u8]) -> Result<Art> {
        let token = self.sp.upload_cover(jpeg)?;
        let picture = writes::registered(&self.sp.library_write(&writes::register_image(playlist, &token))?)?;
        let url = format!("{}{}", metadata::IMAGE_BASE, metadata::hex(&picture));
        self.write(writes::playlist_picture(playlist, picture, writes::now_secs() * 1000))?;
        Ok(Art::Urls(vec![(url, 0)]))
    }

    fn delete_playlist(&self, playlist: &str) -> Result<()> {
        self.write(writes::rootlist_remove(&self.session.username(), playlist, writes::now_secs() * 1000))
    }
}

impl create::Maker for Live {
    fn make(&self, name: &str, description: &str) -> Result<String> {
        Ok(writes::created(&self.sp.library_write(&writes::playlist_create(name, description))?)?.0)
    }

    fn describe(&self, uri: &str, edit: &PlaylistEdit) -> Result<()> {
        self.edit_playlist(uri, edit)
    }

    fn list(&self, uri: &str) -> Result<()> {
        self.write(writes::rootlist_add(&self.session.username(), uri, writes::now_secs() * 1000))
    }

    fn is_listed(&self, uri: &str) -> Result<bool> {
        Ok(self.sp.rootlist()?.iter().any(|e| e.playlist.uri == uri))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_contexts_are_music_only() {
        let body = br#"{"playContexts": [
            {"uri": "spotify:playlist:p", "lastPlayedTime": 1700000000000, "lastPlayedTrackUri": "spotify:track:t"},
            {"uri": "spotify:show:s", "lastPlayedTime": 1, "lastPlayedTrackUri": "spotify:episode:e"},
            {"uri": "spotify:user:x:collection", "lastPlayedTime": 2, "lastPlayedTrackUri": "spotify:episode:e"},
            {"uri": "spotify:album:a", "lastPlayedTime": 3}
        ]}"#;
        let r = parse_recent(body).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].last_track_uri.as_deref(), Some("spotify:track:t"));
        assert_eq!(r[0].played_at_ms, 1_700_000_000_000);
        assert_eq!(r[1].uri, "spotify:album:a");
        assert!(parse_recent(b"not json").is_err());
    }

    #[test]
    fn profile_names() {
        assert_eq!(profile_name(br#"{"name": "Someone", "uri": "spotify:user:x"}"#).as_deref(), Some("Someone"));
        assert_eq!(profile_name(br#"{"name": ""}"#), None);
    }

    fn album(uri: &str, year: u16) -> Album {
        Album { uri: uri.into(), name: uri.into(), year: Some(year), ..Default::default() }
    }

    #[test]
    fn artist_page_groups_and_sorts_releases() {
        let meta = ArtistMeta {
            artist: Artist { uri: "spotify:artist:a".into(), name: "A".into(), ..Default::default() },
            top_tracks: vec![],
            albums: vec!["al1".into(), "al2".into()],
            singles: vec!["s1".into(), "s2".into(), "gone".into()],
            compilations: vec!["c1".into()],
        };
        let uris = release_uris(&meta);
        assert_eq!(uris, vec!["al1", "al2", "c1", "s1", "s2", "gone"], "one lookup for every kind");
        // The lookup answers in any order and may miss some
        let found = vec![album("s1", 2001), album("c1", 2015), album("al1", 2003), album("al2", 2010), album("s2", 2020)];
        let page = artist_page(meta, vec![], found);
        let names = |v: &[Album]| v.iter().map(|a| a.uri.clone()).collect::<Vec<_>>();
        assert_eq!(names(&page.albums), vec!["al2", "al1", "c1"], "albums newest first, then compilations");
        assert_eq!(names(&page.singles), vec!["s2", "s1"]);
        assert_eq!(page.artist.name, "A");
    }

    #[test]
    fn release_uris_cap_each_kind() {
        let many = |p: &str| (0..100).map(|i| format!("{p}{i}")).collect::<Vec<_>>();
        let meta = ArtistMeta { albums: many("a"), singles: many("s"), compilations: many("c"), ..Default::default() };
        let uris = release_uris(&meta);
        assert_eq!(uris.len(), 3 * RELEASES);
        assert!(uris.len() <= metadata::BATCH, "fits one metadata lookup");
    }

    #[test]
    fn saved_keeps_dates() {
        let items = vec![
            CollectionItem { uri: "a".into(), added_at: 5, is_removed: false },
            CollectionItem { uri: "b".into(), added_at: 7, is_removed: false },
        ];
        let s = Live::saved(&items, vec!["b".to_string(), "zz".to_string()], |s| s.as_str());
        assert_eq!(
            s,
            vec![Saved { added_at: 7, item: "b".to_string() }, Saved { added_at: 0, item: "zz".to_string() }]
        );
    }
}
