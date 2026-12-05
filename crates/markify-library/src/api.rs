//! Spotify Web API response shapes, as far as the library needs them.
//!
//! Deserialization is deliberately forgiving: every field has a default, and
//! `null` reads as the default, because Spotify nulls fields freely (playlist
//! `images`, `description`, local files' ids, removed tracks). Unknown fields
//! are ignored. Both the classic playlist shapes (`tracks` / `track`) and the
//! 2026 ones (`items` / `item`) are accepted.
//!
//! The same types serialize back to JSON, which the fake API in `crate::fake` (feature `fake`)
//! uses to serve responses shaped like the real ones.

use serde::{Deserialize, Deserializer, Serialize};

/// `null` → `T::default()`
fn nd<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    #[serde(default, deserialize_with = "nd")]
    pub url: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

/// Offset-based paging (`/me/tracks`, `/me/albums`, `/me/playlists`, `/playlists/{id}/items`)
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>", serialize = "T: Serialize"))]
pub struct Paging<T> {
    #[serde(default = "Vec::new", deserialize_with = "nd")]
    pub items: Vec<T>,
    #[serde(default, deserialize_with = "nd")]
    pub total: u32,
    #[serde(default, deserialize_with = "nd")]
    pub limit: u32,
    #[serde(default, deserialize_with = "nd")]
    pub offset: u32,
    #[serde(default)]
    pub next: Option<String>,
    #[serde(default)]
    pub href: Option<String>,
}

impl<T> Default for Paging<T> {
    fn default() -> Self {
        Paging {
            items: Vec::new(),
            total: 0,
            limit: 0,
            offset: 0,
            next: None,
            href: None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Cursors {
    #[serde(default)]
    pub after: Option<String>,
    #[serde(default)]
    pub before: Option<String>,
}

/// Cursor-based paging (`/me/following`, `/me/player/recently-played`)
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>", serialize = "T: Serialize"))]
pub struct CursorPaging<T> {
    #[serde(default = "Vec::new", deserialize_with = "nd")]
    pub items: Vec<T>,
    #[serde(default)]
    pub total: Option<u32>,
    #[serde(default, deserialize_with = "nd")]
    pub limit: u32,
    #[serde(default)]
    pub next: Option<String>,
    #[serde(default)]
    pub cursors: Option<Cursors>,
    #[serde(default)]
    pub href: Option<String>,
}

impl<T> Default for CursorPaging<T> {
    fn default() -> Self {
        CursorPaging {
            items: Vec::new(),
            total: None,
            limit: 0,
            next: None,
            cursors: None,
            href: None,
        }
    }
}

/// `/me/following?type=artist` wraps its page in `{"artists": …}`
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FollowedArtists {
    #[serde(default, deserialize_with = "nd")]
    pub artists: CursorPaging<Artist>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SimplifiedArtist {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Followers {
    #[serde(default)]
    pub total: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Artist {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub images: Vec<Image>,
    #[serde(default, deserialize_with = "nd")]
    pub genres: Vec<String>,
    #[serde(default)]
    pub followers: Option<Followers>,
    #[serde(default)]
    pub popularity: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SimplifiedAlbum {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default)]
    pub album_type: Option<String>,
    #[serde(default)]
    pub total_tracks: Option<u32>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub release_date_precision: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub images: Vec<Image>,
    #[serde(default, deserialize_with = "nd")]
    pub artists: Vec<SimplifiedArtist>,
}

/// A full album (`/me/albums` items): the simplified fields plus label and the first page of tracks
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Album {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default)]
    pub album_type: Option<String>,
    #[serde(default)]
    pub total_tracks: Option<u32>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub release_date_precision: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub images: Vec<Image>,
    #[serde(default, deserialize_with = "nd")]
    pub artists: Vec<SimplifiedArtist>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub popularity: Option<u32>,
    /// Simplified tracks (no `album` field)
    #[serde(default)]
    pub tracks: Option<Paging<Track>>,
}

impl Album {
    pub fn simplified(&self) -> SimplifiedAlbum {
        SimplifiedAlbum {
            id: self.id.clone(),
            uri: self.uri.clone(),
            name: self.name.clone(),
            album_type: self.album_type.clone(),
            total_tracks: self.total_tracks,
            release_date: self.release_date.clone(),
            release_date_precision: self.release_date_precision.clone(),
            images: self.images.clone(),
            artists: self.artists.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkedTrack {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
}

/// A full or simplified track. Playlist items can also hold episodes, which
/// come through here with `type: "episode"` and get skipped (music only).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub artists: Vec<SimplifiedArtist>,
    #[serde(default)]
    pub album: Option<SimplifiedAlbum>,
    #[serde(default, deserialize_with = "nd")]
    pub duration_ms: u64,
    #[serde(default, deserialize_with = "nd")]
    pub explicit: bool,
    #[serde(default, deserialize_with = "nd")]
    pub track_number: u32,
    #[serde(default, deserialize_with = "nd")]
    pub disc_number: u32,
    #[serde(default)]
    pub is_playable: Option<bool>,
    #[serde(default, deserialize_with = "nd")]
    pub is_local: bool,
    #[serde(default)]
    pub popularity: Option<u32>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub linked_from: Option<LinkedTrack>,
}

impl Track {
    /// A music track we can store: not an episode, and with a URI
    pub fn is_music(&self) -> bool {
        self.kind.as_deref().is_none_or(|k| k == "track")
            && self.uri.as_deref().is_some_and(|u| !u.is_empty())
    }
}

/// `/me/tracks` item
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SavedTrack {
    #[serde(default, deserialize_with = "nd")]
    pub added_at: String,
    #[serde(default)]
    pub track: Option<Track>,
}

/// `/me/albums` item
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SavedAlbum {
    #[serde(default, deserialize_with = "nd")]
    pub added_at: String,
    #[serde(default)]
    pub album: Option<Album>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PublicUser {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemsRef {
    #[serde(default)]
    pub href: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub total: u32,
}

/// `/me/playlists` item
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SimplifiedPlaylist {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub uri: String,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub owner: PublicUser,
    #[serde(default, deserialize_with = "nd")]
    pub collaborative: bool,
    #[serde(default)]
    pub public: Option<bool>,
    #[serde(default, deserialize_with = "nd")]
    pub snapshot_id: String,
    #[serde(default, deserialize_with = "nd")]
    pub images: Vec<Image>,
    /// Classic name of the item count
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracks: Option<ItemsRef>,
    /// 2026 name of the item count
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<ItemsRef>,
}

impl SimplifiedPlaylist {
    pub fn total(&self) -> u32 {
        self.items
            .as_ref()
            .or(self.tracks.as_ref())
            .map_or(0, |t| t.total)
    }

    pub fn uri(&self) -> String {
        if self.uri.is_empty() {
            format!("spotify:playlist:{}", self.id)
        } else {
            self.uri.clone()
        }
    }
}

/// `/playlists/{id}/items` item
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlaylistItem {
    #[serde(default)]
    pub added_at: Option<String>,
    #[serde(default)]
    pub added_by: Option<PublicUser>,
    #[serde(default, deserialize_with = "nd")]
    pub is_local: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<Track>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Track>,
}

impl PlaylistItem {
    pub fn content(&self) -> Option<&Track> {
        self.item.as_ref().or(self.track.as_ref())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Context {
    #[serde(default, deserialize_with = "nd")]
    pub uri: String,
    #[serde(rename = "type", default, deserialize_with = "nd")]
    pub kind: String,
}

/// `/me/player/recently-played` item
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlayHistory {
    #[serde(default)]
    pub track: Option<Track>,
    #[serde(default, deserialize_with = "nd")]
    pub played_at: String,
    #[serde(default)]
    pub context: Option<Context>,
}

/// `/me`
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct User {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub product: Option<String>,
}
