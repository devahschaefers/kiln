//! Turns what Soloist reports into what Markify's player understands, and
//! Markify's player calls into Soloist commands. No I/O: every method gets
//! the time and returns the events and commands, so it's tested offline.
//!
//! Markify owns the queue. Soloist plays one track at a time:
//!
//! * `load` plays the track's URI (or `skip_next` when Soloist's own queue
//!   already has it next, which consumes that entry).
//! * Near the end ([`PRELOAD_BEFORE`]) the tracker asks Markify for the next
//!   track (`EndingSoon`); Markify answers with `preload`, which adds it to
//!   Soloist's queue, so Soloist moves on gaplessly.
//! * When Soloist moves on by itself (our preload, autoplay, a stale queue
//!   entry) at the end of a track, Markify hears `EndOfTrack` and loads
//!   what it wants next; that's free when it's what Soloist is already
//!   playing.
//! * When the track changes mid-way, someone else is controlling Soloist
//!   (a phone): Markify stops driving it and says so, rather than fight.
//!
//! Soloist's queue can only be appended to, so a preloaded track that
//! Markify no longer wants (the queue was edited in the last seconds of a
//! track) plays for a moment before Markify replaces it. The tracker only
//! preloads when Soloist's queue has no hand-queued entries ahead, and as
//! late as gapless allows, to keep that rare.

use super::protocol::{Cmd, Entity, Event, Position, QueueEntry, Status};
use crate::player::BackendEvent;

/// Ask for the next track this long before the end
pub const PRELOAD_BEFORE: u32 = 8_000;
/// A track change this close to the end counts as the track ending
pub const END_SLACK: u32 = 3_000;

pub const NOT_PAIRED: &str = "Soloist isn't signed in yet: in the Spotify app, open the device picker and choose \"Markify\" (run `markify-cli playback setup`)";
pub const TAKEN_OVER: &str =
    "Soloist is playing something else (changed from another Spotify app); Markify stopped driving it";
pub const MOVED_AWAY: &str = "Playback moved to another Spotify device";

/// The track Markify wants Soloist to play
#[derive(Clone, Debug, PartialEq)]
struct Want {
    uri: String,
    duration_ms: u32,
    play: bool,
    /// Loaded paused: Soloist hasn't been told yet (it would play a moment)
    deferred: bool,
    /// Where to start once Soloist has the track
    start_ms: u32,
}

#[derive(Debug, Default)]
pub struct Tracker {
    logged_in: bool,
    active: bool,
    status: Status,
    item: Option<String>,
    item_duration: Option<u32>,
    anchor: Option<Position>,
    upcoming: Vec<QueueEntry>,
    want: Option<Want>,
    /// What we added to Soloist's queue for the next track
    preloaded: Option<String>,
    ending_sent: bool,
    /// We sent `play uri` and wait for Soloist to switch to it
    switching: bool,
    /// After a (re)connect: start the wanted track again once we know
    /// Soloist's state
    resume: bool,
    volume: Option<u8>,
}

pub type Out = (Vec<BackendEvent>, Vec<Cmd>);

impl Tracker {
    pub fn new() -> Tracker {
        Tracker::default()
    }

    pub fn logged_in(&self) -> bool {
        self.logged_in
    }

    pub fn active(&self) -> bool {
        self.active
    }

    pub fn status(&self) -> Status {
        self.status
    }

    /// The track Markify wants playing
    pub fn wanted(&self) -> Option<&str> {
        self.want.as_ref().map(|w| w.uri.as_str())
    }

    /// What Soloist is playing now
    pub fn item(&self) -> Option<&str> {
        self.item.as_deref()
    }

    /// Soloist's position for its current item
    pub fn position(&self, now_ms: f64) -> Option<u32> {
        let p = self.anchor?.at(now_ms);
        Some(match self.item_duration {
            Some(d) if d > 0 => p.min(d),
            _ => p,
        })
    }

    fn wanted_is_current(&self) -> bool {
        matches!((&self.want, &self.item), (Some(w), Some(i)) if w.uri == *i)
    }

    /// A new connection: Soloist will send auth_state (and playback_state)
    pub fn connected(&mut self) -> Vec<Cmd> {
        self.resume = self.want.as_ref().is_some_and(|w| w.play && !w.deferred);
        self.switching = false;
        let mut cmds = vec![Cmd::GetAuthState];
        if let Some(v) = self.volume {
            cmds.push(Cmd::SetVolume { volume: v });
        }
        cmds
    }

    pub fn disconnected(&mut self) {
        self.logged_in = false;
        self.status = Status::Idle;
        self.anchor = None;
        self.upcoming.clear();
        self.preloaded = None;
    }

    pub fn load(&mut self, uri: &str, duration_ms: u32, play: bool, position_ms: u32, now_ms: f64) -> Out {
        self.ending_sent = false;
        let already = self.item.as_deref() == Some(uri) && (self.preloaded.as_deref() == Some(uri) || !self.switching);
        let was_preloaded = self.preloaded.as_deref() == Some(uri);
        self.preloaded = None;
        self.want = Some(Want { uri: uri.into(), duration_ms, play, deferred: !play, start_ms: position_ms });
        if !play {
            // Don't touch Soloist until Play: starting it would make sound
            self.switching = false;
            return (vec![BackendEvent::Paused { uri: uri.into(), position_ms }], vec![]);
        }
        if !self.logged_in {
            return (vec![BackendEvent::Error(NOT_PAIRED.into())], vec![]);
        }
        let mut cmds = Vec::new();
        if already && (was_preloaded || position_ms == 0) {
            // Soloist moved on to it by itself (our preload): nothing to do
            if position_ms > 0 {
                cmds.push(Cmd::Seek { position_ms });
            }
            let events = match self.status {
                Status::Playing => {
                    vec![BackendEvent::Playing { uri: uri.into(), position_ms: self.position(now_ms).unwrap_or(0) }]
                }
                _ => vec![BackendEvent::Loading { uri: uri.into() }],
            };
            if self.status == Status::Paused {
                cmds.push(Cmd::Play { uri: None });
            }
            return (events, cmds);
        }
        let next_in_queue = self.upcoming.first().is_some_and(|e| e.source == "queue" && e.item.uri == uri);
        if next_in_queue && self.item.is_some() {
            cmds.push(Cmd::SkipNext);
        } else {
            cmds.push(Cmd::Play { uri: Some(uri.into()) });
        }
        if position_ms > 0 {
            cmds.push(Cmd::Seek { position_ms });
        }
        self.switching = true;
        (vec![BackendEvent::Loading { uri: uri.into() }], cmds)
    }

    /// Markify's next track: queue it in Soloist for a gapless change
    pub fn preload(&mut self, uri: &str) -> Vec<Cmd> {
        let hand_queued_ahead = self.upcoming.iter().any(|e| e.source == "queue");
        let ok = self.logged_in
            && self.wanted_is_current()
            && self.preloaded.is_none()
            && !hand_queued_ahead
            && uri.starts_with("spotify:track:");
        if !ok {
            return vec![];
        }
        self.preloaded = Some(uri.into());
        vec![Cmd::AddToQueue { uri: uri.into() }]
    }

    pub fn play(&mut self, now_ms: f64) -> Out {
        let Some(w) = self.want.as_mut() else { return (vec![], vec![]) };
        w.play = true;
        if w.deferred {
            w.deferred = false;
            let (uri, d, at) = (w.uri.clone(), w.duration_ms, w.start_ms);
            return self.load(&uri, d, true, at, now_ms);
        }
        if !self.logged_in {
            return (vec![BackendEvent::Error(NOT_PAIRED.into())], vec![]);
        }
        (vec![], vec![Cmd::Play { uri: None }])
    }

    pub fn pause(&mut self) -> Out {
        let Some(w) = self.want.as_mut() else { return (vec![], vec![]) };
        w.play = false;
        if w.deferred {
            return (vec![], vec![]);
        }
        (vec![], vec![Cmd::Pause])
    }

    pub fn seek(&mut self, position_ms: u32) -> Out {
        let Some(w) = self.want.as_mut() else { return (vec![], vec![]) };
        self.ending_sent = false;
        if w.deferred {
            w.start_ms = position_ms;
            return (vec![BackendEvent::Paused { uri: w.uri.clone(), position_ms }], vec![]);
        }
        (vec![], vec![Cmd::Seek { position_ms }])
    }

    pub fn stop(&mut self) -> Vec<Cmd> {
        let driving = self.want.as_ref().is_some_and(|w| !w.deferred) && self.wanted_is_current();
        self.want = None;
        self.switching = false;
        if driving && self.status == Status::Playing {
            vec![Cmd::Pause]
        } else {
            vec![]
        }
    }

    pub fn set_volume(&mut self, volume: f32) -> Vec<Cmd> {
        let v = (volume.clamp(0., 1.) * 100.).round() as u8;
        self.volume = Some(v);
        if self.logged_in {
            vec![Cmd::SetVolume { volume: v }]
        } else {
            vec![]
        }
    }

    /// Called every few hundred ms: the time to ask for the next track
    pub fn tick(&mut self, now_ms: f64) -> Vec<BackendEvent> {
        if self.ending_sent || self.status != Status::Playing || !self.wanted_is_current() {
            return vec![];
        }
        let w = self.want.as_ref().expect("checked");
        let duration = self.item_duration.unwrap_or(w.duration_ms);
        match self.position(now_ms) {
            Some(p) if duration > 0 && p + PRELOAD_BEFORE >= duration => {
                self.ending_sent = true;
                vec![BackendEvent::EndingSoon { uri: w.uri.clone() }]
            }
            _ => vec![],
        }
    }

    /// Close enough to the end of the wanted track that a change means it ended
    fn near_end(&self, now_ms: f64) -> bool {
        let Some(w) = &self.want else { return false };
        let duration =
            if self.wanted_is_current() { self.item_duration.unwrap_or(w.duration_ms) } else { w.duration_ms };
        match self.position(now_ms) {
            Some(p) => duration > 0 && p + END_SLACK >= duration,
            None => false,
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

    /// Soloist switched to `new` (after `set_item`): was it us, the end of
    /// the track, or someone else?
    fn track_switched(&mut self, prev_near_end: bool, out: &mut Out) {
        let Some(w) = self.want.clone() else { return };
        if w.deferred {
            return;
        }
        let new = self.item.clone();
        if new.as_deref() == Some(w.uri.as_str()) {
            // The load took effect
            self.switching = false;
            return;
        }
        if self.switching {
            // Still on the way to ours (Soloist may pass through others)
            return;
        }
        if prev_near_end || new.is_some() && new == self.preloaded {
            out.0.push(BackendEvent::EndOfTrack { uri: w.uri });
        } else {
            self.want = None;
            out.0.push(BackendEvent::Error(TAKEN_OVER.into()));
            out.0.push(BackendEvent::Paused { uri: w.uri, position_ms: 0 });
        }
    }

    /// Report the wanted track's state as Markify's events
    fn report_status(&mut self, now_ms: f64, out: &mut Out) {
        if !self.wanted_is_current() {
            return;
        }
        let w = self.want.as_ref().expect("checked");
        if w.deferred {
            return;
        }
        let uri = w.uri.clone();
        let position_ms = self.position(now_ms).unwrap_or(0);
        match self.status {
            Status::Playing => out.0.push(BackendEvent::Playing { uri, position_ms }),
            Status::Paused => out.0.push(BackendEvent::Paused { uri, position_ms }),
            Status::Buffering => out.0.push(BackendEvent::Loading { uri }),
            Status::Idle | Status::Unknown => {}
        }
    }

    pub fn event(&mut self, event: Event, now_ms: f64) -> Out {
        let mut out: Out = (vec![], vec![]);
        match event {
            Event::AuthState { logged_in, is_active, .. } => {
                let was = self.logged_in;
                self.logged_in = logged_in;
                self.active = is_active;
                if logged_in && !was {
                    out.1.push(Cmd::GetState);
                    out.1.push(Cmd::GetQueue { limit: 10 });
                    if let Some(v) = self.volume {
                        out.1.push(Cmd::SetVolume { volume: v });
                    }
                    // Waiting to play since before the login
                    if self.want.as_ref().is_some_and(|w| w.play && !w.deferred) && !self.switching {
                        self.resume = true;
                    }
                } else if !logged_in && self.want.as_ref().is_some_and(|w| w.play) {
                    out.0.push(BackendEvent::Error(NOT_PAIRED.into()));
                }
            }
            Event::PlaybackState { status, item, position, is_active, .. } => {
                let near = self.near_end(now_ms);
                self.status = status;
                self.active = is_active;
                self.anchor = position;
                self.set_item(item);
                if self.resume {
                    self.resume = false;
                    if !self.wanted_is_current() || self.status == Status::Idle {
                        let w = self.want.clone().expect("resume needs a track");
                        let (e, c) = self.load(&w.uri, w.duration_ms, true, w.start_ms, now_ms);
                        out.0.extend(e);
                        out.1.extend(c);
                        return out;
                    }
                }
                self.track_switched(near, &mut out);
                self.report_status(now_ms, &mut out);
            }
            Event::TrackChanged { item } => {
                let near = self.near_end(now_ms);
                self.set_item(item);
                // Soloist took the head of its queue; its queue_changed may
                // come a moment later
                if self.item.is_some() && self.upcoming.first().is_some_and(|e| Some(&e.item.uri) == self.item.as_ref())
                {
                    self.upcoming.remove(0);
                }
                self.anchor = Some(Position {
                    position_ms: 0.,
                    timestamp_ms: now_ms,
                    speed: if self.status == Status::Playing { 1. } else { 0. },
                });
                self.track_switched(near, &mut out);
            }
            Event::PlaybackChanged { status } => {
                let near = self.near_end(now_ms);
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
                if status == Status::Idle && self.wanted_is_current() && !self.switching {
                    // Soloist ran out of things to play
                    let w = self.want.clone().expect("checked");
                    if near {
                        out.0.push(BackendEvent::EndOfTrack { uri: w.uri });
                    } else {
                        out.0
                            .push(BackendEvent::Paused { uri: w.uri, position_ms: self.position(now_ms).unwrap_or(0) });
                    }
                } else {
                    self.report_status(now_ms, &mut out);
                }
            }
            Event::PositionSync { position } => {
                self.anchor = Some(position);
                if self.wanted_is_current() && !self.want.as_ref().expect("checked").deferred {
                    let uri = self.want.as_ref().expect("checked").uri.clone();
                    out.0.push(BackendEvent::Position { uri, position_ms: self.position(now_ms).unwrap_or(0) });
                }
            }
            Event::QueueChanged { upcoming, .. } => {
                self.upcoming = upcoming;
                // Our preload went (played, or Soloist dropped it)
                if let Some(p) = &self.preloaded {
                    if self.item.as_deref() != Some(p.as_str()) && !self.upcoming.iter().any(|e| &e.item.uri == p) {
                        self.preloaded = None;
                    }
                }
            }
            Event::DeviceChanged { is_active, .. } => {
                self.active = is_active;
                if !is_active && (self.wanted_is_current() || self.switching) {
                    if let Some(w) = self.want.as_ref().filter(|w| w.play && !w.deferred) {
                        let uri = w.uri.clone();
                        let position_ms = self.position(now_ms).unwrap_or(0);
                        self.want = None;
                        out.0.push(BackendEvent::Error(MOVED_AWAY.into()));
                        out.0.push(BackendEvent::Paused { uri, position_ms });
                    }
                }
            }
            Event::Error { message } => {
                self.switching = false;
                out.0.push(BackendEvent::Error(format!("Soloist: {message}")));
            }
            Event::VolumeChanged { .. }
            | Event::ContextChanged { .. }
            | Event::OptionsChanged { .. }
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
    use crate::soloist::protocol::Decorations;
    use crate::soloist::protocol::PlaybackInfo;

    fn entity(uri: &str, ms: u64) -> Entity {
        Entity {
            uri: uri.into(),
            entity_type: "track".into(),
            decorations: Decorations { identity: None, playback: Some(PlaybackInfo { duration_ms: Some(ms) }) },
        }
    }

    fn logged_in() -> Tracker {
        let mut t = Tracker::new();
        t.event(Event::AuthState { logged_in: true, is_active: true, device_name: "Markify".into() }, 0.);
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

    const A: &str = "spotify:track:a";
    const B: &str = "spotify:track:b";
    const X: &str = "spotify:track:x";

    #[test]
    fn plays_a_track_and_reports_it() {
        let mut t = logged_in();
        let (ev, cmds) = t.load(A, 200_000, true, 0, 0.);
        assert_eq!(ev, vec![BackendEvent::Loading { uri: A.into() }]);
        assert_eq!(cmds, vec![Cmd::Play { uri: Some(A.into()) }]);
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
        assert_eq!(t.seek(60_000).1, vec![Cmd::Seek { position_ms: 60_000 }]);
        assert_eq!(t.set_volume(0.0), vec![Cmd::SetVolume { volume: 0 }]);
    }

    #[test]
    fn gapless_through_a_preload() {
        let mut t = logged_in();
        t.load(A, 10_000, true, 0, 0.);
        soloist_plays(&mut t, A, 10_000, 0.);
        assert!(t.tick(1000.).is_empty());
        assert_eq!(t.tick(2500.), vec![BackendEvent::EndingSoon { uri: A.into() }]);
        assert!(t.tick(2600.).is_empty(), "once");
        assert_eq!(t.preload(B), vec![Cmd::AddToQueue { uri: B.into() }]);
        assert!(t.preload(B).is_empty(), "once");
        // Soloist moves on by itself: Markify hears the end, then loads B for free
        let ev = soloist_plays(&mut t, B, 10_000, 10_000.);
        assert_eq!(ev, vec![BackendEvent::EndOfTrack { uri: A.into() }]);
        let (ev, cmds) = t.load(B, 10_000, true, 0, 0.);
        assert!(cmds.is_empty(), "{cmds:?}");
        assert!(matches!(ev[0], BackendEvent::Playing { .. }));
    }

    #[test]
    fn a_queued_next_is_consumed_with_skip() {
        let mut t = logged_in();
        t.load(A, 100_000, true, 0, 0.);
        soloist_plays(&mut t, A, 100_000, 0.);
        t.preload(B);
        t.event(
            Event::QueueChanged {
                previous: vec![],
                upcoming: vec![QueueEntry { uid: B.into(), source: "queue".into(), item: entity(B, 1) }],
            },
            0.,
        );
        // Next pressed before the end: skip, so the queue entry doesn't play twice
        let (_, cmds) = t.load(B, 100_000, true, 0, 0.);
        assert_eq!(cmds, vec![Cmd::SkipNext]);
    }

    #[test]
    fn no_preload_behind_hand_queued_tracks() {
        let mut t = logged_in();
        t.load(A, 10_000, true, 0, 0.);
        soloist_plays(&mut t, A, 10_000, 0.);
        t.event(
            Event::QueueChanged {
                previous: vec![],
                upcoming: vec![QueueEntry { uid: X.into(), source: "queue".into(), item: entity(X, 1) }],
            },
            0.,
        );
        assert!(t.preload(B).is_empty());
        // Soloist plays the stale entry at the end: that's the end of A, and
        // Markify replaces it with its own next
        let ev = soloist_plays(&mut t, X, 10_000, 9_000.);
        assert_eq!(ev, vec![BackendEvent::EndOfTrack { uri: A.into() }]);
        assert_eq!(t.load(B, 10_000, true, 0, 0.).1, vec![Cmd::Play { uri: Some(B.into()) }]);
    }

    #[test]
    fn a_change_from_elsewhere_stops_markify_driving() {
        let mut t = logged_in();
        t.load(A, 200_000, true, 0, 0.);
        soloist_plays(&mut t, A, 200_000, 0.);
        let ev = soloist_plays(&mut t, X, 100_000, 30_000.);
        assert_eq!(
            ev,
            vec![BackendEvent::Error(TAKEN_OVER.into()), BackendEvent::Paused { uri: A.into(), position_ms: 0 }]
        );
        // X's events aren't reported as Markify's track
        assert!(t.event(Event::PlaybackChanged { status: Status::Paused }, 31_000.).0.is_empty());
        assert!(t.stop().is_empty());
    }

    #[test]
    fn moving_to_another_device_is_reported() {
        let mut t = logged_in();
        t.load(A, 200_000, true, 0, 0.);
        soloist_plays(&mut t, A, 200_000, 0.);
        let ev = t.event(Event::DeviceChanged { is_active: false, device_name: "Markify".into() }, 5000.).0;
        assert_eq!(
            ev,
            vec![BackendEvent::Error(MOVED_AWAY.into()), BackendEvent::Paused { uri: A.into(), position_ms: 5000 }]
        );
    }

    #[test]
    fn idle_at_the_end_is_the_end() {
        let mut t = logged_in();
        t.load(A, 10_000, true, 0, 0.);
        soloist_plays(&mut t, A, 10_000, 0.);
        let ev = t.event(Event::PlaybackChanged { status: Status::Idle }, 9_900.).0;
        assert_eq!(ev, vec![BackendEvent::EndOfTrack { uri: A.into() }]);
        assert!(t.stop().is_empty(), "nothing playing: nothing to pause");
    }

    #[test]
    fn paused_loads_wait_for_play() {
        let mut t = logged_in();
        let (ev, cmds) = t.load(A, 10_000, false, 3000, 0.);
        assert_eq!(ev, vec![BackendEvent::Paused { uri: A.into(), position_ms: 3000 }]);
        assert!(cmds.is_empty(), "Soloist isn't touched");
        assert!(t.pause().1.is_empty());
        let (_, cmds) = t.play(0.);
        assert_eq!(cmds, vec![Cmd::Play { uri: Some(A.into()) }, Cmd::Seek { position_ms: 3000 }]);
    }

    #[test]
    fn not_paired_then_login_starts_the_track() {
        let mut t = Tracker::new();
        t.connected();
        t.set_volume(0.);
        let (ev, cmds) = t.load(A, 10_000, true, 0, 0.);
        assert_eq!(ev, vec![BackendEvent::Error(NOT_PAIRED.into())]);
        assert!(cmds.is_empty());
        let (_, cmds) = t.event(Event::AuthState { logged_in: true, is_active: false, device_name: String::new() }, 0.);
        assert_eq!(cmds, vec![Cmd::GetState, Cmd::GetQueue { limit: 10 }, Cmd::SetVolume { volume: 0 }]);
        let (_, cmds) = t.event(
            Event::PlaybackState {
                status: Status::Idle,
                item: None,
                context: None,
                position: None,
                volume: Some(40.),
                is_active: false,
                options: None,
            },
            0.,
        );
        assert_eq!(cmds, vec![Cmd::Play { uri: Some(A.into()) }]);
    }

    #[test]
    fn reconnect_resumes_where_it_was() {
        let mut t = logged_in();
        t.load(A, 100_000, true, 0, 0.);
        soloist_plays(&mut t, A, 100_000, 0.);
        t.disconnected();
        assert_eq!(t.connected(), vec![Cmd::GetAuthState]);
        t.event(Event::AuthState { logged_in: true, is_active: true, device_name: String::new() }, 0.);
        let (_, cmds) = t.event(
            Event::PlaybackState {
                status: Status::Idle,
                item: None,
                context: None,
                position: None,
                volume: None,
                is_active: true,
                options: None,
            },
            0.,
        );
        assert_eq!(cmds, vec![Cmd::Play { uri: Some(A.into()) }]);
    }

    #[test]
    fn errors_pass_through() {
        let mut t = logged_in();
        let ev = t.event(Event::Error { message: "command requires authentication".into() }, 0.).0;
        assert_eq!(ev, vec![BackendEvent::Error("Soloist: command requires authentication".into())]);
    }
}
