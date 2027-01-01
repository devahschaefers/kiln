//! What the app shows: tracks, albums, artists, playlists, and where their
//! art comes from. Filled either by the fixture library or the Web API.

use serde::{Deserialize, Serialize};

/// Where a cover comes from
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Art {
    #[default]
    None,
    /// Spotify's image URLs, largest first, with their widths (0 when unknown)
    Urls(Vec<(String, u32)>),
    /// A fixture cover, drawn from this seed
    Generated(u64),
    /// Four album covers in a 2×2 grid (left to right, top to bottom): a
    /// playlist with no cover of its own, the way Spotify's apps draw one
    Mosaic(Vec<String>),
    /// The picture in a music file's tags (a file on this Mac, never sent
    /// anywhere). One without a picture shows as no cover.
    InFile(std::path::PathBuf),
    /// The tile that stands for the Local Files list
    LocalFiles,
}

impl Art {
    /// The smallest URL at least `size` pixels wide, else the largest there is
    pub fn url_for(&self, size: u32) -> Option<&str> {
        let Art::Urls(urls) = self else { return None };
        let mut best: Option<&(String, u32)> = None;
        for u in urls {
            if u.1 >= size && best.is_none_or(|b| u.1 < b.1 || b.1 < size) {
                best = Some(u);
            }
        }
        best.or_else(|| urls.iter().max_by_key(|u| u.1)).map(|u| u.0.as_str())
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Art::None) || matches!(self, Art::Urls(u) if u.is_empty())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtistRef {
    pub uri: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct AlbumRef {
    pub uri: String,
    pub name: String,
    pub art: Art,
    /// The album's own artists (not the track's), as far as the source said.
    /// Empty when it didn't (local files, the Connect cluster, old caches).
    #[serde(default)]
    pub artists: Vec<ArtistRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Track {
    pub uri: String,
    pub name: String,
    pub artists: Vec<ArtistRef>,
    pub album: AlbumRef,
    pub duration_ms: u64,
    pub explicit: bool,
    pub track_number: u32,
    pub disc_number: u32,
    /// False when it can't be played in the owner's market
    pub playable: bool,
}

impl Track {
    pub fn artist_names(&self) -> String {
        self.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
    }

    /// Who made the track's album: the album's own artists, or the track's
    /// when the source didn't name them
    pub fn album_artist_names(&self) -> String {
        if self.album.artists.is_empty() {
            self.artist_names()
        } else {
            self.album.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AlbumKind {
    #[default]
    Album,
    Single,
    Ep,
    Compilation,
}

impl AlbumKind {
    pub fn label(self) -> &'static str {
        match self {
            AlbumKind::Album => "Album",
            AlbumKind::Single => "Single",
            AlbumKind::Ep => "EP",
            AlbumKind::Compilation => "Compilation",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Album {
    pub uri: String,
    pub name: String,
    pub artists: Vec<ArtistRef>,
    pub art: Art,
    pub year: Option<u16>,
    pub kind: AlbumKind,
    pub total_tracks: u32,
    /// Filled on the album's own page
    pub tracks: Vec<Track>,
    pub label: Option<String>,
}

impl Album {
    pub fn artist_names(&self) -> String {
        self.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
    }

    pub fn as_ref(&self) -> AlbumRef {
        AlbumRef {
            uri: self.uri.clone(),
            name: self.name.clone(),
            art: self.art.clone(),
            artists: self.artists.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Artist {
    pub uri: String,
    pub name: String,
    pub art: Art,
    pub followers: Option<u64>,
    pub genres: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Playlist {
    pub uri: String,
    pub name: String,
    pub owner: String,
    pub description: String,
    pub art: Art,
    pub track_count: u32,
    /// Filled on the playlist's own page
    pub tracks: Vec<Track>,
    /// The owner may add and remove its songs: they made it, or it's
    /// collaborative. False when the source doesn't know.
    #[serde(default)]
    pub editable: bool,
    /// The owner made it: they may also rename it, change its description
    /// and cover, and delete it
    #[serde(default)]
    pub owned: bool,
    /// The library folders it sits in, outermost first (empty at the top
    /// level, or when the source doesn't know)
    #[serde(default)]
    pub folders: Vec<String>,
}

/// An artist's page
#[derive(Clone, Debug, Default)]
pub struct ArtistPage {
    pub artist: Artist,
    pub top_tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub singles: Vec<Album>,
}

#[derive(Clone, Debug, Default)]
pub struct SearchResults {
    pub query: String,
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
    pub playlists: Vec<Playlist>,
}

impl SearchResults {
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.albums.is_empty() && self.artists.is_empty() && self.playlists.is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct User {
    pub id: String,
    pub name: String,
    pub country: Option<String>,
    pub product: Option<String>,
}

/// The kind of thing a `spotify:` URI names
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UriKind {
    Track,
    Album,
    Artist,
    Playlist,
    Collection,
    Other,
}

pub fn uri_kind(uri: &str) -> UriKind {
    match uri.split(':').nth(1) {
        Some("track") => UriKind::Track,
        Some("album") => UriKind::Album,
        Some("artist") => UriKind::Artist,
        Some("playlist") => UriKind::Playlist,
        Some("user") if uri.ends_with(":collection") => UriKind::Collection,
        Some("collection") => UriKind::Collection,
        _ => UriKind::Other,
    }
}

/// The id at the end of a `spotify:kind:id` URI
pub fn uri_id(uri: &str) -> &str {
    uri.rsplit(':').next().unwrap_or(uri)
}

/// The URI of the owner's Liked Songs
pub const LIKED_SONGS: &str = "spotify:collection:tracks";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_art_by_size() {
        let art = Art::Urls(vec![("big".into(), 640), ("mid".into(), 300), ("small".into(), 64)]);
        assert_eq!(art.url_for(40), Some("small"));
        assert_eq!(art.url_for(64), Some("small"));
        assert_eq!(art.url_for(200), Some("mid"));
        assert_eq!(art.url_for(400), Some("big"));
        assert_eq!(art.url_for(2000), Some("big"));
        let unknown = Art::Urls(vec![("only".into(), 0)]);
        assert_eq!(unknown.url_for(100), Some("only"));
        assert_eq!(Art::None.url_for(10), None);
        assert!(Art::Urls(vec![]).is_none());
    }

    #[test]
    fn album_refs_from_before_they_had_artists_still_load() {
        let old = r#"{"uri":"spotify:album:a","name":"A","art":"None"}"#;
        let a: AlbumRef = serde_json::from_str(old).unwrap();
        assert!(a.artists.is_empty());
        let album = Album {
            uri: "spotify:album:a".into(),
            artists: vec![ArtistRef { uri: "spotify:artist:x".into(), name: "X".into() }],
            ..Default::default()
        };
        assert_eq!(album.as_ref().artists, album.artists);
    }

    #[test]
    fn uris() {
        assert_eq!(uri_kind("spotify:track:abc"), UriKind::Track);
        assert_eq!(uri_kind("spotify:playlist:abc"), UriKind::Playlist);
        assert_eq!(uri_kind(LIKED_SONGS), UriKind::Collection);
        assert_eq!(uri_kind("nonsense"), UriKind::Other);
        assert_eq!(uri_id("spotify:album:4aawyAB9vmqN3uQ7FjRGTy"), "4aawyAB9vmqN3uQ7FjRGTy");
    }
}
