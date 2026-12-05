//! Where the app's data comes from: the generated fixture library, or the
//! owner's real library through the Web API. Every call blocks; the app makes
//! them off the UI thread. Every call is read-only.

use crate::model::*;
use anyhow::Result;

pub trait Source: Send + Sync {
    fn me(&self) -> Result<User>;
    /// The owner's playlists (summaries, no tracks)
    fn playlists(&self) -> Result<Vec<Playlist>>;
    fn saved_albums(&self) -> Result<Vec<Album>>;
    fn followed_artists(&self) -> Result<Vec<Artist>>;
    /// Recently played tracks, newest first
    fn recently_played(&self) -> Result<Vec<Track>>;
    /// A playlist with its tracks ([`LIKED_SONGS`] for the saved tracks)
    fn playlist(&self, uri: &str) -> Result<Playlist>;
    fn album(&self, uri: &str) -> Result<Album>;
    fn artist(&self, uri: &str) -> Result<ArtistPage>;
    fn search(&self, query: &str) -> Result<SearchResults>;
    /// The owner's personalized playlists (Daily Mixes, Discover Weekly,
    /// Release Radar...), without tracks. Sources without them return none.
    fn made_for_you(&self) -> Result<Vec<Playlist>> {
        Ok(Vec::new())
    }
}
