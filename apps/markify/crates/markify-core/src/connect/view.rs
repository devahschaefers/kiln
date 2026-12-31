//! The cluster as the UI draws it: the active device, and its playback
//! shaped like the local player's [`PlayerState`] (song, position, modes,
//! what plays next).

use super::cluster::{markify_context, Device, Entry, Playback, Provider};

use super::Snapshot;
use crate::model::{AlbumRef, ArtistRef, Art, Track};
use crate::player::{Item, ItemKind, PlayerState};
use crate::queue::Repeat;

/// What the active device plays
#[derive(Clone, Debug)]
pub struct Now {
    pub device: Device,
    pub state: PlayerState,
}

/// The active device and its playback, if something is active. The item
/// is always there; its details only once known (looked up, or named by
/// the cluster), so a song Markify can't show yet still counts as loaded.
pub fn now(s: &Snapshot) -> Option<Now> {
    let cluster = s.cluster.as_ref()?;
    let device = cluster.active()?.clone();
    let p = cluster.active_playback()?;
    let mut state = PlayerState::default();
    let item = Item::of(&p.track.uri);
    state.track = match item.kind {
        ItemKind::Episode => Some(episode(&p.track, p.duration_ms)),
        _ => song(s, &p.track, p.duration_ms),
    };
    state.item = Some(item);
    state.playing = p.is_running();
    state.loading = p.buffering;
    state.shuffle = p.shuffle;
    state.repeat = repeat(p);
    state.context_uri = p.context_uri.as_deref().map(markify_context);
    state.volume = device.volume;
    show_next(&mut state, s, &p.next);
    // Out of date (Spotify Connect can't be reached): the position stops
    // where it was when the channel dropped
    state.offline = !s.online;
    let state = match s.offline_since {
        Some(at) if !s.online => {
            let ran = if p.is_running() { at.saturating_duration_since(s.received).as_millis() as u32 } else { 0 };
            let ms = s.position_ms().saturating_add(ran);
            let ms = if p.duration_ms > 0 { ms.min(p.duration_ms as u32) } else { ms };
            state.with_position(ms, at)
        }
        _ => state.with_position(s.position_ms(), s.received),
    };
    Some(Now { device, state })
}

/// Nothing active: the last session's song, which Spotify keeps (what
/// [`crate::player::Command::Play`] picks up)
pub fn last(s: &Snapshot) -> Option<Track> {
    let cluster = s.cluster.as_ref()?;
    if cluster.active_playback().is_some() {
        return None;
    }
    let p = cluster.playback.as_ref()?;
    match Item::of(&p.track.uri).kind {
        ItemKind::Episode => Some(episode(&p.track, p.duration_ms)),
        _ => song(s, &p.track, p.duration_ms),
    }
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

/// Show `next` as the queue panel's rows (and their counts)
pub fn show_next(state: &mut PlayerState, s: &Snapshot, next: &[Entry]) {
    let rows = upcoming(s, next);
    state.manual = rows.iter().take_while(|(e, _)| e.provider == Provider::Queue).count();
    state.editable = rows.iter().take_while(|(e, _)| e.provider != Provider::Autoplay).count();
    state.autoplay = rows.len() - state.editable;
    state.upcoming = rows.into_iter().map(|(_, t)| t).collect();
}

/// "Next" as rows: the songs (no delimiters or hidden entries), each with
/// its entry, queued ones first as Spotify keeps them, autoplay last
pub fn upcoming<'a>(s: &Snapshot, next: &'a [Entry]) -> Vec<(&'a Entry, Track)> {
    next.iter()
        .filter(|e| e.is_playable_item())
        .take(super::RESOLVE_NEXT)
        .map(|e| {
            let t = if Item::of(&e.uri).kind == ItemKind::Episode { episode(e, 0) } else { song(s, e, 0).unwrap_or_else(|| placeholder(e, 0)) };
            (e, t)
        })
        .collect()
}

/// A podcast episode, as the cluster names it: its title and its show
/// (Markify doesn't look episodes up)
pub fn episode(e: &Entry, duration_ms: i64) -> Track {
    let mut t = placeholder(e, duration_ms);
    let show = ["album_title", "show_name", "artist_name"].iter().find_map(|k| e.metadata.get(*k).filter(|v| !v.is_empty()).cloned());
    if let Some(show) = show {
        t.artists = vec![ArtistRef { uri: e.metadata.get("album_uri").cloned().unwrap_or_default(), name: show.clone() }];
        t.album.name = show;
    }
    t
}

/// A looked-up song, or what the cluster says about it
fn song(s: &Snapshot, e: &Entry, duration_ms: i64) -> Option<Track> {
    match s.tracks.get(&e.uri) {
        Some(t) => Some(t.clone()),
        None => e.title().map(|_| placeholder(e, duration_ms)),
    }
}

/// A row for a song not looked up yet
pub(super) fn placeholder(e: &Entry, duration_ms: i64) -> Track {
    let meta = |k: &str| e.metadata.get(k).cloned().unwrap_or_default();
    Track {
        uri: e.uri.clone(),
        name: e.title().unwrap_or("").to_string(),
        artists: Vec::new(),
        // The cluster names no album artists
        album: AlbumRef { uri: meta("album_uri"), name: meta("album_title"), art: Art::None, artists: Vec::new() },
        duration_ms: duration_ms.max(0) as u64,
        explicit: false,
        track_number: 0,
        disc_number: 0,
        playable: true,
    }
}
