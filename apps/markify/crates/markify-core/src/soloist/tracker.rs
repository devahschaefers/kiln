//! Turns Markify's player calls into Soloist commands and what Soloist
//! reports into the player's events, one track at a time. No I/O: every
//! method gets the time and returns the events and commands, so it's
//! tested offline.
//!
//! The app drives playback through Spotify Connect ([`crate::connect`]);
//! this is what [`super::backend::SoloistBackend`] (the CLI's one-track
//! hand checks) and [`super::speaker::Speaker`] (sign-in and volume only)
//! sit on.
//!
//! * `load` plays the track's URI (and seeks if it starts later). Loaded
//!   paused, Soloist isn't told until Play (it would make a moment of sound).
//! * What Soloist says about that track becomes Playing, Paused and
//!   Position. Going idle near the end, or on to another track near the end,
//!   is the end of it. Anything else Soloist plays isn't reported.
//! * Until Soloist has said whether it's signed in, a load is held, not
//!   refused; it starts once Soloist says it is. A Soloist that has just
//!   started says "signed out" while it restores its saved session (about
//!   half a second), so "signed out" only counts once it has lasted
//!   [`SIGN_IN_GRACE_MS`]; Soloist's "requires authentication" errors from
//!   before then aren't the owner's business either.
//! * Silent: the volume is held at 0, and put back when something else
//!   turns it up.

use super::protocol::{Cmd, Entity, Event, Position, Status};
use super::SpeakerName;
use crate::player::BackendEvent;

/// A track change this close to the end counts as the track ending
pub const END_SLACK: u32 = 3_000;

/// How long a freshly started Soloist may say it's signed out before
/// Markify believes it (it restores its saved session in about 0.5 s)
pub const SIGN_IN_GRACE_MS: f64 = 10_000.;

/// What to tell the owner while Soloist, called `speaker_name`, is signed out
pub fn not_paired(speaker_name: &SpeakerName) -> String {
    format!("Soloist isn't signed in yet: in the Spotify app, open the device picker and choose \"{speaker_name}\" (run `markify-cli playback setup`)")
}

/// Paired, but Soloist's sign-in failed (often: the network was down when it
/// started). Markify restarts it, so nothing needs doing in a Spotify app.
pub const LOGIN_FAILED: &str = "Spotify didn't sign Markify's player in, so nothing played. Markify keeps trying";

/// The track Markify wants Soloist to play
#[derive(Clone, Debug, PartialEq)]
struct Want {
    uri: String,
    duration_ms: u32,
    play: bool,
    /// Loaded paused: Soloist hasn't been told yet
    deferred: bool,
    /// Where to start once Soloist has the track
    start_ms: u32,
}

#[derive(Debug, Default)]
pub struct Tracker {
    speaker_name: SpeakerName,
    /// Soloist has answered whether it's signed in, on this connection
    auth_known: bool,
    logged_in: bool,
    /// When Soloist first said it was signed out, on this connection
    signed_out_since: Option<f64>,
    /// [`SIGN_IN_GRACE_MS`] unless set (tests use a short one)
    grace_ms: Option<f64>,
    /// Silent: put Soloist's volume back to 0 whatever changes it
    hold_volume: bool,
    /// 0-100, as last set or reported
    volume: Option<u8>,
    /// The last device id Soloist's events carried (log only)
    device_id: Option<String>,
    /// Soloist says it's the account's active device (`is_active`)
    active: Option<bool>,
    status: Status,
    /// Soloist has said what it holds (a `playback_state`), on this
    /// connection
    state_known: bool,
    item: Option<String>,
    item_duration: Option<u32>,
    anchor: Option<Position>,
    want: Option<Want>,
    /// We told Soloist to start `want` and wait for it to say so
    switching: bool,
    /// A start waits for Soloist to say it's signed in
    held: bool,
}

pub type Out = (Vec<BackendEvent>, Vec<Cmd>);

impl Tracker {
    pub fn new() -> Tracker {
        Tracker::default()
    }

    /// How long "signed out" may last before it counts ([`SIGN_IN_GRACE_MS`])
    pub fn set_sign_in_grace(&mut self, ms: f64) {
        self.grace_ms = Some(ms);
    }

    /// What Spotify's device list calls Soloist, for what the owner is told
    pub fn set_speaker_name(&mut self, name: SpeakerName) {
        self.speaker_name = name;
    }

    fn not_paired_error(&self) -> BackendEvent {
        BackendEvent::Error(not_paired(&self.speaker_name))
    }

    fn grace(&self) -> f64 {
        self.grace_ms.unwrap_or(SIGN_IN_GRACE_MS)
    }

    /// Hold Soloist's volume at 0 (silent runs)
    pub fn hold_volume_at_zero(&mut self) {
        self.hold_volume = true;
        self.volume = Some(0);
    }

    pub fn logged_in(&self) -> bool {
        self.logged_in
    }

    /// Signed in or not, once Soloist has said so (signed out counts after
    /// the grace)
    pub fn signed_in(&self) -> Option<bool> {
        (self.logged_in || self.auth_known).then_some(self.logged_in)
    }

    /// 0-100, as last set or reported
    pub fn volume(&self) -> Option<u8> {
        self.volume
    }

    /// The last device id Soloist's events carried. Only for the log: it
    /// may name another device (`device_changed`), so Markify's own id comes
    /// from the ready line alone (`speaker::own_id`).
    pub fn device_id(&self) -> Option<&str> {
        self.device_id.as_deref()
    }

    /// Soloist says it's the account's active device; None until it says
    pub fn active(&self) -> Option<bool> {
        self.active
    }

    /// Soloist says it plays, or is about to
    pub fn playing(&self) -> bool {
        matches!(self.status, Status::Playing | Status::Buffering)
    }

    /// What Soloist holds, once it has said on this connection: the item
    /// it has loaded, or None when it's idle (a Soloist that just started)
    pub fn holds(&self) -> Option<Option<&str>> {
        self.state_known.then(|| self.item.as_deref().filter(|_| self.status != Status::Idle))
    }

    /// The track Markify wants playing
    pub fn wanted(&self) -> Option<&str> {
        self.want.as_ref().map(|w| w.uri.as_str())
    }

    /// A load waits for Soloist to say it's signed in
    pub fn held(&self) -> bool {
        self.held && !self.logged_in
    }

    /// Soloist's position for its current item
    pub fn position(&self, now_ms: f64) -> Option<u32> {
        let p = self.anchor?.at(now_ms);
        Some(match self.item_duration {
            Some(d) if d > 0 => p.min(d),
            _ => p,
        })
    }

    /// Soloist is on the wanted track, and has been told to be
    fn on_ours(&self) -> bool {
        match (&self.want, &self.item) {
            (Some(w), Some(i)) => w.uri == *i && !w.deferred && !self.switching,
            _ => false,
        }
    }

    fn playing_wanted(&self) -> bool {
        self.want.as_ref().is_some_and(|w| w.play && !w.deferred)
    }

    /// A new connection: Soloist will send auth_state
    pub fn connected(&mut self) -> Vec<Cmd> {
        self.auth_known = false;
        self.signed_out_since = None;
        // A start lost with the old connection goes again
        if std::mem::take(&mut self.switching) && self.playing_wanted() {
            self.held = true;
        }
        // The volume goes once Soloist is signed in (before that it's refused)
        vec![Cmd::GetAuthState]
    }

    pub fn disconnected(&mut self, now_ms: f64) {
        // Pick up from here if the connection comes back
        if self.on_ours() {
            if let (Some(p), Some(w)) = (self.position(now_ms), self.want.as_mut()) {
                w.start_ms = p;
            }
        }
        self.auth_known = false;
        self.logged_in = false;
        self.active = None;
        self.signed_out_since = None;
        self.status = Status::Idle;
        self.state_known = false;
        self.item = None;
        self.item_duration = None;
        self.anchor = None;
    }

    pub fn load(&mut self, uri: &str, duration_ms: u32, play: bool, position_ms: u32) -> Out {
        let was_driving = self.want.as_ref().is_some_and(|w| !w.deferred);
        self.want = Some(Want { uri: uri.into(), duration_ms, play, deferred: !play, start_ms: position_ms });
        self.switching = false;
        self.held = false;
        if !play {
            // Don't leave it playing the track before
            let cmds =
                if was_driving && self.logged_in && self.status == Status::Playing { vec![Cmd::Pause] } else { vec![] };
            return (vec![BackendEvent::Paused { uri: uri.into(), position_ms }], cmds);
        }
        self.start()
    }

    /// Tell Soloist to play the wanted track from its start position
    fn start(&mut self) -> Out {
        let Some(w) = self.want.as_mut() else { return (vec![], vec![]) };
        w.deferred = false;
        let (uri, at) = (w.uri.clone(), w.start_ms);
        if !self.logged_in {
            // Start it once Soloist says it's signed in
            self.held = true;
            if self.auth_known {
                return (vec![self.not_paired_error()], vec![]);
            }
            return (vec![BackendEvent::Loading { uri }], vec![]);
        }
        self.held = false;
        self.switching = true;
        let mut cmds = vec![Cmd::Play { uri: Some(uri.clone()) }];
        if at > 0 {
            cmds.push(Cmd::Seek { position_ms: at });
        }
        (vec![BackendEvent::Loading { uri }], cmds)
    }

    pub fn play(&mut self) -> Out {
        let Some(w) = self.want.as_mut() else { return (vec![], vec![]) };
        w.play = true;
        let has_it = self.item.as_deref() == Some(w.uri.as_str()) && self.status != Status::Idle;
        if w.deferred || !self.logged_in || !has_it && !self.switching {
            // Not started yet, or Soloist lost it: start it where it was
            return self.start();
        }
        (vec![], vec![Cmd::Play { uri: None }])
    }

    pub fn pause(&mut self) -> Out {
        let Some(w) = self.want.as_mut() else { return (vec![], vec![]) };
        w.play = false;
        self.held = false;
        if w.deferred || !self.logged_in {
            return (vec![], vec![]);
        }
        (vec![], vec![Cmd::Pause])
    }

    pub fn seek(&mut self, position_ms: u32) -> Out {
        let Some(w) = self.want.as_mut() else { return (vec![], vec![]) };
        if w.deferred || !self.logged_in {
            w.start_ms = position_ms;
            if w.deferred {
                return (vec![BackendEvent::Paused { uri: w.uri.clone(), position_ms }], vec![]);
            }
            return (vec![], vec![]);
        }
        (vec![], vec![Cmd::Seek { position_ms }])
    }

    pub fn stop(&mut self) -> Vec<Cmd> {
        let driving = self.on_ours() || self.switching;
        self.want = None;
        self.switching = false;
        self.held = false;
        if driving && self.logged_in && self.status == Status::Playing {
            vec![Cmd::Pause]
        } else {
            vec![]
        }
    }

    pub fn set_volume(&mut self, volume: f32) -> Vec<Cmd> {
        let v = if self.hold_volume { 0 } else { (volume.clamp(0., 1.) * 100.).round() as u8 };
        self.volume = Some(v);
        if self.logged_in {
            vec![Cmd::SetVolume { volume: v }]
        } else {
            vec![]
        }
    }

    /// Called every few hundred ms: "signed out" past the grace counts
    pub fn tick(&mut self, now_ms: f64) -> Vec<BackendEvent> {
        let expired = !self.logged_in
            && !self.auth_known
            && self.signed_out_since.is_some_and(|since| now_ms - since >= self.grace());
        if !expired {
            return vec![];
        }
        // A held start stays held: signing in later still starts it
        self.auth_known = true;
        if self.playing_wanted() {
            vec![self.not_paired_error()]
        } else {
            vec![]
        }
    }

    /// Close enough to the end of Soloist's current item that a change
    /// means it ended
    fn near_end(&self, now_ms: f64) -> bool {
        let duration = self.item_duration.or_else(|| self.want.as_ref().map(|w| w.duration_ms));
        match (self.position(now_ms), duration) {
            (Some(p), Some(d)) => d > 0 && p + END_SLACK >= d,
            _ => false,
        }
    }

    fn set_item(&mut self, item: Option<Entity>) {
        match item {
            Some(e) if !e.uri.is_empty() => {
                self.item_duration = e.duration_ms().map(|d| d as u32);
                self.item = Some(e.uri);
            }
            _ => {
                self.item = None;
                self.item_duration = None;
            }
        }
    }

    /// Our start took effect once Soloist is on the track
    fn arrived(&mut self) {
        if self.switching && self.item.is_some() && self.item.as_deref() == self.wanted() {
            self.switching = false;
        }
    }

    /// Report the wanted track's state as Markify's events
    fn report_status(&self, now_ms: f64, out: &mut Out) {
        let Some(w) = self.want.as_ref().filter(|_| self.on_ours()) else { return };
        let (uri, position_ms) = (w.uri.clone(), self.position(now_ms).unwrap_or(0));
        match self.status {
            Status::Playing => out.0.push(BackendEvent::Playing { uri, position_ms }),
            Status::Paused => out.0.push(BackendEvent::Paused { uri, position_ms }),
            Status::Buffering => out.0.push(BackendEvent::Loading { uri }),
            Status::Idle | Status::Unknown => {}
        }
    }

    /// Soloist stopped playing the wanted track before its end: paused
    /// there until Play (which starts it again if Soloist lost it)
    fn stopped(&mut self, position_ms: u32, out: &mut Out) {
        if let Some(w) = self.want.as_mut() {
            w.play = false;
            out.0.push(BackendEvent::Paused { uri: w.uri.clone(), position_ms });
        }
    }

    fn note_device_id(&mut self, id: Option<String>) {
        if let Some(id) = id.filter(|i| !i.is_empty()) {
            self.device_id = Some(id);
        }
    }

    pub fn event(&mut self, event: Event, now_ms: f64) -> Out {
        let mut out: Out = (vec![], vec![]);
        match event {
            Event::AuthState { logged_in, device_id, is_active, .. } => {
                self.note_device_id(device_id);
                self.active = Some(is_active);
                let was = self.logged_in;
                if !logged_in && !was && !self.auth_known {
                    // Perhaps still restoring its session: believe it once
                    // it has said so for the grace period (see `tick`)
                    let since = *self.signed_out_since.get_or_insert(now_ms);
                    if now_ms - since < self.grace() {
                        return out;
                    }
                }
                self.auth_known = true;
                self.logged_in = logged_in;
                if logged_in {
                    self.signed_out_since = None;
                }
                if logged_in && !was {
                    // The volume first, then the state
                    if let Some(v) = self.volume {
                        out.1.push(Cmd::SetVolume { volume: v });
                    }
                    out.1.push(Cmd::GetState);
                    if std::mem::take(&mut self.held) && self.playing_wanted() {
                        let (e, c) = self.start();
                        out.0.extend(e);
                        out.1.extend(c);
                    }
                } else if !logged_in && self.playing_wanted() {
                    out.0.push(self.not_paired_error());
                }
            }
            Event::PlaybackState { status, item, position, volume, is_active, .. } => {
                self.active = Some(is_active);
                self.status = status;
                self.state_known = true;
                self.anchor = position;
                self.set_item(item);
                self.arrived();
                if let Some(v) = volume.filter(|_| !self.hold_volume) {
                    self.volume = Some(v.clamp(0., 100.).round() as u8);
                }
                let lost = self.playing_wanted() && !self.switching && !self.held && !self.on_ours();
                if lost || self.on_ours() && status == Status::Idle {
                    // Soloist doesn't have it any more (it restarted)
                    let at = self.want.as_ref().map_or(0, |w| w.start_ms);
                    self.stopped(at, &mut out);
                } else {
                    self.report_status(now_ms, &mut out);
                }
            }
            Event::TrackChanged { item } => {
                let ended = self.on_ours() && self.near_end(now_ms);
                self.set_item(item);
                self.anchor = Some(Position {
                    position_ms: 0.,
                    timestamp_ms: now_ms,
                    speed: if self.status == Status::Playing { 1. } else { 0. },
                });
                if ended {
                    // On to something else (or the same again) at the end
                    if let Some(w) = self.want.take() {
                        out.0.push(BackendEvent::EndOfTrack { uri: w.uri });
                    }
                } else {
                    self.arrived();
                }
            }
            Event::PlaybackChanged { status } => {
                let ended = self.on_ours() && self.near_end(now_ms);
                self.status = status;
                if let Some(a) = self.anchor.as_mut() {
                    // Hold the position until the next sync
                    let p = a.at(now_ms) as f64;
                    *a = Position {
                        position_ms: p,
                        timestamp_ms: now_ms,
                        speed: if status == Status::Playing { 1. } else { 0. },
                    };
                }
                if status == Status::Idle && self.on_ours() {
                    if ended {
                        if let Some(w) = self.want.take() {
                            out.0.push(BackendEvent::EndOfTrack { uri: w.uri });
                        }
                    } else {
                        self.stopped(self.position(now_ms).unwrap_or(0), &mut out);
                    }
                } else {
                    self.report_status(now_ms, &mut out);
                }
            }
            Event::PositionSync { position } => {
                self.anchor = Some(position);
                if let Some(w) = self.want.as_ref().filter(|_| self.on_ours()) {
                    let uri = w.uri.clone();
                    out.0.push(BackendEvent::Position { uri, position_ms: self.position(now_ms).unwrap_or(0) });
                }
            }
            Event::VolumeChanged { volume } => {
                if self.hold_volume {
                    if volume > 0. && self.logged_in {
                        // Something else turned it up (the Spotify app): silent means silent
                        out.1.push(Cmd::SetVolume { volume: 0 });
                    }
                } else {
                    self.volume = Some(volume.clamp(0., 100.).round() as u8);
                }
            }
            Event::DeviceChanged { device_id, is_active, .. } => {
                self.active = Some(is_active);
                self.note_device_id(device_id);
            }
            Event::Error { message } if !self.logged_in && message.contains("requires authentication") => {
                // A command that went before the sign-in finished; what the
                // owner needs to know about signing in comes from auth_state
                log::debug!("[soloist] before sign-in: {message}");
            }
            Event::Error { message } => {
                self.switching = false;
                out.0.push(BackendEvent::Error(format!("Soloist: {message}")));
            }
            Event::ContextChanged { .. }
            | Event::OptionsChanged { .. }
            | Event::QueueChanged { .. }
            | Event::CommandResult { .. }
            | Event::Unknown => {}
        }
        out
    }
}

/// Unix epoch milliseconds (Soloist's clock)
pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.).unwrap_or(0.)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::soloist::protocol::{Decorations, PlaybackInfo};

    fn entity(uri: &str, ms: u64) -> Entity {
        Entity {
            uri: uri.into(),
            entity_type: "track".into(),
            decorations: Decorations { identity: None, playback: Some(PlaybackInfo { duration_ms: Some(ms) }) },
        }
    }

    fn auth(logged_in: bool) -> Event {
        Event::AuthState { logged_in, is_active: false, device_name: String::new(), device_id: None }
    }

    fn state(status: Status, item: Option<(&str, u64)>, at_ms: f64) -> Event {
        Event::PlaybackState {
            status,
            item: item.map(|(u, ms)| entity(u, ms)),
            context: None,
            position: item.map(|_| Position { position_ms: at_ms, timestamp_ms: 0., speed: 0. }),
            volume: Some(40.),
            is_active: true,
            options: None,
        }
    }

    fn logged_in() -> Tracker {
        let mut t = Tracker::new();
        t.event(auth(true), 0.);
        t
    }

    /// Soloist switches to `uri` and plays it from 0 at `at`
    fn soloist_plays(t: &mut Tracker, uri: &str, ms: u64, at: f64) -> Vec<BackendEvent> {
        let mut ev = t.event(Event::TrackChanged { item: Some(entity(uri, ms)) }, at).0;
        ev.extend(t.event(Event::PlaybackChanged { status: Status::Playing }, at).0);
        ev.extend(
            t.event(Event::PositionSync { position: Position { position_ms: 0., timestamp_ms: at, speed: 1. } }, at).0,
        );
        ev
    }

    fn play(uri: &str) -> Vec<Cmd> {
        vec![Cmd::Play { uri: Some(uri.into()) }]
    }

    const A: &str = "spotify:track:a";
    const B: &str = "spotify:track:b";
    const X: &str = "spotify:track:x";

    /// What Soloist holds: unknown until it says, after each (re)connect;
    /// nothing when it's idle (a Soloist that just started)
    #[test]
    fn says_what_soloist_holds() {
        let mut t = logged_in();
        assert_eq!(t.holds(), None, "not said yet");
        t.event(state(Status::Idle, None, 0.), 0.);
        assert_eq!(t.holds(), Some(None), "a fresh Soloist holds nothing");
        t.event(state(Status::Paused, Some((A, 200_000)), 5_000.), 0.);
        assert_eq!(t.holds(), Some(Some(A)));
        assert!(!t.playing());
        for status in [Status::Buffering, Status::Playing] {
            t.event(Event::PlaybackChanged { status }, 5.);
            assert!(t.playing(), "{status:?}");
        }
        t.disconnected(10.);
        assert_eq!(t.holds(), None, "a new connection says again");
        assert!(!t.playing());
    }

    #[test]
    fn plays_a_track_and_reports_it() {
        let mut t = logged_in();
        let (ev, cmds) = t.load(A, 200_000, true, 0);
        assert_eq!(ev, vec![BackendEvent::Loading { uri: A.into() }]);
        assert_eq!(cmds, play(A));
        let ev = soloist_plays(&mut t, A, 200_000, 1000.);
        assert!(ev.contains(&BackendEvent::Playing { uri: A.into(), position_ms: 0 }), "{ev:?}");
        assert!(ev.contains(&BackendEvent::Position { uri: A.into(), position_ms: 0 }));
        // Position runs on from the anchor
        assert_eq!(t.position(4000.), Some(3000));
        let (_, cmds) = t.pause();
        assert_eq!(cmds, vec![Cmd::Pause]);
        let ev = t.event(Event::PlaybackChanged { status: Status::Paused }, 5000.).0;
        assert_eq!(ev, vec![BackendEvent::Paused { uri: A.into(), position_ms: 4000 }]);
        assert_eq!(t.position(9000.), Some(4000), "paused time stands still");
        assert_eq!(t.play().1, vec![Cmd::Play { uri: None }], "resume is a plain play");
        assert_eq!(t.seek(60_000).1, vec![Cmd::Seek { position_ms: 60_000 }]);
        assert_eq!(t.set_volume(0.5), vec![Cmd::SetVolume { volume: 50 }]);
        assert_eq!(t.load(B, 10_000, true, 1_000).1, [play(B), vec![Cmd::Seek { position_ms: 1_000 }]].concat());
    }

    #[test]
    fn idle_at_the_end_is_the_end() {
        let mut t = logged_in();
        t.load(A, 10_000, true, 0);
        soloist_plays(&mut t, A, 10_000, 0.);
        let ev = t.event(Event::PlaybackChanged { status: Status::Idle }, 9_900.).0;
        assert_eq!(ev, vec![BackendEvent::EndOfTrack { uri: A.into() }]);
        assert!(t.stop().is_empty(), "nothing playing: nothing to pause");
    }

    #[test]
    fn a_new_track_near_the_end_is_the_end() {
        let mut t = logged_in();
        t.load(A, 10_000, true, 0);
        soloist_plays(&mut t, A, 10_000, 0.);
        assert_eq!(soloist_plays(&mut t, X, 10_000, 9_000.), vec![BackendEvent::EndOfTrack { uri: A.into() }]);
        // What Soloist plays next isn't Markify's
        assert!(t.event(Event::PlaybackChanged { status: Status::Paused }, 9_500.).0.is_empty());
    }

    #[test]
    fn another_track_mid_way_is_not_reported() {
        let mut t = logged_in();
        t.load(A, 200_000, true, 0);
        soloist_plays(&mut t, A, 200_000, 0.);
        assert!(soloist_plays(&mut t, X, 100_000, 30_000.).is_empty());
        assert!(t.stop().is_empty(), "not Markify's to pause");
    }

    #[test]
    fn paused_loads_wait_for_play() {
        let mut t = logged_in();
        let (ev, cmds) = t.load(A, 10_000, false, 3000);
        assert_eq!(ev, vec![BackendEvent::Paused { uri: A.into(), position_ms: 3000 }]);
        assert!(cmds.is_empty(), "Soloist isn't touched");
        assert!(t.pause().1.is_empty());
        assert_eq!(t.seek(4000).0, vec![BackendEvent::Paused { uri: A.into(), position_ms: 4000 }]);
        assert_eq!(t.play().1, [play(A), vec![Cmd::Seek { position_ms: 4000 }]].concat());
    }

    #[test]
    fn a_load_waits_for_the_sign_in_then_starts() {
        let mut t = Tracker::new();
        t.connected();
        t.set_volume(0.);
        t.event(auth(false), 0.);
        // Soloist restoring its session: the load waits, with no error
        let (ev, cmds) = t.load(A, 10_000, true, 0);
        assert_eq!(ev, vec![BackendEvent::Loading { uri: A.into() }]);
        assert!(cmds.is_empty() && t.held());
        assert!(t.tick(400.).is_empty());
        assert_eq!(t.signed_in(), None, "not believed within the grace");
        let (ev, cmds) = t.event(Event::Error { message: "command requires authentication".into() }, 420.);
        assert!(ev.is_empty() && cmds.is_empty(), "{ev:?}");
        let (_, cmds) = t.event(auth(true), 450.);
        assert_eq!(cmds, [vec![Cmd::SetVolume { volume: 0 }, Cmd::GetState], play(A)].concat());
        assert_eq!(t.signed_in(), Some(true));
    }

    #[test]
    fn signed_out_past_the_grace_period_is_reported() {
        let mut t = Tracker::new();
        t.connected();
        t.event(auth(false), 1_000.);
        assert_eq!(t.load(A, 10_000, true, 0).0, vec![BackendEvent::Loading { uri: A.into() }]);
        assert!(t.tick(1_000. + SIGN_IN_GRACE_MS - 1.).is_empty());
        t.set_speaker_name(SpeakerName::new("Den").unwrap());
        let not_paired = vec![BackendEvent::Error(not_paired(&SpeakerName::new("Den").unwrap()))];
        assert_eq!(t.tick(1_000. + SIGN_IN_GRACE_MS), not_paired);
        assert_eq!(t.signed_in(), Some(false));
        // Said once; a later play says it again straight away
        assert!(t.tick(1_000. + SIGN_IN_GRACE_MS + 200.).is_empty());
        assert_eq!(t.play().0, not_paired);
        // Signing in later still starts it
        let (_, cmds) = t.event(auth(true), 20_000.);
        assert_eq!(cmds, [vec![Cmd::GetState], play(A)].concat());
    }

    #[test]
    fn reconnect_carries_on_or_waits_for_play() {
        let mut t = logged_in();
        t.load(A, 100_000, true, 0);
        soloist_plays(&mut t, A, 100_000, 0.);
        t.disconnected(0.);
        assert_eq!(t.connected(), vec![Cmd::GetAuthState]);
        t.event(auth(true), 0.);
        // Still on it: carry on, nothing sent
        let (ev, cmds) = t.event(state(Status::Playing, Some((A, 100_000)), 5_000.), 0.);
        assert_eq!(ev, vec![BackendEvent::Playing { uri: A.into(), position_ms: 5_000 }]);
        assert!(cmds.is_empty());
        // Lost it (Soloist restarted): paused where it was, until Play
        t.disconnected(0.);
        t.connected();
        t.event(auth(true), 0.);
        let (ev, cmds) = t.event(state(Status::Idle, None, 0.), 0.);
        assert_eq!(ev, vec![BackendEvent::Paused { uri: A.into(), position_ms: 5_000 }]);
        assert!(cmds.is_empty());
        assert_eq!(t.play().1, [play(A), vec![Cmd::Seek { position_ms: 5_000 }]].concat());
    }

    #[test]
    fn errors_pass_through() {
        let mut t = logged_in();
        let ev = t.event(Event::Error { message: "command requires authentication".into() }, 0.).0;
        assert_eq!(ev, vec![BackendEvent::Error("Soloist: command requires authentication".into())]);
    }

    #[test]
    fn silent_holds_the_volume_at_zero() {
        let mut t = Tracker::new();
        t.hold_volume_at_zero();
        assert!(t.set_volume(0.8).is_empty(), "not signed in yet");
        assert_eq!(t.event(auth(true), 0.).1[0], Cmd::SetVolume { volume: 0 }, "the volume goes first");
        assert_eq!(t.set_volume(0.8), vec![Cmd::SetVolume { volume: 0 }]);
        assert_eq!(t.event(Event::VolumeChanged { volume: 60. }, 0.).1, vec![Cmd::SetVolume { volume: 0 }]);
        assert_eq!(t.volume(), Some(0));
        // Audible: an outside change is noted, not fought
        let mut t = logged_in();
        assert!(t.event(Event::VolumeChanged { volume: 60. }, 0.).1.is_empty());
        assert_eq!(t.volume(), Some(60));
    }

    #[test]
    fn a_device_id_in_the_events_is_kept() {
        let mut t = Tracker::new();
        assert_eq!(t.device_id(), None);
        let id = Some("d1".to_string());
        t.event(
            Event::AuthState { logged_in: true, is_active: false, device_name: "Markify".into(), device_id: id },
            0.,
        );
        assert_eq!(t.device_id(), Some("d1"));
        t.event(auth(true), 0.);
        assert_eq!(t.device_id(), Some("d1"), "an event without one doesn't clear it");
    }
}
