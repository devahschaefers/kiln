//! The app's side of the library mirror: where the database lives, a sync on
//! a background thread with progress for the UI, and a core `Source` that
//! answers from the mirror and asks Spotify only for what the mirror can't.
//!
//! From docs/library-integration/app_side.rs (library 9bb58af). Changed
//! here: `MirrorSource::playlist` asks Spotify when the mirror holds a
//! playlist with no rows but a non-zero count (its items fetch failed).

use super::live_source::LiveLibrarySource;
use markify_core::api::Live;
use markify_core::deadline::NoAnswer;
use markify_core::model::{self as core, AlbumKind, Art};
use markify_core::source::{self as core_source, Source};
use markify_library::{
    AlbumSort, AlbumSummary, ArtistSummary, Image, Library, LikedSort, PlaylistSummary, SortDir,
    SyncOptions, SyncProgress, SyncReport, TrackRow, TypedLibrarySource,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

/// `~/Library/Application Support/markify/library.sqlite3`: next to
/// librespot's credentials, but its own file
pub fn library_path() -> PathBuf {
    markify_core::session::support_dir().join("library.sqlite3")
}

// ---- Sync on a background thread ------------------------------------------

/// What the sync thread tells the UI
#[derive(Debug)]
pub enum SyncEvent {
    /// After every page: phase, done / total, the playlist being read
    Progress(SyncProgress),
    /// Finished (or stopped: a cancelled or failed sync resumes next time)
    Done(Result<SyncReport, String>),
}

pub struct SyncHandle {
    /// Set it to stop the sync at the next page
    pub cancel: Arc<AtomicBool>,
    pub events: mpsc::Receiver<SyncEvent>,
    pub thread: JoinHandle<()>,
}

/// Sync the library at `path` from Spotify on its own thread, with its own
/// database connection. The UI keeps reading through its own `Library`
/// meanwhile (WAL: readers never wait for the writer).
///
/// `connect` runs on the sync thread, so a slow login never blocks the UI.
pub fn start_sync(
    path: PathBuf,
    connect: impl FnOnce() -> anyhow::Result<Live> + Send + 'static,
) -> SyncHandle {
    start_sync_from(path, move || {
        Ok(Box::new(LiveLibrarySource::new(connect()?)) as Box<dyn TypedLibrarySource>)
    })
}

/// `start_sync` from any source (a fixture run syncs from the library's fake)
pub fn start_sync_from(
    path: PathBuf,
    connect: impl FnOnce() -> anyhow::Result<Box<dyn TypedLibrarySource>> + Send + 'static,
) -> SyncHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, events) = mpsc::channel();
    let thread = {
        let cancel = cancel.clone();
        std::thread::Builder::new()
            .name("library-sync".into())
            .spawn(move || {
                let result = (|| -> anyhow::Result<SyncReport> {
                    // Stopped before it began (a sign-out): the file must
                    // not come back
                    if cancel.load(Ordering::Relaxed) {
                        anyhow::bail!("the sync was stopped");
                    }
                    let mut lib = Library::open(&path)?;
                    let source = connect()?;
                    let opts = SyncOptions {
                        cancel: Some(cancel),
                        ..Default::default()
                    };
                    Ok(lib.sync_typed(source.as_ref(), &opts, &mut |p| {
                        let _ = tx.send(SyncEvent::Progress(p.clone()));
                    })?)
                })();
                if let Ok(r) = &result {
                    for w in &r.warnings {
                        log::warn!("[library] {w}");
                    }
                }
                let _ = tx.send(SyncEvent::Done(result.map_err(|e| format!("{e:#}"))));
            })
            .expect("spawn the library sync thread")
    };
    SyncHandle {
        cancel,
        events,
        thread,
    }
}

// ---- The UI's source: the mirror first ------------------------------------

/// A core `Source` that answers from the local mirror: Home, the sidebar,
/// Liked Songs, saved albums and stored playlists come from SQLite in
/// microseconds, offline. Catalog search, artist pages, and anything the
/// mirror doesn't have yet (or before the first sync finishes) go to `live`.
/// Something the owner played from lately (Home's "Recently played")
#[derive(Clone, Debug)]
pub enum Played {
    Album(core::Album),
    Playlist(core::Playlist),
    Artist(core::Artist),
    /// Liked Songs, with its count
    Liked(usize),
}

pub struct MirrorSource {
    lib: Mutex<Library>,
    live: Arc<dyn Source>,
    /// A sync has finished at least once (so an empty list means empty)
    ready: AtomicBool,
}

impl MirrorSource {
    pub fn open(path: &Path, live: Arc<dyn Source>) -> markify_library::Result<Self> {
        let lib = Library::open(path)?;
        let ready = lib.stats()?.last_sync_at.is_some();
        Ok(MirrorSource {
            lib: Mutex::new(lib),
            live,
            ready: AtomicBool::new(ready),
        })
    }

    /// Call when a sync reports `Done(Ok(_))`, then reload the views
    pub fn mark_synced(&self) {
        self.ready.store(true, Ordering::Relaxed);
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Relaxed)
    }

    /// Whatever the mirror holds for a playlist, complete or not: the page
    /// to show when Spotify can't be asked for a fresh one
    /// None before the first sync has finished: until then an empty page
    /// would only mean "not fetched yet".
    pub fn stored_playlist(&self, uri: &str) -> Option<core::Playlist> {
        if !self.is_ready() {
            return None;
        }
        let page = self.library().playlist_page(uri, u32::MAX).ok()??;
        let tracks = page.tracks.into_iter().map(track).collect();
        Some(playlist(page.playlist, tracks))
    }

    /// Songs anywhere in the library (liked, in a playlist, on a saved
    /// album) that match, best first, typo-tolerant. None until the mirror
    /// has synced once (the UI falls back to the liked songs it holds).
    pub fn search_songs(&self, query: &str, limit: usize) -> Option<Vec<core::Track>> {
        if !self.is_ready() || query.trim().is_empty() {
            return None;
        }
        let opts = markify_library::SearchOptions { tracks: limit, albums: 0, artists: 0, playlists: 0, ..Default::default() };
        match self.library().search(query, &opts) {
            Ok(r) => Some(r.tracks.into_iter().map(|h| track(h.item)).collect()),
            Err(e) => {
                log::warn!("library search: {e:#}");
                None
            }
        }
    }

    /// Library Search: the owner's liked songs and songs on their saved
    /// albums and playlists, their saved albums, followed artists and
    /// library playlists that match, best first, typo-tolerant. Only the
    /// mirror: nothing goes to Spotify. None until the mirror has synced
    /// once (the UI searches what it holds in memory instead).
    pub fn search_library(&self, query: &str, songs: usize, cards: usize) -> Option<core::SearchResults> {
        if !self.is_ready() || query.trim().is_empty() {
            return None;
        }
        let opts = markify_library::SearchOptions { tracks: songs, albums: cards, artists: cards, playlists: cards, library_only: true };
        match self.library().search(query, &opts) {
            Ok(r) => Some(core::SearchResults {
                query: query.to_string(),
                tracks: r.tracks.into_iter().map(|h| track(h.item)).collect(),
                albums: r.albums.into_iter().map(|h| album(h.item, Vec::new())).collect(),
                artists: r.artists.into_iter().map(|h| artist(h.item)).collect(),
                playlists: r.playlists.into_iter().map(|h| playlist(h.item, Vec::new())).collect(),
            }),
            Err(e) => {
                log::warn!("library search: {e:#}");
                None
            }
        }
    }

    /// A song Markify started, into the mirror's plays, so Home's Recently
    /// played (and search's ranking) has it before the next sync. Local
    /// only: nothing goes to Spotify. False when the song isn't stored.
    pub fn record_play(&self, track_uri: &str, context_uri: Option<&str>) -> bool {
        if !self.is_ready() {
            return false;
        }
        match self.library().record_play(track_uri, markify_library::time::now_ms(), context_uri) {
            Ok(new) => new,
            Err(e) => {
                log::warn!("library: record play: {e:#}");
                false
            }
        }
    }

    /// What the owner played lately, as the things it was played from
    /// (albums, playlists, artists, Liked Songs), newest first. None until
    /// the mirror has synced once.
    pub fn jump_back_in(&self, limit: u32) -> Option<Vec<Played>> {
        if !self.is_ready() {
            return None;
        }
        let entries = match self.library().jump_back_in(limit) {
            Ok(e) => e,
            Err(e) => {
                log::warn!("library: jump back in: {e:#}");
                return None;
            }
        };
        Some(
            entries
                .into_iter()
                .map(|e| match e.item {
                    markify_library::HomeItem::Album(a) => Played::Album(album(a, Vec::new())),
                    markify_library::HomeItem::Playlist(p) => Played::Playlist(playlist(p, Vec::new())),
                    markify_library::HomeItem::Artist(a) => Played::Artist(artist(a)),
                    markify_library::HomeItem::LikedSongs { count } => Played::Liked(count as usize),
                })
                .collect(),
        )
    }

    /// For what the trait doesn't cover: the palette's library search,
    /// `liked_uris` for heart columns, `home()`, `record_play`
    pub fn library(&self) -> MutexGuard<'_, Library> {
        self.lib.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl MirrorSource {
    /// Spotify's answer to a change to `playlist`. With none, the change may
    /// have been made: the songs held here may be old, and the next look at
    /// the playlist asks Spotify.
    fn sent<T>(&self, playlist: &str, answer: anyhow::Result<T>) -> anyhow::Result<T> {
        if self.is_ready() && answer.as_ref().is_err_and(|e| e.is::<NoAnswer>()) {
            if let Err(e) = self.library().forget_playlist_items(playlist) {
                log::warn!("library: {playlist}: {e:#}");
            }
        }
        answer
    }
}

impl Source for MirrorSource {
    fn me(&self) -> anyhow::Result<core::User> {
        self.live.me()
    }

    fn playlists(&self) -> anyhow::Result<Vec<core::Playlist>> {
        if !self.is_ready() {
            return self.live.playlists();
        }
        Ok(self
            .library()
            .library_playlists()?
            .into_iter()
            .map(|p| playlist(p, Vec::new()))
            .collect())
    }

    fn saved_albums(&self) -> anyhow::Result<Vec<core::Album>> {
        if !self.is_ready() {
            return self.live.saved_albums();
        }
        Ok(self
            .library()
            .saved_albums(AlbumSort::DateAdded, 0, u32::MAX)?
            .into_iter()
            .map(|a| album(a, Vec::new()))
            .collect())
    }

    fn followed_artists(&self) -> anyhow::Result<Vec<core::Artist>> {
        if !self.is_ready() {
            return self.live.followed_artists();
        }
        Ok(self
            .library()
            .followed_artists()?
            .into_iter()
            .map(artist)
            .collect())
    }

    fn recently_played(&self) -> anyhow::Result<Vec<core::Track>> {
        Ok(self.recently_played_from()?.into_iter().map(|(t, _)| t).collect())
    }

    /// The mirror's plays, newest first, each song once (where it was
    /// played last), as Spotify's own list is
    fn recently_played_from(&self) -> anyhow::Result<Vec<(core::Track, Option<String>)>> {
        if !self.is_ready() {
            return self.live.recently_played_from();
        }
        let mut seen = std::collections::HashSet::new();
        Ok(self
            .library()
            .recently_played(50)?
            .into_iter()
            .filter(|p| seen.insert(p.track.uri.clone()))
            .map(|p| (track(p.track), p.context_uri))
            .collect())
    }

    fn playlist(&self, uri: &str) -> anyhow::Result<core::Playlist> {
        if self.is_ready() {
            let lib = self.library();
            if let Some(page) = lib.playlist_page(uri, u32::MAX)? {
                // Items not mirrored yet (the sync is still on its way): ask Spotify.
                // Nor when it has no rows but Spotify counts some: its items
                // fetch failed (404/403), and the library still calls that
                // complete (fix in the library: TODO.md)
                let failed = page.tracks.is_empty() && page.playlist.total_tracks > 0;
                if page.complete && !failed {
                    let tracks = page.tracks.into_iter().map(track).collect();
                    return Ok(playlist(page.playlist, tracks));
                }
            }
        }
        self.live.playlist(uri)
    }

    fn album(&self, uri: &str) -> anyhow::Result<core::Album> {
        if let Some(page) = self.library().album(uri)? {
            if page.complete {
                let tracks = page.tracks.into_iter().map(track).collect();
                return Ok(album(page.album, tracks));
            }
        }
        self.live.album(uri)
    }

    /// The catalog's page (top tracks, discography). `library().artist(uri)`
    /// has the owner's own tracks and albums by them, for a "In your
    /// library" section.
    fn artist(&self, uri: &str) -> anyhow::Result<core::ArtistPage> {
        self.live.artist(uri)
    }

    fn related_artists(&self, uri: &str) -> anyhow::Result<Vec<core::Artist>> {
        self.live.related_artists(uri)
    }

    /// The catalog only. Library Search and the palette search the mirror
    /// (`search_library`, `search_songs`).
    fn search(&self, query: &str) -> anyhow::Result<core::SearchResults> {
        self.live.search(query)
    }

    fn made_for_you(&self) -> anyhow::Result<Vec<core::Playlist>> {
        if !self.is_ready() {
            return self.live.made_for_you();
        }
        Ok(self
            .library()
            .made_for_you(50)?
            .into_iter()
            .map(|p| playlist(p, Vec::new()))
            .collect())
    }

    fn liked_uris(&self) -> anyhow::Result<std::collections::HashSet<String>> {
        if !self.is_ready() {
            return self.live.liked_uris();
        }
        Ok(self.library().all_liked_uris()?)
    }

    // Writes go to Spotify; once it took them, the mirror shows them at
    // once (the next sync confirms). A mirror that can't follow forgets
    // what it held, so it never shows the old state as current. So does one
    // whose Spotify didn't answer (`sent`).

    fn save_tracks(&self, tracks: &[core::Track]) -> anyhow::Result<()> {
        self.live.save_tracks(tracks)?;
        if self.is_ready() {
            let rows: Vec<_> = tracks.iter().map(|t| super::live_source::track(&t.uri, t.clone())).collect();
            if let Err(e) = self.library().like_tracks(&rows, markify_library::time::now_ms()) {
                log::warn!("library: liked songs: {e:#}");
            }
        }
        Ok(())
    }

    fn remove_saved_tracks(&self, uris: &[String]) -> anyhow::Result<()> {
        self.live.remove_saved_tracks(uris)?;
        if self.is_ready() {
            let uris: Vec<&str> = uris.iter().map(String::as_str).collect();
            if let Err(e) = self.library().unlike_tracks(&uris) {
                log::warn!("library: liked songs: {e:#}");
            }
        }
        Ok(())
    }

    fn add_to_playlist(&self, playlist: &str, tracks: &[core::Track]) -> anyhow::Result<()> {
        self.sent(playlist, self.live.add_to_playlist(playlist, tracks))?;
        if self.is_ready() {
            let rows: Vec<_> = tracks.iter().map(|t| super::live_source::track(&t.uri, t.clone())).collect();
            let lib = self.library();
            let me = lib.owner_id().ok().flatten().unwrap_or_default();
            match lib.playlist_append(playlist, &rows, &me, markify_library::time::now_ms()) {
                Ok(_) => {}
                Err(e) => {
                    log::warn!("library: add to {playlist}: {e:#}");
                    let _ = lib.forget_playlist_items(playlist);
                }
            }
        }
        Ok(())
    }

    fn remove_from_playlist(&self, playlist: &str, rows: &[core_source::PlaylistRow]) -> anyhow::Result<()> {
        self.sent(playlist, self.live.remove_from_playlist(playlist, rows))?;
        if self.is_ready() {
            let pairs: Vec<(String, usize)> = rows.iter().map(|r| (r.uri.clone(), r.nth)).collect();
            let lib = self.library();
            match lib.playlist_remove(playlist, &pairs, markify_library::time::now_ms()) {
                Ok(true) => {}
                done => {
                    if let Err(e) = done {
                        log::warn!("library: remove from {playlist}: {e:#}");
                    }
                    let _ = lib.forget_playlist_items(playlist);
                }
            }
        }
        Ok(())
    }

    fn move_in_playlist(&self, playlist: &str, rows: &[core_source::PlaylistRow], before: Option<&core_source::PlaylistRow>) -> anyhow::Result<()> {
        self.sent(playlist, self.live.move_in_playlist(playlist, rows, before))?;
        if self.is_ready() {
            let lib = self.library();
            let order = |uris: &[String]| core_source::PlaylistRow::moved_order(rows, before, uris.iter().map(String::as_str)).ok();
            match lib.playlist_reorder(playlist, order, markify_library::time::now_ms()) {
                Ok(true) => {}
                done => {
                    if let Err(e) = done {
                        log::warn!("library: reorder {playlist}: {e:#}");
                    }
                    let _ = lib.forget_playlist_items(playlist);
                }
            }
        }
        Ok(())
    }

    fn create_playlist(&self, name: &str, description: &str) -> anyhow::Result<core::Playlist> {
        let p = self.live.create_playlist(name, description)?;
        if self.is_ready() {
            let lib = self.library();
            let me = lib.owner_id().ok().flatten().unwrap_or_default();
            if let Err(e) = lib.playlist_created(&p.uri, &p.name, &p.description, (&me, &p.owner), markify_library::time::now_ms()) {
                log::warn!("library: new playlist: {e:#}");
            }
        }
        Ok(p)
    }

    fn edit_playlist(&self, playlist: &str, edit: &core_source::PlaylistEdit) -> anyhow::Result<()> {
        self.sent(playlist, self.live.edit_playlist(playlist, edit))?;
        if self.is_ready() {
            if let Err(e) = self.library().playlist_described(playlist, edit.name.as_deref(), edit.description.as_deref()) {
                log::warn!("library: details of {playlist}: {e:#}");
            }
        }
        Ok(())
    }

    fn set_playlist_cover(&self, playlist: &str, jpeg: &[u8]) -> anyhow::Result<Art> {
        let art = self.sent(playlist, self.live.set_playlist_cover(playlist, jpeg))?;
        if self.is_ready() {
            if let Err(e) = self.library().playlist_covered(playlist, &super::live_source::images(&art)) {
                log::warn!("library: cover of {playlist}: {e:#}");
            }
        }
        Ok(art)
    }

    fn delete_playlist(&self, playlist: &str) -> anyhow::Result<()> {
        self.live.delete_playlist(playlist)?;
        if self.is_ready() {
            if let Err(e) = self.library().playlist_deleted(playlist) {
                log::warn!("library: delete {playlist}: {e:#}");
            }
        }
        Ok(())
    }

    fn liked_preview(&self, limit: usize) -> anyhow::Result<(usize, Vec<core::Track>)> {
        if !self.is_ready() {
            return self.live.liked_preview(limit);
        }
        let lib = self.library();
        let count = lib.liked_count()? as usize;
        let tracks = lib
            .liked_songs(LikedSort::DateAdded, SortDir::Desc, 0, limit as u32)?
            .into_iter()
            .map(track)
            .collect();
        Ok((count, tracks))
    }
}

// ---- The library's rows as core's model ------------------------------------

fn art(images: &[Image]) -> Art {
    if images.is_empty() {
        Art::None
    } else {
        Art::Urls(images.iter().map(|i| (i.url.clone(), i.width)).collect())
    }
}

fn artist_refs(v: &[markify_library::ArtistRef]) -> Vec<core::ArtistRef> {
    v.iter()
        .map(|a| core::ArtistRef {
            uri: a.uri.clone(),
            name: a.name.clone(),
        })
        .collect()
}

pub fn track(t: TrackRow) -> core::Track {
    core::Track {
        artists: artist_refs(&t.artists),
        album: t
            .album
            .map(|a| core::AlbumRef {
                art: art(&a.images),
                artists: artist_refs(&a.artists),
                uri: a.uri,
                name: a.name,
            })
            .unwrap_or_default(),
        duration_ms: t.duration_ms,
        explicit: t.explicit,
        track_number: t.track_number,
        disc_number: t.disc_number,
        playable: t.playable,
        uri: t.uri,
        name: t.name,
    }
}

pub fn album(a: AlbumSummary, tracks: Vec<core::Track>) -> core::Album {
    core::Album {
        artists: artist_refs(&a.artists),
        art: art(&a.images),
        kind: match a.album_type.as_deref() {
            Some("single") => AlbumKind::Single,
            Some("ep") => AlbumKind::Ep,
            Some("compilation") => AlbumKind::Compilation,
            _ => AlbumKind::Album,
        },
        year: a.year,
        total_tracks: a.total_tracks,
        tracks,
        label: a.label,
        uri: a.uri,
        name: a.name,
    }
}

pub fn artist(a: ArtistSummary) -> core::Artist {
    core::Artist {
        art: art(&a.images),
        uri: a.uri,
        name: a.name,
        followers: a.followers,
        genres: a.genres,
    }
}

/// A playlist's own cover, else what Spotify's apps draw: a 2×2 mosaic of
/// its first four albums' covers, or the first album's cover when it has
/// fewer than four
fn playlist_art(p: &PlaylistSummary) -> Art {
    if !p.images.is_empty() {
        return art(&p.images);
    }
    if p.cover_albums.len() >= 4 {
        // Each tile is drawn at most ~150 pt, so the ~300 px image is plenty
        let tiles: Vec<String> =
            p.cover_albums.iter().take(4).filter_map(|i| art(i).url_for(300).map(str::to_string)).collect();
        if tiles.len() == 4 {
            return Art::Mosaic(tiles);
        }
    }
    p.cover_albums.first().map_or(Art::None, |i| art(i))
}

pub fn playlist(p: PlaylistSummary, tracks: Vec<core::Track>) -> core::Playlist {
    core::Playlist {
        art: playlist_art(&p),
        owner: p.owner_name,
        description: p.description,
        track_count: p.total_tracks,
        tracks,
        editable: p.owned || p.collaborative,
        owned: p.owned,
        folders: p.folders,
        uri: p.uri,
        name: p.name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coverless(albums: usize) -> PlaylistSummary {
        PlaylistSummary {
            uri: "spotify:playlist:x".into(),
            name: "x".into(),
            description: String::new(),
            owner_id: String::new(),
            owner_name: String::new(),
            images: Vec::new(),
            cover_albums: (0..albums)
                .map(|i| vec![Image { url: format!("big{i}"), width: 640 }, Image { url: format!("mid{i}"), width: 300 }])
                .collect(),
            total_tracks: 9,
            kind: markify_library::PlaylistKind::Own,
            owned: true,
            collaborative: false,
            in_library: true,
            snapshot_id: String::new(),
            folders: Vec::new(),
            modified_at: None,
        }
    }

    #[test]
    fn a_playlist_without_a_cover_borrows_its_albums_covers() {
        assert_eq!(
            playlist_art(&coverless(5)),
            Art::Mosaic(vec!["mid0".into(), "mid1".into(), "mid2".into(), "mid3".into()])
        );
        assert_eq!(playlist_art(&coverless(3)), Art::Urls(vec![("big0".into(), 640), ("mid0".into(), 300)]));
        assert_eq!(playlist_art(&coverless(0)), Art::None);
        let own = PlaylistSummary { images: vec![Image { url: "own".into(), width: 0 }], ..coverless(4) };
        assert_eq!(playlist_art(&own), Art::Urls(vec![("own".into(), 0)]));
    }
    use markify_library::fake::{synthetic, FakeClient, FakeSpotify, SyntheticSpec};
    use markify_library::LIKED_SONGS;

    /// Stands in for Spotify: fails loudly if the mirror should have answered
    struct NoLive;
    impl Source for NoLive {
        fn me(&self) -> anyhow::Result<core::User> {
            Ok(core::User::default())
        }
        fn playlists(&self) -> anyhow::Result<Vec<core::Playlist>> {
            anyhow::bail!("live playlists")
        }
        fn saved_albums(&self) -> anyhow::Result<Vec<core::Album>> {
            anyhow::bail!("live saved albums")
        }
        fn followed_artists(&self) -> anyhow::Result<Vec<core::Artist>> {
            anyhow::bail!("live artists")
        }
        fn recently_played(&self) -> anyhow::Result<Vec<core::Track>> {
            anyhow::bail!("live recent")
        }
        fn playlist(&self, uri: &str) -> anyhow::Result<core::Playlist> {
            anyhow::bail!("live playlist {uri}")
        }
        fn album(&self, uri: &str) -> anyhow::Result<core::Album> {
            anyhow::bail!("live album {uri}")
        }
        fn artist(&self, uri: &str) -> anyhow::Result<core::ArtistPage> {
            anyhow::bail!("live artist {uri}")
        }
        fn search(&self, q: &str) -> anyhow::Result<core::SearchResults> {
            anyhow::bail!("live search {q}")
        }
    }

    #[test]
    fn the_ui_reads_the_mirror() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.sqlite3");
        let api = FakeSpotify::new(synthetic(&SyntheticSpec {
            tracks: 400,
            playlists: 20,
            saved_albums: 10,
            followed_artists: 10,
            plays: 20,
            ..Default::default()
        }));

        // Before any sync, everything goes to Spotify
        let ui = MirrorSource::open(&path, Arc::new(NoLive)).unwrap();
        assert!(!ui.is_ready());
        assert!(ui.playlists().is_err());

        // A sync on another connection (here inline; the app uses start_sync)
        let mut writer = Library::open(&path).unwrap();
        writer
            .sync_typed(&FakeClient(&api), &SyncOptions::default(), &mut |_| {})
            .unwrap();
        ui.mark_synced();

        let pls = ui.playlists().unwrap();
        assert_eq!(pls.len(), 20);
        let first = ui.playlist(&pls[0].uri).unwrap();
        assert!(!first.tracks.is_empty());
        assert!(
            first.tracks.len() <= first.track_count as usize,
            "episodes and gone tracks aren't rows"
        );
        let albums = ui.saved_albums().unwrap();
        assert_eq!(albums.len(), api.lib().saved_albums.len());
        let a = ui.album(&albums[0].uri).unwrap();
        assert_eq!(a.tracks.len() as u32, a.total_tracks);
        let (count, preview) = ui.liked_preview(4).unwrap();
        assert_eq!(count, api.lib().liked.len());
        assert_eq!(preview.len(), 4);
        let liked = ui.playlist(LIKED_SONGS).unwrap();
        assert_eq!(liked.tracks.len(), count);
        assert_eq!(
            ui.followed_artists().unwrap().len(),
            api.lib().followed.len()
        );
        assert!(!ui.recently_played().unwrap().is_empty());
        // A song Markify plays shows on Home right away, from where it played
        assert!(ui.record_play(&liked.tracks[0].uri, Some(LIKED_SONGS)));
        assert!(matches!(ui.jump_back_in(8).unwrap().first(), Some(Played::Liked(_))));
        assert!(!ui.record_play("spotify:track:not-stored", None));
        // Not in the mirror: Spotify
        assert!(ui.album("spotify:album:notsaved").is_err());
        assert!(ui.search("x").is_err());
    }

    /// Spotify that takes every write (or refuses each, when `refuse`)
    /// and keeps a list of them; reads fail as `NoLive`'s do
    struct Takes {
        refuse: bool,
        /// It takes them and doesn't answer
        quiet: AtomicBool,
        log: Mutex<Vec<String>>,
    }
    impl Takes {
        fn took(&self, what: String) -> anyhow::Result<()> {
            if self.refuse {
                anyhow::bail!("error trying to connect: dns error");
            }
            self.log.lock().unwrap().push(what);
            if self.quiet.load(Ordering::Relaxed) {
                return Err(NoAnswer.into());
            }
            Ok(())
        }
    }
    impl Source for Takes {
        fn me(&self) -> anyhow::Result<core::User> {
            NoLive.me()
        }
        fn playlists(&self) -> anyhow::Result<Vec<core::Playlist>> {
            NoLive.playlists()
        }
        fn saved_albums(&self) -> anyhow::Result<Vec<core::Album>> {
            NoLive.saved_albums()
        }
        fn followed_artists(&self) -> anyhow::Result<Vec<core::Artist>> {
            NoLive.followed_artists()
        }
        fn recently_played(&self) -> anyhow::Result<Vec<core::Track>> {
            NoLive.recently_played()
        }
        fn playlist(&self, uri: &str) -> anyhow::Result<core::Playlist> {
            NoLive.playlist(uri)
        }
        fn album(&self, uri: &str) -> anyhow::Result<core::Album> {
            NoLive.album(uri)
        }
        fn artist(&self, uri: &str) -> anyhow::Result<core::ArtistPage> {
            NoLive.artist(uri)
        }
        fn search(&self, q: &str) -> anyhow::Result<core::SearchResults> {
            NoLive.search(q)
        }
        fn save_tracks(&self, tracks: &[core::Track]) -> anyhow::Result<()> {
            self.took(format!("save {}", tracks.len()))
        }
        fn remove_saved_tracks(&self, uris: &[String]) -> anyhow::Result<()> {
            self.took(format!("unsave {}", uris.len()))
        }
        fn add_to_playlist(&self, playlist: &str, tracks: &[core::Track]) -> anyhow::Result<()> {
            self.took(format!("add {} to {playlist}", tracks.len()))
        }
        fn remove_from_playlist(&self, playlist: &str, rows: &[core_source::PlaylistRow]) -> anyhow::Result<()> {
            self.took(format!("remove {} from {playlist}", rows.len()))
        }
        fn move_in_playlist(&self, playlist: &str, rows: &[core_source::PlaylistRow], _: Option<&core_source::PlaylistRow>) -> anyhow::Result<()> {
            self.took(format!("move {} in {playlist}", rows.len()))
        }
        fn create_playlist(&self, name: &str, description: &str) -> anyhow::Result<core::Playlist> {
            self.took(format!("create {name}"))?;
            Ok(core::Playlist {
                uri: "spotify:playlist:made".into(),
                name: name.into(),
                owner: "Me".into(),
                description: description.into(),
                editable: true,
                owned: true,
                ..Default::default()
            })
        }
        fn edit_playlist(&self, playlist: &str, _: &core_source::PlaylistEdit) -> anyhow::Result<()> {
            self.took(format!("edit {playlist}"))
        }
        fn set_playlist_cover(&self, playlist: &str, _: &[u8]) -> anyhow::Result<Art> {
            self.took(format!("cover {playlist}"))?;
            Ok(Art::Urls(vec![("https://example.invalid/cover".into(), 0)]))
        }
        fn delete_playlist(&self, playlist: &str) -> anyhow::Result<()> {
            self.took(format!("delete {playlist}"))
        }
    }

    fn synced(live: Arc<dyn Source>, dir: &Path) -> MirrorSource {
        let path = dir.join("library.sqlite3");
        let api = FakeSpotify::new(synthetic(&SyntheticSpec { tracks: 300, playlists: 8, saved_albums: 4, plays: 5, seed: 5, ..Default::default() }));
        let ui = MirrorSource::open(&path, live).unwrap();
        Library::open(&path).unwrap().sync_typed(&FakeClient(&api), &SyncOptions::default(), &mut |_| {}).unwrap();
        ui.mark_synced();
        ui
    }

    #[test]
    fn writes_go_to_spotify_and_show_in_the_mirror_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let live = Arc::new(Takes { refuse: false, quiet: false.into(), log: Mutex::new(Vec::new()) });
        let ui = synced(live.clone(), dir.path());
        let liked = ui.liked_uris().unwrap();
        let count = liked.len();
        // A song from a playlist that isn't liked, and one from the catalog the mirror never saw
        let pls = ui.playlists().unwrap();
        let mine = pls.iter().find(|p| p.editable).expect("an owned playlist").clone();
        let listed = ui.playlist(&mine.uri).unwrap();
        let stored = listed.tracks.iter().find(|t| !liked.contains(&t.uri)).expect("an unliked song").clone();
        let mut fresh = stored.clone();
        fresh.uri = "spotify:track:fromthecatalog".into();
        fresh.name = "From the Catalog".into();
        ui.save_tracks(&[fresh.clone(), stored.clone()]).unwrap();
        let (n, newest) = ui.liked_preview(2).unwrap();
        assert_eq!(n, count + 2);
        assert_eq!(newest.iter().map(|t| t.uri.as_str()).collect::<Vec<_>>(), vec![fresh.uri.as_str(), stored.uri.as_str()]);
        assert!(ui.liked_uris().unwrap().contains(&fresh.uri));
        ui.remove_saved_tracks(&[fresh.uri.clone()]).unwrap();
        assert!(!ui.liked_uris().unwrap().contains(&fresh.uri));
        assert_eq!(ui.liked_preview(1).unwrap().0, count + 1);

        ui.add_to_playlist(&mine.uri, &[fresh.clone()]).unwrap();
        let after = ui.playlist(&mine.uri).unwrap();
        assert_eq!(after.tracks.len(), listed.tracks.len() + 1);
        assert_eq!(after.tracks.last().unwrap().uri, fresh.uri);
        assert_eq!(after.track_count, mine.track_count + 1);
        let rows = core_source::PlaylistRow::of(&after.tracks, &[0]);
        ui.remove_from_playlist(&mine.uri, &rows).unwrap();
        let back = ui.playlist(&mine.uri).unwrap();
        assert_eq!(back.tracks.len(), listed.tracks.len());
        assert_eq!(back.tracks[0].uri, listed.tracks[1].uri);
        assert_eq!(live.log.lock().unwrap().len(), 4, "every write went to Spotify");
    }

    #[test]
    fn playlists_are_managed_through_the_mirror_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let live = Arc::new(Takes { refuse: false, quiet: false.into(), log: Mutex::new(Vec::new()) });
        let ui = synced(live.clone(), dir.path());
        let mine = ui.playlists().unwrap().into_iter().find(|p| p.owned && p.track_count > 3).unwrap();
        let listed = ui.playlist(&mine.uri).unwrap().tracks;
        // The first and third songs before the last one
        let rows = core_source::PlaylistRow::of(&listed, &[0, 2]);
        let last = listed.len() - 1;
        let before = core_source::PlaylistRow::of(&listed, &[last]).remove(0);
        ui.move_in_playlist(&mine.uri, &rows, Some(&before)).unwrap();
        let want: Vec<&core::Track> = core_source::moved(listed.len(), &[0, 2], last).into_iter().map(|i| &listed[i]).collect();
        assert_eq!(ui.playlist(&mine.uri).unwrap().tracks.iter().collect::<Vec<_>>(), want);

        let new = ui.create_playlist("Night Drive", "").unwrap();
        ui.add_to_playlist(&new.uri, &listed[..2]).unwrap();
        ui.edit_playlist(&new.uri, &core_source::PlaylistEdit { name: Some("Night Drives".into()), description: Some("Late.".into()) }).unwrap();
        let art = ui.set_playlist_cover(&new.uri, b"jpeg").unwrap();
        let first = ui.playlists().unwrap().remove(0);
        assert_eq!((first.uri.as_str(), first.name.as_str(), first.description.as_str()), (new.uri.as_str(), "Night Drives", "Late."));
        assert!(first.owned && first.editable && first.track_count == 2 && first.art == art);
        // Read from the mirror: `Takes` has no playlist to give
        assert_eq!(ui.playlist(&new.uri).unwrap().tracks, listed[..2]);
        ui.delete_playlist(&new.uri).unwrap();
        assert!(!ui.playlists().unwrap().iter().any(|p| p.uri == new.uri));
        assert_eq!(live.log.lock().unwrap().len(), 6, "every write went to Spotify");
    }

    /// The mirror's plays name a song once per play: Resume and the
    /// palette get each song once, where it was played last (the owner's
    /// list had the song the bar named twice, 2026-12-10)
    #[test]
    fn recent_songs_come_once_with_where_they_were_played() {
        let dir = tempfile::tempdir().unwrap();
        let ui = synced(Arc::new(NoLive), dir.path());
        let songs = ui.liked_preview(2).unwrap().1;
        let (a, b) = (songs[0].uri.clone(), songs[1].uri.clone());
        // A stand-in for Spotify's own name for Liked Songs
        let liked = "spotify:playlist:LikedSongsAliasForTest";
        let now = 4_000_000_000_000;
        {
            let lib = ui.library();
            assert!(lib.record_play(&a, now - 3_000, Some("spotify:album:old")).unwrap());
            assert!(lib.record_play(&b, now - 2_000, Some(liked)).unwrap());
            assert!(lib.record_play(&a, now - 1_000, Some(liked)).unwrap());
        }
        let recent = ui.recently_played_from().unwrap();
        let firsts: Vec<_> = recent.iter().take(2).map(|(t, c)| (t.uri.clone(), c.clone())).collect();
        assert_eq!(firsts, [(a.clone(), Some(liked.to_string())), (b.clone(), Some(liked.to_string()))]);
        assert_eq!(recent.iter().filter(|(t, _)| t.uri == a).count(), 1, "once");
        let uris: Vec<_> = ui.recently_played().unwrap().into_iter().map(|t| t.uri).collect();
        assert_eq!(uris, recent.iter().map(|(t, _)| t.uri.clone()).collect::<Vec<_>>());
    }

    #[test]
    fn a_write_spotify_refused_leaves_the_mirror_alone() {
        let dir = tempfile::tempdir().unwrap();
        let ui = synced(Arc::new(Takes { refuse: true, quiet: false.into(), log: Mutex::new(Vec::new()) }), dir.path());
        let before = ui.liked_uris().unwrap();
        let library = ui.playlists().unwrap();
        let mine = library.iter().find(|p| p.editable).unwrap().clone();
        let listed = ui.playlist(&mine.uri).unwrap();
        let song = listed.tracks[0].clone();
        assert!(ui.save_tracks(std::slice::from_ref(&song)).is_err());
        assert!(ui.add_to_playlist(&mine.uri, std::slice::from_ref(&song)).is_err());
        assert!(ui.remove_from_playlist(&mine.uri, &core_source::PlaylistRow::of(&listed.tracks, &[0])).is_err());
        assert!(ui.move_in_playlist(&mine.uri, &core_source::PlaylistRow::of(&listed.tracks, &[0]), None).is_err());
        assert!(ui.create_playlist("Night Drive", "").is_err());
        let rename = core_source::PlaylistEdit { name: Some("Other".into()), description: None };
        assert!(ui.edit_playlist(&mine.uri, &rename).is_err());
        assert!(ui.set_playlist_cover(&mine.uri, b"jpeg").is_err());
        assert!(ui.delete_playlist(&mine.uri).is_err());
        assert_eq!(ui.playlists().unwrap(), library, "same playlists, names and covers");
        assert_eq!(ui.liked_uris().unwrap(), before);
        assert_eq!(ui.playlist(&mine.uri).unwrap().tracks, listed.tracks);
    }

    /// Whether the change landed isn't known: the next look asks Spotify,
    /// not the copy from before it
    #[test]
    fn a_write_without_an_answer_makes_the_mirror_ask_again() {
        let dir = tempfile::tempdir().unwrap();
        let live = Arc::new(Takes { refuse: false, quiet: false.into(), log: Mutex::new(Vec::new()) });
        let ui = synced(live.clone(), dir.path());
        let own: Vec<_> = ui.playlists().unwrap().into_iter().filter(|p| p.owned && p.track_count > 3).collect();
        let (mine, other) = (&own[0].uri, &own[1].uri);
        let rows = |uri: &str| core_source::PlaylistRow::of(&ui.playlist(uri).unwrap().tracks, &[0]);
        let (row, others) = (rows(mine), ui.playlist(other).unwrap());
        live.quiet.store(true, Ordering::Relaxed);
        assert!(ui.move_in_playlist(mine, &row, None).unwrap_err().is::<NoAnswer>());
        // (`Takes` has no playlist to give)
        assert_eq!(ui.playlist(mine).unwrap_err().to_string(), NoLive.playlist(mine).unwrap_err().to_string());
        assert_eq!(ui.playlist(other).unwrap(), others, "the rest stays");
    }

    #[test]
    fn home_names_the_artist_of_an_unsaved_album_played_lately() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.sqlite3");
        let api = FakeSpotify::new(synthetic(&SyntheticSpec {
            tracks: 300,
            playlists: 6,
            saved_albums: 5,
            plays: 10,
            seed: 11,
            ..Default::default()
        }));
        let ui = MirrorSource::open(&path, Arc::new(NoLive)).unwrap();
        let mut writer = Library::open(&path).unwrap();
        writer.sync_typed(&FakeClient(&api), &SyncOptions::default(), &mut |_| {}).unwrap();
        ui.mark_synced();

        // A liked song from an album the owner never saved, played from that album
        let (track_uri, album_uri, album_artists) = {
            let lib = api.lib();
            let saved: std::collections::HashSet<&str> = lib.saved_albums.iter().map(|(id, _)| id.as_str()).collect();
            lib.liked
                .iter()
                .filter_map(|(id, _)| lib.tracks.get(id))
                .find_map(|t| {
                    let al = t.album.as_ref()?;
                    let id = al.id.as_deref()?;
                    (!saved.contains(id)).then(|| {
                        let names: Vec<String> = al.artists.iter().map(|a| a.name.clone()).collect();
                        (t.uri.clone().unwrap(), al.uri.clone().unwrap(), names.join(", "))
                    })
                })
                .expect("a liked song on an unsaved album")
        };
        assert!(!album_artists.is_empty());
        assert!(ui.record_play(&track_uri, Some(&album_uri)));
        let Some(Played::Album(a)) = ui.jump_back_in(8).unwrap().into_iter().next() else {
            panic!("the album comes first");
        };
        assert_eq!(a.uri, album_uri);
        assert_eq!(a.artist_names(), album_artists);
        // As Home shows it
        let card = crate::views::pages::Card::album(&a);
        assert!(card.subtitle.starts_with(&album_artists), "{}", card.subtitle);
        // And the song itself knows its album's artists
        let played = ui.recently_played().unwrap();
        let t = played.iter().find(|t| t.uri == track_uri).unwrap();
        assert_eq!(t.album_artist_names(), album_artists);
    }
}
