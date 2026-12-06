//! "Playing on Kitchen": the account's playback on another device.
//!
//! When the owner plays on their phone or a speaker, the bar shows that song,
//! its progress (run forward between polls) and the device, as Spotify's own
//! desktop app does. It's read-only: Markify can't control another device
//! (the token's transport here is GET-only, and Spotify Connect commands
//! would need Markify registered as a Connect controller), so the transport
//! goes quiet instead of starting the song here. See
//! `markify_library::player` for the poll schedule and what's shown.
//!
//! Local playback always wins: the moment Markify plays or loads a song,
//! its own state shows and the other device's is dropped.

use crate::app::MarkifyApp;
use gpui_kit::Context;
use markify_core::model::{AlbumRef, Art, ArtistRef, Track};
use markify_core::player::{Command, PlayerState};
use markify_core::queue::Repeat;
use markify_library::api;
use markify_library::player::{Conditions, DeviceKind, Outcome, PlaybackState, Poller, Remote};
use markify_library::SourceResult;
use std::sync::Arc;
use std::time::Instant;

/// Asks `GET /me/player` (blocking; run off the UI thread)
pub type Fetch = Arc<dyn Fn() -> SourceResult<Option<PlaybackState>> + Send + Sync>;

/// Markify's own Connect device, whose state its engine reports better
pub const OWN_DEVICE: &str = markify_core::soloist::DEVICE_NAME;

/// Another device's playback, ready to draw
#[derive(Clone, Debug)]
pub struct ElsewhereNow {
    pub device: String,
    pub kind: DeviceKind,
    /// The song and its position (run forward while playing), shaped like
    /// the local player's state so the bar, Now Playing and lyrics draw it
    /// as they draw their own. No queue: `/me/player` doesn't carry it.
    pub state: PlayerState,
}

/// The poller and the last answer
#[derive(Default)]
pub struct Elsewhere {
    /// None: not asked at all (signed out, `MARKIFY_NO_SYNC`, a fixture
    /// without `MARKIFY_REMOTE_FIXTURE`)
    pub fetch: Option<Fetch>,
    pub poller: Poller,
    pub now: Option<ElsewhereNow>,
    pub focused: bool,
}

impl Elsewhere {
    pub fn new(fetch: Option<Fetch>, focused: bool) -> Elsewhere {
        Elsewhere { fetch, poller: Poller::new(), now: None, focused }
    }

    pub fn conditions(&self, local: &PlayerState) -> Conditions {
        Conditions { local_active: local_active(local), focused: self.focused }
    }

    /// An answer arrived at `at`
    pub fn answered(&mut self, answer: SourceResult<Option<PlaybackState>>, local: &PlayerState, at: Instant) {
        let c = self.conditions(local);
        match answer {
            Ok(state) => {
                // Markify started playing while it was asked: that answer is old news
                let state = state.filter(|_| !local_active(local));
                let remote = Remote::from_state(state, OWN_DEVICE, at);
                let ends_in = remote.as_ref().and_then(|r| r.ends_in(at));
                self.now = remote.map(|r| shown(&r, local.volume));
                self.poller.finished(at, &Outcome::Answer { ends_in }, c);
            }
            Err(e) => {
                log::debug!("[elsewhere] {e}");
                self.poller.finished(at, &Outcome::Failed(e), c);
            }
        }
    }

    /// What shows instead of the local player, if anything
    pub fn shown(&self, local: &PlayerState) -> Option<&ElsewhereNow> {
        self.now.as_ref().filter(|_| !local_active(local))
    }
}

/// The commands that act on what's playing: while another device's song
/// shows, they'd act on the local player instead, so they're held back
pub fn is_transport(c: &Command) -> bool {
    matches!(
        c,
        Command::Play | Command::Pause | Command::Toggle | Command::Next | Command::Previous | Command::Seek(_) | Command::Shuffle(_) | Command::Repeat(_)
    )
}

impl MarkifyApp {
    /// Another device's song, when it's what shows (Markify isn't playing)
    pub fn playing_elsewhere(&self) -> Option<&ElsewhereNow> {
        self.elsewhere.shown(&self.now)
    }

    /// What the bar, Now Playing and lyrics draw: the local player's state,
    /// or another device's while Markify isn't playing
    pub fn shown_now(&self) -> PlayerState {
        match self.playing_elsewhere() {
            Some(e) => e.state.clone(),
            None => self.now.clone(),
        }
    }

    /// The transport was asked for while another device plays: say why
    /// nothing happened
    pub fn tell_elsewhere(&mut self, cx: &mut Context<Self>) {
        let Some(device) = self.playing_elsewhere().map(|e| e.device.clone()) else { return };
        self.show_toast(format!("Playing on {device}. Control it there, or play a song here."), false, cx);
    }

    /// Ask, if it's time
    pub fn elsewhere_tick(&mut self, cx: &mut Context<Self>) {
        let Some(fetch) = self.elsewhere.fetch.clone() else { return };
        let c = self.elsewhere.conditions(&self.now);
        if !self.elsewhere.poller.due(Instant::now(), c) {
            return;
        }
        self.elsewhere.poller.started();
        let task = cx.background_executor().spawn(async move { fetch() });
        self.push_task(cx.spawn(async move |this, cx| {
            let answer = task.await;
            this.update(cx, |this, cx| {
                let local = this.now.clone();
                this.elsewhere.answered(answer, &local, Instant::now());
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn elsewhere_focus(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.elsewhere.focused = focused;
        self.elsewhere.poller.focus(Instant::now(), focused);
        if focused {
            self.elsewhere_tick(cx);
        }
    }

    /// The player changed: playing here drops the other device's song;
    /// stopping here (paused, or playback moved away) asks who plays now
    pub fn elsewhere_local_changed(&mut self, was_active: bool) {
        if local_active(&self.now) {
            self.elsewhere.now = None;
        } else if was_active {
            self.elsewhere.poller.local_stopped(Instant::now());
        }
    }
}

/// Markify is playing (or starting) a song: it's the active device
pub fn local_active(local: &PlayerState) -> bool {
    local.track.is_some() && (local.playing || local.loading)
}

/// The other device's state, shaped like the player's
pub fn shown(r: &Remote, volume: f32) -> ElsewhereNow {
    let mut state = PlayerState::default();
    state.track = Some(track(&r.track));
    state.playing = r.playing;
    state.volume = volume;
    state.shuffle = r.shuffle;
    state.repeat = match r.repeat.as_str() {
        "track" => Repeat::One,
        "context" => Repeat::All,
        _ => Repeat::Off,
    };
    state.context_uri = r.context_uri.clone();
    let state = state.with_position(r.progress_ms.min(u32::MAX as u64) as u32, r.fetched_at);
    ElsewhereNow { device: r.device_name.clone(), kind: r.device_kind, state }
}

/// A Web API track as the app's
pub fn track(t: &api::Track) -> Track {
    let album = t.album.clone().unwrap_or_default();
    let art = match album.images.first().map(|i| i.url.as_str()) {
        // The fixture's covers are drawn, not fetched (MARKIFY_REMOTE_FIXTURE)
        Some(u) if u.starts_with(FIXTURE_ART) => u[FIXTURE_ART.len()..].parse().map(Art::Generated).unwrap_or_default(),
        Some(_) => Art::Urls(album.images.iter().filter(|i| !i.url.is_empty()).map(|i| (i.url.clone(), i.width.unwrap_or(0))).collect()),
        None => Art::None,
    };
    Track {
        uri: t.uri.clone().unwrap_or_default(),
        name: t.name.clone(),
        artists: t.artists.iter().map(|a| ArtistRef { uri: a.uri.clone().unwrap_or_default(), name: a.name.clone() }).collect(),
        album: AlbumRef { uri: album.uri.unwrap_or_default(), name: album.name, art },
        duration_ms: t.duration_ms,
        explicit: t.explicit,
        track_number: t.track_number,
        disc_number: t.disc_number,
        playable: t.is_playable.unwrap_or(true),
    }
}

/// The glyph for a kind of device
pub fn device_icon(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Computer => "icons/laptop.svg",
        DeviceKind::Phone => "icons/smartphone.svg",
        DeviceKind::Speaker => "icons/speaker.svg",
        DeviceKind::Tv => "icons/tv.svg",
        DeviceKind::Car => "icons/car.svg",
        DeviceKind::Console => "icons/gamepad-2.svg",
    }
}

const FIXTURE_ART: &str = "fixture-art:";

/// `MARKIFY_REMOTE_FIXTURE=playing|paused|none` (fixture runs only): the
/// account plays `t` on a phone called "Pixel 9", 37% in. Nothing is asked
/// of Spotify.
pub fn fixture_fetch(mode: &str, t: &Track) -> Option<Fetch> {
    let playing = match mode {
        "playing" => true,
        "paused" => false,
        "none" => return Some(Arc::new(|| Ok(None))),
        _ => return None,
    };
    let images = match &t.album.art {
        Art::Generated(seed) => vec![api::Image { url: format!("{FIXTURE_ART}{seed}"), width: Some(640), height: Some(640) }],
        Art::Urls(urls) => urls.iter().map(|(u, w)| api::Image { url: u.clone(), width: Some(*w), height: None }).collect(),
        _ => Vec::new(),
    };
    let item = api::Track {
        uri: Some(t.uri.clone()),
        name: t.name.clone(),
        artists: t.artists.iter().map(|a| api::SimplifiedArtist { id: None, uri: Some(a.uri.clone()), name: a.name.clone() }).collect(),
        album: Some(api::SimplifiedAlbum { uri: Some(t.album.uri.clone()), name: t.album.name.clone(), images, ..Default::default() }),
        duration_ms: t.duration_ms,
        explicit: t.explicit,
        track_number: t.track_number,
        disc_number: t.disc_number,
        kind: Some("track".into()),
        ..Default::default()
    };
    let state = PlaybackState {
        device: Some(markify_library::player::Device { name: "Pixel 9".into(), kind: "Smartphone".into(), is_active: Some(true), ..Default::default() }),
        is_playing: playing,
        progress_ms: Some(t.duration_ms * 37 / 100),
        repeat_state: "off".into(),
        context: Some(api::Context { uri: t.album.uri.clone(), kind: "album".into() }),
        currently_playing_type: "track".into(),
        item: Some(item),
        ..Default::default()
    };
    Some(Arc::new(move || Ok(Some(state.clone()))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use markify_library::player::parse_player;
    use markify_library::SourceError;
    use std::time::Duration;

    const PLAYING: &str = include_str!("../../markify-library/tests/fixtures/me_player.json");
    const OURS: &str = include_str!("../../markify-library/tests/fixtures/me_player_markify.json");

    fn local(playing: bool, loading: bool) -> PlayerState {
        let t = track(&parse_player(PLAYING.as_bytes()).unwrap().unwrap().item.unwrap());
        let mut s = PlayerState::default();
        s.track = Some(Track { uri: "spotify:track:local".into(), ..t });
        (s.playing, s.loading) = (playing, loading);
        s
    }

    fn answered(body: &str, local: &PlayerState, at: Instant) -> Elsewhere {
        let mut e = Elsewhere::new(None, true);
        e.answered(parse_player(body.as_bytes()), local, at);
        e
    }

    #[test]
    fn another_device_shows_while_markify_is_idle_or_paused() {
        let at = Instant::now();
        let idle = PlayerState::default();
        let e = answered(PLAYING, &idle, at);
        let shown = e.shown(&idle).expect("shown");
        assert_eq!((shown.device.as_str(), shown.kind), ("Pixel 9", DeviceKind::Phone));
        let t = shown.state.track.as_ref().unwrap();
        assert_eq!((t.name.as_str(), t.uri.as_str()), ("The Funeral", "spotify:track:3TO7bbrUKrOSPGRTB5MeCz"));
        assert_eq!(t.artist_names(), "Band of Horses, Guest Singer");
        assert_eq!(t.artists[1].uri, "", "an artist without a page isn't linked");
        assert_eq!(t.album.name, "Everything All the Time");
        assert!(matches!(&t.album.art, Art::Urls(u) if u.len() == 3 && u[0].1 == 640));
        assert_eq!((shown.state.shuffle, shown.state.repeat), (true, Repeat::All));
        assert!(shown.state.upcoming.is_empty());
        // Paused here: the other device is the active one
        assert!(e.shown(&local(false, false)).is_some());
    }

    #[test]
    fn local_playback_wins_at_once() {
        let at = Instant::now();
        let e = answered(PLAYING, &PlayerState::default(), at);
        assert!(e.shown(&local(true, false)).is_none());
        assert!(e.shown(&local(false, true)).is_none(), "a song loading here wins too");
        // …and while it plays, nothing is asked
        assert!(!e.poller.due(at + Duration::from_secs(60), e.conditions(&local(true, false))));
    }

    #[test]
    fn markifys_own_device_never_shows() {
        let e = answered(OURS, &PlayerState::default(), Instant::now());
        assert!(e.now.is_none());
    }

    #[test]
    fn nothing_playing_anywhere_clears_it() {
        let at = Instant::now();
        let mut e = answered(PLAYING, &PlayerState::default(), at);
        e.answered(parse_player(b""), &PlayerState::default(), at);
        assert!(e.now.is_none());
    }

    #[test]
    fn a_failed_poll_keeps_what_shows() {
        let at = Instant::now();
        let mut e = answered(PLAYING, &PlayerState::default(), at);
        e.answered(Err(SourceError::RateLimited { retry_after: Duration::from_secs(59) }), &PlayerState::default(), at);
        assert!(e.now.is_some());
        assert!(!e.poller.due(at + Duration::from_secs(30), e.conditions(&PlayerState::default())));
    }

    #[test]
    fn the_progress_runs_forward_between_polls() {
        let at = Instant::now() - Duration::from_secs(3);
        let e = answered(PLAYING, &PlayerState::default(), at);
        let ms = e.now.as_ref().unwrap().state.position_ms();
        assert!((86_400..87_500).contains(&ms), "{ms}");
        // Paused there: it holds still
        let paused = PLAYING.replace("\"is_playing\": true", "\"is_playing\": false");
        let e = answered(&paused, &PlayerState::default(), at);
        assert_eq!(e.now.as_ref().unwrap().state.position_ms(), 83_412);
    }

    #[test]
    fn the_fixture_plays_a_fixture_song_with_its_drawn_cover() {
        let t = Track {
            uri: "spotify:track:x".into(),
            name: "Song".into(),
            artists: vec![ArtistRef { uri: "spotify:artist:a".into(), name: "A".into() }],
            album: AlbumRef { uri: "spotify:album:b".into(), name: "B".into(), art: Art::Generated(42) },
            duration_ms: 200_000,
            explicit: false,
            track_number: 1,
            disc_number: 1,
            playable: true,
        };
        let at = Instant::now();
        let mut e = Elsewhere::new(fixture_fetch("paused", &t), true);
        let answer = (e.fetch.as_ref().unwrap())();
        e.answered(answer, &PlayerState::default(), at);
        let shown = e.now.as_ref().unwrap();
        assert_eq!(shown.state.track.as_ref().unwrap(), &t);
        assert_eq!((shown.state.playing, shown.state.position_ms()), (false, 74_000));
        let mut none = Elsewhere::new(fixture_fetch("none", &t), true);
        let answer = (none.fetch.as_ref().unwrap())();
        none.answered(answer, &PlayerState::default(), at);
        assert!(none.now.is_none());
        assert!(fixture_fetch("bogus", &t).is_none());
    }
}
