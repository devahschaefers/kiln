//! "Playing on Kitchen": the account's playback on another device.
//!
//! When the owner plays on their phone or a speaker, the bar shows that
//! song, its progress and the device, as Spotify's own desktop app does.
//! The state comes from Spotify Connect's cluster, pushed to Markify's
//! hidden controller (`markify_core::connect`): no polling.
//!
//! Local playback always wins: the moment Markify plays or loads a song,
//! its own state shows and the other device's is set aside.

use crate::app::MarkifyApp;
use gpui_kit::Context;
use markify_core::connect::cluster::DeviceKind;
use markify_core::connect::{view, Connect};
use markify_core::player::{Command, PlayerState};

/// Markify's own Connect device (its Soloist), whose state the player
/// reports itself
pub const OWN_DEVICE: &str = markify_core::soloist::DEVICE_NAME;

/// Another device's playback, ready to draw
#[derive(Clone, Debug)]
pub struct ElsewhereNow {
    pub device: String,
    pub kind: DeviceKind,
    /// The song and its position (run forward while playing), shaped like
    /// the local player's state so the bar, Now Playing and lyrics draw it
    /// as they draw their own
    pub state: PlayerState,
}

/// The controller, and what it last said
#[derive(Default)]
pub struct Elsewhere {
    /// None: not watched (signed out, `MARKIFY_NO_SYNC`, a fixture run
    /// without `MARKIFY_REMOTE_FIXTURE`)
    pub connect: Option<Connect>,
    pub now: Option<ElsewhereNow>,
}

impl Elsewhere {
    pub fn new(connect: Option<Connect>) -> Elsewhere {
        let mut e = Elsewhere { connect, now: None };
        e.refresh();
        e
    }

    /// Read the controller's latest cluster
    pub fn refresh(&mut self) {
        self.now = self.connect.as_ref().and_then(|c| shown(&c.snapshot()));
    }

    /// What shows instead of the local player, if anything
    pub fn shown(&self, local: &PlayerState) -> Option<&ElsewhereNow> {
        self.now.as_ref().filter(|_| !local_active(local))
    }
}

/// The active device's playback, unless that device is Markify's own
pub fn shown(s: &markify_core::connect::Snapshot) -> Option<ElsewhereNow> {
    let now = view::now(s)?;
    if now.device.name == OWN_DEVICE {
        return None;
    }
    // Another device's queue isn't Markify's to show yet
    let mut state = now.state;
    state.upcoming.clear();
    (state.manual, state.editable, state.autoplay) = (0, 0, 0);
    Some(ElsewhereNow { device: now.device.name, kind: now.device.kind, state })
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

    /// The controller heard something
    pub fn elsewhere_changed(&mut self, cx: &mut Context<Self>) {
        self.elsewhere.refresh();
        cx.notify();
    }
}

/// Markify is playing (or starting) a song: it's the active device
pub fn local_active(local: &PlayerState) -> bool {
    local.track.is_some() && (local.playing || local.loading)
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

/// `MARKIFY_REMOTE_FIXTURE=playing|paused|none` (fixture runs only): a
/// pretend Spotify (`connect::fake`) where a phone called "Pixel 9" plays
/// `album`'s third song, 37% in, or nothing plays anywhere. The controller
/// watches it as it would watch Spotify; nothing leaves the process.
pub fn fixture_connect(
    mode: &str,
    album: &markify_core::model::Album,
    resolve: markify_core::connect::Resolve,
) -> Option<Connect> {
    use markify_core::connect::fake::{FakeSpotify, PHONE_ID};
    use markify_core::connect::{link, Options};
    let playing = match mode {
        "playing" => true,
        "paused" | "none" => false,
        _ => return None,
    };
    let fake = FakeSpotify::new();
    for t in &album.tracks {
        fake.set_duration(&t.uri, t.duration_ms as i64);
    }
    fake.add_context(&album.uri, album.tracks.iter().map(|t| t.uri.clone()).collect());
    // The pretend server's clock stands still, so the shown position does too
    fake.freeze_clock(1_765_000_000_000);
    if mode != "none" {
        let t = album.tracks.get(2)?;
        fake.play_on(PHONE_ID, &album.uri, 2, (t.duration_ms * 37 / 100) as i64, playing);
    }
    let c = Connect::start(std::sync::Arc::new(fake), Options { device_id: link::observer_id(), resolve: Some(resolve) });
    // Registered and the song looked up before the first frame, so
    // screenshots don't race the controller
    c.wait_for(std::time::Duration::from_secs(5), |s| s.online && (mode == "none" || shown(s).is_some()));
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use markify_core::connect::fake::{FakeSpotify, PHONE_ID, SOLOIST_ID};
    use markify_core::connect::{link, Options, Resolve, Snapshot};
    use markify_core::fixture::Fixture;
    use markify_core::model::{Album, Track};
    use markify_core::queue::Repeat;
    use std::sync::Arc;
    use std::time::Duration;

    fn resolver(tracks: Vec<Track>) -> Resolve {
        Arc::new(move |uris: &[String]| tracks.iter().filter(|t| uris.contains(&t.uri)).cloned().collect())
    }

    fn album() -> Album {
        Fixture::generate(1).albums.into_iter().find(|a| a.tracks.len() >= 4).expect("an album")
    }

    fn setup() -> (FakeSpotify, Album, Connect) {
        let a = album();
        let fake = FakeSpotify::new();
        fake.add_context(&a.uri, a.tracks.iter().map(|t| t.uri.clone()).collect());
        fake.freeze_clock(1_000_000);
        let c = Connect::start(Arc::new(fake.clone()), Options { device_id: link::observer_id(), resolve: Some(resolver(a.tracks.clone())) });
        c.wait_for(Duration::from_secs(5), |s| s.online).unwrap();
        (fake, a, c)
    }

    fn wait(c: &Connect, what: impl Fn(&Snapshot) -> bool) -> Snapshot {
        c.wait_for(Duration::from_secs(5), what).expect("timed out")
    }

    #[test]
    fn the_phone_shows_while_markify_is_idle_or_paused() {
        let (fake, a, c) = setup();
        fake.play_on(PHONE_ID, &a.uri, 1, 30_000, true);
        let s = wait(&c, |s| shown(s).is_some());
        let e = shown(&s).unwrap();
        assert_eq!((e.device.as_str(), e.kind), ("Pixel 9", DeviceKind::Phone));
        assert_eq!(e.state.track.as_ref().unwrap(), &a.tracks[1]);
        assert_eq!(e.state.context_uri.as_deref(), Some(a.uri.as_str()));
        assert_eq!(e.state.repeat, Repeat::Off);
        assert!(e.state.playing);
        assert!(e.state.upcoming.is_empty());
        let mut el = Elsewhere::new(Some(c.clone()));
        el.refresh();
        assert!(el.shown(&PlayerState::default()).is_some());
        // Playing here wins
        let mut local = PlayerState::default();
        (local.track, local.playing) = (Some(a.tracks[0].clone()), true);
        assert!(el.shown(&local).is_none());
        local.playing = false;
        assert!(el.shown(&local).is_some(), "paused here: the phone is what plays");
        c.shutdown();
    }

    #[test]
    fn markifys_own_device_never_shows() {
        let (fake, a, c) = setup();
        fake.play_on(SOLOIST_ID, &a.uri, 0, 0, true);
        let s = wait(&c, |s| s.cluster.as_ref().is_some_and(|c| c.active().is_some()) && !s.tracks.is_empty());
        assert!(shown(&s).is_none());
        c.shutdown();
    }

    #[test]
    fn nothing_playing_anywhere_clears_it() {
        let (fake, a, c) = setup();
        fake.play_on(PHONE_ID, &a.uri, 0, 0, true);
        wait(&c, |s| shown(s).is_some());
        fake.stop_everything();
        let s = wait(&c, |s| shown(s).is_none());
        assert!(s.cluster.unwrap().playback.is_some(), "Spotify still remembers the last song");
        c.shutdown();
    }

    #[test]
    fn the_fixture_plays_the_third_song_on_the_phone() {
        let a = album();
        let resolve = resolver(a.tracks.clone());
        let c = fixture_connect("paused", &a, resolve.clone()).unwrap();
        let e = shown(&c.snapshot()).expect("ready before the first frame");
        assert_eq!(e.state.track.as_ref().unwrap(), &a.tracks[2]);
        assert_eq!((e.state.playing, e.state.position_ms()), (false, (a.tracks[2].duration_ms * 37 / 100) as u32));
        c.shutdown();
        let none = fixture_connect("none", &a, resolve.clone()).unwrap();
        assert!(shown(&none.snapshot()).is_none());
        none.shutdown();
        assert!(fixture_connect("bogus", &a, resolve).is_none());
    }
}
