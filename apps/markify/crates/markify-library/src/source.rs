//! Where sync reads the owner's library from.
//!
//! [`LibrarySource`] mirrors the Web API endpoints one-to-one, page by page,
//! so a real implementation is "GET + deserialize". The easiest way to get one
//! is [`WebApiSource`]: give it anything that can do an authenticated GET
//! against `https://api.spotify.com/v1` ([`WebApi`]), and it builds the paths
//! and parses the JSON. Every call is read-only.

use crate::api::*;
use std::fmt;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceError {
    /// HTTP 429. Sync waits `retry_after` (capped by `SyncOptions::max_retry_wait`) and retries.
    RateLimited {
        retry_after: Duration,
    },
    /// HTTP 404. A playlist that went away, or one Spotify won't serve to this client.
    NotFound,
    /// HTTP 401: the token expired. Not retried: the caller refreshes and syncs again (sync resumes).
    Unauthorized,
    /// HTTP 403
    Forbidden,
    Http {
        status: u16,
        message: String,
    },
    /// Connection problems; retried with backoff
    Network(String),
    /// The body wasn't the JSON we expected
    Parse(String),
    /// The source doesn't offer this endpoint (only for optional ones)
    Unsupported,
}

impl SourceError {
    /// Worth retrying after a pause
    pub fn is_transient(&self) -> bool {
        match self {
            SourceError::RateLimited { .. } | SourceError::Network(_) => true,
            SourceError::Http { status, .. } => *status >= 500,
            _ => false,
        }
    }

    /// Map an HTTP status (and `Retry-After` seconds, if any) to an error
    pub fn from_status(
        status: u16,
        retry_after_secs: Option<u64>,
        message: impl Into<String>,
    ) -> Self {
        match status {
            429 => SourceError::RateLimited {
                retry_after: Duration::from_secs(retry_after_secs.unwrap_or(1)),
            },
            404 => SourceError::NotFound,
            401 => SourceError::Unauthorized,
            403 => SourceError::Forbidden,
            _ => SourceError::Http {
                status,
                message: message.into(),
            },
        }
    }
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SourceError::RateLimited { retry_after } => {
                write!(f, "rate limited (retry after {retry_after:?})")
            }
            SourceError::NotFound => write!(f, "not found"),
            SourceError::Unauthorized => write!(f, "unauthorized"),
            SourceError::Forbidden => write!(f, "forbidden"),
            SourceError::Http { status, message } => write!(f, "HTTP {status}: {message}"),
            SourceError::Network(m) => write!(f, "network: {m}"),
            SourceError::Parse(m) => write!(f, "unexpected response: {m}"),
            SourceError::Unsupported => write!(f, "not supported by this source"),
        }
    }
}

impl std::error::Error for SourceError {}

pub type SourceResult<T> = Result<T, SourceError>;

/// The owner's library, one Web API page at a time. Offsets and limits are
/// passed straight through (Spotify caps `limit` at 50 for most of these).
pub trait LibrarySource {
    /// `GET /me`
    fn me(&self) -> SourceResult<User>;
    /// `GET /me/tracks` (Liked Songs), newest first
    fn saved_tracks(&self, offset: u32, limit: u32) -> SourceResult<Paging<SavedTrack>>;
    /// `GET /me/albums`, newest first; each album carries its first page of tracks
    fn saved_albums(&self, offset: u32, limit: u32) -> SourceResult<Paging<SavedAlbum>>;
    /// `GET /albums/{id}/tracks`, for saved albums longer than the first page
    fn album_tracks(&self, album_id: &str, offset: u32, limit: u32) -> SourceResult<Paging<Track>>;
    /// `GET /me/playlists`, in the owner's sidebar order
    fn playlists(&self, offset: u32, limit: u32) -> SourceResult<Paging<SimplifiedPlaylist>>;
    /// `GET /playlists/{id}/items`
    fn playlist_items(
        &self,
        playlist_id: &str,
        offset: u32,
        limit: u32,
    ) -> SourceResult<Paging<PlaylistItem>>;
    /// `GET /me/following?type=artist&after=…`
    fn followed_artists(
        &self,
        after: Option<&str>,
        limit: u32,
    ) -> SourceResult<CursorPaging<Artist>>;
    /// `GET /me/player/recently-played?after=…` (`after` in ms since the epoch)
    fn recently_played(
        &self,
        after_ms: Option<i64>,
        limit: u32,
    ) -> SourceResult<CursorPaging<PlayHistory>>;
    /// The owner's "Made for you" playlists (Daily Mixes, Discover Weekly, …),
    /// including ones they haven't saved. The public Web API has no endpoint
    /// for this, so the default is "none"; playlists in `/me/playlists` are
    /// still recognised as personalized by [`crate::classify_playlist`].
    fn made_for_you(&self) -> SourceResult<Vec<SimplifiedPlaylist>> {
        Err(SourceError::Unsupported)
    }
}

impl<T: LibrarySource + ?Sized> LibrarySource for &T {
    fn me(&self) -> SourceResult<User> {
        (**self).me()
    }
    fn saved_tracks(&self, o: u32, l: u32) -> SourceResult<Paging<SavedTrack>> {
        (**self).saved_tracks(o, l)
    }
    fn saved_albums(&self, o: u32, l: u32) -> SourceResult<Paging<SavedAlbum>> {
        (**self).saved_albums(o, l)
    }
    fn album_tracks(&self, id: &str, o: u32, l: u32) -> SourceResult<Paging<Track>> {
        (**self).album_tracks(id, o, l)
    }
    fn playlists(&self, o: u32, l: u32) -> SourceResult<Paging<SimplifiedPlaylist>> {
        (**self).playlists(o, l)
    }
    fn playlist_items(&self, id: &str, o: u32, l: u32) -> SourceResult<Paging<PlaylistItem>> {
        (**self).playlist_items(id, o, l)
    }
    fn followed_artists(&self, after: Option<&str>, l: u32) -> SourceResult<CursorPaging<Artist>> {
        (**self).followed_artists(after, l)
    }
    fn recently_played(
        &self,
        after: Option<i64>,
        l: u32,
    ) -> SourceResult<CursorPaging<PlayHistory>> {
        (**self).recently_played(after, l)
    }
    fn made_for_you(&self) -> SourceResult<Vec<SimplifiedPlaylist>> {
        (**self).made_for_you()
    }
}

/// An authenticated GET against the Web API. `path` is relative to
/// `https://api.spotify.com/v1` and includes the query string, e.g.
/// `/me/tracks?limit=50&offset=0&market=from_token`. Return the response body
/// on 2xx, and map failures with [`SourceError::from_status`].
pub trait WebApi {
    fn get(&self, path: &str) -> SourceResult<Vec<u8>>;
}

/// Turns a [`WebApi`] into a [`LibrarySource`]
pub struct WebApiSource<A>(pub A);

impl<A: WebApi> WebApiSource<A> {
    fn json<T: serde::de::DeserializeOwned>(&self, path: &str) -> SourceResult<T> {
        let body = self.0.get(path)?;
        serde_json::from_slice(&body).map_err(|e| SourceError::Parse(format!("{path}: {e}")))
    }
}

/// Spotify ids are base62, but don't trust input that ends up in a URL path
fn path_id(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

impl<A: WebApi> LibrarySource for WebApiSource<A> {
    fn me(&self) -> SourceResult<User> {
        self.json("/me")
    }

    fn saved_tracks(&self, offset: u32, limit: u32) -> SourceResult<Paging<SavedTrack>> {
        self.json(&format!(
            "/me/tracks?limit={limit}&offset={offset}&market=from_token"
        ))
    }

    fn saved_albums(&self, offset: u32, limit: u32) -> SourceResult<Paging<SavedAlbum>> {
        self.json(&format!(
            "/me/albums?limit={limit}&offset={offset}&market=from_token"
        ))
    }

    fn album_tracks(&self, album_id: &str, offset: u32, limit: u32) -> SourceResult<Paging<Track>> {
        let id = path_id(album_id);
        self.json(&format!(
            "/albums/{id}/tracks?limit={limit}&offset={offset}&market=from_token"
        ))
    }

    fn playlists(&self, offset: u32, limit: u32) -> SourceResult<Paging<SimplifiedPlaylist>> {
        self.json(&format!("/me/playlists?limit={limit}&offset={offset}"))
    }

    fn playlist_items(
        &self,
        playlist_id: &str,
        offset: u32,
        limit: u32,
    ) -> SourceResult<Paging<PlaylistItem>> {
        let id = path_id(playlist_id);
        self.json(&format!(
            "/playlists/{id}/items?limit={limit}&offset={offset}&market=from_token&additional_types=track"
        ))
    }

    fn followed_artists(
        &self,
        after: Option<&str>,
        limit: u32,
    ) -> SourceResult<CursorPaging<Artist>> {
        let mut path = format!("/me/following?type=artist&limit={limit}");
        if let Some(after) = after {
            path.push_str("&after=");
            path.push_str(&path_id(after));
        }
        Ok(self.json::<FollowedArtists>(&path)?.artists)
    }

    fn recently_played(
        &self,
        after_ms: Option<i64>,
        limit: u32,
    ) -> SourceResult<CursorPaging<PlayHistory>> {
        let mut path = format!("/me/player/recently-played?limit={limit}");
        if let Some(after) = after_ms {
            path.push_str(&format!("&after={after}"));
        }
        self.json(&path)
    }
}
