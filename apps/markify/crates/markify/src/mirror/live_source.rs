//! `LiveLibrarySource`: markify-library's typed source over markify-core's `Live`
//! (Spotify's own client endpoints, read-only).
//!
//! From docs/library-integration/live_source.rs (library 9bb58af). Changed
//! here: 410 Gone counts as not found and 408 as transient, and a
//! collection whose next page token repeats the current one ends there
//! (as core's own `collection()` does).
//!
//! What it does with core's data, in short:
//! - Liked Songs and saved albums share one collection set; their pages are
//!   read once per sync and served to both from a cache (cleared in `me()`,
//!   which sync calls first). Pages without the wanted kind are skipped.
//! - Collection dates are seconds (0 = unknown); the library wants ms or None.
//! - Removal markers (`is_removed`) pass through; sync ignores them in full reads.
//! - Playlist items come back as bare URIs; sync looks up only the tracks it
//!   doesn't already have. Episodes are skipped by sync; tracks Spotify no
//!   longer knows are left out by core's metadata, and keep their position.
//! - Metadata answers a relinked track with another id; tracks are paired
//!   with the URI that was asked for, which becomes `linked_from`.
//! - Local files (`spotify:local:…`, also in Liked Songs) are built from their URI.
//! - Albums come with their track URIs; their tracks are looked up in one go
//!   so album pages are complete.
//! - The rootlist gives revisions and folders. The Made for you feed has no
//!   revisions (sync refreshes those mixes on a timer) and marks them personalized.

use markify_core::api::collection::{CollectionItem, CollectionPage, SET_ARTISTS, SET_COLLECTION};
use markify_core::api::{Live, NotFound, PlaylistContents, RateLimited, RecentContext, RootEntry};
use markify_core::model::{self as core, AlbumKind, Art};
use markify_core::source::Source;
use markify_library::ingest;
use markify_library::{
    ArtistRef, Image, Millis, Page, PageAt, SourceCaps, SourceError, SourceResult,
    TypedLibrarySource,
};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

/// The calls sync needs from core. `Live` implements it; tests use a fake.
pub trait CoreLibrary: Send + Sync {
    fn me(&self) -> anyhow::Result<core::User>;
    fn collection_page(&self, set: &str, token: &str) -> anyhow::Result<CollectionPage>;
    fn rootlist(&self) -> anyhow::Result<Vec<RootEntry>>;
    fn playlist_contents(&self, uri: &str) -> anyhow::Result<PlaylistContents>;
    /// Each track found, with the URI it was asked for (relinked tracks
    /// answer with another URI). Local files are built from their URI.
    fn tracks_by_uri(&self, uris: &[String]) -> anyhow::Result<Vec<(String, core::Track)>>;
    /// Albums (tracks empty) with their track URIs
    fn albums_with_tracks(
        &self,
        uris: &[String],
    ) -> anyhow::Result<Vec<(core::Album, Vec<String>)>>;
    fn artists(&self, uris: &[String]) -> anyhow::Result<Vec<core::Artist>>;
    fn recent_contexts(&self) -> anyhow::Result<Vec<RecentContext>>;
    fn made_for_you(&self) -> anyhow::Result<Vec<core::Playlist>>;
}

impl CoreLibrary for Live {
    fn me(&self) -> anyhow::Result<core::User> {
        Source::me(self)
    }
    fn collection_page(&self, set: &str, token: &str) -> anyhow::Result<CollectionPage> {
        Live::collection_page(self, set, token)
    }
    fn rootlist(&self) -> anyhow::Result<Vec<RootEntry>> {
        Live::rootlist(self)
    }
    fn playlist_contents(&self, uri: &str) -> anyhow::Result<PlaylistContents> {
        self.spclient().playlist_contents(uri)
    }
    fn tracks_by_uri(&self, uris: &[String]) -> anyhow::Result<Vec<(String, core::Track)>> {
        // One batched lookup fills core's cache (keyed by the URI asked
        // for); asking per URI afterwards is a cache hit, which pairs each
        // answer with its question even when Spotify relinked it.
        let meta = self.metadata();
        meta.tracks(uris)?;
        let mut out = Vec::with_capacity(uris.len());
        for u in uris {
            if let Some(t) = meta.tracks(std::slice::from_ref(u))?.pop() {
                out.push((u.clone(), t));
            }
        }
        Ok(out)
    }
    fn albums_with_tracks(
        &self,
        uris: &[String],
    ) -> anyhow::Result<Vec<(core::Album, Vec<String>)>> {
        self.metadata().albums_with_tracks(uris)
    }
    fn artists(&self, uris: &[String]) -> anyhow::Result<Vec<core::Artist>> {
        Ok(self
            .metadata()
            .artists(uris)?
            .into_iter()
            .map(|a| a.artist)
            .collect())
    }
    fn recent_contexts(&self) -> anyhow::Result<Vec<RecentContext>> {
        Live::recent_contexts(self)
    }
    fn made_for_you(&self) -> anyhow::Result<Vec<core::Playlist>> {
        Live::made_for_you(self)
    }
}

/// markify-library's source over core
pub struct LiveLibrarySource<C: CoreLibrary = Live> {
    core: C,
    /// Collection pages read during this sync, by (set, page token)
    pages: Mutex<HashMap<(String, String), CollectionPage>>,
    /// Page tokens Spotify handed out during this sync, by set. Only these
    /// are used: a token kept from an earlier, interrupted sync may have
    /// expired, and an expired token answered with a short or empty page
    /// would look like the end of the collection (and drop everything after
    /// it). Refusing it makes sync start that collection over instead.
    issued: Mutex<HashSet<(String, String)>>,
}

impl<C: CoreLibrary> LiveLibrarySource<C> {
    pub fn new(core: C) -> Self {
        LiveLibrarySource {
            core,
            pages: Mutex::new(HashMap::new()),
            issued: Mutex::new(HashSet::new()),
        }
    }

    /// The core underneath (tests read their fake back through it)
    #[cfg(test)]
    pub fn core(&self) -> &C {
        &self.core
    }

    fn raw_page(&self, set: &str, token: &str) -> SourceResult<CollectionPage> {
        let key = (set.to_string(), token.to_string());
        if let Some(p) = self
            .pages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
        {
            return Ok(p.clone());
        }
        let mut issued = self.issued.lock().unwrap_or_else(|e| e.into_inner());
        if !token.is_empty() && !issued.contains(&key) {
            // From an earlier sync: sync reads this collection from the top
            return Err(SourceError::NotFound);
        }
        let page = self
            .core
            .collection_page(set, token)
            .map_err(source_error)?;
        if !page.next_page_token.is_empty() {
            issued.insert((set.to_string(), page.next_page_token.clone()));
        }
        self.pages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, page.clone());
        Ok(page)
    }

    /// The next page of a collection set holding any of `prefixes`
    fn collection<T>(
        &self,
        set: &str,
        prefixes: &[&str],
        at: PageAt<'_>,
    ) -> SourceResult<Page<ingest::Saved<T>>> {
        let mut token = match at {
            PageAt::Start => String::new(),
            PageAt::Cursor(c) => c.to_string(),
            // No delta reads or offsets in core (yet)
            _ => return Err(SourceError::Unsupported),
        };
        loop {
            let page = self.raw_page(set, &token)?;
            let items: Vec<ingest::Saved<T>> = page
                .items
                .iter()
                .filter(|i| prefixes.iter().any(|p| i.uri.starts_with(p)))
                .map(saved)
                .collect();
            // An empty token ends the set, and so does Spotify handing back
            // the token it was just asked with (core's pager guards the same)
            let next = Some(page.next_page_token.clone()).filter(|t| !t.is_empty() && *t != token);
            match next {
                // A page of only the other kind (the set mixes tracks and albums)
                Some(n) if items.is_empty() => token = n,
                next => {
                    return Ok(Page {
                        items,
                        next,
                        total: None,
                        sync_token: Some(page.sync_token).filter(|t| !t.is_empty()),
                    })
                }
            }
        }
    }
}

impl<C: CoreLibrary> TypedLibrarySource for LiveLibrarySource<C> {
    fn caps(&self) -> SourceCaps {
        SourceCaps {
            saved_offsets: false,
            saved_newest_first: false,
            saved_changes: false,
            item_offsets: false,
            // Core batches 200 per request, three at a time
            lookup_batch: 600,
        }
    }

    fn me(&self) -> SourceResult<ingest::Profile> {
        // Sync starts here: forget the last sync's collection pages
        self.pages.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.issued
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        let me = self.core.me().map_err(source_error)?;
        Ok(ingest::Profile {
            id: me.id,
            name: me.name,
        })
    }

    fn liked_tracks(
        &self,
        at: PageAt<'_>,
        _: u32,
    ) -> SourceResult<Page<ingest::Saved<ingest::Track>>> {
        self.collection(SET_COLLECTION, &["spotify:track:", "spotify:local:"], at)
    }

    fn saved_albums(
        &self,
        at: PageAt<'_>,
        _: u32,
    ) -> SourceResult<Page<ingest::Saved<ingest::Album>>> {
        self.collection(SET_COLLECTION, &["spotify:album:"], at)
    }

    fn followed_artists(
        &self,
        at: PageAt<'_>,
        _: u32,
    ) -> SourceResult<Page<ingest::Saved<ingest::Artist>>> {
        self.collection(SET_ARTISTS, &["spotify:artist:"], at)
    }

    fn playlists(&self, at: PageAt<'_>, _: u32) -> SourceResult<Page<ingest::Playlist>> {
        if at != PageAt::Start {
            return Ok(Page::default());
        }
        let root = self.core.rootlist().map_err(source_error)?;
        Ok(Page::all(root.into_iter().map(root_playlist).collect()))
    }

    fn playlist_items(
        &self,
        playlist_uri: &str,
        at: PageAt<'_>,
        _: u32,
    ) -> SourceResult<Page<ingest::PlaylistItem>> {
        if at != PageAt::Start {
            return Ok(Page::default());
        }
        // All of it in one go (core follows truncated responses itself)
        let contents = self
            .core
            .playlist_contents(playlist_uri)
            .map_err(source_error)?;
        Ok(Page::all(
            contents
                .items
                .into_iter()
                .map(|i| ingest::PlaylistItem {
                    uri: i.uri,
                    added_at: ms(i.added_at),
                    added_by: Some(i.added_by).filter(|s| !s.is_empty()),
                    track: None,
                })
                .collect(),
        ))
    }

    fn tracks(&self, uris: &[String]) -> SourceResult<Vec<ingest::Track>> {
        Ok(self
            .core
            .tracks_by_uri(uris)
            .map_err(source_error)?
            .into_iter()
            .map(|(asked, t)| track(&asked, t))
            .collect())
    }

    fn albums(&self, uris: &[String]) -> SourceResult<Vec<ingest::Album>> {
        let found = self.core.albums_with_tracks(uris).map_err(source_error)?;
        let all: Vec<String> = found.iter().flat_map(|(_, t)| t.iter().cloned()).collect();
        let tracks: HashMap<String, core::Track> = self
            .core
            .tracks_by_uri(&all)
            .map_err(source_error)?
            .into_iter()
            .collect();
        Ok(found
            .into_iter()
            .map(|(a, uris)| {
                let tracks = uris
                    .iter()
                    .filter_map(|u| Some(track(u, tracks.get(u)?.clone())))
                    .collect();
                album(a, tracks)
            })
            .collect())
    }

    fn artists(&self, uris: &[String]) -> SourceResult<Vec<ingest::Artist>> {
        Ok(self
            .core
            .artists(uris)
            .map_err(source_error)?
            .into_iter()
            .map(|a| ingest::Artist {
                images: images(&a.art),
                uri: a.uri,
                name: a.name,
                genres: a.genres,
                followers: a.followers,
            })
            .collect())
    }

    fn album_tracks(&self, uri: &str, at: PageAt<'_>, _: u32) -> SourceResult<Page<ingest::Track>> {
        if at != PageAt::Start {
            return Ok(Page::default());
        }
        let album = self
            .albums(&[uri.to_string()])?
            .pop()
            .ok_or(SourceError::NotFound)?;
        Ok(Page::all(album.tracks))
    }

    fn recently_played(
        &self,
        after: Option<Millis>,
        limit: u32,
    ) -> SourceResult<Vec<ingest::RecentPlay>> {
        // One entry per context: the track last played in it, and when
        Ok(self
            .core
            .recent_contexts()
            .map_err(source_error)?
            .into_iter()
            .filter_map(|c| {
                Some(ingest::RecentPlay {
                    track_uri: c.last_track_uri?,
                    played_at: c.played_at_ms,
                    context_uri: Some(c.uri),
                    track: None,
                })
            })
            .filter(|p| p.played_at > 0 && after.is_none_or(|a| p.played_at > a))
            .take(limit as usize)
            .collect())
    }

    fn made_for_you(&self) -> SourceResult<Vec<ingest::Playlist>> {
        Ok(self
            .core
            .made_for_you()
            .map_err(source_error)?
            .into_iter()
            .map(|p| ingest::Playlist {
                images: images(&p.art),
                uri: p.uri,
                name: p.name,
                description: p.description,
                // The feed only lists Spotify's own; `owner` is a display name
                owner_id: "spotify".into(),
                owner_name: p.owner,
                track_count: p.track_count,
                // No revisions in the feed: sync refreshes these on a timer
                revision: String::new(),
                folders: None,
                personalized: Some(true),
                ..Default::default()
            })
            .collect())
    }
}

// ---- Mapping --------------------------------------------------------------

/// Core's seconds (0 = unknown) as the library's milliseconds
fn ms(secs: i64) -> Option<Millis> {
    (secs > 0).then(|| secs * 1000)
}

fn saved<T>(i: &CollectionItem) -> ingest::Saved<T> {
    ingest::Saved {
        removed: i.is_removed,
        ..ingest::Saved::new(i.uri.clone(), ms(i.added_at))
    }
}

/// `Art::Urls` is already largest first with widths (0 = unknown)
pub(super) fn images(art: &Art) -> Vec<Image> {
    match art {
        Art::Urls(urls) => urls
            .iter()
            .map(|(url, width)| Image {
                url: url.clone(),
                width: *width,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn artist_refs(v: &[core::ArtistRef]) -> Vec<ArtistRef> {
    v.iter()
        .map(|a| ArtistRef {
            uri: a.uri.clone(),
            name: a.name.clone(),
        })
        .collect()
}

pub(crate) fn track(asked: &str, t: core::Track) -> ingest::Track {
    let album = (!t.album.uri.is_empty() || !t.album.name.is_empty()).then(|| ingest::AlbumRef {
        uri: t.album.uri.clone(),
        name: t.album.name.clone(),
        images: images(&t.album.art),
        artists: artist_refs(&t.album.artists),
        ..Default::default()
    });
    ingest::Track {
        linked_from: (t.uri != asked).then(|| asked.to_string()),
        artists: artist_refs(&t.artists),
        album,
        duration_ms: t.duration_ms,
        explicit: t.explicit,
        track_number: t.track_number,
        disc_number: t.disc_number,
        playable: t.playable,
        popularity: None,
        uri: t.uri,
        name: t.name,
    }
}

fn album(a: core::Album, tracks: Vec<ingest::Track>) -> ingest::Album {
    // Core counts the album's track URIs. A track metadata can't answer for
    // would leave the album incomplete forever (and looked up on every
    // sync), so the count is what was found, unless nothing was.
    let total = if tracks.is_empty() {
        a.total_tracks
    } else {
        tracks.len() as u32
    };
    ingest::Album {
        artists: artist_refs(&a.artists),
        images: images(&a.art),
        album_type: Some(
            match a.kind {
                AlbumKind::Album => "album",
                AlbumKind::Single => "single",
                AlbumKind::Ep => "ep",
                AlbumKind::Compilation => "compilation",
            }
            .into(),
        ),
        release_date: a.year.map(|y| y.to_string()),
        total_tracks: Some(total),
        label: a.label,
        tracks,
        uri: a.uri,
        name: a.name,
    }
}

fn root_playlist(e: RootEntry) -> ingest::Playlist {
    let p = e.playlist;
    ingest::Playlist {
        images: images(&p.art),
        owner_name: if p.owner.is_empty() {
            e.owner_id.clone()
        } else {
            p.owner
        },
        owner_id: e.owner_id,
        uri: p.uri,
        name: p.name,
        description: p.description,
        track_count: p.track_count,
        revision: e.revision,
        folders: Some(e.folders),
        // Someone else's that the owner may still add to
        collaborative: p.editable && !p.owned,
        personalized: None,
        ..Default::default()
    }
}

/// Core's errors as the library's. Core returns `anyhow` errors: typed ones
/// for "not found" and long rate limits, otherwise librespot's message, e.g.
/// `spclient /playlist/v2/…: Requested entity was not found { Response status code: 404 Not Found }`.
pub fn source_error(e: anyhow::Error) -> SourceError {
    if e.downcast_ref::<NotFound>().is_some() {
        return SourceError::NotFound;
    }
    if let Some(r) = e.downcast_ref::<RateLimited>() {
        return SourceError::RateLimited {
            retry_after: r.retry_after,
        };
    }
    let text = format!("{e:#}");
    let status = status_code(&text);
    let has = |s: &str| text.contains(s);
    match status {
        // Gone is as good as not found (librespot maps it the same)
        Some(404) | Some(410) => SourceError::NotFound,
        // A request timeout is worth retrying, like a dropped connection
        Some(408) => SourceError::Network(text),
        Some(401) => SourceError::Unauthorized,
        Some(403) => SourceError::Forbidden,
        Some(429) => SourceError::RateLimited {
            retry_after: Duration::from_secs(5),
        },
        Some(s) if s >= 400 => SourceError::Http {
            status: s,
            message: text,
        },
        _ if has("Requested entity was not found") => SourceError::NotFound,
        _ if has("No valid authentication credentials") => SourceError::Unauthorized,
        _ if has("Permission denied") => SourceError::Forbidden,
        _ if has("Resource has been exhausted") => SourceError::RateLimited {
            retry_after: Duration::from_secs(5),
        },
        _ if has("Service unavailable") => SourceError::Http {
            status: 503,
            message: text,
        },
        // Connection trouble and anything unrecognized: retried a few times
        _ => SourceError::Network(text),
    }
}

/// librespot appends `{ Response status code: 503 Service Unavailable }`
fn status_code(text: &str) -> Option<u16> {
    let rest = text.split("status code: ").nth(1)?;
    rest.get(..3)?.parse().ok()
}

#[cfg(test)]
mod tests {
    //! Offline: a fake core with the shapes `Live` returns
    use super::*;
    use markify_core::api::PlaylistItemRef;
    use markify_library::{Library, PlaylistKind, SyncOptions};
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    const NOW: Millis = 1_764_892_800_000;

    fn t(id: &str, album: &str) -> core::Track {
        core::Track {
            uri: format!("spotify:track:{id}"),
            name: format!("Song {id}"),
            artists: vec![core::ArtistRef {
                uri: "spotify:artist:ar1".into(),
                name: "The Band".into(),
            }],
            album: core::AlbumRef {
                uri: format!("spotify:album:{album}"),
                name: format!("Record {album}"),
                art: Art::Urls(vec![("https://i.example.invalid/a".into(), 640)]),
                artists: vec![core::ArtistRef {
                    uri: "spotify:artist:ar1".into(),
                    name: "The Band".into(),
                }],
            },
            duration_ms: 200_000,
            explicit: false,
            track_number: 1,
            disc_number: 1,
            playable: true,
        }
    }

    #[derive(Default)]
    struct FakeCore {
        /// (uri, added_at secs, removed), oldest first, as the pager serves them
        collection: Vec<(String, i64, bool)>,
        artists_set: Vec<(String, i64, bool)>,
        page_size: usize,
        tracks: BTreeMap<String, core::Track>,
        /// asked id -> served track uri
        relinked: BTreeMap<String, String>,
        albums: BTreeMap<String, (core::Album, Vec<String>)>,
        root: Vec<RootEntry>,
        contents: BTreeMap<String, PlaylistContents>,
        calls: Mutex<Vec<String>>,
        /// Fail once when this page token is asked for
        fail_token: Mutex<Option<String>>,
        /// The page at this token hands the same token back as its next
        repeat_token: Option<String>,
    }

    impl FakeCore {
        fn log(&self, s: String) {
            self.calls.lock().unwrap().push(s);
        }
        fn calls(&self, prefix: &str) -> Vec<String> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.starts_with(prefix))
                .cloned()
                .collect()
        }
    }

    impl CoreLibrary for FakeCore {
        fn me(&self) -> anyhow::Result<core::User> {
            Ok(core::User {
                id: "owner".into(),
                name: "The Owner".into(),
                country: None,
                product: None,
            })
        }
        fn collection_page(&self, set: &str, token: &str) -> anyhow::Result<CollectionPage> {
            self.log(format!("collection {set} {token}"));
            let mut fail = self.fail_token.lock().unwrap();
            if fail.as_deref() == Some(token) {
                *fail = None;
                anyhow::bail!("spclient /collection/v2/paging: No valid authentication credentials {{ Response status code: 401 Unauthorized }}");
            }
            let all = if set == SET_ARTISTS {
                &self.artists_set
            } else {
                &self.collection
            };
            let start: usize = token.parse().unwrap_or(0);
            let end = (start + self.page_size).min(all.len());
            Ok(CollectionPage {
                items: all[start..end]
                    .iter()
                    .map(|(uri, at, removed)| CollectionItem {
                        uri: uri.clone(),
                        added_at: *at,
                        is_removed: *removed,
                    })
                    .collect(),
                next_page_token: if self.repeat_token.as_deref() == Some(token) {
                    token.to_string()
                } else if end < all.len() {
                    end.to_string()
                } else {
                    String::new()
                },
                sync_token: "sync".into(),
            })
        }
        fn rootlist(&self) -> anyhow::Result<Vec<RootEntry>> {
            self.log("rootlist".into());
            Ok(self.root.clone())
        }
        fn playlist_contents(&self, uri: &str) -> anyhow::Result<PlaylistContents> {
            self.log(format!("playlist {uri}"));
            self.contents
                .get(uri)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("spclient /playlist/v2/playlist/x: Requested entity was not found {{ Response status code: 404 Not Found }}"))
        }
        fn tracks_by_uri(&self, uris: &[String]) -> anyhow::Result<Vec<(String, core::Track)>> {
            self.log(format!("tracks {}", uris.len()));
            Ok(uris
                .iter()
                .filter_map(|u| {
                    if u.starts_with("spotify:local:") {
                        return Some((u.clone(), markify_core::api::metadata::local_track(u)?));
                    }
                    let served = self.relinked.get(u).unwrap_or(u);
                    Some((u.clone(), self.tracks.get(served)?.clone()))
                })
                .collect())
        }
        fn albums_with_tracks(
            &self,
            uris: &[String],
        ) -> anyhow::Result<Vec<(core::Album, Vec<String>)>> {
            self.log(format!("albums {}", uris.len()));
            Ok(uris
                .iter()
                .filter_map(|u| self.albums.get(u).cloned())
                .collect())
        }
        fn artists(&self, uris: &[String]) -> anyhow::Result<Vec<core::Artist>> {
            self.log(format!("artists {}", uris.len()));
            Ok(uris
                .iter()
                .map(|u| core::Artist {
                    uri: u.clone(),
                    name: "The Band".into(),
                    art: Art::None,
                    followers: None,
                    genres: vec![],
                })
                .collect())
        }
        fn recent_contexts(&self) -> anyhow::Result<Vec<RecentContext>> {
            Ok(vec![RecentContext {
                uri: "spotify:album:al1".into(),
                played_at_ms: NOW - 60_000,
                last_track_uri: Some("spotify:track:t1".into()),
            }])
        }
        fn made_for_you(&self) -> anyhow::Result<Vec<core::Playlist>> {
            Ok(vec![core::Playlist {
                uri: "spotify:playlist:37i9dQZF1E00mix".into(),
                name: "Something For Tonight".into(),
                owner: "Spotify".into(),
                ..Default::default()
            }])
        }
    }

    fn entry(id: &str, owner: &str, revision: &str, n: u32) -> RootEntry {
        RootEntry {
            playlist: core::Playlist {
                uri: format!("spotify:playlist:{id}"),
                name: format!("List {id}"),
                // Live::rootlist names the owner's own; others have no display name
                owner: if owner == "owner" {
                    "The Owner".into()
                } else {
                    String::new()
                },
                track_count: n,
                ..Default::default()
            },
            owner_id: owner.into(),
            revision: revision.into(),
            folders: if id == "p2" {
                vec!["Moods".into()]
            } else {
                vec![]
            },
        }
    }

    fn contents(e: &RootEntry, items: &[&str]) -> PlaylistContents {
        PlaylistContents {
            playlist: e.playlist.clone(),
            owner_id: e.owner_id.clone(),
            revision: e.revision.clone(),
            items: items
                .iter()
                .map(|u| PlaylistItemRef {
                    uri: u.to_string(),
                    added_at: 1_700_000_000,
                    added_by: "owner".into(),
                })
                .collect(),
        }
    }

    /// Tracks t1..t6 on albums al1 (t1-t3) and al2 (t4-t6); liked: t1, t2,
    /// t5 (relinked to t6), a local file; saved: al1. Playlists p1 (with an
    /// episode, a track Spotify no longer knows and a local file), p2, p3.
    fn library() -> FakeCore {
        let mut c = FakeCore {
            page_size: 2,
            ..Default::default()
        };
        for (i, al) in [
            (1, "al1"),
            (2, "al1"),
            (3, "al1"),
            (4, "al2"),
            (5, "al2"),
            (6, "al2"),
        ] {
            let mut tr = t(&format!("t{i}"), al);
            tr.track_number = (i - 1) % 3 + 1;
            c.tracks.insert(tr.uri.clone(), tr);
        }
        c.relinked
            .insert("spotify:track:t5".into(), "spotify:track:t6".into());
        for (al, ids) in [("al1", [1, 2, 3]), ("al2", [4, 5, 6])] {
            let uris: Vec<String> = ids.iter().map(|i| format!("spotify:track:t{i}")).collect();
            c.albums.insert(
                format!("spotify:album:{al}"),
                (
                    core::Album {
                        uri: format!("spotify:album:{al}"),
                        name: format!("Record {al}"),
                        artists: vec![core::ArtistRef {
                            uri: "spotify:artist:ar1".into(),
                            name: "The Band".into(),
                        }],
                        year: Some(1999),
                        kind: AlbumKind::Ep,
                        total_tracks: 3,
                        label: Some("Label".into()),
                        ..Default::default()
                    },
                    uris,
                ),
            );
        }
        // Mixed set, oldest first, with an album between tracks and a removal marker
        c.collection = vec![
            ("spotify:track:t1".into(), 1_600_000_000, false),
            ("spotify:album:al1".into(), 1_600_000_100, false),
            (
                "spotify:local:Me::Home+Tape:200".into(),
                1_600_000_200,
                false,
            ),
            ("spotify:track:t5".into(), 1_600_000_300, false),
            ("spotify:track:t2".into(), 1_600_000_400, false),
            ("spotify:track:gone".into(), 0, true),
        ];
        c.artists_set = vec![("spotify:artist:ar1".into(), 1_600_000_000, false)];
        let (p1, p2, p3) = (
            entry("p1", "owner", "r1", 6),
            entry("p2", "friend", "r1", 1),
            entry("p3", "owner", "r1", 1),
        );
        c.contents.insert(
            p1.playlist.uri.clone(),
            contents(
                &p1,
                &[
                    "spotify:track:t3",
                    "spotify:episode:e1",
                    "spotify:track:unknown0000000000000000",
                    "spotify:local:Me::Home+Tape:200",
                    "spotify:track:t4",
                    "spotify:track:t1",
                ],
            ),
        );
        c.contents.insert(
            p2.playlist.uri.clone(),
            contents(&p2, &["spotify:track:t2"]),
        );
        c.contents.insert(
            p3.playlist.uri.clone(),
            contents(&p3, &["spotify:track:t4"]),
        );
        let mix = entry("37i9dQZF1E00mix", "spotify", "", 1);
        c.contents.insert(
            mix.playlist.uri.clone(),
            contents(&mix, &["spotify:track:t5"]),
        );
        c.root = vec![p1, p2, p3];
        c
    }

    fn opts(now: Millis) -> SyncOptions {
        SyncOptions {
            now: Some(now),
            full_rescan_after: None,
            max_retry_wait: Duration::ZERO,
            ..Default::default()
        }
    }

    #[test]
    fn maps_core_into_the_library() {
        let src = LiveLibrarySource::new(library());
        let mut lib = Library::open_in_memory().unwrap();
        let r = lib.sync_typed(&src, &opts(NOW), &mut |_| {}).unwrap();
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);

        // The mixed set is paged once for both Liked Songs and saved albums
        assert_eq!(src.core().calls("collection collection").len(), 3);

        // Liked Songs: newest first, seconds as ms, the relinked one under its served URI
        let liked = lib
            .liked_songs(
                markify_library::LikedSort::DateAdded,
                markify_library::SortDir::Desc,
                0,
                10,
            )
            .unwrap();
        let uris: Vec<&str> = liked.iter().map(|t| t.uri.as_str()).collect();
        assert_eq!(
            uris,
            vec![
                "spotify:track:t2",
                "spotify:track:t6",
                "spotify:local:Me::Home+Tape:200",
                "spotify:track:t1"
            ]
        );
        assert_eq!(liked[0].liked_at, Some(1_600_000_400_000));
        assert!(lib
            .liked_uris(&["spotify:track:t5"])
            .unwrap()
            .contains("spotify:track:t5"));
        let tape = &liked[2];
        assert!(tape.is_local && !tape.playable);
        assert_eq!(
            (tape.name.as_str(), tape.duration_ms),
            ("Home Tape", 200_000)
        );

        // Saved album: complete, with its kind, year and label
        let page = lib.album("spotify:album:al1").unwrap().unwrap();
        assert!(page.complete);
        assert_eq!(page.tracks.len(), 3);
        assert_eq!(page.album.album_type.as_deref(), Some("ep"));
        assert_eq!(page.album.release_date.as_deref(), Some("1999"));

        // Playlist items: episode and unknown track skipped, positions kept
        let p1 = lib
            .playlist_page("spotify:playlist:p1", 10)
            .unwrap()
            .unwrap();
        let got: Vec<(u32, &str)> = p1
            .tracks
            .iter()
            .map(|t| (t.position.unwrap(), t.uri.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, "spotify:track:t3"),
                (3, "spotify:local:Me::Home+Tape:200"),
                (4, "spotify:track:t4"),
                (5, "spotify:track:t1")
            ]
        );
        assert_eq!(p1.tracks[0].added_at, Some(1_700_000_000_000));
        // An album nobody saved, seen only on a track, names its artists
        let t4 = p1.tracks.iter().find(|t| t.uri == "spotify:track:t4").unwrap();
        let album = t4.album.as_ref().unwrap();
        assert!(lib.album(&album.uri).unwrap().unwrap().album.saved_at.is_none());
        assert_eq!(
            album.artists,
            vec![ArtistRef { uri: "spotify:artist:ar1".into(), name: "The Band".into() }]
        );
        assert_eq!(p1.playlist.kind, PlaylistKind::Own);
        assert_eq!(p1.playlist.owner_name, "The Owner");

        // Folders, kinds, the Made for you feed
        let pls = lib.library_playlists().unwrap();
        assert_eq!(pls[1].folders, vec!["Moods"]);
        assert_eq!(pls[1].kind, PlaylistKind::Followed);
        let mfy = lib.made_for_you(5).unwrap();
        assert_eq!(mfy.len(), 1);
        assert_eq!(mfy[0].kind, PlaylistKind::Personalized);
        assert_eq!(lib.followed_artists().unwrap().len(), 1);
        assert_eq!(lib.recently_played(5).unwrap().len(), 1);
    }

    /// One unlike, one playlist with a new revision, one unchanged
    #[test]
    fn incremental_resync() {
        let mut core = library();
        let src = LiveLibrarySource::new(std::mem::take(&mut core));
        let mut lib = Library::open_in_memory().unwrap();
        lib.sync_typed(&src, &opts(NOW), &mut |_| {}).unwrap();

        let mut core = src.core;
        core.calls.lock().unwrap().clear();
        core.collection.retain(|(u, _, _)| u != "spotify:track:t2");
        core.collection.push(("spotify:track:t2".into(), 0, true));
        let p3 = &mut core.root[2];
        p3.revision = "r2".into();
        p3.playlist.track_count = 2;
        let p3 = p3.clone();
        core.contents.insert(
            p3.playlist.uri.clone(),
            contents(&p3, &["spotify:track:t4", "spotify:track:t2"]),
        );
        let src = LiveLibrarySource::new(core);
        let r = lib
            .sync_typed(&src, &opts(NOW + 60_000), &mut |_| {})
            .unwrap();

        assert_eq!((r.liked_added, r.liked_removed), (0, 1));
        assert_eq!(r.playlists_fetched, 1);
        // p1, p2, and the mix (no revision; its 12-hour timer hasn't run out)
        assert_eq!(r.playlists_unchanged, 3);
        assert_eq!(
            src.core().calls("playlist "),
            vec!["playlist spotify:playlist:p3"]
        );
        assert_eq!(r.looked_up, 0, "every track is already stored");
        assert!(src.core().calls("tracks").is_empty());
        assert!(lib.liked_uris(&["spotify:track:t2"]).unwrap().is_empty());
        let p3 = lib
            .playlist_page("spotify:playlist:p3", 10)
            .unwrap()
            .unwrap();
        assert_eq!(p3.tracks.len(), 2);
        assert_eq!(p3.playlist.snapshot_id, "r2");
    }

    /// A sync stopped mid-collection doesn't hand an old page token back to
    /// Spotify next time: that collection is read from the top
    #[test]
    fn an_interrupted_collection_restarts_instead_of_reusing_old_tokens() {
        let core = library();
        *core.fail_token.lock().unwrap() = Some("4".into());
        let src = LiveLibrarySource::new(core);
        let mut lib = Library::open_in_memory().unwrap();
        let err = lib.sync_typed(&src, &opts(NOW), &mut |_| {}).unwrap_err();
        assert!(err.to_string().contains("unauthorized"), "{err}");

        src.core().calls.lock().unwrap().clear();
        lib.sync_typed(&src, &opts(NOW + 60_000), &mut |_| {})
            .unwrap();
        let reads = src.core().calls("collection collection");
        assert_eq!(
            reads,
            vec![
                "collection collection ",
                "collection collection 2",
                "collection collection 4"
            ],
            "from the top, each page once"
        );
        assert_eq!(lib.liked_count().unwrap(), 4);
        assert!(lib.album("spotify:album:al1").unwrap().unwrap().complete);
    }

    /// A playlist whose items fetch failed (404) is stored "complete" with no
    /// rows; the UI's source asks Spotify for it instead of showing it empty
    #[test]
    fn a_playlist_whose_items_failed_comes_from_spotify() {
        use crate::mirror::app_side::MirrorSource;
        struct Spotify;
        impl Source for Spotify {
            fn me(&self) -> anyhow::Result<core::User> {
                Ok(core::User::default())
            }
            fn playlists(&self) -> anyhow::Result<Vec<core::Playlist>> {
                anyhow::bail!("unused")
            }
            fn saved_albums(&self) -> anyhow::Result<Vec<core::Album>> {
                anyhow::bail!("unused")
            }
            fn followed_artists(&self) -> anyhow::Result<Vec<core::Artist>> {
                anyhow::bail!("unused")
            }
            fn recently_played(&self) -> anyhow::Result<Vec<core::Track>> {
                anyhow::bail!("unused")
            }
            fn playlist(&self, uri: &str) -> anyhow::Result<core::Playlist> {
                Ok(core::Playlist { uri: uri.into(), name: "From Spotify".into(), ..Default::default() })
            }
            fn album(&self, _: &str) -> anyhow::Result<core::Album> {
                anyhow::bail!("unused")
            }
            fn artist(&self, _: &str) -> anyhow::Result<core::ArtistPage> {
                anyhow::bail!("unused")
            }
            fn search(&self, _: &str) -> anyhow::Result<core::SearchResults> {
                anyhow::bail!("unused")
            }
        }
        let mut core = library();
        // In the rootlist with 5 songs, but its contents answer 404
        core.root.push(entry("gone", "owner", "r1", 5));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.sqlite3");
        let mut lib = Library::open(&path).unwrap();
        let report = lib.sync_typed(&LiveLibrarySource::new(core), &opts(NOW), &mut |_| {}).unwrap();
        assert!(!report.warnings.is_empty(), "the 404 is a warning");
        // Before a first sync has finished, the mirror has nothing to stand
        // in with (Liked Songs would come back as an empty page)
        let fresh = MirrorSource::open(&dir.path().join("fresh.sqlite3"), Arc::new(Spotify)).unwrap();
        assert!(!fresh.is_ready());
        assert!(fresh.stored_playlist(markify_core::model::LIKED_SONGS).is_none());
        let ui = MirrorSource::open(&path, Arc::new(Spotify)).unwrap();
        ui.mark_synced();
        assert_eq!(ui.playlist("spotify:playlist:gone").unwrap().name, "From Spotify");
        // When Spotify fails as well, the page shows the mirror's copy:
        // the header (name, owner) with no songs, not an error page
        let stored = ui.stored_playlist("spotify:playlist:gone").expect("the mirror keeps the header");
        assert_eq!(stored.uri, "spotify:playlist:gone");
        assert!(stored.tracks.is_empty());
        assert!(ui.stored_playlist("spotify:playlist:never-seen").is_none());
    }

    /// Spotify handing back the token it was asked with ends the set
    /// instead of reading that page forever
    #[test]
    fn a_repeated_page_token_ends_the_collection() {
        let mut core = library();
        core.repeat_token = Some("2".into());
        let src = LiveLibrarySource::new(core);
        let mut lib = Library::open_in_memory().unwrap();
        lib.sync_typed(&src, &opts(NOW), &mut |_| {}).unwrap();
        let reads = src.core().calls("collection collection");
        assert_eq!(reads, vec!["collection collection ", "collection collection 2"], "each page once, then stop");
    }

    #[test]
    fn errors_map_to_the_library_kinds() {
        let e = |s: &str| source_error(anyhow::anyhow!("{s}"));
        assert_eq!(e("spclient /x: Gone { Response status code: 410 Gone }"), SourceError::NotFound);
        let timeout = e("spclient /x: timeout { Response status code: 408 Request Timeout }");
        assert!(matches!(timeout, SourceError::Network(_)) && timeout.is_transient());
        let e = |s: &str| source_error(anyhow::anyhow!("{s}"));
        assert_eq!(
            e("spclient /x: Requested entity was not found { Response status code: 404 Not Found }"),
            SourceError::NotFound
        );
        assert_eq!(
            e("spclient /x: Permission denied { Response status code: 403 Forbidden }"),
            SourceError::Forbidden
        );
        assert_eq!(
            e("No valid authentication credentials"),
            SourceError::Unauthorized
        );
        assert!(matches!(
            e("spclient /x: Service unavailable { Response status code: 503 Service Unavailable }"),
            SourceError::Http { status: 503, .. }
        ));
        assert!(matches!(
            e("spclient /x: Resource has been exhausted"),
            SourceError::RateLimited { .. }
        ));
        assert!(matches!(e("connection reset"), SourceError::Network(_)));
        assert_eq!(
            source_error(anyhow::Error::new(NotFound("spotify:album:x".into())).context("album")),
            SourceError::NotFound
        );
        assert_eq!(
            source_error(anyhow::Error::new(RateLimited {
                retry_after: Duration::from_secs(59)
            })),
            SourceError::RateLimited {
                retry_after: Duration::from_secs(59)
            }
        );
        let e = source_error(anyhow::anyhow!(
            "spclient /x: boom {{ Response status code: 500 Internal Server Error }}"
        ));
        assert!(e.is_transient());
    }
}
