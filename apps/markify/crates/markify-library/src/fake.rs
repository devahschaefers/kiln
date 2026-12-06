//! An in-memory stand-in for the Web API: a library you can change, served as
//! JSON shaped like Spotify's real responses through [`WebApi`]. Tests use it
//! to sync, mutate, and sync again; the benchmark builds a 20k-track library
//! with [`synthetic`]. The app can use it for offline previews.
//!
//! Nothing here touches the network or a real account.

use crate::api::{self, Image, Paging, PublicUser};
use crate::ingest;
use crate::source::{SourceError, SourceResult, WebApi};
use crate::time::{format_timestamp, Millis};
use crate::typed::{Page, PageAt, SourceCaps, TypedLibrarySource};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard};

#[derive(Clone, Debug, Default)]
pub struct FakeAlbum {
    /// Without `tracks`; those come from `track_ids`
    pub album: api::Album,
    pub track_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FakeContent {
    Track(String),
    Episode(String),
    /// A local file (no id, `spotify:local:` URI)
    Local {
        name: String,
        artist: String,
    },
    /// Spotify sometimes returns `"track": null`
    Missing,
}

#[derive(Clone, Debug)]
pub struct FakeItem {
    pub content: FakeContent,
    pub added_at: Millis,
    pub added_by: String,
}

#[derive(Clone, Debug)]
pub struct FakePlaylist {
    pub id: String,
    pub name: String,
    pub description: String,
    pub owner_id: String,
    pub owner_name: String,
    pub collaborative: bool,
    pub snapshot: u64,
    pub items: Vec<FakeItem>,
    pub image: Option<String>,
}

impl FakePlaylist {
    fn bump(&mut self) {
        self.snapshot += 1;
    }
    pub fn snapshot_id(&self) -> String {
        format!(
            "snap{:08}{}",
            self.snapshot,
            &self.id[..6.min(self.id.len())]
        )
    }
    pub fn push(&mut self, track_id: &str, at: Millis, by: &str) {
        self.items.push(FakeItem {
            content: FakeContent::Track(track_id.into()),
            added_at: at,
            added_by: by.into(),
        });
        self.bump();
    }
    pub fn push_content(&mut self, content: FakeContent, at: Millis, by: &str) {
        self.items.push(FakeItem {
            content,
            added_at: at,
            added_by: by.into(),
        });
        self.bump();
    }
    pub fn remove(&mut self, pos: usize) {
        self.items.remove(pos);
        self.bump();
    }
    pub fn rename(&mut self, name: &str) {
        self.name = name.into();
        self.bump();
    }
    pub fn swap(&mut self, a: usize, b: usize) {
        self.items.swap(a, b);
        self.bump();
    }
}

/// The library behind the fake API. Lists are in Spotify's order (newest first
/// for saved things and plays, sidebar order for playlists).
#[derive(Clone, Debug, Default)]
pub struct FakeLibrary {
    pub user_id: String,
    pub user_name: String,
    pub artists: BTreeMap<String, api::Artist>,
    pub albums: BTreeMap<String, FakeAlbum>,
    pub tracks: BTreeMap<String, api::Track>,
    pub liked: Vec<(String, Millis)>,
    pub saved_albums: Vec<(String, Millis)>,
    pub playlists: Vec<FakePlaylist>,
    /// Playlists outside the library (unsaved "Made for you" mixes)
    pub other_playlists: Vec<FakePlaylist>,
    /// Ids served by `made_for_you` (if `serve_made_for_you`)
    pub made_for_you: Vec<String>,
    pub serve_made_for_you: bool,
    pub followed: Vec<String>,
    pub plays: Vec<(String, Millis, Option<api::Context>)>,
    /// Serve playlists with the 2026 field names (`items` / `item`) instead of `tracks` / `track`
    pub new_playlist_shape: bool,
    /// URIs removed from a saved collection; [`FakeClient`]'s collection
    /// pages carry them as removal markers, as Spotify's collection pager does
    pub tombstones: Vec<String>,
    /// Every URI saved or removed, in order: [`FakeClient`] answers "changes
    /// since" from it (if `serve_changes`)
    pub change_log: Vec<String>,
    pub serve_changes: bool,
    /// Track ids [`FakeClient`]'s lookups relink: asking for the key returns
    /// the value's track, with `linked_from` set
    pub relinked: BTreeMap<String, String>,
    /// Folders by playlist id, outermost first (served by [`FakeClient`]'s rootlist)
    pub folders: BTreeMap<String, Vec<String>>,
    /// [`FakeClient`] answers reads of these playlists' items with this
    /// error, every time, until removed
    pub playlist_errors: BTreeMap<String, SourceError>,
    /// Bumping it expires every collection page token [`FakeClient`]
    /// handed out before (they then fail with `NotFound`)
    pub token_epoch: u32,
    next_id: u64,
}

const BASE62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

impl FakeLibrary {
    pub fn new(user_id: &str, user_name: &str) -> Self {
        FakeLibrary {
            user_id: user_id.into(),
            user_name: user_name.into(),
            ..Default::default()
        }
    }

    /// A Spotify-looking 22-character id, deterministic
    pub fn new_id(&mut self) -> String {
        self.next_id += 1;
        let mut n = self.next_id.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut s = String::with_capacity(22);
        for _ in 0..22 {
            s.push(BASE62[(n % 62) as usize] as char);
            n = (n / 62) ^ self.next_id.rotate_left(17);
        }
        s
    }

    fn image(&self, kind: &str, id: &str) -> Vec<Image> {
        [640, 300, 64]
            .iter()
            .map(|w| Image {
                url: format!("https://i.example.invalid/{kind}/{id}/{w}"),
                width: Some(*w),
                height: Some(*w),
            })
            .collect()
    }

    pub fn add_artist(&mut self, name: &str) -> String {
        let id = self.new_id();
        let images = self.image("artist", &id);
        self.artists.insert(
            id.clone(),
            api::Artist {
                id: Some(id.clone()),
                uri: Some(format!("spotify:artist:{id}")),
                name: name.into(),
                images,
                genres: vec!["indie".into()],
                followers: Some(api::Followers { total: Some(1000) }),
                popularity: Some(50),
            },
        );
        id
    }

    fn simple_artist(&self, id: &str) -> api::SimplifiedArtist {
        let a = &self.artists[id];
        api::SimplifiedArtist {
            id: a.id.clone(),
            uri: a.uri.clone(),
            name: a.name.clone(),
        }
    }

    /// An album and its tracks. `tracks` are `(name, extra artist ids)`.
    pub fn add_album(
        &mut self,
        name: &str,
        artist_ids: &[&str],
        tracks: &[(&str, &[&str])],
        release_date: &str,
    ) -> (String, Vec<String>) {
        let id = self.new_id();
        let artists: Vec<_> = artist_ids.iter().map(|a| self.simple_artist(a)).collect();
        let album = api::Album {
            id: Some(id.clone()),
            uri: Some(format!("spotify:album:{id}")),
            name: name.into(),
            album_type: Some(if tracks.len() <= 3 { "single" } else { "album" }.into()),
            total_tracks: Some(tracks.len() as u32),
            release_date: Some(release_date.into()),
            release_date_precision: Some("day".into()),
            images: self.image("album", &id),
            artists: artists.clone(),
            label: Some("Fake Records".into()),
            popularity: Some(40),
            tracks: None,
        };
        let simple = album.simplified();
        let mut ids = Vec::new();
        for (i, (tname, feat)) in tracks.iter().enumerate() {
            let tid = self.new_id();
            let mut tartists = artists.clone();
            tartists.extend(feat.iter().map(|a| self.simple_artist(a)));
            self.tracks.insert(
                tid.clone(),
                api::Track {
                    id: Some(tid.clone()),
                    uri: Some(format!("spotify:track:{tid}")),
                    name: (*tname).into(),
                    artists: tartists,
                    album: Some(simple.clone()),
                    duration_ms: 150_000 + (i as u64 * 7919) % 120_000,
                    explicit: i % 7 == 3,
                    track_number: i as u32 + 1,
                    disc_number: 1,
                    is_playable: Some(true),
                    is_local: false,
                    popularity: Some(30),
                    kind: Some("track".into()),
                    linked_from: None,
                },
            );
            ids.push(tid);
        }
        self.albums.insert(
            id.clone(),
            FakeAlbum {
                album,
                track_ids: ids.clone(),
            },
        );
        (id, ids)
    }

    pub fn track_uri(&self, id: &str) -> String {
        format!("spotify:track:{id}")
    }

    /// Like a track at `at` (moves it to its place by time if already liked)
    pub fn like(&mut self, track_id: &str, at: Millis) {
        self.change_log.push(format!("spotify:track:{track_id}"));
        self.liked.retain(|(t, _)| t != track_id);
        self.tombstones
            .retain(|u| *u != format!("spotify:track:{track_id}"));
        let pos = self
            .liked
            .iter()
            .position(|(_, a)| *a < at)
            .unwrap_or(self.liked.len());
        self.liked.insert(pos, (track_id.into(), at));
    }

    pub fn unlike(&mut self, track_id: &str) {
        self.change_log.push(format!("spotify:track:{track_id}"));
        if self.liked.iter().any(|(t, _)| t == track_id) {
            self.tombstones.push(format!("spotify:track:{track_id}"));
        }
        self.liked.retain(|(t, _)| t != track_id);
    }

    pub fn save_album(&mut self, album_id: &str, at: Millis) {
        self.change_log.push(format!("spotify:album:{album_id}"));
        self.saved_albums.retain(|(a, _)| a != album_id);
        self.tombstones
            .retain(|u| *u != format!("spotify:album:{album_id}"));
        let pos = self
            .saved_albums
            .iter()
            .position(|(_, a)| *a < at)
            .unwrap_or(self.saved_albums.len());
        self.saved_albums.insert(pos, (album_id.into(), at));
    }

    pub fn unsave_album(&mut self, album_id: &str) {
        self.change_log.push(format!("spotify:album:{album_id}"));
        if self.saved_albums.iter().any(|(a, _)| a == album_id) {
            self.tombstones.push(format!("spotify:album:{album_id}"));
        }
        self.saved_albums.retain(|(a, _)| a != album_id);
    }

    pub fn follow(&mut self, artist_id: &str) {
        self.change_log.push(format!("spotify:artist:{artist_id}"));
        self.tombstones
            .retain(|u| *u != format!("spotify:artist:{artist_id}"));
        if !self.followed.iter().any(|a| a == artist_id) {
            self.followed.push(artist_id.into());
        }
    }

    pub fn unfollow(&mut self, artist_id: &str) {
        self.change_log.push(format!("spotify:artist:{artist_id}"));
        if self.followed.iter().any(|a| a == artist_id) {
            self.tombstones.push(format!("spotify:artist:{artist_id}"));
        }
        self.followed.retain(|a| a != artist_id);
    }

    /// A playlist in the library (appended to the sidebar)
    pub fn add_playlist(&mut self, name: &str, owner_id: &str, owner_name: &str) -> String {
        let p = self.make_playlist(name, owner_id, owner_name);
        let id = p.id.clone();
        self.playlists.push(p);
        id
    }

    pub fn make_playlist(&mut self, name: &str, owner_id: &str, owner_name: &str) -> FakePlaylist {
        let id = self.new_id();
        FakePlaylist {
            image: Some(format!("https://i.example.invalid/playlist/{id}")),
            id,
            name: name.into(),
            description: String::new(),
            owner_id: owner_id.into(),
            owner_name: owner_name.into(),
            collaborative: false,
            snapshot: 1,
            items: Vec::new(),
        }
    }

    pub fn playlist_mut(&mut self, id: &str) -> &mut FakePlaylist {
        self.playlists
            .iter_mut()
            .chain(self.other_playlists.iter_mut())
            .find(|p| p.id == id)
            .expect("no such fake playlist")
    }

    pub fn remove_playlist(&mut self, id: &str) {
        self.playlists.retain(|p| p.id != id);
    }

    pub fn play(&mut self, track_id: &str, at: Millis, context: Option<(&str, &str)>) {
        let ctx = context.map(|(uri, kind)| api::Context {
            uri: uri.into(),
            kind: kind.into(),
        });
        let pos = self
            .plays
            .iter()
            .position(|(_, a, _)| *a < at)
            .unwrap_or(self.plays.len());
        self.plays.insert(pos, (track_id.into(), at, ctx));
    }

    // ---- Serving JSON ----------------------------------------------------

    fn simplified_playlist(&self, p: &FakePlaylist) -> api::SimplifiedPlaylist {
        let count = api::ItemsRef {
            href: Some(format!(
                "https://api.spotify.com/v1/playlists/{}/items",
                p.id
            )),
            total: p.items.len() as u32,
        };
        api::SimplifiedPlaylist {
            id: p.id.clone(),
            uri: format!("spotify:playlist:{}", p.id),
            name: p.name.clone(),
            description: Some(p.description.clone()),
            owner: PublicUser {
                id: p.owner_id.clone(),
                display_name: Some(p.owner_name.clone()),
                uri: Some(format!("spotify:user:{}", p.owner_id)),
            },
            collaborative: p.collaborative,
            public: Some(!p.collaborative),
            snapshot_id: p.snapshot_id(),
            images: p
                .image
                .iter()
                .map(|u| Image {
                    url: u.clone(),
                    width: None,
                    height: None,
                })
                .collect(),
            tracks: (!self.new_playlist_shape).then(|| count.clone()),
            items: self.new_playlist_shape.then_some(count),
        }
    }

    fn album_with_tracks(&self, id: &str) -> api::Album {
        let fa = &self.albums[id];
        let mut album = fa.album.clone();
        let items: Vec<api::Track> = fa
            .track_ids
            .iter()
            .take(50)
            .map(|t| self.simplified_track(t))
            .collect();
        album.tracks = Some(Paging {
            items,
            total: fa.track_ids.len() as u32,
            limit: 50,
            offset: 0,
            next: (fa.track_ids.len() > 50).then(|| {
                format!("https://api.spotify.com/v1/albums/{id}/tracks?offset=50&limit=50")
            }),
            href: Some(format!(
                "https://api.spotify.com/v1/albums/{id}/tracks?offset=0&limit=50"
            )),
        });
        album
    }

    fn simplified_track(&self, id: &str) -> api::Track {
        let mut t = self.tracks[id].clone();
        t.album = None;
        t
    }

    fn item_json(&self, item: &FakeItem) -> api::PlaylistItem {
        let content = match &item.content {
            FakeContent::Track(id) => self.tracks.get(id).cloned(),
            FakeContent::Episode(name) => Some(api::Track {
                id: Some("episode0000000000000000".into()),
                uri: Some("spotify:episode:episode0000000000000000".into()),
                name: name.clone(),
                kind: Some("episode".into()),
                duration_ms: 1_800_000,
                ..Default::default()
            }),
            FakeContent::Local { name, artist } => Some(api::Track {
                id: None,
                uri: Some(format!(
                    "spotify:local:{}::{}:200",
                    artist.replace(' ', "+"),
                    name.replace(' ', "+")
                )),
                name: name.clone(),
                artists: vec![api::SimplifiedArtist {
                    id: None,
                    uri: None,
                    name: artist.clone(),
                }],
                album: Some(api::SimplifiedAlbum {
                    name: String::new(),
                    ..Default::default()
                }),
                duration_ms: 200_000,
                is_local: true,
                kind: Some("track".into()),
                ..Default::default()
            }),
            FakeContent::Missing => None,
        };
        let is_local = matches!(item.content, FakeContent::Local { .. });
        api::PlaylistItem {
            added_at: Some(format_timestamp(item.added_at)),
            added_by: Some(PublicUser {
                id: item.added_by.clone(),
                display_name: None,
                uri: None,
            }),
            is_local,
            track: if self.new_playlist_shape {
                None
            } else {
                content.clone()
            },
            item: if self.new_playlist_shape {
                content
            } else {
                None
            },
        }
    }

    fn route(&self, path: &str, q: &HashMap<&str, &str>) -> SourceResult<Value> {
        let num = |k: &str, d: u32| q.get(k).and_then(|v| v.parse().ok()).unwrap_or(d);
        let (offset, limit) = (num("offset", 0), num("limit", 20).clamp(1, 100));
        let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
        let base = format!("https://api.spotify.com/v1/{}", path.trim_matches('/'));
        fn page<T: serde::Serialize>(
            all: Vec<T>,
            offset: u32,
            limit: u32,
            total: usize,
            base: &str,
        ) -> Value {
            let end = (offset as usize + all.len()).min(total);
            json!(Paging {
                items: all,
                total: total as u32,
                limit,
                offset,
                next: (end < total).then(|| format!("{base}?offset={end}&limit={limit}")),
                href: Some(format!("{base}?offset={offset}&limit={limit}")),
            })
        }
        let window =
            |len: usize| (offset as usize).min(len)..(offset as usize + limit as usize).min(len);
        Ok(match segs.as_slice() {
            ["me"] => json!(api::User {
                id: self.user_id.clone(),
                display_name: Some(self.user_name.clone()),
                country: Some("US".into()),
                product: Some("premium".into()),
            }),
            ["me", "tracks"] => {
                let items: Vec<api::SavedTrack> = self.liked[window(self.liked.len())]
                    .iter()
                    .map(|(id, at)| api::SavedTrack {
                        added_at: format_timestamp(*at),
                        track: self.tracks.get(id).cloned(),
                    })
                    .collect();
                page(items, offset, limit, self.liked.len(), &base)
            }
            ["me", "albums"] => {
                let items: Vec<api::SavedAlbum> = self.saved_albums
                    [window(self.saved_albums.len())]
                .iter()
                .map(|(id, at)| api::SavedAlbum {
                    added_at: format_timestamp(*at),
                    album: Some(self.album_with_tracks(id)),
                })
                .collect();
                page(items, offset, limit, self.saved_albums.len(), &base)
            }
            ["albums", id, "tracks"] => {
                let fa = self.albums.get(*id).ok_or(SourceError::NotFound)?;
                let items: Vec<api::Track> = fa.track_ids[window(fa.track_ids.len())]
                    .iter()
                    .map(|t| self.simplified_track(t))
                    .collect();
                page(items, offset, limit, fa.track_ids.len(), &base)
            }
            ["me", "playlists"] => {
                let items: Vec<api::SimplifiedPlaylist> = self.playlists
                    [window(self.playlists.len())]
                .iter()
                .map(|p| self.simplified_playlist(p))
                .collect();
                page(items, offset, limit, self.playlists.len(), &base)
            }
            ["playlists", id, "items"] | ["playlists", id, "tracks"] => {
                let p = self
                    .playlists
                    .iter()
                    .chain(self.other_playlists.iter())
                    .find(|p| p.id == *id)
                    .ok_or(SourceError::NotFound)?;
                let items: Vec<api::PlaylistItem> = p.items[window(p.items.len())]
                    .iter()
                    .map(|i| self.item_json(i))
                    .collect();
                page(items, offset, limit, p.items.len(), &base)
            }
            ["me", "following"] => {
                let limit = limit.min(50) as usize;
                let start = match q.get("after") {
                    Some(after) => self
                        .followed
                        .iter()
                        .position(|a| a == after)
                        .map_or(self.followed.len(), |p| p + 1),
                    None => 0,
                };
                let slice = &self.followed
                    [start.min(self.followed.len())..(start + limit).min(self.followed.len())];
                let more = start + slice.len() < self.followed.len();
                let after = more.then(|| slice.last().cloned()).flatten();
                json!({ "artists": {
                    "items": slice.iter().map(|a| &self.artists[a]).collect::<Vec<_>>(),
                    "total": self.followed.len(),
                    "limit": limit,
                    "next": after.as_ref().map(|a| format!("{base}?type=artist&after={a}&limit={limit}")),
                    "cursors": { "after": after },
                    "href": format!("{base}?type=artist&limit={limit}"),
                }})
            }
            ["me", "player", "recently-played"] => {
                let after: Option<Millis> = q.get("after").and_then(|v| v.parse().ok());
                let newer: Vec<&(String, Millis, Option<api::Context>)> = self
                    .plays
                    .iter()
                    .filter(|(_, at, _)| after.is_none_or(|a| *at > a))
                    .collect();
                // Spotify only keeps the last 50; with `after`, the oldest ones after the cursor
                let limit = (limit as usize).min(50);
                let chosen: Vec<_> = if after.is_some() {
                    newer[newer.len().saturating_sub(limit)..].to_vec()
                } else {
                    newer.into_iter().take(limit).collect()
                };
                let items: Vec<api::PlayHistory> = chosen
                    .iter()
                    .map(|(id, at, ctx)| api::PlayHistory {
                        track: self.tracks.get(id).cloned(),
                        played_at: format_timestamp(*at).replace('Z', ".000Z").to_string(),
                        context: ctx.clone(),
                    })
                    .collect();
                json!({
                    "items": items,
                    "limit": limit,
                    "next": null,
                    "cursors": { "after": chosen.first().map(|p| p.1.to_string()), "before": chosen.last().map(|p| p.1.to_string()) },
                    "href": base,
                })
            }
            _ => return Err(SourceError::NotFound),
        })
    }
}

/// Failures to inject, by request number (1-based, counting every request)
#[derive(Clone, Debug, Default)]
pub struct Faults {
    pub at: BTreeMap<u32, SourceError>,
}

/// The fake API: a [`FakeLibrary`] behind [`WebApi`], with a request log and
/// injectable failures. Wrap it in [`crate::WebApiSource`] to sync from it.
#[derive(Default)]
pub struct FakeSpotify {
    lib: Mutex<FakeLibrary>,
    log: Mutex<Vec<String>>,
    faults: Mutex<Faults>,
}

impl FakeSpotify {
    pub fn new(lib: FakeLibrary) -> Self {
        FakeSpotify {
            lib: Mutex::new(lib),
            ..Default::default()
        }
    }

    /// Change the library
    pub fn lib(&self) -> MutexGuard<'_, FakeLibrary> {
        self.lib.lock().unwrap()
    }

    /// Requests served so far (paths with query strings)
    pub fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    pub fn request_count(&self) -> usize {
        self.log.lock().unwrap().len()
    }

    pub fn clear_log(&self) {
        self.log.lock().unwrap().clear();
    }

    /// Make the `n`th request from now (1 = the next one) fail with `error`
    pub fn fail_in(&self, n: u32, error: SourceError) {
        let base = self.request_count() as u32;
        self.faults.lock().unwrap().at.insert(base + n, error);
    }
}

impl WebApi for FakeSpotify {
    fn get(&self, path: &str) -> SourceResult<Vec<u8>> {
        let n = {
            let mut log = self.log.lock().unwrap();
            log.push(path.to_string());
            log.len() as u32
        };
        if let Some(e) = self.faults.lock().unwrap().at.remove(&n) {
            return Err(e);
        }
        let (route, query) = path.split_once('?').unwrap_or((path, ""));
        let q: HashMap<&str, &str> = query
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .collect();
        let body = self.lib().route(route, &q)?;
        Ok(serde_json::to_vec(&body).expect("serialize"))
    }
}

/// `made_for_you` isn't a Web API endpoint, so it isn't part of [`WebApi`]:
/// this source serves it from the fake directly.
pub struct FakeSource<'a>(pub &'a FakeSpotify);

impl crate::LibrarySource for FakeSource<'_> {
    fn me(&self) -> SourceResult<api::User> {
        crate::WebApiSource(self.0).me()
    }
    fn saved_tracks(&self, o: u32, l: u32) -> SourceResult<Paging<api::SavedTrack>> {
        crate::WebApiSource(self.0).saved_tracks(o, l)
    }
    fn saved_albums(&self, o: u32, l: u32) -> SourceResult<Paging<api::SavedAlbum>> {
        crate::WebApiSource(self.0).saved_albums(o, l)
    }
    fn album_tracks(&self, id: &str, o: u32, l: u32) -> SourceResult<Paging<api::Track>> {
        crate::WebApiSource(self.0).album_tracks(id, o, l)
    }
    fn playlists(&self, o: u32, l: u32) -> SourceResult<Paging<api::SimplifiedPlaylist>> {
        crate::WebApiSource(self.0).playlists(o, l)
    }
    fn playlist_items(&self, id: &str, o: u32, l: u32) -> SourceResult<Paging<api::PlaylistItem>> {
        crate::WebApiSource(self.0).playlist_items(id, o, l)
    }
    fn followed_artists(
        &self,
        after: Option<&str>,
        l: u32,
    ) -> SourceResult<api::CursorPaging<api::Artist>> {
        crate::WebApiSource(self.0).followed_artists(after, l)
    }
    fn recently_played(
        &self,
        after: Option<i64>,
        l: u32,
    ) -> SourceResult<api::CursorPaging<api::PlayHistory>> {
        crate::WebApiSource(self.0).recently_played(after, l)
    }
    fn made_for_you(&self) -> SourceResult<Vec<api::SimplifiedPlaylist>> {
        let lib = self.0.lib();
        if !lib.serve_made_for_you {
            return Err(SourceError::Unsupported);
        }
        Ok(lib
            .made_for_you
            .iter()
            .filter_map(|id| {
                lib.playlists
                    .iter()
                    .chain(lib.other_playlists.iter())
                    .find(|p| &p.id == id)
            })
            .map(|p| lib.simplified_playlist(p))
            .collect())
    }
}

impl<T: WebApi + ?Sized> WebApi for &T {
    fn get(&self, path: &str) -> SourceResult<Vec<u8>> {
        (**self).get(path)
    }
}

// ---- The same library, the way Spotify's own client endpoints serve it ----

/// [`FakeSpotify`]'s library served the way `markify_core::api::Live` reads
/// the owner's Spotify (spclient's collection pager, batched metadata, the
/// playlist service, recently played contexts, the pathfinder home feed),
/// already mapped into the library's types the way an adapter over `Live`
/// maps them (`docs/library-integration.md`):
///
/// - Liked Songs, saved albums, followed artists: cursor pages of 300 URIs,
///   oldest first, dates in whole seconds, no totals, removal markers for
///   things removed lately; objects only through the lookups
/// - lookups: tracks whose album is a bare reference (URI, name, art), local
///   files answered from the URI, unknown URIs left out; albums with all
///   their tracks; artists with images and genres
/// - playlists: the rootlist with revisions; items as bare references
///   (unavailable tracks are URIs metadata doesn't know)
/// - recently played: the last track of each recent context
/// - made for you: from a feed, without revisions
///
/// Requests go into the same log as the Web API fake's (as `client:<what>`),
/// and [`FakeSpotify::fail_in`] works the same way.
pub struct FakeClient<'a>(pub &'a FakeSpotify);

/// Page size of Spotify's collection pager
pub const CLIENT_PAGE: usize = 300;

impl FakeClient<'_> {
    fn hit(&self, what: String) -> SourceResult<MutexGuard<'_, FakeLibrary>> {
        let n = {
            let mut log = self.0.log.lock().unwrap();
            log.push(format!("client:{what}"));
            log.len() as u32
        };
        if let Some(e) = self.0.faults.lock().unwrap().at.remove(&n) {
            return Err(e);
        }
        Ok(self.0.lib())
    }

    /// One page of a collection set: the URIs oldest first, then removal markers
    fn collection<T>(
        &self,
        set: &str,
        at: PageAt<'_>,
        entries: impl FnOnce(&FakeLibrary) -> (Vec<(String, Millis)>, &'static str),
    ) -> SourceResult<Page<ingest::Saved<T>>> {
        let token = match at {
            PageAt::Start => "",
            PageAt::Cursor(c) => c,
            PageAt::ChangesSince(since) => {
                let lib = self.hit(format!("collection {set} changes {since}"))?;
                if !lib.serve_changes {
                    return Err(SourceError::Unsupported);
                }
                let from: usize = since
                    .rsplit('-')
                    .next()
                    .and_then(|n| n.parse().ok())
                    .ok_or(SourceError::NotFound)?;
                let (list, prefix) = entries(&lib);
                let dates: BTreeMap<&str, Millis> =
                    list.iter().map(|(u, at)| (u.as_str(), *at)).collect();
                // The latest state of each URI touched since, in the order last touched
                let mut touched: Vec<&String> = Vec::new();
                for u in lib
                    .change_log
                    .iter()
                    .skip(from)
                    .filter(|u| u.starts_with(prefix))
                {
                    touched.retain(|t| *t != u);
                    touched.push(u);
                }
                let items = touched
                    .into_iter()
                    .map(|u| match dates.get(u.as_str()) {
                        Some(at) => ingest::Saved::new(u.clone(), Some(at / 1000 * 1000)),
                        None => ingest::Saved {
                            removed: true,
                            ..ingest::Saved::new(u.clone(), None)
                        },
                    })
                    .collect();
                return Ok(Page {
                    items,
                    next: None,
                    total: None,
                    sync_token: Some(format!("sync-{set}-{}", lib.change_log.len())),
                });
            }
            PageAt::Offset(_) => return Err(SourceError::Unsupported),
        };
        let lib = self.hit(format!("collection {set} {token}"))?;
        let tok = if lib.token_epoch == 0 {
            "tok".to_string()
        } else {
            format!("e{}tok", lib.token_epoch)
        };
        let start: usize = if token.is_empty() {
            0
        } else {
            token
                .strip_prefix(&tok)
                .and_then(|n| n.parse().ok())
                .ok_or(SourceError::NotFound)?
        };
        let (mut list, prefix) = entries(&lib);
        list.reverse();
        let mut all: Vec<ingest::Saved<T>> = list
            .into_iter()
            .map(|(uri, at)| ingest::Saved::new(uri, Some(at / 1000 * 1000)))
            .collect();
        all.extend(
            lib.tombstones
                .iter()
                .filter(|u| u.starts_with(prefix))
                .map(|u| ingest::Saved {
                    removed: true,
                    ..ingest::Saved::new(u.clone(), None)
                }),
        );
        let len = all.len();
        let end = (start + CLIENT_PAGE).min(len);
        let items: Vec<_> = all.drain(start.min(end)..end).collect();
        Ok(Page {
            items,
            next: (end < len).then(|| format!("{tok}{end}")),
            total: None,
            sync_token: Some(format!("sync-{set}-{}", lib.change_log.len())),
        })
    }

    fn core_track(lib: &FakeLibrary, uri: &str) -> Option<ingest::Track> {
        if let Some(rest) = uri.strip_prefix("spotify:local:") {
            // spotify:local:artist:album:title:seconds, '+' for spaces
            let parts: Vec<String> = rest.split(':').map(|p| p.replace('+', " ")).collect();
            let [artist, album, title, secs] = parts.as_slice() else {
                return None;
            };
            return Some(ingest::Track {
                uri: uri.to_string(),
                name: title.clone(),
                artists: vec![crate::model::ArtistRef {
                    uri: String::new(),
                    name: artist.clone(),
                }],
                album: Some(ingest::AlbumRef {
                    name: album.clone(),
                    ..Default::default()
                }),
                duration_ms: secs.parse::<u64>().unwrap_or(0) * 1000,
                disc_number: 1,
                playable: false,
                ..Default::default()
            });
        }
        let asked = uri.strip_prefix("spotify:track:")?;
        let id = lib.relinked.get(asked).map_or(asked, |s| s.as_str());
        let mut t = lib.tracks.get(id)?.to_ingest()?;
        if id != asked {
            t.linked_from = Some(uri.to_string());
        }
        // Core's track metadata carries only the album's URI, name, cover
        // and artists
        if let Some(al) = &mut t.album {
            *al = ingest::AlbumRef {
                uri: al.uri.clone(),
                name: al.name.clone(),
                images: al.images.clone(),
                artists: al.artists.clone(),
                ..Default::default()
            };
        }
        t.popularity = None;
        Some(t)
    }

    fn core_album(lib: &FakeLibrary, id: &str) -> Option<ingest::Album> {
        let fa = lib.albums.get(id)?;
        let mut album = ingest::Album::from(&fa.album);
        album.total_tracks = Some(fa.track_ids.len() as u32);
        album.tracks = fa
            .track_ids
            .iter()
            .filter_map(|t| Self::core_track(lib, &format!("spotify:track:{t}")))
            .collect();
        Some(album)
    }

    fn core_playlist(lib: &FakeLibrary, p: &FakePlaylist) -> ingest::Playlist {
        ingest::Playlist {
            folders: Some(lib.folders.get(&p.id).cloned().unwrap_or_default()),
            ..ingest::Playlist::from(&lib.simplified_playlist(p))
        }
    }
}

impl TypedLibrarySource for FakeClient<'_> {
    fn caps(&self) -> SourceCaps {
        SourceCaps {
            saved_changes: self.0.lib().serve_changes,
            ..SourceCaps::default()
        }
    }

    fn me(&self) -> SourceResult<ingest::Profile> {
        let lib = self.hit("me".into())?;
        Ok(ingest::Profile {
            id: lib.user_id.clone(),
            name: lib.user_name.clone(),
        })
    }

    fn liked_tracks(
        &self,
        at: PageAt<'_>,
        _: u32,
    ) -> SourceResult<Page<ingest::Saved<ingest::Track>>> {
        self.collection("liked", at, |l| {
            (
                l.liked
                    .iter()
                    .map(|(id, at)| (format!("spotify:track:{id}"), *at))
                    .collect(),
                "spotify:track:",
            )
        })
    }

    fn saved_albums(
        &self,
        at: PageAt<'_>,
        _: u32,
    ) -> SourceResult<Page<ingest::Saved<ingest::Album>>> {
        self.collection("albums", at, |l| {
            (
                l.saved_albums
                    .iter()
                    .map(|(id, at)| (format!("spotify:album:{id}"), *at))
                    .collect(),
                "spotify:album:",
            )
        })
    }

    fn followed_artists(
        &self,
        at: PageAt<'_>,
        _: u32,
    ) -> SourceResult<Page<ingest::Saved<ingest::Artist>>> {
        self.collection("artists", at, |l| {
            // Follow order stands in for follow dates (the Web API fake has none)
            let n = l.followed.len() as Millis;
            (
                l.followed
                    .iter()
                    .enumerate()
                    .map(|(i, id)| {
                        (
                            format!("spotify:artist:{id}"),
                            1_600_000_000_000 + (n - i as Millis) * 1000,
                        )
                    })
                    .collect(),
                "spotify:artist:",
            )
        })
    }

    fn playlists(&self, at: PageAt<'_>, _: u32) -> SourceResult<Page<ingest::Playlist>> {
        let lib = self.hit("rootlist".into())?;
        if at != PageAt::Start {
            return Ok(Page::default());
        }
        Ok(Page::all(
            lib.playlists
                .iter()
                .map(|p| Self::core_playlist(&lib, p))
                .collect(),
        ))
    }

    fn playlist_items(
        &self,
        playlist_uri: &str,
        at: PageAt<'_>,
        _: u32,
    ) -> SourceResult<Page<ingest::PlaylistItem>> {
        let id = playlist_uri.rsplit(':').next().unwrap_or_default();
        let lib = self.hit(format!("playlist {id}"))?;
        if let Some(e) = lib.playlist_errors.get(id) {
            return Err(e.clone());
        }
        if at != PageAt::Start {
            return Ok(Page::default());
        }
        let p = lib
            .playlists
            .iter()
            .chain(lib.other_playlists.iter())
            .find(|p| p.id == id)
            .ok_or(SourceError::NotFound)?;
        Ok(Page::all(
            p.items
                .iter()
                .map(|i| ingest::PlaylistItem {
                    uri: match &i.content {
                        FakeContent::Track(t) => format!("spotify:track:{t}"),
                        FakeContent::Episode(_) => "spotify:episode:episode0000000000000000".into(),
                        FakeContent::Local { name, artist } => format!(
                            "spotify:local:{}::{}:200",
                            artist.replace(' ', "+"),
                            name.replace(' ', "+")
                        ),
                        // Gone from Spotify: metadata doesn't know it
                        FakeContent::Missing => "spotify:track:0000000000000000000000".into(),
                    },
                    added_at: Some(i.added_at / 1000 * 1000),
                    added_by: Some(i.added_by.clone()).filter(|s| !s.is_empty()),
                    track: None,
                })
                .collect(),
        ))
    }

    fn tracks(&self, uris: &[String]) -> SourceResult<Vec<ingest::Track>> {
        let lib = self.hit(format!("metadata tracks {}", uris.len()))?;
        Ok(uris
            .iter()
            .filter_map(|u| Self::core_track(&lib, u))
            .collect())
    }

    fn albums(&self, uris: &[String]) -> SourceResult<Vec<ingest::Album>> {
        let lib = self.hit(format!("metadata albums {}", uris.len()))?;
        Ok(uris
            .iter()
            .filter_map(|u| Self::core_album(&lib, u.rsplit(':').next()?))
            .collect())
    }

    fn artists(&self, uris: &[String]) -> SourceResult<Vec<ingest::Artist>> {
        let lib = self.hit(format!("metadata artists {}", uris.len()))?;
        Ok(uris
            .iter()
            .filter_map(|u| lib.artists.get(u.rsplit(':').next()?))
            // Core's artist metadata has no genres or follower counts
            .map(|a| ingest::Artist {
                genres: Vec::new(),
                followers: None,
                ..ingest::Artist::from(a)
            })
            .collect())
    }

    fn recently_played(
        &self,
        _after: Option<Millis>,
        _: u32,
    ) -> SourceResult<Vec<ingest::RecentPlay>> {
        let lib = self.hit("recently played".into())?;
        let mut seen = std::collections::HashSet::new();
        Ok(lib
            .plays
            .iter()
            .filter_map(|(id, at, ctx)| {
                let ctx = ctx.as_ref()?;
                seen.insert(ctx.uri.clone()).then(|| ingest::RecentPlay {
                    track_uri: format!("spotify:track:{id}"),
                    played_at: *at,
                    context_uri: Some(ctx.uri.clone()),
                    track: None,
                })
            })
            .take(50)
            .collect())
    }

    fn made_for_you(&self) -> SourceResult<Vec<ingest::Playlist>> {
        let lib = self.hit("made for you".into())?;
        if !lib.serve_made_for_you {
            return Err(SourceError::Unsupported);
        }
        Ok(lib
            .made_for_you
            .iter()
            .filter_map(|id| {
                lib.playlists
                    .iter()
                    .chain(lib.other_playlists.iter())
                    .find(|p| &p.id == id)
            })
            .map(|p| ingest::Playlist {
                // The home feed has no revisions
                revision: String::new(),
                personalized: Some(true),
                ..Self::core_playlist(&lib, p)
            })
            .collect())
    }
}

// ---- Synthetic libraries ---------------------------------------------------

/// SplitMix64: small, fast, deterministic
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// 0..n
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }
    pub fn chance(&mut self, p: f64) -> bool {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64 * 1.0 < p
    }
    pub fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.below(v.len())]
    }
}

#[derive(Clone, Debug)]
pub struct SyntheticSpec {
    pub tracks: usize,
    pub liked_fraction: f64,
    pub saved_albums: usize,
    pub playlists: usize,
    pub followed_artists: usize,
    pub plays: usize,
    pub seed: u64,
    /// Newest timestamp in the library (likes, plays)
    pub now: Millis,
}

impl Default for SyntheticSpec {
    fn default() -> Self {
        SyntheticSpec {
            tracks: 20_000,
            liked_fraction: 0.6,
            saved_albums: 400,
            playlists: 120,
            followed_artists: 250,
            plays: 50,
            seed: 7,
            now: 1_764_892_800_000, // 2025-12-05
        }
    }
}

const WORDS: &[&str] = &[
    "love",
    "night",
    "light",
    "heart",
    "dream",
    "fire",
    "summer",
    "rain",
    "city",
    "blue",
    "gold",
    "river",
    "moon",
    "star",
    "shadow",
    "dance",
    "echo",
    "wild",
    "ocean",
    "silver",
    "glass",
    "storm",
    "paper",
    "ghost",
    "honey",
    "midnight",
    "electric",
    "velvet",
    "highway",
    "garden",
    "mirror",
    "thunder",
    "neon",
    "crystal",
    "winter",
    "sunrise",
    "forever",
    "lonely",
    "golden",
    "satellite",
    "paradise",
    "machine",
    "kingdom",
    "harbor",
    "signal",
    "violet",
    "orbit",
    "canyon",
    "lantern",
    "meadow",
    "comet",
    "tide",
    "ember",
    "willow",
    "atlas",
    "sparrow",
    "cathedral",
    "frequency",
    "horizon",
    "voltage",
    "bloom",
    "static",
    "marble",
    "copper",
    "fever",
    "lullaby",
    "wolves",
    "anchor",
    "desert",
    "island",
    "parade",
    "prism",
    "radio",
    "saint",
    "temple",
    "venus",
    "wonder",
    "café",
    "mañana",
    "noël",
    "über",
    "déjà",
    "señorita",
    "rosé",
    "naïve",
    "jalapeño",
    "smörgåsbord",
    "fiancé",
    "coração",
    "dreamer",
    "runaway",
    "heartbeat",
    "skyline",
    "afterglow",
    "undertow",
    "wildfire",
    "daydream",
    "nightfall",
    "starlight",
    "moonlight",
    "firefly",
    "goodbye",
    "hello",
    "tonight",
    "tomorrow",
    "yesterday",
    "slow",
    "fast",
    "bright",
    "dark",
    "young",
    "old",
    "sweet",
    "bitter",
    "broken",
    "endless",
    "hollow",
    "quiet",
    "loud",
    "falling",
    "rising",
    "burning",
    "drifting",
    "waiting",
    "running",
    "dancing",
    "singing",
    "chasing",
];
const PUNCTUATED: &[&str] = &[
    "don't",
    "can't",
    "won't",
    "it's",
    "rock'n'roll",
    "hip-hop",
    "lo-fi",
    "x/y",
    "a.m.",
    "p.m.",
];

fn title_case(w: &str) -> String {
    let mut c = w.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

fn phrase(rng: &mut Rng, min: usize, max: usize) -> String {
    let n = min + rng.below(max - min + 1);
    let mut words: Vec<String> = Vec::with_capacity(n);
    for _ in 0..n {
        let w = if rng.chance(0.04) {
            rng.pick(PUNCTUATED)
        } else {
            rng.pick(WORDS)
        };
        words.push(title_case(w));
    }
    words.join(" ")
}

/// A believable library of `spec.tracks` tracks: albums by artists, liked
/// songs with some same-second bulk adds, saved albums, owned, followed and
/// Spotify playlists (with episodes, local files and missing tracks mixed
/// in), followed artists and recent plays. Deterministic for a seed.
pub fn synthetic(spec: &SyntheticSpec) -> FakeLibrary {
    let mut rng = Rng::new(spec.seed);
    let mut lib = FakeLibrary::new("owner", "The Owner");
    let artist_count = (spec.tracks / 12).max(3);
    let mut artists = Vec::with_capacity(artist_count);
    for i in 0..artist_count {
        let name = match i % 25 {
            0 => format!("The {}", phrase(&mut rng, 1, 2)),
            1 => format!(
                "{}/{}",
                title_case(rng.pick(WORDS)),
                title_case(rng.pick(WORDS))
            )
            .to_uppercase(),
            2 => format!(
                "{}-{}",
                title_case(rng.pick(WORDS)),
                title_case(rng.pick(WORDS))
            ),
            _ => phrase(&mut rng, 1, 3),
        };
        artists.push(lib.add_artist(&name));
    }
    let mut all_tracks = Vec::with_capacity(spec.tracks);
    let mut albums = Vec::new();
    while all_tracks.len() < spec.tracks {
        let artist = rng.pick(&artists).clone();
        let n = (6 + rng.below(9))
            .min(spec.tracks - all_tracks.len())
            .max(1);
        let names: Vec<String> = (0..n)
            .map(|_| {
                let mut t = phrase(&mut rng, 1, 5);
                if rng.chance(0.05) {
                    t.push_str(" (Remix)");
                }
                t
            })
            .collect();
        let feats: Vec<Vec<String>> = (0..n)
            .map(|_| {
                if rng.chance(0.15) {
                    vec![rng.pick(&artists).clone()]
                } else {
                    vec![]
                }
            })
            .collect();
        let tracks: Vec<(&str, Vec<&str>)> = names
            .iter()
            .zip(&feats)
            .map(|(n, f)| (n.as_str(), f.iter().map(String::as_str).collect()))
            .collect();
        let tracks: Vec<(&str, &[&str])> = tracks.iter().map(|(n, f)| (*n, f.as_slice())).collect();
        let year = 1965 + rng.below(60);
        let (album, ids) = lib.add_album(
            &phrase(&mut rng, 1, 4),
            &[&artist],
            &tracks,
            &format!("{year}-{:02}-{:02}", 1 + rng.below(12), 1 + rng.below(28)),
        );
        albums.push(album);
        all_tracks.extend(ids);
    }

    // Liked Songs over six years, newest first, with a few bulk adds sharing a second
    let span: Millis = 6 * 365 * 24 * 3600 * 1000;
    let mut liked: Vec<(String, Millis)> = Vec::new();
    for t in &all_tracks {
        if rng.chance(spec.liked_fraction) {
            liked.push((
                t.clone(),
                spec.now - (rng.next_u64() % span as u64) as Millis / 1000 * 1000,
            ));
        }
    }
    let mut i = 0;
    while i < liked.len() {
        if rng.chance(0.01) {
            let at = liked[i].1;
            let n = 5 + rng.below(60);
            for item in liked.iter_mut().skip(i).take(n) {
                item.1 = at;
            }
            i += n;
        } else {
            i += 1;
        }
    }
    liked.sort_by_key(|b| std::cmp::Reverse(b.1));
    lib.liked = liked;

    let mut saved = Vec::new();
    for _ in 0..spec.saved_albums.min(albums.len()) {
        let a = rng.pick(&albums).clone();
        if !saved.iter().any(|(x, _): &(String, Millis)| *x == a) {
            saved.push((
                a,
                spec.now - (rng.next_u64() % span as u64) as Millis / 1000 * 1000,
            ));
        }
    }
    saved.sort_by_key(|b| std::cmp::Reverse(b.1));
    lib.saved_albums = saved;

    for p in 0..spec.playlists {
        let (owner, owner_name, name) = match p % 10 {
            0..=6 => (
                "owner".to_string(),
                "The Owner".to_string(),
                phrase(&mut rng, 1, 3),
            ),
            7 | 8 => (
                format!("friend{}", p % 5),
                format!("Friend {}", p % 5),
                phrase(&mut rng, 1, 3),
            ),
            _ if p % 20 == 9 => (
                "spotify".to_string(),
                "Spotify".to_string(),
                format!("Daily Mix {}", p / 20 + 1),
            ),
            _ => (
                "spotify".to_string(),
                "Spotify".to_string(),
                format!("{} Hits", phrase(&mut rng, 1, 2)),
            ),
        };
        let id = lib.add_playlist(&name, &owner, &owner_name);
        let n = 10 + rng.below(290);
        let base = spec.now - (rng.next_u64() % span as u64) as Millis / 1000 * 1000;
        let mut items = Vec::with_capacity(n);
        for k in 0..n {
            let content = if rng.chance(0.005) {
                FakeContent::Episode("A Podcast Episode".into())
            } else if rng.chance(0.005) {
                FakeContent::Local {
                    name: phrase(&mut rng, 1, 3),
                    artist: phrase(&mut rng, 1, 2),
                }
            } else if rng.chance(0.003) {
                FakeContent::Missing
            } else {
                FakeContent::Track(rng.pick(&all_tracks).clone())
            };
            items.push(FakeItem {
                content,
                added_at: base + k as Millis * 60_000,
                added_by: owner.clone(),
            });
        }
        let pl = lib.playlist_mut(&id);
        pl.items = items;
        pl.description = if name.starts_with("Daily Mix") {
            "Made for The Owner".into()
        } else {
            String::new()
        };
    }

    for _ in 0..spec.followed_artists.min(artists.len()) {
        let a = rng.pick(&artists).clone();
        lib.follow(&a);
    }

    let contexts: Vec<(String, String)> = lib
        .playlists
        .iter()
        .take(10)
        .map(|p| (format!("spotify:playlist:{}", p.id), "playlist".to_string()))
        .chain(
            albums
                .iter()
                .take(10)
                .map(|a| (format!("spotify:album:{a}"), "album".to_string())),
        )
        .collect();
    for k in 0..spec.plays {
        let t = rng.pick(&all_tracks).clone();
        let ctx = if rng.chance(0.8) {
            Some(rng.pick(&contexts).clone())
        } else {
            None
        };
        lib.play(
            &t,
            spec.now - k as Millis * 240_000,
            ctx.as_ref().map(|(u, k)| (u.as_str(), k.as_str())),
        );
    }
    lib
}
