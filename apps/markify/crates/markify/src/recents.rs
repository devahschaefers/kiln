//! "Recent" on the two search pages: what the owner picked from a search's
//! results, not what they typed. Search (Spotify's catalog) and Library
//! Search keep a list each, newest first, kept across launches in a small
//! JSON file of Markify's own (never the mirror's synced tables).
//!
//! What counts as picking a result (each call site notes the item through
//! `MarkifyApp::note_search_pick`, which records it only when it is one of
//! the results on screen, or one of the recents when the field is empty):
//!
//! - opening a card (click, ↩, its menu's "Go to …")
//! - playing a song row (double-click, ↩, its ▶, its menu's "Play")
//! - playing a card (its ▶, its menu's "Play")
//! - queueing a song or a card (the hover glyphs, ⌥↩ / ⇧↩, the menus):
//!   queueing is as deliberate a pick as playing
//!
//! Dragging onto the queue doesn't count: a drag can be dropped back where
//! it started, and it says nothing about the pick until it lands.

use crate::app::*;
use crate::views::pages::CardTarget;
use gpui_kit::*;
use markify_core::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// How many each list keeps
pub const CAP: usize = 20;
/// How many the page shows
pub const SHOWN: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecentKind {
    Song,
    Album,
    Artist,
    Playlist,
}

/// One pick, with all a row needs to draw (and a song to play) without
/// asking Spotify
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recent {
    pub uri: String,
    pub kind: RecentKind,
    pub name: String,
    /// "Song · Artist", "Album · Artist", "Artist", "Playlist · Owner"
    pub subtitle: String,
    #[serde(default)]
    pub art: Art,
    /// A song's own data, so ↩ plays it at once
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<Track>,
}

impl Recent {
    pub fn song(t: &Track) -> Recent {
        let subtitle = join("Song", &t.artist_names());
        Recent { uri: t.uri.clone(), kind: RecentKind::Song, name: t.name.clone(), subtitle, art: t.album.art.clone(), track: Some(t.clone()) }
    }

    pub fn album(a: &Album) -> Recent {
        let subtitle = join(a.kind.label(), &a.artist_names());
        Recent { uri: a.uri.clone(), kind: RecentKind::Album, name: a.name.clone(), subtitle, art: a.art.clone(), track: None }
    }

    pub fn artist(a: &Artist) -> Recent {
        Recent { uri: a.uri.clone(), kind: RecentKind::Artist, name: a.name.clone(), subtitle: "Artist".into(), art: a.art.clone(), track: None }
    }

    pub fn playlist(p: &Playlist) -> Recent {
        let subtitle = join("Playlist", &p.owner);
        Recent { uri: p.uri.clone(), kind: RecentKind::Playlist, name: p.name.clone(), subtitle, art: p.art.clone(), track: None }
    }
}

fn join(kind: &str, rest: &str) -> String {
    if rest.is_empty() {
        kind.to_string()
    } else {
        format!("{kind} · {rest}")
    }
}

/// One search page's picks, newest first
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Recents(Vec<Recent>);

impl Recents {
    /// Put `item` on top; picked again, it moves there (one entry per URI)
    pub fn record(&mut self, item: Recent) {
        self.0.retain(|r| r.uri != item.uri);
        self.0.insert(0, item);
        self.0.truncate(CAP);
    }

    pub fn remove(&mut self, uri: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|r| r.uri != uri);
        self.0.len() != before
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    #[cfg(test)]
    pub fn all(&self) -> &[Recent] {
        &self.0
    }

    /// What the page lists
    pub fn shown(&self) -> &[Recent] {
        &self.0[..self.0.len().min(SHOWN)]
    }

    pub fn find(&self, uri: &str) -> Option<&Recent> {
        self.shown().iter().find(|r| r.uri == uri)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The file: both lists, by page
#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    search: Recents,
    #[serde(default)]
    library: Recents,
}

const VERSION: u32 = 1;

/// Both pages' lists and where they're kept (nowhere for a dev run)
pub struct RecentStore {
    path: Option<PathBuf>,
    search: Recents,
    library: Recents,
}

impl RecentStore {
    /// Read the lists at `path`; a missing, unreadable or corrupt file is
    /// an empty start (the next pick writes a good one over it)
    pub fn load(path: Option<PathBuf>) -> RecentStore {
        let file = path.as_deref().map(read).unwrap_or_default();
        let mut store = RecentStore { path, search: file.search, library: file.library };
        // A hand-edited file may hold more than the cap
        store.search.0.truncate(CAP);
        store.library.0.truncate(CAP);
        store
    }

    pub fn get(&self, scope: SearchScope) -> &Recents {
        match scope {
            SearchScope::Spotify => &self.search,
            SearchScope::Library => &self.library,
        }
    }

    pub fn get_mut(&mut self, scope: SearchScope) -> &mut Recents {
        match scope {
            SearchScope::Spotify => &mut self.search,
            SearchScope::Library => &mut self.library,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The file's contents as they'd be written now
    pub fn to_json(&self) -> Vec<u8> {
        let file = File { version: VERSION, search: self.search.clone(), library: self.library.clone() };
        serde_json::to_vec_pretty(&file).unwrap_or_default()
    }
}

/// Read the file leniently: each list item by item, so a bad entry (or a
/// bad list) costs only itself
fn read(path: &Path) -> File {
    let Ok(bytes) = std::fs::read(path) else { return File::default() };
    let value = match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(v) => v,
        Err(e) => {
            log::warn!("recent searches: {} is unreadable ({e}); starting empty", path.display());
            return File::default();
        }
    };
    let list = |key: &str| {
        let items = value.get(key).and_then(|v| v.as_array()).map(Vec::as_slice).unwrap_or_default();
        Recents(items.iter().filter_map(|v| Recent::deserialize(v).ok()).collect())
    };
    File { version: VERSION, search: list("search"), library: list("library") }
}

/// Write `bytes` to `path` whole: a temporary file, then a rename, so a
/// crash mid-write never leaves half a file
pub fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    kiln_core::fs::write_atomic(path, bytes)
}

/// Where the lists live:
/// - `MARKIFY_RECENTS_FILE=<path>`, when set (to try persistence in a
///   fixture run)
/// - nowhere for a fixture, screenshot, `MARKIFY_OPEN` or `MARKIFY_NO_SYNC`
///   (agent) run: each starts empty and keeps its picks in memory, so
///   renders don't depend on what an earlier run picked and no dev run
///   writes the owner's file (`recents:seed` fills them)
/// - `~/Library/Application Support/markify/recent-searches.json`
pub fn store_path() -> Option<PathBuf> {
    if let Some(p) = kiln_core::env::path("MARKIFY_RECENTS_FILE") {
        return Some(p);
    }
    let no_sync = kiln_core::env::flag("MARKIFY_NO_SYNC");
    // Nor do tests
    if cfg!(test) || no_sync || crate::session::fixture_requested() || crate::dev::shot_requested() || crate::dev::open_request().is_some() {
        return None;
    }
    Some(markify_core::session::support_dir().join("recent-searches.json"))
}

/// The item `uri` names among what a search page shows: its results (the
/// first `songs` of their songs), or with none (the field empty), its recents
pub fn pick_from(results: Option<&SearchResults>, songs: usize, recents: &Recents, showing_recents: bool, uri: &str) -> Option<Recent> {
    if showing_recents {
        return recents.find(uri).cloned();
    }
    let r = results?;
    if let Some(t) = r.tracks.iter().take(songs).find(|t| t.uri == uri) {
        return Some(Recent::song(t));
    }
    if let Some(a) = r.albums.iter().find(|a| a.uri == uri) {
        return Some(Recent::album(a));
    }
    if let Some(a) = r.artists.iter().find(|a| a.uri == uri) {
        return Some(Recent::artist(a));
    }
    r.playlists.iter().find(|p| p.uri == uri).map(Recent::playlist)
}

// ---- The app's side --------------------------------------------------------

impl CardTarget {
    /// The Spotify URI a card stands for (none for an artist's liked songs)
    pub fn uri(&self) -> Option<&str> {
        match self {
            CardTarget::Page(Route::Album(u) | Route::Playlist(u) | Route::Artist(u)) => Some(u),
            CardTarget::Song(t) => Some(&t.uri),
            _ => None,
        }
    }
}

impl Recent {
    /// What its row opens, plays and queues
    pub fn target(&self) -> Option<CardTarget> {
        Some(match self.kind {
            RecentKind::Song => CardTarget::Song(Box::new(self.track.clone()?)),
            RecentKind::Album => CardTarget::Page(Route::Album(self.uri.clone())),
            RecentKind::Artist => CardTarget::Page(Route::Artist(self.uri.clone())),
            RecentKind::Playlist => CardTarget::Page(Route::Playlist(self.uri.clone())),
        })
    }
}

/// Saves started in this run, to order their writes
static SAVES: AtomicU64 = AtomicU64::new(0);
/// The newest save written (an older one finishing late must not
/// overwrite it). Held while writing.
static WRITTEN: std::sync::Mutex<u64> = std::sync::Mutex::new(0);

/// Write `bytes` as save `seq`, unless a later one was written or saves up
/// to it were dropped
fn save(path: &Path, seq: u64, bytes: &[u8]) {
    let mut last = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    if seq > *last {
        if let Err(e) = write(path, bytes) {
            log::warn!("recent searches: couldn't write {}: {e}", path.display());
        }
        *last = seq;
    }
}

/// Sign-out: a save still waiting for its turn is never written (one being
/// written finishes first), so the file can be deleted after this
pub fn drop_saves() {
    let mut last = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    *last = SAVES.load(Ordering::SeqCst);
}

impl MarkifyApp {
    /// The owner acted on `uri` on a search page (opened, played or queued
    /// it): on top of that page's Recent, if it's one of the results on
    /// screen (or a recent, with the field empty). Anywhere else, nothing.
    pub fn note_search_pick(&mut self, uri: &str, cx: &mut Context<Self>) {
        let Some(scope) = self.search_scope() else { return };
        let st = self.search_state(scope);
        let songs = match scope {
            SearchScope::Spotify => SEARCH_TRACKS,
            SearchScope::Library => LIB_SEARCH_SONGS,
        };
        let Some(item) = pick_from(st.results.as_deref(), songs, self.recents.get(scope), st.results.is_none(), uri) else { return };
        self.recents.get_mut(scope).record(item);
        self.save_recents(cx);
    }

    /// Songs played or queued from a search page, the first ending on top
    pub fn note_search_songs(&mut self, tracks: &[Track], cx: &mut Context<Self>) {
        if self.search_scope().is_none() {
            return;
        }
        for t in tracks.iter().rev().filter(|t| t.playable) {
            self.note_search_pick(&t.uri, cx);
        }
    }

    /// The × on a recent (or ⌫ on the keyboard's)
    pub fn remove_recent(&mut self, scope: SearchScope, uri: &str, cx: &mut Context<Self>) {
        if self.recents.get_mut(scope).remove(uri) {
            // The cursor stays on the row that slid up into its place
            let n = self.recents.get(scope).shown().len();
            self.card_cursor = self.card_cursor.filter(|_| n > 0).map(|k| k.min(n.saturating_sub(1)));
            self.save_recents(cx);
        }
    }

    pub fn clear_recents(&mut self, scope: SearchScope, cx: &mut Context<Self>) {
        self.recents.get_mut(scope).clear();
        self.card_cursor = None;
        self.save_recents(cx);
    }

    /// Write both lists off the main thread
    fn save_recents(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        // (An answer that comes while signing out has nothing left to keep)
        if self.is_leaving() {
            return;
        }
        let Some(path) = self.recents.path().map(Path::to_path_buf) else { return };
        let (seq, bytes) = (SAVES.fetch_add(1, Ordering::SeqCst) + 1, self.recents.to_json());
        cx.background_executor().spawn(async move { save(&path, seq, &bytes) }).detach();
    }

    /// The search page on screen has an empty field and recents under it
    pub fn recents_on_screen(&self, cx: &App) -> bool {
        self.search_scope().is_some_and(|scope| {
            let st = self.search_state(scope);
            st.results.is_none() && st.input.read(cx).value().trim().is_empty() && !self.recents.get(scope).is_empty()
        })
    }

    /// The recent the keyboard is on, on an empty search page
    pub fn keyed_recent(&self) -> Option<(SearchScope, String)> {
        let scope = self.search_scope()?;
        if self.search_state(scope).results.is_some() {
            return None;
        }
        let uri = self.keyed_card()?.uri()?.to_string();
        self.recents.get(scope).find(&uri).map(|_| (scope, uri))
    }

    /// `recents:seed` (dev): a mix of picks on both pages from the fixture
    /// library, as if searched for and picked
    pub fn seed_recents(&mut self, cx: &mut Context<Self>) {
        let lib = &self.library;
        let mut search = Vec::new();
        let mut library = Vec::new();
        let songs: Vec<&Track> = lib.liked.iter().chain(lib.recent.iter()).collect();
        search.extend(songs.iter().take(2).map(|t| Recent::song(t)));
        search.extend(lib.artists.first().map(Recent::artist));
        search.extend(lib.albums.get(1).map(Recent::album));
        search.extend(songs.get(4).map(|t| Recent::song(t)));
        search.extend(lib.playlists.get(2).map(Recent::playlist));
        search.extend(lib.artists.get(3).map(Recent::artist));
        search.extend(lib.albums.get(4).map(Recent::album));
        library.extend(lib.playlists.first().map(Recent::playlist));
        library.extend(songs.get(7).map(|t| Recent::song(t)));
        library.extend(lib.artists.get(2).map(Recent::artist));
        library.extend(lib.albums.first().map(Recent::album));
        for (scope, items) in [(SearchScope::Spotify, search), (SearchScope::Library, library)] {
            // Oldest first, so the list reads in the order above
            for item in items.into_iter().rev() {
                self.recents.get_mut(scope).record(item);
            }
        }
        self.save_recents(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // gpui_kit's glob brings its own `test` attribute
    use core::prelude::v1::test;

    fn song(n: usize) -> Track {
        Track {
            uri: format!("spotify:track:{n}"),
            name: format!("Song {n}"),
            artists: vec![ArtistRef { uri: "spotify:artist:t".into(), name: "Taylor".into() }],
            album: AlbumRef { uri: "spotify:album:a".into(), name: "Album".into(), art: Art::Generated(n as u64), artists: Vec::new() },
            duration_ms: 200_000,
            explicit: false,
            track_number: 1,
            disc_number: 1,
            playable: true,
        }
    }

    #[test]
    fn a_save_still_waiting_at_sign_out_is_never_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recent-searches.json");
        let next = || SAVES.fetch_add(1, Ordering::SeqCst) + 1;
        let (early, late) = (next(), next());
        save(&path, early, b"early");
        assert!(path.exists());
        drop_saves();
        std::fs::remove_file(&path).unwrap();
        save(&path, late, b"late");
        assert!(!path.exists());
        // The next account's saves are
        save(&path, next(), b"new");
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
    }

    fn artist(name: &str) -> Artist {
        Artist { uri: format!("spotify:artist:{name}"), name: name.into(), ..Default::default() }
    }

    fn uris(r: &Recents) -> Vec<&str> {
        r.all().iter().map(|r| r.uri.as_str()).collect()
    }

    #[test]
    fn picks_list_newest_first_and_a_repick_moves_to_the_top() {
        let mut r = Recents::default();
        // Searched "taylor", played a song; then opened Taylor Swift
        r.record(Recent::song(&song(1)));
        r.record(Recent::artist(&artist("swift")));
        assert_eq!(uris(&r), ["spotify:artist:swift", "spotify:track:1"]);
        r.record(Recent::song(&song(2)));
        r.record(Recent::song(&song(1)));
        assert_eq!(uris(&r), ["spotify:track:1", "spotify:track:2", "spotify:artist:swift"], "one entry per URI, on top");
    }

    #[test]
    fn the_list_keeps_twenty_and_shows_ten() {
        let mut r = Recents::default();
        for i in 0..30 {
            r.record(Recent::song(&song(i)));
        }
        assert_eq!(r.all().len(), CAP);
        assert_eq!(r.all()[0].uri, "spotify:track:29");
        assert_eq!(r.all()[CAP - 1].uri, "spotify:track:10", "the oldest fall off");
        assert_eq!(r.shown().len(), SHOWN);
        assert!(r.find("spotify:track:15").is_none(), "only what's shown can be picked");
    }

    #[test]
    fn each_search_page_keeps_its_own_list() {
        let mut store = RecentStore::load(None);
        store.get_mut(SearchScope::Spotify).record(Recent::song(&song(1)));
        store.get_mut(SearchScope::Library).record(Recent::artist(&artist("a")));
        assert_eq!(uris(store.get(SearchScope::Spotify)), ["spotify:track:1"]);
        assert_eq!(uris(store.get(SearchScope::Library)), ["spotify:artist:a"]);
        store.get_mut(SearchScope::Library).clear();
        assert!(store.get(SearchScope::Library).is_empty());
        assert!(!store.get(SearchScope::Spotify).is_empty(), "clearing one leaves the other");
    }

    #[test]
    fn the_lists_survive_a_relaunch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/recent-searches.json");
        let mut store = RecentStore::load(Some(path.clone()));
        store.get_mut(SearchScope::Spotify).record(Recent::song(&song(1)));
        store.get_mut(SearchScope::Spotify).record(Recent::album(&Album { uri: "spotify:album:x".into(), name: "X".into(), art: Art::Urls(vec![("https://i/x".into(), 640)]), ..Default::default() }));
        store.get_mut(SearchScope::Library).record(Recent::playlist(&Playlist { uri: "spotify:playlist:p".into(), name: "P".into(), owner: "You".into(), ..Default::default() }));
        write(&path, &store.to_json()).unwrap();

        let again = RecentStore::load(Some(path));
        assert_eq!(again.get(SearchScope::Spotify), store.get(SearchScope::Spotify));
        assert_eq!(again.get(SearchScope::Library), store.get(SearchScope::Library));
        let s = &again.get(SearchScope::Spotify).all()[1];
        assert_eq!(s.track.as_ref().map(|t| t.name.as_str()), Some("Song 1"), "a song plays without a fetch");
        assert_eq!(s.subtitle, "Song · Taylor");
        assert_eq!(again.get(SearchScope::Spotify).all()[0].subtitle, "Album");
        assert_eq!(again.get(SearchScope::Library).all()[0].subtitle, "Playlist · You");
    }

    #[test]
    fn a_missing_or_corrupt_file_starts_empty() {
        let dir = tempfile::tempdir().unwrap();
        let missing = RecentStore::load(Some(dir.path().join("none.json")));
        assert!(missing.get(SearchScope::Spotify).is_empty());

        for junk in [&b"{not json"[..], b"", b"[1,2,3]", b"{\"search\": 7}", b"{\"search\": [{\"uri\": 1}]}", b"\xff\xfe"] {
            let path = dir.path().join("bad.json");
            std::fs::write(&path, junk).unwrap();
            let store = RecentStore::load(Some(path.clone()));
            assert!(store.get(SearchScope::Spotify).is_empty() && store.get(SearchScope::Library).is_empty());
            // ...and the next pick writes a good file over it
            let mut store = store;
            store.get_mut(SearchScope::Spotify).record(Recent::song(&song(3)));
            write(&path, &store.to_json()).unwrap();
            assert_eq!(uris(RecentStore::load(Some(path)).get(SearchScope::Spotify)), ["spotify:track:3"]);
        }

        // One bad entry costs only itself
        let path = dir.path().join("partial.json");
        std::fs::write(&path, br#"{"search":[{"uri":"spotify:artist:y","kind":"artist","name":"Y","subtitle":"Artist"},{"uri":"spotify:x","kind":"podcast"}],"library":"nope"}"#).unwrap();
        let store = RecentStore::load(Some(path));
        assert_eq!(uris(store.get(SearchScope::Spotify)), ["spotify:artist:y"]);
        assert!(store.get(SearchScope::Library).is_empty());

        // A file from a later version with fields this one doesn't know
        let path = dir.path().join("later.json");
        std::fs::write(&path, br#"{"version":9,"extra":true,"search":[{"uri":"spotify:artist:z","kind":"artist","name":"Z","subtitle":"Artist","new":1}]}"#).unwrap();
        assert_eq!(uris(RecentStore::load(Some(path)).get(SearchScope::Spotify)), ["spotify:artist:z"]);
    }

    #[test]
    fn only_what_the_page_shows_is_recorded() {
        let results = SearchResults {
            query: "taylor".into(),
            tracks: (0..12).map(song).collect(),
            artists: vec![artist("swift")],
            albums: vec![Album { uri: "spotify:album:a".into(), name: "A".into(), ..Default::default() }],
            playlists: vec![Playlist { uri: "spotify:playlist:p".into(), name: "P".into(), owner: "Spotify".into(), ..Default::default() }],
        };
        let mut recents = Recents::default();
        recents.record(Recent::artist(&artist("old")));
        let pick = |uri: &str, empty: bool| pick_from(Some(&results), 8, &recents, empty, uri).map(|r| r.kind);

        // Every kind of result on screen
        assert_eq!(pick("spotify:track:0", false), Some(RecentKind::Song));
        assert_eq!(pick("spotify:artist:swift", false), Some(RecentKind::Artist));
        assert_eq!(pick("spotify:album:a", false), Some(RecentKind::Album));
        assert_eq!(pick("spotify:playlist:p", false), Some(RecentKind::Playlist));
        // A song past the ones listed, or something not in the results (a
        // sidebar playlist's menu used while Search is open): no
        assert_eq!(pick("spotify:track:10", false), None);
        assert_eq!(pick("spotify:playlist:sidebar", false), None);
        // With the field empty, the recents are what's on screen
        assert_eq!(pick("spotify:artist:old", true), Some(RecentKind::Artist));
        assert_eq!(pick("spotify:artist:swift", true), None);
        // Nothing searched yet
        assert_eq!(pick_from(None, 8, &recents, false, "spotify:track:0"), None);
    }
}
