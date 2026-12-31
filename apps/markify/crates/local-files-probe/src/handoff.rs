//! Which song a Connect command asks this device to play, and out of what.

use librespot_core::dealer::protocol::{PlayCommand, SkipTo};
use librespot_protocol::context_track::ContextTrack;
use librespot_protocol::transfer_state::TransferState;

/// What the song is played from. Local files reach a device by two roads,
/// and librespot-connect treats them differently: it plays a playlist's
/// local songs, and refuses the Local Files collection outright
/// (`state/context.rs`, `update_context`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayedFrom {
    /// An ordinary Spotify playlist
    Playlist(String),
    /// Spotify's own "Local Files" list (`spotify:local-files…`)
    LocalFilesCollection(String),
    Other(String),
    Unnamed,
}

impl PlayedFrom {
    pub fn from_uri(uri: Option<&str>) -> PlayedFrom {
        // "-" is what Spotify sends for a bare list of songs
        let Some(uri) = uri.filter(|u| !u.is_empty() && *u != "-") else { return PlayedFrom::Unnamed };
        let is_playlist = uri.starts_with("spotify:playlist:") || (uri.starts_with("spotify:user:") && uri.contains(":playlist:"));
        if is_playlist {
            PlayedFrom::Playlist(uri.into())
        } else if uri.starts_with("spotify:local-files") {
            PlayedFrom::LocalFilesCollection(uri.into())
        } else {
            PlayedFrom::Other(uri.into())
        }
    }

    pub fn uri(&self) -> Option<&str> {
        match self {
            PlayedFrom::Playlist(u) | PlayedFrom::LocalFilesCollection(u) | PlayedFrom::Other(u) => Some(u),
            PlayedFrom::Unnamed => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            PlayedFrom::Playlist(_) => "an ordinary playlist",
            PlayedFrom::LocalFilesCollection(_) => "the Local Files collection",
            PlayedFrom::Other(_) => "another context",
            PlayedFrom::Unnamed => "no named context",
        }
    }
}

/// Which field of the command named the song
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedBy {
    /// `playback.current_track` of a transfer
    CurrentTrack,
    /// The first of `queue.tracks`: a hand-queued song was playing
    Queue,
    /// `skip_to` of a play command
    SkipTo,
    /// The first song of a play command's own list
    FirstOfContext,
}

/// The song handed to this device
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handoff {
    /// Exactly as Spotify sent it; never rebuilt
    pub song_uri: String,
    pub song_uid: String,
    pub named_by: NamedBy,
    pub played_from: PlayedFrom,
    pub position_ms: u32,
    pub paused: bool,
}

impl Handoff {
    pub fn is_local_file(&self) -> bool {
        self.song_uri.starts_with("spotify:local:")
    }

    /// `None`: the transfer names no song. `now_ms` runs the position
    /// forward by the time the transfer took.
    pub fn from_transfer(transfer: &TransferState, now_ms: i64) -> Option<Handoff> {
        // While a hand-queued song plays it is the queue's first entry, and
        // `current_track` is where the context left off (librespot-connect,
        // `current_track_from_transfer`)
        let (song, named_by) = if transfer.queue.is_playing_queue() {
            (transfer.queue.tracks.first()?, NamedBy::Queue)
        } else {
            (transfer.playback.current_track.as_ref()?, NamedBy::CurrentTrack)
        };
        let playback = &transfer.playback;
        let paused = playback.is_paused();
        let then = i64::from(playback.position_as_of_timestamp());
        let moved = if paused || playback.timestamp() == 0 { 0 } else { (now_ms - playback.timestamp()).max(0) };
        Some(Handoff {
            song_uri: song_uri(song)?,
            song_uid: song.uid().into(),
            named_by,
            played_from: PlayedFrom::from_uri(transfer.current_session.context.uri.as_deref()),
            position_ms: then.saturating_add(moved).clamp(0, i64::from(u32::MAX)) as u32,
            paused,
        })
    }

    /// `None`: the command names only a context, whose songs would have to
    /// be fetched from Spotify (the probe doesn't)
    pub fn from_play(play: &PlayCommand) -> Option<Handoff> {
        let songs: Vec<&ContextTrack> = play.context.pages.iter().flat_map(|p| &p.tracks).collect();
        let (song_uri, song_uid, named_by) = match &play.options.skip_to {
            Some(skip) => {
                let listed = listed_song(skip, &songs);
                let uri = skip.track_uri.clone().filter(|u| !u.is_empty()).or_else(|| song_uri(listed?))?;
                let uid = skip.track_uid.clone().or_else(|| listed.map(|s| s.uid().to_string()));
                (uri, uid.unwrap_or_default(), NamedBy::SkipTo)
            }
            None => (song_uri(songs.first()?)?, songs.first()?.uid().to_string(), NamedBy::FirstOfContext),
        };
        Some(Handoff {
            song_uri,
            song_uid,
            named_by,
            played_from: PlayedFrom::from_uri(play.context.uri.as_deref()),
            position_ms: play.options.seek_to.unwrap_or(0),
            paused: play.options.initially_paused.unwrap_or(false),
        })
    }
}

/// The entry `skip_to` points at: by uid (a playlist can hold a song
/// twice), then URI, then place
fn listed_song<'a>(skip: &SkipTo, songs: &[&'a ContextTrack]) -> Option<&'a ContextTrack> {
    let by_uid = skip.track_uid.as_deref().and_then(|uid| songs.iter().find(|s| s.uid() == uid));
    let by_uri = || skip.track_uri.as_deref().and_then(|uri| songs.iter().find(|s| s.uri() == uri));
    let by_place = || skip.track_index.and_then(|i| songs.get(i as usize));
    by_uid.or_else(by_uri).or_else(by_place).copied()
}

/// Catalogue songs may come as a `gid` alone
fn song_uri(song: &ContextTrack) -> Option<String> {
    if !song.uri().is_empty() {
        return Some(song.uri().to_string());
    }
    markify_core::api::metadata::gid_uri("track", song.gid())
}
