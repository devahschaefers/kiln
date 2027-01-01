//! The owner's library with their local songs in it: a [`Source`] in front
//! of another that says which of its `spotify:local:` rows play, and lists
//! the folder as a playlist of its own ([`LOCAL_FILES`]). It never writes
//! to the library; writes go through as they are.

use super::{is_local, LocalSongs, LOCAL_FILES};
use crate::model::*;
use crate::source::{PlaylistEdit, PlaylistRow, Source};
use anyhow::Result;
use std::collections::HashSet;
use std::sync::Arc;

pub struct WithLocalFiles {
    inner: Arc<dyn Source>,
    songs: LocalSongs,
}

impl WithLocalFiles {
    pub fn new(inner: Arc<dyn Source>, songs: LocalSongs) -> WithLocalFiles {
        WithLocalFiles { inner, songs }
    }

    fn resolved(&self, mut tracks: Vec<Track>) -> Vec<Track> {
        self.songs.resolve_all(&mut tracks);
        tracks
    }
}

/// The folder's songs, as a playlist
pub fn local_files_playlist(songs: &LocalSongs) -> Playlist {
    let tracks = songs.contents().tracks.as_ref().clone();
    Playlist { uri: LOCAL_FILES.into(), name: "Local Files".into(), owner: "This Mac".into(), art: Art::LocalFiles, track_count: tracks.len() as u32, tracks, ..Default::default() }
}

/// A file Spotify doesn't know can't be in Liked Songs or a playlist of
/// Spotify's, and asking would tell Spotify its name
fn refuse_local<'a>(mut uris: impl Iterator<Item = &'a str>) -> Result<()> {
    anyhow::ensure!(!uris.any(is_local), "local files can't be added from Markify");
    Ok(())
}

impl Source for WithLocalFiles {
    fn me(&self) -> Result<User> {
        self.inner.me()
    }
    fn playlists(&self) -> Result<Vec<Playlist>> {
        self.inner.playlists()
    }
    fn saved_albums(&self) -> Result<Vec<Album>> {
        self.inner.saved_albums()
    }
    fn followed_artists(&self) -> Result<Vec<Artist>> {
        self.inner.followed_artists()
    }
    fn recently_played(&self) -> Result<Vec<Track>> {
        Ok(self.resolved(self.inner.recently_played()?))
    }
    fn recently_played_from(&self) -> Result<Vec<(Track, Option<String>)>> {
        let mut played = self.inner.recently_played_from()?;
        played.iter_mut().for_each(|(t, _)| self.songs.resolve(t));
        Ok(played)
    }
    fn playlist(&self, uri: &str) -> Result<Playlist> {
        if uri == LOCAL_FILES {
            return Ok(local_files_playlist(&self.songs));
        }
        let mut playlist = self.inner.playlist(uri)?;
        self.songs.resolve_all(&mut playlist.tracks);
        Ok(playlist)
    }
    fn album(&self, uri: &str) -> Result<Album> {
        self.inner.album(uri)
    }
    fn artist(&self, uri: &str) -> Result<ArtistPage> {
        self.inner.artist(uri)
    }
    fn related_artists(&self, uri: &str) -> Result<Vec<Artist>> {
        self.inner.related_artists(uri)
    }
    fn search(&self, query: &str) -> Result<SearchResults> {
        self.inner.search(query)
    }
    fn made_for_you(&self) -> Result<Vec<Playlist>> {
        self.inner.made_for_you()
    }
    fn liked_preview(&self, limit: usize) -> Result<(usize, Vec<Track>)> {
        let (count, tracks) = self.inner.liked_preview(limit)?;
        Ok((count, self.resolved(tracks)))
    }
    fn liked_uris(&self) -> Result<HashSet<String>> {
        self.inner.liked_uris()
    }
    fn save_tracks(&self, tracks: &[Track]) -> Result<()> {
        refuse_local(tracks.iter().map(|t| t.uri.as_str()))?;
        self.inner.save_tracks(tracks)
    }
    fn remove_saved_tracks(&self, uris: &[String]) -> Result<()> {
        self.inner.remove_saved_tracks(uris)
    }
    fn add_to_playlist(&self, playlist: &str, tracks: &[Track]) -> Result<()> {
        refuse_local(tracks.iter().map(|t| t.uri.as_str()))?;
        self.inner.add_to_playlist(playlist, tracks)
    }
    fn remove_from_playlist(&self, playlist: &str, rows: &[PlaylistRow]) -> Result<()> {
        self.inner.remove_from_playlist(playlist, rows)
    }
    fn move_in_playlist(&self, playlist: &str, rows: &[PlaylistRow], before: Option<&PlaylistRow>) -> Result<()> {
        self.inner.move_in_playlist(playlist, rows, before)
    }
    fn create_playlist(&self, name: &str, description: &str) -> Result<Playlist> {
        self.inner.create_playlist(name, description)
    }
    fn edit_playlist(&self, playlist: &str, edit: &PlaylistEdit) -> Result<()> {
        self.inner.edit_playlist(playlist, edit)
    }
    fn set_playlist_cover(&self, playlist: &str, jpeg: &[u8]) -> Result<Art> {
        self.inner.set_playlist_cover(playlist, jpeg)
    }
    fn delete_playlist(&self, playlist: &str) -> Result<()> {
        self.inner.delete_playlist(playlist)
    }
}
