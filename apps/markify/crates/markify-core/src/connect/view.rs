//! The cluster as the UI draws it: the active device, and its playback
//! shaped like the local player's [`PlayerState`] (song, position, modes,
//! what plays next).

use super::cluster::{markify_context, Device, Entry, Playback, Provider};
use super::Snapshot;
use crate::model::{AlbumRef, Track};
use crate::player::PlayerState;
use crate::queue::Repeat;

/// What the active device plays
#[derive(Clone, Debug)]
pub struct Now {
    pub device: Device,
    pub state: PlayerState,
}

/// The active device and its playback, if something is active and its
/// song is known (looked up, or named by the cluster)
pub fn now(s: &Snapshot) -> Option<Now> {
    let cluster = s.cluster.as_ref()?;
    let device = cluster.active()?.clone();
    let p = cluster.active_playback()?;
    let track = song(s, &p.track, p.duration_ms)?;
    let mut state = PlayerState::default();
    state.track = Some(track);
    state.playing = p.is_running();
    state.loading = p.buffering;
    state.shuffle = p.shuffle;
    state.repeat = repeat(p);
    state.context_uri = p.context_uri.as_deref().map(markify_context);
    state.volume = device.volume;
    let rows = upcoming(s, p);
    state.manual = rows.iter().take_while(|(e, _)| e.provider == Provider::Queue).count();
    state.editable = rows.iter().take_while(|(e, _)| e.provider != Provider::Autoplay).count();
    state.autoplay = rows.len() - state.editable;
    state.upcoming = rows.into_iter().map(|(_, t)| t).collect();
    let state = state.with_position(s.position_ms(), s.received);
    Some(Now { device, state })
}

pub fn repeat(p: &Playback) -> Repeat {
    if p.repeat_track {
        Repeat::One
    } else if p.repeat_context {
        Repeat::All
    } else {
        Repeat::Off
    }
}

/// "Next" as rows: the songs (no delimiters or hidden entries), each with
/// its entry, queued ones first as Spotify keeps them, autoplay last
pub fn upcoming<'a>(s: &Snapshot, p: &'a Playback) -> Vec<(&'a Entry, Track)> {
    p.next
        .iter()
        .filter(|e| e.is_playable_item())
        .take(super::RESOLVE_NEXT)
        .map(|e| (e, song(s, e, 0).unwrap_or_else(|| placeholder(e, 0))))
        .collect()
}

/// A looked-up song, or what the cluster says about it
fn song(s: &Snapshot, e: &Entry, duration_ms: i64) -> Option<Track> {
    match s.tracks.get(&e.uri) {
        Some(t) => Some(t.clone()),
        None => e.title().map(|_| placeholder(e, duration_ms)),
    }
}

/// A row for a song not looked up yet
fn placeholder(e: &Entry, duration_ms: i64) -> Track {
    let meta = |k: &str| e.metadata.get(k).cloned().unwrap_or_default();
    Track {
        uri: e.uri.clone(),
        name: e.title().unwrap_or("").to_string(),
        artists: Vec::new(),
        album: AlbumRef { uri: meta("album_uri"), name: meta("album_title"), ..Default::default() },
        duration_ms: duration_ms.max(0) as u64,
        explicit: false,
        track_number: 0,
        disc_number: 0,
        playable: true,
    }
}
