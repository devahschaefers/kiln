//! What the queries return. Plain data, cheap to clone, shaped so the app can
//! map it onto `markify_core::model` without thinking (images are
//! `(url, width)` pairs, largest first, like `Art::Urls`).

use crate::time::Millis;
use serde::{Deserialize, Serialize};

/// The URI of the owner's Liked Songs (same as `markify_core::LIKED_SONGS`)
pub const LIKED_SONGS: &str = "spotify:collection:tracks";

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Image {
    pub url: String,
    /// 0 when Spotify didn't say
    pub width: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtistRef {
    pub uri: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumRef {
    pub uri: String,
    pub name: String,
    pub images: Vec<Image>,
    /// The album's own artists; empty when no source has said yet
    pub artists: Vec<ArtistRef>,
}

/// A track row, wherever it appears
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackRow {
    pub uri: String,
    pub name: String,
    pub artists: Vec<ArtistRef>,
    /// `None` for local files
    pub album: Option<AlbumRef>,
    pub duration_ms: u64,
    pub explicit: bool,
    pub track_number: u32,
    pub disc_number: u32,
    /// False when it can't be played in the owner's market
    pub playable: bool,
    pub is_local: bool,
    /// When it was added to Liked Songs, if it's there
    pub liked_at: Option<Millis>,
    /// In a playlist: its position, when it was added and by whom
    pub position: Option<u32>,
    pub added_at: Option<Millis>,
    pub added_by: Option<String>,
}

impl TrackRow {
    pub fn artist_names(&self) -> String {
        self.artists
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumSummary {
    pub uri: String,
    pub name: String,
    pub artists: Vec<ArtistRef>,
    pub images: Vec<Image>,
    /// `album`, `single`, `compilation` (Spotify's `album_type`)
    pub album_type: Option<String>,
    pub release_date: Option<String>,
    pub year: Option<u16>,
    pub total_tracks: u32,
    pub label: Option<String>,
    /// When the owner saved it, if they did
    pub saved_at: Option<Millis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtistSummary {
    pub uri: String,
    pub name: String,
    pub images: Vec<Image>,
    pub genres: Vec<String>,
    pub followers: Option<u64>,
    pub followed: bool,
}

/// Who made a playlist, as far as Home is concerned
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlaylistKind {
    /// The owner made it
    Own,
    /// Someone else made it and the owner follows it
    Followed,
    /// Spotify made it for the owner: Daily Mix, Discover Weekly, Release Radar, On Repeat, …
    Personalized,
    /// Spotify's editorial playlists (the owner followed one; Home never shows these)
    Editorial,
    /// The Liked Songs pseudo-playlist (only in search results)
    LikedSongs,
}

impl PlaylistKind {
    pub(crate) fn to_db(self) -> i64 {
        match self {
            PlaylistKind::Own => 0,
            PlaylistKind::Followed => 1,
            PlaylistKind::Personalized => 2,
            PlaylistKind::Editorial => 3,
            PlaylistKind::LikedSongs => 4,
        }
    }

    pub(crate) fn from_db(v: i64) -> Self {
        match v {
            0 => PlaylistKind::Own,
            2 => PlaylistKind::Personalized,
            3 => PlaylistKind::Editorial,
            4 => PlaylistKind::LikedSongs,
            _ => PlaylistKind::Followed,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistSummary {
    pub uri: String,
    pub name: String,
    pub description: String,
    pub owner_id: String,
    pub owner_name: String,
    pub images: Vec<Image>,
    /// When `images` is empty: the covers of the first (up to four)
    /// different albums in playlist order, which Spotify's apps draw as the
    /// playlist's cover (a 2×2 mosaic from four, else the first one)
    pub cover_albums: Vec<Vec<Image>>,
    pub total_tracks: u32,
    pub kind: PlaylistKind,
    /// The owner made it (same as `kind == Own`, kept for convenience)
    pub owned: bool,
    pub collaborative: bool,
    /// In the owner's library (sidebar). False for "Made for you" mixes they haven't saved.
    pub in_library: bool,
    /// The playlist's revision (Web API `snapshot_id`); empty when the source has none
    pub snapshot_id: String,
    /// The sidebar folders it sits in, outermost first (when the source reports them)
    pub folders: Vec<String>,
    /// Best estimate of the last change: the newest item's `added_at`, or
    /// when sync saw the snapshot change, whichever is later
    pub modified_at: Option<Millis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumPage {
    pub album: AlbumSummary,
    /// In disc and track order
    pub tracks: Vec<TrackRow>,
    /// All of the album's tracks are here (it's saved and fully synced).
    /// Otherwise only the tracks the library knows about (liked, in playlists).
    pub complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistPage {
    pub playlist: PlaylistSummary,
    /// In playlist order
    pub tracks: Vec<TrackRow>,
    /// The stored items match the playlist's current snapshot
    pub complete: bool,
}

/// An artist as far as the owner's library goes
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtistPage {
    pub artist: ArtistSummary,
    /// Every library track the artist plays on: liked first (newest like
    /// first), then the rest by most played, then album order
    pub tracks: Vec<TrackRow>,
    /// Albums where they're an album artist: saved first, then newest release
    pub albums: Vec<AlbumSummary>,
    /// Other artists' albums with tracks of theirs in the library
    pub appears_on: Vec<AlbumSummary>,
}

/// One card on Home
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HomeItem {
    Album(AlbumSummary),
    Playlist(PlaylistSummary),
    Artist(ArtistSummary),
    LikedSongs { count: u32 },
}

impl HomeItem {
    pub fn uri(&self) -> &str {
        match self {
            HomeItem::Album(a) => &a.uri,
            HomeItem::Playlist(p) => &p.uri,
            HomeItem::Artist(a) => &a.uri,
            HomeItem::LikedSongs { .. } => LIKED_SONGS,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeEntry {
    pub item: HomeItem,
    /// Last played (jump back in) or added (recently added)
    pub at: Option<Millis>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Home {
    /// Albums, playlists, artists and Liked Songs the owner played lately, newest first
    pub jump_back_in: Vec<HomeEntry>,
    /// Newly saved albums, newly followed playlists and artists
    pub recently_added: Vec<HomeEntry>,
    /// The owner's own and followed playlists, most recently changed first
    pub your_playlists: Vec<PlaylistSummary>,
    /// Personalized mixes (never editorial ones)
    pub made_for_you: Vec<PlaylistSummary>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum LikedSort {
    #[default]
    DateAdded,
    Title,
    Artist,
    Album,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum SortDir {
    Asc,
    /// The natural default for dates (newest first)
    #[default]
    Desc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum AlbumSort {
    /// Newest saved first
    #[default]
    DateAdded,
    Name,
    Artist,
    /// Newest release first
    ReleaseDate,
}
