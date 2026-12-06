//! Where the app's data comes from: the generated fixture library, or the
//! owner's real library through the Web API. Every call blocks; the app makes
//! them off the UI thread. Every call is read-only.
//!
//! **Plug point for real data:** implement [`Source`] (the Web API client,
//! or a local library mirror in front of it) and hand it to the app. Art
//! comes back as [`crate::Art::Urls`]; the app fetches covers through a
//! separate `Fn(&str) -> Result<Vec<u8>>` (see `markify::art::Fetch`).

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
    /// Personalized playlists made for the owner (daily mixes, weekly
    /// discoveries): shown in one quiet section on Home. Never editorial or
    /// promoted playlists.
    fn made_for_you(&self) -> Result<Vec<Playlist>> {
        Ok(Vec::new())
    }
    /// The owner's liked songs, most recently liked first, at most `limit`
    /// of them, and how many there are in all. Feeds the Liked Songs cover
    /// (the latest four covers), its count, and an artist page's "Your liked
    /// songs by …". The default reads the whole Liked Songs playlist; a live
    /// source can stop after `limit`.
    fn liked_preview(&self, limit: usize) -> Result<(usize, Vec<Track>)> {
        let all = self.playlist(crate::model::LIKED_SONGS)?.tracks;
        let count = all.len();
        Ok((count, all.into_iter().take(limit).collect()))
    }
}
