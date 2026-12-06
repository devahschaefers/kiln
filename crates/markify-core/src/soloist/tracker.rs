//! Turns what Soloist reports into what Markify's player understands, and
//! Markify's player calls into Soloist commands. No I/O: every method gets
//! the time and returns the events and commands, so it's tested offline.
//!
//! Markify owns the queue. Soloist plays one track at a time:
//!
//! * `load` plays the track's URI (or `skip_next` when Soloist's own queue
//!   has it next, which consumes that entry). Loading the track Soloist
//!   already has (replay, Previous at the start) restarts it with a seek.
//! * Near the end ([`PRELOAD_BEFORE`]) the tracker asks Markify for the next
//!   track (`EndingSoon`); Markify answers with `preload`, which adds it to
//!   Soloist's queue, so Soloist moves on gaplessly.
//! * A new playback is recognised by Soloist's `track_changed` (or, as a
//!   fallback, the position jumping back to the start after the end), never
//!   by comparing URIs: the next track can be the same song (repeat one, a
//!   song twice in a row). When Soloist starts our preload, or anything at
//!   the end of a track, Markify hears `EndOfTrack`; the `load` that
//!   follows claims what Soloist is already playing for free.
//! * When the track changes mid-way, someone else is controlling Soloist
//!   (a phone): Markify stops driving it and says so, rather than fight.
//! * Until Soloist has said whether it's signed in, a load is held, not
//!   refused; it starts once Soloist says it is. A Soloist that has just
//!   started says "signed out" while it restores its saved session (about
//!   half a second), so "signed out" only counts once it has lasted
//!   [`SIGN_IN_GRACE_MS`]; Soloist's "requires authentication" errors from
//!   before then aren't the owner's business either.
//! * After a reconnect Markify only picks up again if Soloist is still on
//!   its track, or Soloist is still the active device with nothing playing.
//!   Otherwise it reports a pause: it never takes playback back from
//!   another device.
//!
//! * Spotify's own repeat stays off while Markify drives: every track
//!   Markify starts with `play` is a one-track Spotify context, and with
//!   repeat on (left on from earlier) it would loop forever on a phone that
//!   takes playback over. So a fresh start turns repeat off first, once.
//!   Markify's repeat lives in its queue (which loads the track again).
//!   Repeat or shuffle changed from elsewhere is noted and left alone.
//!
//! Soloist's queue can only be appended to. The tracker keeps at most one
//! entry of its own there and remembers it until Soloist plays it or drops
//! it, so nothing is queued twice. A preloaded track Markify no longer
//! wants (the queue was edited in the last seconds of a track) plays for a
//! moment before Markify replaces it.

use super::protocol::{Cmd, Entity, Event, Options, Position, QueueEntry, Status};
use crate::player::BackendEvent;

/// Ask for the next track this long before the end
pub const PRELOAD_BEFORE: u32 = 8_000;
/// A track change this close to the end counts as the track ending
pub const END_SLACK: u32 = 3_000;

/// How long a freshly started Soloist may say it's signed out before
/// Markify believes it (it restores its saved session in about 0.5 s)
pub const SIGN_IN_GRACE_MS: f64 = 10_000.;
pub const NOT_PAIRED: &str = "Soloist isn't signed in yet: in the Spotify app, open the device picker and choose \"Markify\" (run `markify-cli playback setup`)";
pub const TAKEN_OVER: &str =
    "Soloist is playing something else (changed from another Spotify app); Markify stopped driving it";
pub const MOVED_AWAY: &str = "Playback moved to another Spotify device";
pub const RESTARTED: &str = "Soloist restarted; press Play to continue";

// Order matters where a message goes with a pause: the player clears its
// error on a Paused (or Playing) event for the current track, so the
// Paused goes first and the Error after it, or the message is wiped as
// soon as it lands.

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

/// Something to start once Soloist's state is known
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Pending {
    #[default]
    None,
    /// The owner asked to play before Soloist said it was signed in
    Start,
    /// It was playing when the connection dropped
    Resume { was_active: bool },
}

#[derive(Debug, Default)]
pub struct Tracker {
    /// Soloist has answered whether it's signed in, on this connection
    auth_known: bool,
    logged_in: bool,
    /// When Soloist first said it was signed out, on this connection
    signed_out_since: Option<f64>,
    /// [`SIGN_IN_GRACE_MS`] unless set (tests use a short one)
    grace_ms: Option<f64>,
    active: bool,
    status: Status,
    item: Option<String>,
    item_duration: Option<u32>,
    anchor: Option<Position>,
    upcoming: Vec<QueueEntry>,
    want: Option<Want>,
    /// Our entry in Soloist's queue, until Soloist plays or drops it
    preloaded: Option<String>,
    /// `add_to_queue`s Soloist hasn't answered yet. Soloist answers in
    /// order, so a queue snapshot that arrives before the answer may predate
    /// our entry, and its absence there proves nothing
    adds_unanswered: u32,
    /// We told Soloist to start this and wait for its track change
    switching: Option<String>,
    /// Soloist started this by itself when Markify's track ended; the next
    /// `load` of it is free
    fresh: Option<String>,
    pending: Pending,
    /// We moved the position ourselves; the next jump isn't a new playback
    expect_jump: bool,
    /// Silent: put Soloist's volume back to 0 whatever changes it
    hold_volume: bool,
    volume: Option<u8>,
    ending_sent: bool,
    /// Spotify's repeat and shuffle, as Soloist last reported them
    options: Option<Options>,
    /// Repeat commands Soloist hasn't answered yet (they go out just before
    /// a `play`, so an error while they wait is theirs, not the play's)
    options_unanswered: u32,
    /// A fresh start of this track: once Soloist reports it playing, check
    /// that repeat is really off (a `play` may bring a saved repeat back, or
    /// the commands before it may have been refused with nothing loaded)
    recheck_repeat: Option<String>,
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

    pub fn active(&self) -> bool {
        self.active
    }

    pub fn status(&self) -> Status {
        self.status
    }

    /// Spotify's repeat and shuffle, as Soloist last reported them
    pub fn options(&self) -> Option<&Options> {
        self.options.as_ref()
    }

    /// The first report of a freshly started track: repeat off again if
    /// Spotify still has it on. Once per start, so a phone that turns repeat
    /// on afterwards isn't fought
    fn recheck_repeat(&mut self, out: &mut Out) {
        let Some(uri) = &self.recheck_repeat else { return };
        if self.switching.is_some() || self.item.as_deref() != Some(uri.as_str()) {
            return;
        }
        self.recheck_repeat = None;
        if let Some(o) = self.options.as_ref().filter(|o| o.repeat != "off") {
            log::info!("[soloist] repeat still {:?} after the start: off again", o.repeat);
            out.1.push(Cmd::SetRepeatContext { enabled: false });
            out.1.push(Cmd::SetRepeatTrack { enabled: false });
            self.options_unanswered += 2;
        }
    }

    fn note_options(&mut self, options: Options) {
        if self.options.as_ref() != Some(&options) {
            log::info!("[soloist] Spotify repeat: {:?}, shuffle: {}", options.repeat, options.shuffle);
            self.options = Some(options);
        }
    }

    /// The track Markify wants playing
    pub fn wanted(&self) -> Option<&str> {
        self.want.as_ref().map(|w| w.uri.as_str())
    }

    /// A load waits for Soloist to say it's signed in
    pub fn held(&self) -> bool {
        self.pending == Pending::Start && !self.logged_in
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

    fn playing_wanted(&self) -> bool {
        self.want.as_ref().is_some_and(|w| w.play && !w.deferred)
    }

    /// A new connection: Soloist will send auth_state (and playback_state)
    pub fn connected(&mut self) -> Vec<Cmd> {
        self.auth_known = false;
        // A start we sent may have been lost with the old connection: it's
        // still the owner's request, not a resume
        let starting = self.switching.take().is_some();
        if self.pending != Pending::Start {
            self.pending = match (self.playing_wanted(), starting) {
                (false, _) => Pending::None,
                (true, true) => Pending::Start,
                (true, false) => Pending::Resume { was_active: self.active },
            };
        }
        self.signed_out_since = None;
        // The volume goes once Soloist is signed in (before that it's refused
        // with "command requires authentication"); it starts at 0 anyway
        vec![Cmd::GetAuthState]
    }

    pub fn disconnected(&mut self, now_ms: f64) {
        // Pick up from here if the connection comes back
        if self.wanted_is_current() {
            if let (Some(p), Some(w)) = (self.position(now_ms), self.want.as_mut()) {
                w.start_ms = p;
            }
        }
        self.auth_known = false;
        self.logged_in = false;
        self.signed_out_since = None;
        self.status = Status::Idle;
        self.item = None;
        self.item_duration = None;
        self.anchor = None;
        self.upcoming.clear();
        self.fresh = None;
        // Answers lost with the connection: the queue Soloist sends after the
        // reconnect is current
        self.adds_unanswered = 0;
        self.options_unanswered = 0;
        self.recheck_repeat = None;
        // `preloaded` stays: Soloist may still have the entry; the queue it
        // sends after the reconnect settles it
    }

    pub fn load(&mut self, uri: &str, duration_ms: u32, play: bool, position_ms: u32, now_ms: f64) -> Out {
        self.ending_sent = false;
        let ours_playing = (self.wanted_is_current() && self.switching.is_none() || self.fresh.is_some())
            && self.status == Status::Playing;
        let fresh = self.fresh.take();
        self.want = Some(Want { uri: uri.into(), duration_ms, play, deferred: !play, start_ms: position_ms });
        if !play {
            // Don't start Soloist until Play (it would make sound), and
            // don't leave it playing the track before
            self.switching = None;
            if self.pending == Pending::Start {
                self.pending = Pending::None;
            }
            let cmds = if ours_playing && self.logged_in { vec![Cmd::Pause] } else { vec![] };
            return (vec![BackendEvent::Paused { uri: uri.into(), position_ms }], cmds);
        }
        if !self.logged_in {
            if self.auth_known {
                return (vec![BackendEvent::Error(NOT_PAIRED.into())], vec![]);
            }
            // Soloist hasn't said yet: start it once it does
            self.pending = Pending::Start;
            return (vec![BackendEvent::Loading { uri: uri.into() }], vec![]);
        }
        self.pending = Pending::None;
        let mut cmds = Vec::new();
        let here = |t: &Tracker| t.status != Status::Idle && t.item.as_deref() == Some(uri);
        if fresh.as_deref() == Some(uri) && here(self) {
            // Soloist moved on to it by itself (our preload): nothing to start
            self.switching = None;
            if position_ms > 0 {
                cmds.push(Cmd::Seek { position_ms });
                self.expect_jump = true;
            }
            if self.status == Status::Paused {
                cmds.push(Cmd::Play { uri: None });
            }
            let events = match self.status {
                Status::Playing => vec![BackendEvent::Playing {
                    uri: uri.into(),
                    position_ms: if position_ms > 0 { position_ms } else { self.position(now_ms).unwrap_or(0) },
                }],
                _ => vec![BackendEvent::Loading { uri: uri.into() }],
            };
            return (events, cmds);
        }
        if self.switching.is_none() && here(self) {
            // The track Soloist has (a replay, Previous at the start):
            // start it over where asked
            cmds.push(Cmd::Seek { position_ms });
            self.expect_jump = true;
            self.anchor = Some(Position {
                position_ms: position_ms as f64,
                timestamp_ms: now_ms,
                speed: if self.status == Status::Playing { 1. } else { 0. },
            });
            if self.status == Status::Paused {
                cmds.push(Cmd::Play { uri: None });
                return (vec![BackendEvent::Loading { uri: uri.into() }], cmds);
            }
            return (vec![BackendEvent::Playing { uri: uri.into(), position_ms }], cmds);
        }
        // Our own entry counts from the moment add_to_queue went out, before
        // Soloist's queue_changed confirms it: commands arrive in order, so
        // the skip finds it there. (We only preload when nothing was queued
        // by hand, so ours is the next queued entry.)
        let ours_next = self.preloaded.as_deref() == Some(uri);
        let next_in_queue =
            ours_next || self.upcoming.first().is_some_and(|e| e.source == "queue" && e.item.uri == uri);
        if next_in_queue && self.item.is_some() {
            cmds.push(Cmd::SkipNext);
            if self.preloaded.as_deref() == Some(uri) {
                self.preloaded = None;
            }
        } else {
            // A fresh start makes the track Spotify's whole context: repeat
            // off first, or a phone that takes over loops it forever. Once
            // per start, never in answer to options_changed
            cmds.push(Cmd::SetRepeatContext { enabled: false });
            cmds.push(Cmd::SetRepeatTrack { enabled: false });
            self.options_unanswered += 2;
            self.recheck_repeat = Some(uri.into());
            cmds.push(Cmd::Play { uri: Some(uri.into()) });
        }
        if position_ms > 0 {
            cmds.push(Cmd::Seek { position_ms });
        }
        self.switching = Some(uri.into());
        (vec![BackendEvent::Loading { uri: uri.into() }], cmds)
    }

    /// Markify's next track: queue it in Soloist for a gapless change
    pub fn preload(&mut self, uri: &str) -> Vec<Cmd> {
        let hand_queued_ahead = self.upcoming.iter().any(|e| e.source == "queue");
        let ok = self.logged_in
            && self.wanted_is_current()
            && self.switching.is_none()
            && self.preloaded.is_none()
            && !hand_queued_ahead
            && uri.starts_with("spotify:track:");
        if !ok {
            return vec![];
        }
        self.preloaded = Some(uri.into());
        self.adds_unanswered += 1;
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
            if self.auth_known {
                return (vec![BackendEvent::Error(NOT_PAIRED.into())], vec![]);
            }
            self.pending = Pending::Start;
            return (vec![], vec![]);
        }
        let (uri, d, at) = (w.uri.clone(), w.duration_ms, w.start_ms);
        if !self.wanted_is_current() && self.switching.is_none() {
            // Soloist doesn't have it (it restarted): start it where it was
            return self.load(&uri, d, true, at, now_ms);
        }
        (vec![], vec![Cmd::Play { uri: None }])
    }

    pub fn pause(&mut self) -> Out {
        let Some(w) = self.want.as_mut() else { return (vec![], vec![]) };
        w.play = false;
        if self.pending == Pending::Start {
            self.pending = Pending::None;
        }
        if w.deferred || !self.logged_in {
            return (vec![], vec![]);
        }
        (vec![], vec![Cmd::Pause])
    }

    pub fn seek(&mut self, position_ms: u32) -> Out {
        let Some(w) = self.want.as_mut() else { return (vec![], vec![]) };
        self.ending_sent = false;
        if w.deferred || !self.logged_in {
            w.start_ms = position_ms;
            if w.deferred {
                return (vec![BackendEvent::Paused { uri: w.uri.clone(), position_ms }], vec![]);
            }
            return (vec![], vec![]);
        }
        self.expect_jump = true;
        (vec![], vec![Cmd::Seek { position_ms }])
    }

    pub fn stop(&mut self) -> Vec<Cmd> {
        let driving = self.want.as_ref().is_some_and(|w| !w.deferred) && self.wanted_is_current()
            || self.fresh.is_some()
            || self.switching.is_some();
        self.want = None;
        self.switching = None;
        self.fresh = None;
        self.pending = Pending::None;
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

    /// Called every few hundred ms: the time to ask for the next track
    pub fn tick(&mut self, now_ms: f64) -> Vec<BackendEvent> {
        // Signed out for the whole grace period: not restoring, really not
        // signed in. Say so if the owner is waiting to hear something.
        if !self.logged_in
            && !self.auth_known
            && self.signed_out_since.is_some_and(|since| now_ms - since >= self.grace())
        {
            self.auth_known = true;
            if self.pending == Pending::Start {
                self.pending = Pending::None;
            }
            if self.playing_wanted() {
                return vec![BackendEvent::Error(NOT_PAIRED.into())];
            }
            return vec![];
        }
        if self.ending_sent
            || self.status != Status::Playing
            || self.switching.is_some()
            || !self.wanted_is_current()
            || !self.playing_wanted()
        {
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

    /// Close enough to the end of Soloist's current item that a change
    /// means it ended
    fn near_end(&self, now_ms: f64) -> bool {
        let duration = self
            .item_duration
            .or_else(|| self.want.as_ref().filter(|_| self.wanted_is_current()).map(|w| w.duration_ms));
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

    /// Soloist started a new playback of `self.item` (after `set_item`):
    /// was it us, the end of Markify's track, or someone else?
    fn new_playback(&mut self, prev_near_end: bool, same_item: bool, out: &mut Out) {
        let new = self.item.clone();
        self.expect_jump = false;
        // Soloist started our queued entry, unless we started the same track
        // ourselves (then the entry is still queued)
        let took_preload = new.is_some() && self.preloaded == new && self.switching != new;
        if took_preload {
            self.preloaded = None;
        }
        if let Some(s) = &self.switching {
            if Some(s) == new.as_ref() {
                // Our load took effect
                self.switching = None;
            }
            // else on the way to ours (Soloist may pass through others)
            return;
        }
        let Some(w) = self.want.clone() else { return };
        if w.deferred {
            return;
        }
        if took_preload || prev_near_end {
            // Markify's track ended and Soloist went on: the player loads
            // its next, which is free when it's this one
            self.fresh = new;
            self.want = None;
            out.0.push(BackendEvent::EndOfTrack { uri: w.uri });
        } else if same_item {
            // The same item announced again mid-way: nothing new
        } else {
            self.want = None;
            out.0.push(BackendEvent::Paused { uri: w.uri, position_ms: 0 });
            out.0.push(BackendEvent::Error(TAKEN_OVER.into()));
        }
    }

    /// Report the wanted track's state as Markify's events
    fn report_status(&mut self, now_ms: f64, out: &mut Out) {
        if !self.wanted_is_current() || self.want.as_ref().is_some_and(|w| w.deferred) {
            return;
        }
        let w = self.want.as_ref().expect("checked");
        let uri = w.uri.clone();
        let position_ms = self.position(now_ms).unwrap_or(0);
        match self.status {
            Status::Playing => out.0.push(BackendEvent::Playing { uri, position_ms }),
            Status::Paused => out.0.push(BackendEvent::Paused { uri, position_ms }),
            Status::Buffering => out.0.push(BackendEvent::Loading { uri }),
            Status::Idle | Status::Unknown => {}
        }
    }

    /// Soloist's state is known after a (re)connect or login: start what
    /// was waiting, carefully
    fn settle_pending(&mut self, is_active: bool, now_ms: f64, out: &mut Out) -> bool {
        let pending = std::mem::take(&mut self.pending);
        if pending == Pending::None || !self.playing_wanted() {
            return false;
        }
        let w = self.want.clone().expect("checked");
        let on_ours = self.wanted_is_current() && self.status != Status::Idle;
        let start = match pending {
            Pending::Start => !on_ours,
            Pending::Resume { was_active } => {
                let others = self.item.is_some() && !self.wanted_is_current() && self.status != Status::Idle;
                let why = if others {
                    // Someone played something else on Soloist meanwhile
                    Some(TAKEN_OVER)
                } else if self.wanted_is_current() && !is_active {
                    // Still ours, but playback went to another device
                    Some(MOVED_AWAY)
                } else if on_ours || was_active && is_active && (self.item.is_none() || self.status == Status::Idle) {
                    // Still playing ours (carry on), or still the active
                    // device with nothing playing (start it again)
                    None
                } else {
                    // Soloist restarted (a crash): nothing plays, and it isn't
                    // the active device any more
                    Some(RESTARTED)
                };
                match why {
                    Some(why) => {
                        // Don't take playback back: say why and wait for Play
                        let position_ms = if self.wanted_is_current() {
                            self.position(now_ms).unwrap_or(w.start_ms)
                        } else {
                            w.start_ms
                        };
                        if why == RESTARTED {
                            if let Some(want) = self.want.as_mut() {
                                want.play = false;
                            }
                        } else {
                            self.want = None;
                        }
                        out.0.push(BackendEvent::Paused { uri: w.uri, position_ms });
                        out.0.push(BackendEvent::Error(why.into()));
                        return true;
                    }
                    None => !on_ours,
                }
            }
            Pending::None => false,
        };
        if start {
            let (e, c) = self.load(&w.uri, w.duration_ms, true, w.start_ms, now_ms);
            out.0.extend(e);
            out.1.extend(c);
            return true;
        }
        false
    }

    pub fn event(&mut self, event: Event, now_ms: f64) -> Out {
        let mut out: Out = (vec![], vec![]);
        match event {
            Event::AuthState { logged_in, is_active, .. } => {
                let was = self.logged_in;
                self.active = is_active;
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
                    out.1.push(Cmd::GetState);
                    out.1.push(Cmd::GetQueue { limit: 10 });
                    if let Some(v) = self.volume {
                        out.1.push(Cmd::SetVolume { volume: v });
                    }
                    // Asked to play before the login (pairing just happened)
                    if self.pending == Pending::None && self.playing_wanted() && self.switching.is_none() {
                        self.pending = Pending::Start;
                    }
                } else if !logged_in && self.playing_wanted() {
                    out.0.push(BackendEvent::Error(NOT_PAIRED.into()));
                }
            }
            Event::PlaybackState { status, item, position, is_active, options, .. } => {
                if let Some(o) = options {
                    self.note_options(o);
                }
                let near = self.near_end(now_ms);
                let old = self.item.clone();
                self.status = status;
                self.active = is_active;
                self.anchor = position;
                self.set_item(item);
                if self.settle_pending(is_active, now_ms, &mut out) {
                    return out;
                }
                if self.item != old && old.is_some() {
                    self.new_playback(near, false, &mut out);
                } else if self.item.is_some() && self.switching == self.item {
                    self.switching = None;
                }
                self.recheck_repeat(&mut out);
                self.report_status(now_ms, &mut out);
            }
            Event::TrackChanged { item } => {
                let near = self.near_end(now_ms);
                let old = self.item.clone();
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
                self.new_playback(near, old.is_some() && old == self.item, &mut out);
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
                if status == Status::Idle && self.wanted_is_current() && self.switching.is_none() {
                    // Soloist ran out of things to play
                    let w = self.want.clone().expect("checked");
                    if near {
                        out.0.push(BackendEvent::EndOfTrack { uri: w.uri });
                    } else if !w.deferred {
                        out.0
                            .push(BackendEvent::Paused { uri: w.uri, position_ms: self.position(now_ms).unwrap_or(0) });
                    }
                } else {
                    self.report_status(now_ms, &mut out);
                }
            }
            Event::PositionSync { position } => {
                // A jump back to the start right after the end, with our
                // preload of this same item queued: Soloist started it again
                // without (or before) a track_changed
                let restarted = !self.expect_jump
                    && self.switching.is_none()
                    && self.item.is_some()
                    && self.preloaded == self.item
                    && self.near_end(now_ms)
                    && position.position_ms < END_SLACK as f64;
                if self.anchor.is_some() {
                    self.expect_jump = false;
                }
                self.anchor = Some(position);
                if restarted {
                    if self.upcoming.first().is_some_and(|e| Some(&e.item.uri) == self.item.as_ref()) {
                        self.upcoming.remove(0);
                    }
                    self.new_playback(true, true, &mut out);
                }
                if self.wanted_is_current() && !self.want.as_ref().expect("checked").deferred {
                    let uri = self.want.as_ref().expect("checked").uri.clone();
                    out.0.push(BackendEvent::Position { uri, position_ms: self.position(now_ms).unwrap_or(0) });
                }
            }
            Event::QueueChanged { upcoming, .. } => {
                self.upcoming = upcoming;
                // Our preload went (played, or Soloist dropped it), unless
                // this snapshot was built before Soloist handled our add
                if let Some(p) = &self.preloaded {
                    if self.upcoming.iter().any(|e| &e.item.uri == p) {
                        self.adds_unanswered = 0;
                    } else if self.adds_unanswered == 0 {
                        self.preloaded = None;
                    }
                }
            }
            Event::DeviceChanged { is_active, .. } => {
                self.active = is_active;
                if !is_active && (self.wanted_is_current() || self.switching.is_some()) && self.playing_wanted() {
                    let w = self.want.take().expect("checked");
                    let position_ms = self.position(now_ms).unwrap_or(0);
                    self.switching = None;
                    out.0.push(BackendEvent::Paused { uri: w.uri, position_ms });
                    out.0.push(BackendEvent::Error(MOVED_AWAY.into()));
                }
            }
            Event::VolumeChanged { volume } => {
                if self.hold_volume && volume > 0. && self.logged_in {
                    // Something else turned it up (the Spotify app): silent means silent
                    out.1.push(Cmd::SetVolume { volume: 0 });
                }
            }
            // Repeat answers come before the play's: any still counted are lost,
            // and must not swallow a later error (a failed seek, the next play)
            Event::CommandResult { command } if command == "play" => self.options_unanswered = 0,
            Event::CommandResult { command } => {
                // An empty name: a Soloist that doesn't say which; in order,
                // so count it as the add's answer only while one is due
                if command == "add_to_queue" || (command.is_empty() && self.adds_unanswered > 0) {
                    self.adds_unanswered = self.adds_unanswered.saturating_sub(1);
                } else if command == "set_repeat_context" || command == "set_repeat_track" || command.is_empty() {
                    self.options_unanswered = self.options_unanswered.saturating_sub(1);
                }
            }
            Event::Error { message } if !self.logged_in && message.contains("requires authentication") => {
                // A command that went before the sign-in finished; what the
                // owner needs to know about signing in comes from auth_state
                log::debug!("[soloist] before sign-in: {message}");
            }
            Event::Error { message } if self.options_unanswered > 0 && self.adds_unanswered == 0 => {
                // Repeat refused (perhaps nothing loaded yet): the play after
                // it still goes ahead, and isn't the owner's business
                self.options_unanswered -= 1;
                log::info!("[soloist] repeat off refused: {message}");
            }
            Event::Error { message } => {
                if self.adds_unanswered > 0 {
                    // Perhaps our add failed. Forgetting an entry Soloist has
                    // costs a repeat at worst; keeping one it hasn't would
                    // make Next skip into an empty queue
                    self.adds_unanswered -= 1;
                    self.preloaded = None;
                }
                self.switching = None;
                out.0.push(BackendEvent::Error(format!("Soloist: {message}")));
            }
            // Changed from elsewhere (a phone): noted, never fought
            Event::OptionsChanged { options } => self.note_options(options),
            Event::ContextChanged { .. } | Event::Unknown => {}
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

    /// What Markify sends to start a track fresh: Spotify's repeat off, then play
    fn start(uri: &str) -> Vec<Cmd> {
        vec![
            Cmd::SetRepeatContext { enabled: false },
            Cmd::SetRepeatTrack { enabled: false },
            Cmd::Play { uri: Some(uri.into()) },
        ]
    }

    fn is_repeat(c: &Cmd) -> bool {
        matches!(c, Cmd::SetRepeatContext { .. } | Cmd::SetRepeatTrack { .. })
    }

    fn options(repeat: &str, shuffle: bool) -> Options {
        Options { shuffle, repeat: repeat.into() }
    }

    const A: &str = "spotify:track:a";
    const B: &str = "spotify:track:b";
    const X: &str = "spotify:track:x";

    #[test]
    fn plays_a_track_and_reports_it() {
        let mut t = logged_in();
        let (ev, cmds) = t.load(A, 200_000, true, 0, 0.);
        assert_eq!(ev, vec![BackendEvent::Loading { uri: A.into() }]);
        assert_eq!(cmds, start(A));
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
        assert_eq!(t.load(B, 10_000, true, 0, 0.).1, start(B));
    }

    #[test]
    fn a_change_from_elsewhere_stops_markify_driving() {
        let mut t = logged_in();
        t.load(A, 200_000, true, 0, 0.);
        soloist_plays(&mut t, A, 200_000, 0.);
        let ev = soloist_plays(&mut t, X, 100_000, 30_000.);
        assert_eq!(
            ev,
            vec![BackendEvent::Paused { uri: A.into(), position_ms: 0 }, BackendEvent::Error(TAKEN_OVER.into())]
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
            vec![BackendEvent::Paused { uri: A.into(), position_ms: 5000 }, BackendEvent::Error(MOVED_AWAY.into())]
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
        assert_eq!(cmds, [start(A), vec![Cmd::Seek { position_ms: 3000 }]].concat());
    }

    #[test]
    fn not_paired_then_login_starts_the_track() {
        let mut t = Tracker::new();
        t.connected();
        t.set_volume(0.);
        t.event(Event::AuthState { logged_in: false, is_active: false, device_name: String::new() }, 0.);
        // Soloist restoring its session: the load waits, with no error
        let (ev, cmds) = t.load(A, 10_000, true, 0, 0.);
        assert_eq!(ev, vec![BackendEvent::Loading { uri: A.into() }]);
        assert!(cmds.is_empty());
        assert!(t.tick(400.).is_empty());
        let (ev, cmds) = t.event(Event::Error { message: "command requires authentication".into() }, 420.);
        assert!(ev.is_empty() && cmds.is_empty(), "{ev:?}");
        let (_, cmds) = t.event(Event::AuthState { logged_in: true, is_active: false, device_name: String::new() }, 450.);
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
        assert_eq!(cmds, start(A));
    }

    #[test]
    fn reconnect_resumes_where_it_was() {
        let mut t = logged_in();
        t.load(A, 100_000, true, 0, 0.);
        soloist_plays(&mut t, A, 100_000, 0.);
        t.disconnected(0.);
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
        assert_eq!(cmds, start(A));
    }

    #[test]
    fn signed_out_past_the_grace_period_is_reported() {
        let mut t = Tracker::new();
        t.connected();
        t.event(Event::AuthState { logged_in: false, is_active: false, device_name: String::new() }, 1_000.);
        assert_eq!(t.load(A, 10_000, true, 0, 1_000.).0, vec![BackendEvent::Loading { uri: A.into() }]);
        assert!(t.tick(1_000. + SIGN_IN_GRACE_MS - 1.).is_empty());
        assert_eq!(t.tick(1_000. + SIGN_IN_GRACE_MS), vec![BackendEvent::Error(NOT_PAIRED.into())]);
        // Said once; a later play says it again straight away
        assert!(t.tick(1_000. + SIGN_IN_GRACE_MS + 200.).is_empty());
        assert_eq!(t.play(1_000. + SIGN_IN_GRACE_MS + 300.).0, vec![BackendEvent::Error(NOT_PAIRED.into())]);
        // Signing in later still starts it
        let (_, cmds) = t.event(Event::AuthState { logged_in: true, is_active: false, device_name: String::new() }, 20_000.);
        assert!(cmds.contains(&Cmd::GetState), "{cmds:?}");
    }

    #[test]
    fn errors_pass_through() {
        let mut t = logged_in();
        let ev = t.event(Event::Error { message: "command requires authentication".into() }, 0.).0;
        assert_eq!(ev, vec![BackendEvent::Error("Soloist: command requires authentication".into())]);
    }

    #[test]
    fn repeat_seen_by_the_position_jumping_back() {
        // A Soloist that restarts the same item without a track_changed
        let mut t = logged_in();
        t.load(A, 10_000, true, 0, 0.);
        soloist_plays(&mut t, A, 10_000, 0.);
        assert_eq!(t.tick(3_000.), vec![BackendEvent::EndingSoon { uri: A.into() }]);
        assert_eq!(t.preload(A), vec![Cmd::AddToQueue { uri: A.into() }]);
        let ev = t
            .event(
                Event::PositionSync { position: Position { position_ms: 0., timestamp_ms: 10_050., speed: 1. } },
                10_050.,
            )
            .0;
        assert_eq!(ev[0], BackendEvent::EndOfTrack { uri: A.into() });
        // The player loads A again: free, and the next round can preload again
        let (_, cmds) = t.load(A, 10_000, true, 0, 10_100.);
        assert!(cmds.is_empty(), "{cmds:?}");
        assert_eq!(t.tick(13_100.), vec![BackendEvent::EndingSoon { uri: A.into() }]);
        assert_eq!(t.preload(A), vec![Cmd::AddToQueue { uri: A.into() }]);
    }

    #[test]
    fn our_queue_entry_is_remembered_until_soloist_plays_it() {
        let mut t = logged_in();
        t.load(A, 10_000, true, 0, 0.);
        soloist_plays(&mut t, A, 10_000, 0.);
        t.tick(2_500.);
        t.preload(B);
        // Previous at the start: A starts over in place; B stays queued once
        let (ev, cmds) = t.load(A, 10_000, true, 0, 2_600.);
        assert_eq!(cmds, vec![Cmd::Seek { position_ms: 0 }]);
        assert_eq!(ev, vec![BackendEvent::Playing { uri: A.into(), position_ms: 0 }]);
        assert_eq!(t.tick(5_000.), vec![BackendEvent::EndingSoon { uri: A.into() }]);
        assert!(t.preload(B).is_empty(), "already in Soloist's queue");
        // A repeat of the same item mid-way isn't a takeover
        assert!(t.event(Event::TrackChanged { item: Some(entity(A, 10_000)) }, 5_100.).0.is_empty());
    }

    #[test]
    fn next_right_after_the_preload_skips_to_it() {
        // Next pressed before Soloist's queue_changed confirmed our entry
        let mut t = logged_in();
        t.load(A, 10_000, true, 0, 0.);
        soloist_plays(&mut t, A, 10_000, 0.);
        t.tick(2_500.);
        assert_eq!(t.preload(B), vec![Cmd::AddToQueue { uri: B.into() }]);
        let (_, cmds) = t.load(B, 10_000, true, 0, 2_600.);
        assert_eq!(cmds, vec![Cmd::SkipNext], "the queued B is used, not played a second time");
        let ev = soloist_plays(&mut t, B, 10_000, 2_700.);
        assert!(ev.iter().all(|e| !matches!(e, BackendEvent::EndOfTrack { .. } | BackendEvent::Error(_))), "{ev:?}");
        // Nothing of ours is queued any more: the next preload goes out
        t.tick(5_000.);
        assert_eq!(t.preload(X), vec![Cmd::AddToQueue { uri: X.into() }]);
    }

    fn reconnect_to(t: &mut Tracker, status: Status, item: Option<&str>, is_active: bool) -> Out {
        t.disconnected(1_000.);
        t.connected();
        t.event(Event::AuthState { logged_in: true, is_active, device_name: String::new() }, 1_000.);
        t.event(
            Event::PlaybackState {
                status,
                item: item.map(|u| entity(u, 100_000)),
                context: None,
                position: Some(Position { position_ms: 500., timestamp_ms: 1_000., speed: 0. }),
                volume: None,
                is_active,
                options: None,
            },
            1_000.,
        )
    }

    #[test]
    fn after_a_reconnect_the_right_reason() {
        let playing_a = || {
            let mut t = logged_in();
            t.load(A, 100_000, true, 0, 0.);
            soloist_plays(&mut t, A, 100_000, 0.);
            t
        };
        // Another app played something else on Soloist meanwhile
        let (ev, cmds) = reconnect_to(&mut playing_a(), Status::Playing, Some(X), true);
        assert!(cmds.iter().all(|c| !matches!(c, Cmd::Play { .. })), "{cmds:?}");
        assert_eq!(ev.last(), Some(&BackendEvent::Error(TAKEN_OVER.into())));
        // Still A, but another device has playback
        let (ev, _) = reconnect_to(&mut playing_a(), Status::Paused, Some(A), false);
        assert_eq!(ev.last(), Some(&BackendEvent::Error(MOVED_AWAY.into())));
        // Soloist restarted: nothing, not active
        let (ev, cmds) = reconnect_to(&mut playing_a(), Status::Idle, None, false);
        assert!(cmds.iter().all(|c| !matches!(c, Cmd::Play { .. })));
        assert_eq!(ev.last(), Some(&BackendEvent::Error(RESTARTED.into())));
        // Still playing A: carry on, nothing said
        let (ev, cmds) = reconnect_to(&mut playing_a(), Status::Playing, Some(A), true);
        assert!(cmds.iter().all(|c| !matches!(c, Cmd::Play { .. })));
        assert!(ev.iter().all(|e| !matches!(e, BackendEvent::Error(_))), "{ev:?}");
    }

    #[test]
    fn our_own_start_of_the_queued_track_keeps_the_entry() {
        // The link dropped while our B waited in Soloist's queue; B is picked
        // before Soloist's queue arrives, so it starts with play, not skip
        let mut t = logged_in();
        t.load(A, 100_000, true, 0, 0.);
        soloist_plays(&mut t, A, 100_000, 0.);
        t.tick(93_000.);
        assert_eq!(t.preload(B), vec![Cmd::AddToQueue { uri: B.into() }]);
        reconnect_to(&mut t, Status::Idle, None, false);
        let (_, cmds) = t.load(B, 10_000, true, 0, 2_000.);
        assert_eq!(cmds, start(B));
        soloist_plays(&mut t, B, 10_000, 2_100.);
        // That was our play, not Soloist taking the queued copy: the copy
        // still waits, so nothing more goes in behind it
        t.tick(10_000.);
        assert!(t.preload(X).is_empty(), "our B is still queued ahead");
    }

    #[test]
    fn a_queue_from_before_our_add_doesnt_drop_the_entry() {
        let queue = |uris: &[&str]| Event::QueueChanged {
            previous: vec![],
            upcoming: uris
                .iter()
                .map(|u| QueueEntry { uid: u.to_string(), source: "queue".into(), item: entity(u, 1) })
                .collect(),
        };
        let preloaded = || {
            let mut t = logged_in();
            t.load(A, 10_000, true, 0, 0.);
            soloist_plays(&mut t, A, 10_000, 0.);
            t.tick(2_500.);
            assert_eq!(t.preload(B), vec![Cmd::AddToQueue { uri: B.into() }]);
            t
        };
        // Built before Soloist handled our add: B isn't in it yet
        let mut t = preloaded();
        t.event(queue(&[]), 2_550.);
        assert_eq!(t.load(B, 10_000, true, 0, 2_600.).1, vec![Cmd::SkipNext]);
        // Confirmed, then answered, then gone: Soloist dropped it
        let mut t = preloaded();
        t.event(queue(&[B]), 2_550.);
        t.event(Event::CommandResult { command: "add_to_queue".into() }, 2_560.);
        t.event(queue(&[]), 2_570.);
        assert_eq!(t.load(B, 10_000, true, 0, 2_600.).1, start(B));
        // Answered without ever showing up: a snapshot without it counts
        let mut t = preloaded();
        t.event(Event::CommandResult { command: "add_to_queue".into() }, 2_560.);
        t.event(queue(&[]), 2_570.);
        assert_eq!(t.load(B, 10_000, true, 0, 2_600.).1, start(B));
        // The add failed: B isn't there, so it's played, not skipped to
        let mut t = preloaded();
        t.event(Event::Error { message: "queue full".into() }, 2_560.);
        assert_eq!(t.load(B, 10_000, true, 0, 2_600.).1, start(B));
    }

    #[test]
    fn a_fresh_start_turns_spotify_repeat_off() {
        let mut t = logged_in();
        // Spotify's repeat was left on from earlier
        t.event(Event::OptionsChanged { options: options("context", false) }, 0.);
        let (_, cmds) = t.load(A, 100_000, true, 0, 0.);
        assert_eq!(cmds, start(A), "repeat off first, then the play");
        // Started part-way: still once, before the play
        let mut t = logged_in();
        let (_, cmds) = t.load(A, 100_000, true, 5_000, 0.);
        assert_eq!(cmds, [start(A), vec![Cmd::Seek { position_ms: 5_000 }]].concat());
        // Soloist's answers settle it; nothing more goes out
        let mut t = logged_in();
        t.load(A, 100_000, true, 0, 0.);
        for c in ["set_repeat_context", "set_repeat_track", "play"] {
            let (ev, cmds) = t.event(Event::CommandResult { command: c.into() }, 10.);
            assert!(ev.is_empty() && cmds.is_empty(), "{ev:?} {cmds:?}");
        }
        let ev = soloist_plays(&mut t, A, 100_000, 20.);
        assert!(ev.iter().all(|e| !matches!(e, BackendEvent::Error(_))), "{ev:?}");
        // A track after it that Markify starts itself (not from Soloist's
        // queue) turns it off again, once
        let (_, cmds) = t.load(B, 100_000, true, 0, 1_000.);
        assert_eq!(cmds, start(B));
    }

    #[test]
    fn a_refused_repeat_command_doesnt_stop_the_start() {
        // A Soloist with nothing loaded may refuse repeat changes: the play
        // after them goes on, and nobody hears about it
        let mut t = logged_in();
        t.load(A, 100_000, true, 0, 0.);
        let (ev, _) = t.event(Event::Error { message: "no active playback".into() }, 5.);
        assert!(ev.is_empty(), "{ev:?}");
        let (ev, _) = t.event(Event::Error { message: "no active playback".into() }, 6.);
        assert!(ev.is_empty(), "{ev:?}");
        let ev = soloist_plays(&mut t, A, 100_000, 20.);
        assert!(ev.contains(&BackendEvent::Playing { uri: A.into(), position_ms: 0 }), "not a takeover: {ev:?}");
        // The play's own error still reaches the owner
        let mut t = logged_in();
        t.load(A, 100_000, true, 0, 0.);
        t.event(Event::CommandResult { command: "set_repeat_context".into() }, 5.);
        t.event(Event::CommandResult { command: "set_repeat_track".into() }, 6.);
        let (ev, _) = t.event(Event::Error { message: "track unavailable".into() }, 7.);
        assert_eq!(ev, vec![BackendEvent::Error("Soloist: track unavailable".into())]);
    }

    /// Soloist's full report of `uri` playing, with Spotify's repeat
    fn state_with_repeat(uri: &str, repeat: &str) -> Event {
        Event::PlaybackState {
            status: Status::Playing,
            item: Some(entity(uri, 100_000)),
            context: Some(entity(uri, 100_000)),
            position: Some(Position { position_ms: 0., timestamp_ms: 20., speed: 1. }),
            volume: Some(40.),
            is_active: true,
            options: Some(options(repeat, false)),
        }
    }

    #[test]
    fn repeat_still_on_after_the_start_goes_off_once() {
        let mut t = logged_in();
        t.load(A, 100_000, true, 0, 0.);
        // The play brought a saved repeat back
        let (_, cmds) = t.event(state_with_repeat(A, "context"), 20.);
        assert_eq!(cmds, vec![Cmd::SetRepeatContext { enabled: false }, Cmd::SetRepeatTrack { enabled: false }]);
        // Once: a phone that turns it on afterwards isn't fought
        let (_, cmds) = t.event(state_with_repeat(A, "track"), 30.);
        assert!(cmds.is_empty(), "{cmds:?}");
        // Off as asked: nothing more
        let mut t = logged_in();
        t.load(A, 100_000, true, 0, 0.);
        let (_, cmds) = t.event(state_with_repeat(A, "off"), 20.);
        assert!(cmds.is_empty(), "{cmds:?}");
        let (_, cmds) = t.event(state_with_repeat(A, "context"), 30.);
        assert!(cmds.is_empty(), "{cmds:?}");
    }

    #[test]
    fn lost_repeat_answers_dont_swallow_a_later_error() {
        // Soloist answers the play but never the repeat commands: the
        // play's answer clears them, so a failed seek still reaches the owner
        let mut t = logged_in();
        t.load(A, 100_000, true, 0, 0.);
        t.event(Event::CommandResult { command: "play".into() }, 5.);
        let (ev, _) = t.event(Event::Error { message: "seek failed".into() }, 7.);
        assert_eq!(ev, vec![BackendEvent::Error("Soloist: seek failed".into())]);
    }

    #[test]
    fn resume_seek_and_preload_send_no_repeat_commands() {
        let mut t = logged_in();
        t.load(A, 10_000, true, 0, 0.);
        soloist_plays(&mut t, A, 10_000, 0.);
        let mut sent = Vec::new();
        sent.extend(t.pause().1);
        sent.extend(t.play(1_000.).1);
        sent.extend(t.seek(2_000).1);
        // Replay of the track Soloist has: a seek
        sent.extend(t.load(A, 10_000, true, 0, 2_100.).1);
        t.tick(2_500.);
        sent.extend(t.preload(B));
        // Next while ours is queued: a skip
        sent.extend(t.load(B, 10_000, true, 0, 2_600.).1);
        soloist_plays(&mut t, B, 10_000, 2_700.);
        // Soloist moving on to our preload by itself: free
        t.tick(10_000.);
        sent.extend(t.preload(X));
        soloist_plays(&mut t, X, 10_000, 12_700.);
        sent.extend(t.load(X, 10_000, true, 0, 12_800.).1);
        assert!(sent.contains(&Cmd::SkipNext) && sent.contains(&Cmd::Seek { position_ms: 0 }), "{sent:?}");
        assert!(!sent.iter().any(is_repeat), "{sent:?}");
        // A reconnect that finds Soloist still on ours carries on without them
        let (_, cmds) = reconnect_to(&mut t, Status::Playing, Some(X), true);
        assert!(!cmds.iter().any(is_repeat), "{cmds:?}");
    }

    #[test]
    fn options_changed_from_elsewhere_is_not_fought() {
        let mut t = logged_in();
        t.load(A, 100_000, true, 0, 0.);
        soloist_plays(&mut t, A, 100_000, 0.);
        assert_eq!(t.options(), None);
        // The owner's phone turns repeat (and shuffle) on
        let (ev, cmds) = t.event(Event::OptionsChanged { options: options("track", true) }, 1_000.);
        assert!(ev.is_empty() && cmds.is_empty(), "{ev:?} {cmds:?}");
        assert_eq!(t.options(), Some(&options("track", true)));
        let (ev, cmds) = t.event(Event::OptionsChanged { options: options("context", false) }, 2_000.);
        assert!(ev.is_empty() && cmds.is_empty(), "{ev:?} {cmds:?}");
        // The full state carries them too
        let (_, cmds) = t.event(
            Event::PlaybackState {
                status: Status::Playing,
                item: Some(entity(A, 100_000)),
                context: None,
                position: Some(Position { position_ms: 3_000., timestamp_ms: 3_000., speed: 1. }),
                volume: None,
                is_active: true,
                options: Some(options("off", true)),
            },
            3_000.,
        );
        assert!(!cmds.iter().any(is_repeat), "{cmds:?}");
        assert_eq!(t.options(), Some(&options("off", true)));
        // Ticking, pausing and resuming don't put it back either
        let mut sent = Vec::new();
        for i in 0..20 {
            t.tick(3_000. + i as f64 * 300.);
        }
        sent.extend(t.pause().1);
        sent.extend(t.play(10_000.).1);
        assert!(!sent.iter().any(is_repeat), "{sent:?}");
    }
}
