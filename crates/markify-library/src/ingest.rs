//! Source-neutral library data: what any source (the Web API, Spotify's own
//! client endpoints, a fixture) hands the store.
//!
//! The shapes follow `markify_core::model` closely (URIs everywhere, images
//! as `(url, width)` largest first, `added_at` per saved item), so an adapter
//! from core is mostly field moves. Times are milliseconds since 1970.
//!
//! Everything a sync writes goes through these types, whichever source it
//! came from: [`crate::TypedLibrarySource`] pages carry them (the Web API's
//! shapes convert with the `From` impls below).

use crate::api;
use crate::model::{ArtistRef, Image};
use crate::time::{parse_timestamp, Millis};

/// The signed-in account
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    /// Spotify user id (username)
    pub id: String,
    /// Display name (falls back to `id` when empty)
    pub name: String,
}

/// An album as a track refers to it. Only `uri` and `name` are needed; the
/// rest fills in what's known (empty / `None` leaves the stored value alone).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AlbumRef {
    pub uri: String,
    pub name: String,
    pub images: Vec<Image>,
    pub artists: Vec<ArtistRef>,
    pub album_type: Option<String>,
    pub release_date: Option<String>,
    pub total_tracks: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Track {
    /// `spotify:track:…`, or `spotify:local:…` for local files
    pub uri: String,
    pub name: String,
    pub artists: Vec<ArtistRef>,
    /// `None` (or an empty URI) for local files
    pub album: Option<AlbumRef>,
    pub duration_ms: u64,
    pub explicit: bool,
    pub track_number: u32,
    /// 1-based (0 is read as 1)
    pub disc_number: u32,
    /// False when it can't be played in the owner's market
    pub playable: bool,
    /// Spotify relinked it: the URI that was asked for, when it differs from `uri`
    pub linked_from: Option<String>,
    pub popularity: Option<u32>,
}

impl Track {
    pub fn is_local(&self) -> bool {
        self.uri.starts_with("spotify:local:")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Album {
    pub uri: String,
    pub name: String,
    pub artists: Vec<ArtistRef>,
    pub images: Vec<Image>,
    /// `album`, `single`, `ep` or `compilation`
    pub album_type: Option<String>,
    /// `YYYY`, `YYYY-MM` or `YYYY-MM-DD`
    pub release_date: Option<String>,
    /// How many tracks the album has (not how many are in `tracks`)
    pub total_tracks: Option<u32>,
    pub label: Option<String>,
    /// Its tracks in disc/track order, when the source has them at hand. The
    /// album counts as complete once `tracks.len() >= total_tracks`;
    /// otherwise sync asks [`crate::TypedLibrarySource::album_tracks`].
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Artist {
    pub uri: String,
    pub name: String,
    pub images: Vec<Image>,
    pub genres: Vec<String>,
    pub followers: Option<u64>,
}

/// A playlist in the owner's library list, or a "Made for you" mix
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Playlist {
    pub uri: String,
    pub name: String,
    /// Plain text or Spotify's HTML-escaped form (both are cleaned)
    pub description: String,
    /// The owner's username (`spotify` for Spotify's own)
    pub owner_id: String,
    /// Display name (falls back to `owner_id`)
    pub owner_name: String,
    pub images: Vec<Image>,
    pub track_count: u32,
    /// Changes whenever the playlist does: the Web API's `snapshot_id`, the
    /// playlist service's `revision`. Empty when the source doesn't know
    /// (then items are refreshed on a timer, see `SyncOptions::unknown_revision_refresh`).
    pub revision: String,
    pub collaborative: bool,
    pub public: Option<bool>,
    /// The folders it sits in, outermost first (`Some(vec![])`: at the top
    /// level). `None` when the source doesn't know folders (the Web API).
    pub folders: Option<Vec<String>>,
    /// Spotify made it for this listener. `Some(true)` from a real "Made for
    /// you" feed, `Some(false)` when the source knows it isn't, `None` to let
    /// the library decide (owner, id range, name and description heuristics).
    pub personalized: Option<bool>,
}

/// One entry of a playlist
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlaylistItem {
    /// The item's URI: a track, a local file, or something sync skips
    /// (episodes). Empty for an item the source couldn't read; it still
    /// takes its position.
    pub uri: String,
    pub added_at: Option<Millis>,
    /// Username of whoever added it
    pub added_by: Option<String>,
    /// The track, when the source has it at hand. Otherwise sync looks it up
    /// with [`crate::TypedLibrarySource::tracks`] (only if the store doesn't
    /// already know it).
    pub track: Option<Track>,
}

/// Something the owner saved (a liked track, a saved album, a followed artist)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved<T> {
    /// Empty for an entry the source couldn't read (it still counts for
    /// offsets and totals)
    pub uri: String,
    /// When it was saved (`None` when the source doesn't say: followed
    /// artists on the Web API)
    pub added_at: Option<Millis>,
    /// In a page of changes: this entry was removed
    pub removed: bool,
    /// The object, when the source has it at hand. Otherwise sync looks it up
    /// (only if the store doesn't already know it).
    pub item: Option<T>,
}

impl<T> Saved<T> {
    pub fn new(uri: impl Into<String>, added_at: Option<Millis>) -> Self {
        Saved {
            uri: uri.into(),
            added_at,
            removed: false,
            item: None,
        }
    }

    pub fn with(mut self, item: T) -> Self {
        self.item = Some(item);
        self
    }
}

/// A play from the owner's history
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecentPlay {
    pub track_uri: String,
    pub played_at: Millis,
    /// Album, playlist, artist or collection URI (normalized on the way in)
    pub context_uri: Option<String>,
    /// The track, when the source has it at hand
    pub track: Option<Track>,
}

/// Which saved collection
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SavedSet {
    LikedSongs,
    SavedAlbums,
    FollowedArtists,
}

impl SavedSet {
    pub(crate) fn key(self) -> &'static str {
        match self {
            SavedSet::LikedSongs => "liked",
            SavedSet::SavedAlbums => "albums",
            SavedSet::FollowedArtists => "artists",
        }
    }
}

// ---- From the Web API's shapes ---------------------------------------------

fn images(v: &[api::Image]) -> Vec<Image> {
    let mut out: Vec<Image> = v
        .iter()
        .filter(|i| !i.url.is_empty())
        .map(|i| Image {
            url: i.url.clone(),
            width: i.width.unwrap_or(0),
        })
        .collect();
    out.sort_by_key(|b| std::cmp::Reverse(b.width));
    out
}

fn artist_refs(v: &[api::SimplifiedArtist]) -> Vec<ArtistRef> {
    v.iter()
        .filter(|a| !a.name.is_empty())
        .map(|a| ArtistRef {
            uri: a.uri.clone().unwrap_or_default(),
            name: a.name.clone(),
        })
        .collect()
}

impl From<&api::SimplifiedAlbum> for AlbumRef {
    fn from(a: &api::SimplifiedAlbum) -> Self {
        AlbumRef {
            uri: a.uri.clone().unwrap_or_default(),
            name: a.name.clone(),
            images: images(&a.images),
            artists: artist_refs(&a.artists),
            album_type: a.album_type.clone(),
            release_date: a.release_date.clone(),
            total_tracks: a.total_tracks,
        }
    }
}

impl Album {
    /// The fields a track's album reference carries
    pub fn as_ref(&self) -> AlbumRef {
        AlbumRef {
            uri: self.uri.clone(),
            name: self.name.clone(),
            images: self.images.clone(),
            artists: self.artists.clone(),
            album_type: self.album_type.clone(),
            release_date: self.release_date.clone(),
            total_tracks: self.total_tracks,
        }
    }
}

impl api::Track {
    /// The neutral form; `None` for episodes and items without a URI
    pub fn to_ingest(&self) -> Option<Track> {
        if !self.is_music() {
            return None;
        }
        let uri = self.uri.clone().unwrap_or_default();
        Some(Track {
            linked_from: self
                .linked_from
                .as_ref()
                .and_then(|l| l.uri.clone())
                .filter(|u| *u != uri),
            uri,
            name: self.name.clone(),
            artists: artist_refs(&self.artists),
            album: self
                .album
                .as_ref()
                .filter(|a| a.uri.as_deref().is_some_and(|u| !u.is_empty()))
                .map(AlbumRef::from),
            duration_ms: self.duration_ms,
            explicit: self.explicit,
            track_number: self.track_number,
            disc_number: self.disc_number,
            playable: self.is_playable.unwrap_or(true),
            popularity: self.popularity,
        })
    }
}

impl From<&api::SimplifiedAlbum> for Album {
    fn from(a: &api::SimplifiedAlbum) -> Self {
        Album {
            uri: a.uri.clone().unwrap_or_default(),
            name: a.name.clone(),
            artists: artist_refs(&a.artists),
            images: images(&a.images),
            album_type: a.album_type.clone(),
            release_date: a.release_date.clone(),
            total_tracks: a.total_tracks,
            label: None,
            tracks: Vec::new(),
        }
    }
}

impl From<&api::Album> for Album {
    fn from(a: &api::Album) -> Self {
        let mut out = Album::from(&a.simplified());
        out.label = a.label.clone().filter(|l| !l.is_empty());
        let me = out.as_ref();
        if let Some(page) = &a.tracks {
            out.tracks = page
                .items
                .iter()
                .filter_map(|t| t.to_ingest())
                .map(|mut t| {
                    t.album = Some(me.clone());
                    t
                })
                .collect();
            // A truncated first page: the album's own count says how many there are
            out.total_tracks = Some(out.total_tracks.unwrap_or(0).max(page.total));
        }
        out
    }
}

impl From<&api::Artist> for Artist {
    fn from(a: &api::Artist) -> Self {
        Artist {
            uri: a.uri.clone().unwrap_or_default(),
            name: a.name.clone(),
            images: images(&a.images),
            genres: a.genres.clone(),
            followers: a.followers.as_ref().and_then(|f| f.total),
        }
    }
}

impl From<&api::SimplifiedPlaylist> for Playlist {
    fn from(p: &api::SimplifiedPlaylist) -> Self {
        Playlist {
            uri: p.uri(),
            name: p.name.clone(),
            description: p.description.clone().unwrap_or_default(),
            owner_id: p.owner.id.clone(),
            owner_name: p
                .owner
                .display_name
                .clone()
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| p.owner.id.clone()),
            images: images(&p.images),
            track_count: p.total(),
            revision: p.snapshot_id.clone(),
            collaborative: p.collaborative,
            public: p.public,
            folders: None,
            personalized: None,
        }
    }
}

impl From<&api::PlaylistItem> for PlaylistItem {
    fn from(i: &api::PlaylistItem) -> Self {
        let content = i.content();
        PlaylistItem {
            uri: content.and_then(|t| t.uri.clone()).unwrap_or_default(),
            added_at: i.added_at.as_deref().and_then(parse_timestamp),
            added_by: i
                .added_by
                .as_ref()
                .map(|u| u.id.clone())
                .filter(|s| !s.is_empty()),
            track: content.and_then(|t| t.to_ingest()),
        }
    }
}
