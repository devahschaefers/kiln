//! Spotify's songs and the owner's own files, one after another, on this
//! Mac: a player in front of Spotify Connect's ([`crate::connect::player`]).
//!
//! Spotify can't play the files and is never told of them, so while a list
//! with files in it plays, the list is kept here (a [`Queue`]: its order,
//! shuffle, repeat and undo). Its Spotify songs are sent to this Mac's
//! speaker in runs, its files play through [`LocalPlayer`], and never both
//! at once:
//!
//! * before a file starts, the speaker is paused, and said to be;
//! * just before a Spotify song ends with something else due than what
//!   Spotify would play next, this player starts what's due itself.
//!
//! With no file involved there is no [`Session`], and every command goes to
//! Spotify Connect's player as it is. A session ends, without a word to
//! Spotify, as soon as another device plays or someone starts something
//! else on this Mac's speaker. When only the speaker goes (it's starting
//! again for another name, say), the list stays, paused, and files play on;
//! its next Spotify song waits for the speaker. Playback elsewhere is never paused or moved
//! for a file: a file picked while another device plays is refused.

use super::output::{MakeOutput, Volume};
use super::{is_local, LocalSongs};
use crate::connect::cluster::{Playback, Provider};
use crate::connect::player::{MakeSpeaker, RESTARTING};
use crate::connect::{Connect, Snapshot};
use crate::model::Track;
use crate::player::{same_spot, seed, Command, Input, Item, Player, PlayerState, Rename, SpeakerActivity};
use crate::queue::{Queue, Repeat};
use markify_local_files::player::{LocalPlayer, PlayerEvent};
use std::collections::HashSet;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How far before a Spotify song's end the next thing is started, when it
/// isn't what Spotify would play. A pause takes about this long to arrive;
/// later, and the start of the wrong song is heard.
const BEFORE_THE_END: u32 = 250;
/// A song that stopped this close to its end has ended
const AT_THE_END: u32 = 2_500;
/// How many Spotify songs are sent at a time
const RUN: usize = 100;
/// How many rows of the queue show
const ROWS: usize = 60;
/// Past this, Previous starts the song again
const RESTARTS_AFTER: u32 = 3_000;
/// How long a Spotify song has to start
const STARTS: Duration = if cfg!(test) { Duration::from_secs(3) } else { Duration::from_secs(15) };
/// How long a song sent to the speaker is waited for, so it can be paused
const LANDS: Duration = Duration::from_millis(1500);
/// How long the speaker has to fall silent before it's started again, and
/// how long after that
const FALLS_SILENT: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(4) };
/// How often it's asked to
const ASK_AGAIN: Duration = Duration::from_millis(700);
/// A song of ours that starts on the speaker this long after it was sent is
/// late, not somebody else's doing
const LATE: Duration = Duration::from_secs(12);
/// Files in a row that don't play before it gives up
const FAILURES: usize = 10;

const ELSEWHERE: &str = "Local files only play on this Mac";

/// What a context holds, if Markify has it stored: the songs of a playlist,
/// Liked Songs or Local Files, in order
pub type SongsOf = Arc<dyn Fn(&str) -> Option<Vec<Track>> + Send + Sync>;

pub struct LocalPlayback {
    pub songs: LocalSongs,
    pub output: MakeOutput,
    /// What `output` plays at, at first this Mac's volume
    pub volume: Volume,
    pub songs_of: SongsOf,
}

/// Start the player. `connect` and `speaker` are as for
/// [`crate::connect::player::start`].
pub fn start(connect: Connect, speaker: Option<MakeSpeaker>, local: LocalPlayback, on_change: impl Fn() + Send + 'static) -> Player {
    Player::spawn(move |rx, tx, state| {
        let wake = tx.clone();
        let spotify = crate::connect::player::start(connect.clone(), speaker, move || {
            let _ = wake.send(Input::Wake);
        });
        Worker {
            connect,
            spotify,
            local,
            session: None,
            received_queue_edits: 0,
            forwarded_queue_edits: 0,
            queue_refused: None,
            error: None,
            songs_started: 0,
            plays_here: 0,
            tx,
            state,
            on_change: Box::new(on_change),
        }
        .run(rx);
    })
}

struct Worker {
    connect: Connect,
    /// Spotify Connect's player
    spotify: Player,
    local: LocalPlayback,
    session: Option<Session>,
    received_queue_edits: u64,
    /// Those that went to Spotify Connect's player
    forwarded_queue_edits: u64,
    /// Whether the last queue edit was refused here (None: it went to
    /// Spotify Connect's player, which says)
    queue_refused: Option<bool>,
    /// Why what the owner asked for didn't happen
    error: Option<String>,
    /// Numbers the local songs, so one that's gone isn't listened to
    songs_started: u64,
    /// [`Command::PlayHere`]s sent
    plays_here: u64,
    tx: Sender<Input>,
    state: Arc<Mutex<PlayerState>>,
    on_change: Box<dyn Fn() + Send>,
}

/// A list played from here
struct Session {
    queue: Queue,
    /// Queues as they were before each edit, newest last
    undo: Vec<Queue>,
    stage: Stage,
    /// Songs this session had the speaker play, or found lined up on it
    sent: HashSet<String>,
    last_sent: Option<Instant>,
    /// When a song that came late was last paused
    silenced: Option<Instant>,
    /// Local songs in a row that couldn't be played
    failures: usize,
}

/// What the current song is doing
enum Stage {
    /// Nothing: it shows paused at `position_ms`
    Held { position_ms: u32 },
    /// Sent to this Mac's speaker
    Starting(Starting),
    /// Spotify plays (or has paused) it on this Mac's speaker
    OnSpeaker {
        /// It was last seen playing this far in
        reached_ms: u32,
        /// The owner paused it
        paused: bool,
    },
    /// A file, waiting for the speaker to fall silent
    Silencing { since: Instant, asked: Option<Instant>, restarted: bool, position_ms: u32 },
    /// A file, playing or paused
    Local { player: LocalPlayer, number: u64, paused: bool, loading: bool },
}

struct Starting {
    since: Instant,
    position_ms: u32,
    /// Spotify's word from before it was sent doesn't count
    pushes: u64,
    /// What [`PlayerState::plays_here`] is once it was received
    plays_here: u64,
    /// The owner picked this very song: if it doesn't start, nothing else does
    picked: bool,
}

impl Session {
    fn new(mut queue: Queue, shuffle: bool, repeat: Repeat) -> Session {
        queue.shuffle = shuffle;
        queue.repeat = repeat;
        Session { queue, undo: Vec::new(), stage: Stage::Held { position_ms: 0 }, sent: HashSet::new(), last_sent: None, silenced: None, failures: 0 }
    }

    fn current(&self) -> Option<&Track> {
        self.queue.current()
    }

    fn is_late_arrival(&self, uri: &str) -> bool {
        self.sent.contains(uri) && self.last_sent.is_some_and(|at| at.elapsed() < LATE)
    }
}

/// What Spotify says plays, and where
struct Shown {
    playback: Playback,
    /// On this Mac's speaker
    here: bool,
}

impl Shown {
    fn uri(&self) -> &str {
        &self.playback.track.uri
    }
}

impl Worker {
    fn run(mut self, rx: Receiver<Input>) {
        self.publish();
        loop {
            match rx.recv_timeout(self.look_again_in()) {
                Ok(Input::Command(Command::Shutdown)) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Input::Command(c)) => {
                    self.command(c);
                    self.follow();
                    self.publish();
                }
                Ok(Input::Wake) => {
                    self.follow();
                    self.publish();
                }
                Ok(Input::LocalSong(number, event)) => {
                    self.heard(number, event);
                    self.publish();
                }
                Ok(Input::Backend(_)) => {}
                Err(RecvTimeoutError::Timeout) => {
                    if self.follow() {
                        self.publish();
                    }
                }
            }
        }
        // The file's sound first, then Spotify Connect and its speaker
        self.session = None;
        self.spotify.shutdown(Duration::from_secs(10));
    }

    /// Soon while something is waited for, and in time for a song's end
    fn look_again_in(&self) -> Duration {
        const SELDOM: Duration = Duration::from_millis(500);
        const SOON: Duration = Duration::from_millis(40);
        let Some(session) = &self.session else { return Duration::from_secs(5) };
        match &session.stage {
            Stage::Starting(_) | Stage::Silencing { .. } => SOON,
            Stage::OnSpeaker { paused: false, .. } => {
                let snap = self.connect.snapshot();
                let duration = snap.cluster.as_ref().and_then(|c| c.active_playback()).map_or(0, |p| p.duration_ms.max(0) as u32);
                let left = duration.saturating_sub(self.spotify.state().position_ms());
                Duration::from_millis(u64::from(left.saturating_sub(BEFORE_THE_END))).clamp(Duration::from_millis(15), SELDOM)
            }
            _ => SELDOM,
        }
    }

    fn shown(&self, snap: &Snapshot) -> Option<Shown> {
        let cluster = snap.cluster.as_ref().filter(|_| snap.online)?;
        let playback = cluster.active_playback()?.clone();
        let active = cluster.active()?.id.clone();
        let ours = self.spotify.state().devices.iter().any(|d| d.ours && d.id == active);
        Some(Shown { playback, here: ours })
    }

    /// Another device plays
    fn plays_elsewhere(&self) -> bool {
        self.shown(&self.connect.snapshot()).is_some_and(|s| !s.here && s.playback.is_running())
    }

    fn plays_from_file(&self, track: &Track) -> bool {
        self.local.songs.file(&track.uri).is_some()
    }

    /// Can come up in a session
    fn can_come_up(&self, track: &Track) -> bool {
        if is_local(&track.uri) { self.plays_from_file(track) } else { track.playable }
    }

    // --- Following what plays ------------------------------------------

    /// Keep up with Spotify and the clock; true if something changed
    fn follow(&mut self) -> bool {
        let snap = self.connect.snapshot();
        let shown = self.shown(&snap);
        let spotify = self.spotify.state();
        let speaker = spotify.speaker_activity;
        let restarting = matches!(spotify.rename, Some(Rename::UnderWay(_)));
        let Some(session) = &mut self.session else { return false };
        let current = session.current().cloned();
        let running = shown.as_ref().filter(|s| s.playback.is_running());
        if running.is_some_and(|s| !s.here) {
            log::info!("[local] another device plays: this Mac's list is over");
            self.session = None;
            return true;
        }
        match &mut session.stage {
            Stage::Held { .. } | Stage::Local { .. } => {
                let Some(s) = running else { return false };
                if session.is_late_arrival(s.uri()) {
                    if session.silenced.is_none_or(|at| at.elapsed() >= ASK_AGAIN) {
                        session.silenced = Some(Instant::now());
                        self.spotify.send(Command::SilenceSpeaker { restart: false });
                    }
                    return false;
                }
                // The pause may not show yet: its song isn't a new one
                if matches!(session.stage, Stage::Held { .. }) && session.sent.contains(s.uri()) {
                    return false;
                }
                log::info!("[local] something else was started on this Mac's speaker: its list is over");
                self.session = None;
                true
            }
            Stage::Starting(starting) => {
                let Some(current) = current else { return false };
                if restarting {
                    // Not received yet, or held until the speaker is back:
                    // its time to start begins then
                    if spotify.loading || spotify.plays_here < starting.plays_here {
                        (starting.since, starting.pushes) = (Instant::now(), snap.pushes);
                        session.last_sent = Some(Instant::now());
                        return false;
                    }
                    // It went to the speaker that's being stopped
                    session.stage = Stage::Held { position_ms: starting.position_ms };
                    return true;
                }
                let new = snap.pushes > starting.pushes;
                let here = shown.as_ref().filter(|s| new && s.here && s.uri() == current.uri);
                let latest = starting.position_ms.saturating_add(starting.since.elapsed().as_millis() as u32 + 2_000);
                let overdue = starting.since.elapsed() >= STARTS;
                if here.is_some_and(|s| overdue || s.playback.is_running() && snap.position_ms() <= latest) {
                    session.stage = Stage::OnSpeaker { reached_ms: snap.position_ms(), paused: false };
                    session.failures = 0;
                    self.error = None;
                    return true;
                }
                let s = self.spotify.state();
                // One of Spotify's own errors may be about something else:
                // the song gets a moment to start anyway
                let refused = s.plays_here >= starting.plays_here
                    && !s.loading
                    && s.error.is_some()
                    && (snap.error.is_none() || starting.since.elapsed() >= Duration::from_secs(2));
                if !refused && !overdue {
                    return false;
                }
                let picked = starting.picked;
                let position_ms = starting.position_ms;
                let why = s.error.unwrap_or_else(|| format!("Spotify didn't start {}", current.name));
                log::warn!("[local] a Spotify song didn't start: {why}");
                self.error = Some(why);
                self.spotify.send(Command::SilenceSpeaker { restart: false });
                if picked || !self.skip_to_file() {
                    if let Some(session) = &mut self.session {
                        session.stage = Stage::Held { position_ms };
                    }
                }
                true
            }
            Stage::OnSpeaker { reached_ms, paused } => {
                // The speaker is gone, and its song with it
                if speaker == SpeakerActivity::Silent && (restarting || snap.online && shown.is_none()) {
                    log::info!("[local] this Mac's speaker is gone: its list waits");
                    let over = !*paused && current.as_ref().is_some_and(|t| reached_ms.saturating_add(AT_THE_END) >= t.duration_ms as u32);
                    if over {
                        return self.move_on(true);
                    }
                    session.stage = Stage::Held { position_ms: *reached_ms };
                    return true;
                }
                let (Some(current), Some(s)) = (current, shown) else { return false };
                let duration = if s.playback.duration_ms > 0 { s.playback.duration_ms as u32 } else { current.duration_ms as u32 };
                let due = session.queue.peek_next();
                if s.uri() == current.uri {
                    let on_screen = self.spotify.state();
                    if !s.playback.is_running() {
                        // Spotify stopped at the end (it had nothing next)
                        let ended = !*paused && reached_ms.saturating_add(AT_THE_END) >= duration && due.is_some();
                        return ended && self.move_on(true);
                    }
                    *paused = false;
                    if !on_screen.is_current(&current.uri) {
                        return false;
                    }
                    let position = on_screen.position_ms();
                    *reached_ms = position;
                    let Some(due) = due else { return false };
                    let lined_up = s.playback.next.iter().find(|e| e.is_playable_item() && !is_local(&e.uri));
                    let flows = session.queue.repeat != Repeat::One && lined_up.is_some_and(|e| e.uri == due.uri);
                    if flows || position.saturating_add(BEFORE_THE_END) < duration {
                        return false;
                    }
                    return self.move_on(true);
                }
                // Spotify went on by itself, to what was due
                if session.queue.repeat != Repeat::One && due.as_ref().is_some_and(|t| t.uri == s.uri()) {
                    session.queue.advance(true);
                    *reached_ms = 0;
                    return true;
                }
                // … or to something that isn't, a moment before it was stopped
                let autoplay = s.playback.track.provider == Provider::Autoplay;
                if due.is_some() && (autoplay || session.sent.contains(s.uri())) {
                    return self.move_on(true);
                }
                log::info!("[local] {}: this Mac's list is over", if autoplay { "it ended, and Spotify's autoplay goes on" } else { "something else was started on this Mac's speaker" });
                self.session = None;
                true
            }
            Stage::Silencing { since, asked, restarted, position_ms } => {
                let position_ms = *position_ms;
                if speaker == SpeakerActivity::Silent && asked.is_none_or(|at| at.elapsed() > Duration::from_millis(30)) {
                    self.play_file(position_ms);
                    return true;
                }
                // It ends by itself, which takes up to 4 s
                if restarting {
                    *since = Instant::now();
                    return false;
                }
                if since.elapsed() >= FALLS_SILENT {
                    if !*restarted {
                        (*since, *restarted) = (Instant::now(), true);
                        self.spotify.send(Command::SilenceSpeaker { restart: true });
                        return false;
                    }
                    session.stage = Stage::Held { position_ms };
                    self.error = Some("Couldn't pause Spotify on this Mac, so nothing else played".into());
                    return true;
                }
                // One on its way is paused once it's there
                let landed = speaker == SpeakerActivity::Playing || since.elapsed() >= LANDS;
                if landed && !*restarted && asked.is_none_or(|at| at.elapsed() >= ASK_AGAIN) {
                    *asked = Some(Instant::now());
                    self.spotify.send(Command::SilenceSpeaker { restart: false });
                }
                false
            }
        }
    }

    fn heard(&mut self, number: u64, event: PlayerEvent) {
        let Some(session) = &mut self.session else { return };
        let Stage::Local { number: playing, paused, loading, .. } = &mut session.stage else { return };
        if *playing != number {
            return;
        }
        match event {
            PlayerEvent::Playing { .. } => {
                (*paused, *loading) = (false, false);
                session.failures = 0;
            }
            PlayerEvent::Paused { .. } => (*paused, *loading) = (true, false),
            PlayerEvent::Ended => {
                self.move_on(true);
            }
            PlayerEvent::Failed(why) => self.file_failed(&why),
        }
    }

    fn file_failed(&mut self, why: &str) {
        let Some(session) = &mut self.session else { return };
        let name = session.current().map(|t| t.name.clone()).unwrap_or_default();
        log::warn!("[local] a file doesn't play: {why}");
        session.stage = Stage::Held { position_ms: 0 };
        session.failures += 1;
        self.error = Some(format!("Couldn't play {name}"));
        // (Repeat-one would only fail again)
        if session.failures < FAILURES && session.queue.peek_next().is_some() {
            self.move_on(false);
        }
    }

    // --- Playing the current song --------------------------------------

    /// The next song, by itself (`auto`) or because it was asked for. At
    /// the end of the list, the last one stays, paused at its start.
    fn move_on(&mut self, auto: bool) -> bool {
        let Some(session) = &mut self.session else { return false };
        let mut next = session.queue.clone();
        if next.advance(auto).is_none() {
            self.hold_at(0);
            return true;
        }
        session.queue = next;
        self.start_current(0, false);
        true
    }

    /// Stop whatever this session plays; the current song shows paused
    fn hold_at(&mut self, position_ms: u32) {
        let Some(session) = &mut self.session else { return };
        if matches!(session.stage, Stage::Starting(_) | Stage::OnSpeaker { .. }) {
            self.spotify.send(Command::SilenceSpeaker { restart: false });
        }
        session.stage = Stage::Held { position_ms };
    }

    /// Past the Spotify songs to the next file; false if there's none
    fn skip_to_file(&mut self) -> bool {
        let Some(session) = &mut self.session else { return false };
        let mut ahead = session.queue.clone();
        for _ in 0..=ahead.upcoming(usize::MAX).len() {
            match ahead.advance(false) {
                Some(t) if is_local(&t.uri) => {
                    session.queue = ahead;
                    self.start_current(0, false);
                    return true;
                }
                Some(_) => {}
                None => return false,
            }
        }
        false
    }

    fn start_current(&mut self, position_ms: u32, picked: bool) {
        let Some(session) = &mut self.session else { return };
        let Some(current) = session.current().cloned() else {
            session.stage = Stage::Held { position_ms: 0 };
            return;
        };
        if is_local(&current.uri) {
            // (A file that plays stops here, as its stage goes)
            session.stage = Stage::Silencing { since: Instant::now(), asked: None, restarted: false, position_ms };
            // Takes back a play that waits; pauses what plays
            if self.spotify.state().speaker_activity != SpeakerActivity::SongOnItsWay {
                self.spotify.send(Command::SilenceSpeaker { restart: false });
            }
            return;
        }
        // The file before it has to be silent first
        session.stage = Stage::Held { position_ms };
        let mut run = vec![current];
        if session.queue.repeat != Repeat::One {
            for t in session.queue.upcoming(RUN - 1) {
                // A song twice would look like no change at all
                if is_local(&t.uri) || run.iter().any(|r| r.uri == t.uri) {
                    break;
                }
                run.push(t);
            }
        }
        session.sent.extend(run.iter().map(|t| t.uri.clone()));
        self.plays_here += 1;
        self.expect(position_ms, picked);
        self.spotify.send(Command::PlayHere { tracks: run, position_ms });
    }

    /// The current song was just sent to the speaker
    fn expect(&mut self, position_ms: u32, picked: bool) {
        let pushes = self.connect.snapshot().pushes;
        let Some(session) = &mut self.session else { return };
        session.last_sent = Some(Instant::now());
        session.stage = Stage::Starting(Starting { since: Instant::now(), position_ms, pushes, plays_here: self.plays_here, picked });
    }

    /// The speaker is silent: play the current file
    fn play_file(&mut self, position_ms: u32) {
        let Some(session) = &mut self.session else { return };
        let Some(path) = session.current().and_then(|t| self.local.songs.file(&t.uri)) else {
            return self.file_failed("it isn't in the folder any more");
        };
        self.songs_started += 1;
        let number = self.songs_started;
        let events = self.tx.clone();
        let output = self.local.output.clone();
        let started = LocalPlayer::start(
            &path,
            Duration::from_millis(u64::from(position_ms)),
            false,
            move || output(),
            move |event| {
                let _ = events.send(Input::LocalSong(number, event));
            },
        );
        match started {
            Ok(player) => session.stage = Stage::Local { player, number, paused: false, loading: true },
            Err(e) => self.file_failed(&format!("{:#}", e)),
        }
    }

    // --- What the owner asks for ---------------------------------------

    fn forward(&mut self, command: Command) {
        if command.is_queue_edit() {
            self.forwarded_queue_edits += 1;
            self.queue_refused = None;
        }
        self.spotify.send(command);
    }

    /// Hand everything back to Spotify Connect's player, with the shuffle
    /// and repeat the owner had here
    fn end_session(&mut self) {
        let Some(session) = self.session.take() else { return };
        if matches!(session.stage, Stage::Starting(_)) {
            self.spotify.send(Command::SilenceSpeaker { restart: false });
        }
        let s = self.spotify.state();
        // (A speaker that's starting again has neither)
        if s.device.as_ref().is_some_and(|d| d.ours) && !matches!(s.rename, Some(Rename::UnderWay(_))) {
            if s.shuffle != session.queue.shuffle {
                self.spotify.send(Command::Shuffle(session.queue.shuffle));
            }
            if s.repeat != session.queue.repeat {
                self.spotify.send(Command::Repeat(session.queue.repeat));
            }
        }
    }

    /// Play a list from here. Songs that can't play are left out.
    fn start_session(&mut self, context_uri: Option<String>, tracks: Vec<Track>, index: usize) {
        let picked = tracks.get(index).is_some_and(|t| self.can_come_up(t));
        let index = tracks.iter().take(index).filter(|t| self.can_come_up(t)).count();
        let mut tracks: Vec<Track> = tracks.into_iter().filter(|t| self.can_come_up(t)).collect();
        self.local.songs.resolve_all(&mut tracks);
        if tracks.is_empty() {
            return;
        }
        let (shuffle, repeat) = self.modes();
        let mut queue = Queue::new(seed());
        queue.shuffle = shuffle;
        queue.start(context_uri, tracks, index);
        // What was queued by hand is still to come
        let queued = match &self.session {
            Some(s) => s.queue.upcoming(s.queue.manual_len()),
            None => self.queued_on_spotify(),
        };
        queue.add_to_queue(queued);
        // The one before keeps what it sent: its last songs may still land
        let before = self.session.take();
        let mut session = Session::new(queue, shuffle, repeat);
        if let Some(before) = before {
            session.sent = before.sent;
            session.last_sent = before.last_sent;
        }
        self.session = Some(session);
        self.start_current(0, picked);
    }

    /// Songs queued by hand on this Mac's speaker, or waiting for a device
    fn queued_on_spotify(&self) -> Vec<Track> {
        let s = self.spotify.state();
        if s.device.as_ref().is_some_and(|d| !d.ours) {
            return Vec::new();
        }
        s.upcoming.into_iter().take(s.manual).filter(|t| self.can_come_up(t)).collect()
    }

    /// Shuffle and repeat as the owner has them now
    fn modes(&self) -> (bool, Repeat) {
        match &self.session {
            Some(s) => (s.queue.shuffle, s.queue.repeat),
            None => {
                let s = self.spotify.state();
                (s.shuffle, s.repeat)
            }
        }
    }

    fn command(&mut self, command: Command) {
        let edits_queue = command.is_queue_edit();
        if edits_queue {
            self.received_queue_edits += 1;
            self.queue_refused = Some(false);
        }
        if !matches!(command, Command::Volume(_) | Command::RenameSpeaker { .. }) {
            self.error = None;
        }
        match command {
            Command::Volume(v) if self.session.is_some() => {
                self.local.volume.set(v);
                self.spotify.send(Command::SpeakerVolume(v));
            }
            Command::Volume(v) => {
                if self.spotify.state().device.is_none_or(|d| d.ours) {
                    self.local.volume.set(v);
                }
                self.forward(Command::Volume(v));
            }
            Command::PlayContext { context_uri, tracks, index } => self.play_list(context_uri, tracks, index),
            Command::PlayIn { context_uri, track, liked_at } => {
                let stored = (self.local.songs_of)(&context_uri).filter(|songs| songs.iter().any(|t| self.plays_from_file(t)));
                let at = stored.as_ref().and_then(|songs| {
                    let here = |i: &usize| songs.get(*i).is_some_and(|t| t.uri == track.uri);
                    liked_at.filter(here).or_else(|| songs.iter().position(|t| t.uri == track.uri))
                });
                match (stored, at) {
                    (Some(songs), Some(at)) => self.play_list(Some(context_uri), songs, at),
                    _ if is_local(&track.uri) => self.play_list(None, vec![*track], 0),
                    _ => {
                        self.end_session();
                        self.forward(Command::PlayIn { context_uri, track, liked_at });
                    }
                }
            }
            Command::Stop => {
                self.session = None;
                self.forward(Command::Stop);
            }
            Command::RenameSpeaker { .. } => self.forward(command),
            Command::Play | Command::Toggle | Command::Resume { .. } if self.session.is_none() => self.resume(command),
            c if self.session.is_some() => self.session_command(c),
            c if edits_queue => self.edit_spotify_queue(c),
            c => self.forward(c),
        }
    }

    fn play_list(&mut self, context_uri: Option<String>, tracks: Vec<Track>, index: usize) {
        let start_is_local = tracks.get(index).is_some_and(|t| is_local(&t.uri));
        if start_is_local && !tracks.get(index).is_some_and(|t| self.plays_from_file(t)) {
            self.error = Some("That song's file isn't in the Local Files folder".into());
            return;
        }
        let has_files = tracks.iter().any(|t| self.plays_from_file(t));
        let active_elsewhere = self.session.is_none() && self.spotify.state().device.is_some_and(|d| !d.ours);
        if start_is_local && self.plays_elsewhere() {
            self.error = Some(ELSEWHERE.into());
        } else if has_files && (start_is_local || !active_elsewhere) {
            self.start_session(context_uri, tracks, index);
        } else {
            // Spotify's alone. A file's name stays out of a list sent to it.
            self.end_session();
            let index = tracks.iter().take(index).filter(|t| !is_local(&t.uri)).count();
            let tracks = tracks.into_iter().filter(|t| !is_local(&t.uri)).collect();
            self.forward(Command::PlayContext { context_uri, tracks, index });
        }
    }

    /// Play what's loaded, with no session (`pressed`: play, toggle or
    /// resume). A list with files in it that Spotify stopped in on this Mac
    /// (Markify was closed since) goes on from here, files and all.
    /// Anything else goes as it was pressed: Spotify Connect's player knows
    /// best what it means.
    fn resume(&mut self, pressed: Command) {
        let s = self.spotify.state();
        let otherwise = match &pressed {
            Command::Resume { otherwise } => otherwise.as_deref(),
            _ => None,
        };
        if s.unknown {
            // Files play without Spotify
            let starts_with_file = match otherwise {
                Some(Command::PlayContext { tracks, index, .. }) => tracks.get(*index).is_some_and(|t| self.plays_from_file(t)),
                Some(Command::PlayIn { track, .. }) => self.plays_from_file(track),
                _ => false,
            };
            return match pressed {
                Command::Resume { otherwise: Some(c) } if starts_with_file => self.command(*c),
                pressed => self.forward(pressed),
            };
        }
        let waits_for_device = !s.loaded() && !s.upcoming.is_empty();
        if s.playing || s.loading || waits_for_device || s.device.as_ref().is_some_and(|d| !d.ours) {
            return self.forward(pressed);
        }
        match pressed {
            Command::Resume { otherwise: Some(c) } if !s.loaded() => self.command(*c),
            pressed => {
                if !self.resume_list_with_files(&s) {
                    self.forward(pressed);
                }
            }
        }
    }

    fn resume_list_with_files(&mut self, s: &PlayerState) -> bool {
        let snap = self.connect.snapshot();
        let Some(p) = snap.cluster.as_ref().and_then(|c| c.playback.clone()) else { return false };
        let context = s.context_uri.clone().or(p.context_uri.clone());
        let stored = context.as_deref().and_then(|uri| (self.local.songs_of)(uri)).unwrap_or_default();
        let from_file = self.local.songs.file(&p.track.uri).is_some();
        if !from_file && !stored.iter().any(|t| self.plays_from_file(t)) {
            return false;
        }
        let Some(mut queue) = self.queue_as_shown(s, &p, context, stored) else { return false };
        queue.repeat = s.repeat;
        let (position_ms, shuffle, repeat) = (snap.position_ms(), queue.shuffle, queue.repeat);
        let mut session = Session::new(queue, shuffle, repeat);
        session.sent = p.next.iter().map(|e| e.uri.clone()).chain([p.track.uri.clone()]).collect();
        self.session = Some(session);
        if from_file {
            self.start_current(position_ms, true);
        } else {
            self.expect(position_ms, true);
            self.spotify.send(Command::Play);
        }
        true
    }

    /// Spotify's queue, as one kept here: the whole list when its order is
    /// known, else the songs Spotify has lined up
    fn queue_as_shown(&self, s: &PlayerState, p: &Playback, context: Option<String>, mut stored: Vec<Track>) -> Option<Queue> {
        self.local.songs.resolve_all(&mut stored);
        let stored: Vec<Track> = stored.into_iter().filter(|t| self.can_come_up(t)).collect();
        let mut queue = Queue::new(seed());
        let in_context = !matches!(p.track.provider, Provider::Queue | Provider::Autoplay);
        let at = stored.iter().position(|t| t.uri == p.track.uri).filter(|_| in_context);
        let queued = self.queued_on_spotify();
        match at {
            // Nothing lined up to go by: it's shuffled afresh
            Some(at) if !p.shuffle || s.upcoming.is_empty() => {
                queue.shuffle = p.shuffle;
                queue.start(context, stored, at);
            }
            _ => {
                let current = s.track.clone().or_else(|| stored.iter().find(|t| t.uri == p.track.uri).cloned())?;
                let lined_up = s.upcoming.iter().take(s.upcoming.len() - s.autoplay).skip(s.manual);
                let mut tracks = vec![current];
                tracks.extend(lined_up.filter(|t| self.can_come_up(t)).cloned());
                self.local.songs.resolve_all(&mut tracks);
                queue.start(context, tracks, 0);
                queue.shuffle = p.shuffle;
            }
        }
        queue.add_to_queue(queued);
        Some(queue)
    }

    /// A queue edit with no session: Spotify's queue, unless files go in it
    fn edit_spotify_queue(&mut self, command: Command) {
        let tracks = match &command {
            Command::PlayNext(t) | Command::AddToQueue(t) => t,
            Command::InsertQueued { tracks, .. } | Command::Place { tracks, .. } => tracks,
            _ => return self.forward(command),
        };
        if !tracks.iter().any(|t| is_local(&t.uri)) {
            return self.forward(command);
        }
        let s = self.spotify.state();
        let any_file = tracks.iter().any(|t| self.plays_from_file(t));
        let elsewhere = s.device.as_ref().is_some_and(|d| !d.ours);
        if elsewhere || !any_file {
            if let Some(command) = without_files(command) {
                self.forward(command);
            }
            self.error = Some(if any_file { ELSEWHERE.into() } else { "That song's file isn't in the Local Files folder".into() });
            self.queue_refused = Some(true);
            return;
        }
        // (As Spotify Connect's player answers for its own songs)
        if s.loading && matches!(s.rename, Some(Rename::UnderWay(_))) {
            self.error = Some(RESTARTING.into());
            self.queue_refused = Some(true);
            return;
        }
        // Spotify's queue goes on from here, with the files in it
        let snap = self.connect.snapshot();
        let playback = snap.cluster.as_ref().filter(|_| s.loaded()).and_then(|c| c.active_playback().cloned());
        let adopted = playback.as_ref().and_then(|p| {
            let stored = s.context_uri.as_deref().and_then(|uri| (self.local.songs_of)(uri)).unwrap_or_default();
            self.queue_as_shown(&s, p, s.context_uri.clone(), stored)
        });
        let mut session = match (adopted, &playback) {
            (Some(queue), Some(p)) => {
                let shuffle = queue.shuffle;
                let mut session = Session::new(queue, shuffle, s.repeat);
                session.sent = p.next.iter().map(|e| e.uri.clone()).chain([p.track.uri.clone()]).collect();
                session.stage = Stage::OnSpeaker { reached_ms: snap.position_ms(), paused: !p.is_running() };
                session
            }
            _ => {
                let mut queue = Queue::new(seed());
                queue.add_to_queue(self.queued_on_spotify());
                Session::new(queue, s.shuffle, s.repeat)
            }
        };
        session.last_sent = None;
        self.session = Some(session);
        self.session_command(command);
    }

    fn edit_queue(&mut self, edit: impl FnOnce(&mut Queue)) {
        let Some(session) = &mut self.session else { return };
        let before = session.queue.clone();
        edit(&mut session.queue);
        if session.queue != before {
            session.undo.push(before);
            if session.undo.len() > 30 {
                session.undo.remove(0);
            }
        }
    }

    /// Those of `tracks` that play, as the queue holds them
    fn queueable(&mut self, mut tracks: Vec<Track>) -> Vec<Track> {
        tracks.retain(|t| self.can_come_up(t));
        self.local.songs.resolve_all(&mut tracks);
        tracks
    }

    fn session_command(&mut self, command: Command) {
        let shown = self.state.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(session) = &mut self.session else { return };
        match command {
            Command::Toggle if shown.playing => self.session_command(Command::Pause),
            Command::Play | Command::Toggle | Command::Resume { .. } => match &mut session.stage {
                Stage::Held { position_ms } => {
                    let position_ms = *position_ms;
                    if session.queue.current().is_none() {
                        session.queue.advance(false);
                    }
                    self.start_current(position_ms, true);
                }
                Stage::OnSpeaker { paused, .. } => {
                    *paused = false;
                    self.spotify.send(Command::Resume { otherwise: None });
                }
                Stage::Local { player, paused, .. } => {
                    *paused = false;
                    player.resume();
                }
                Stage::Starting(_) | Stage::Silencing { .. } => {}
            },
            Command::Pause => match &mut session.stage {
                Stage::Held { .. } => {}
                Stage::OnSpeaker { paused, .. } => {
                    *paused = true;
                    self.spotify.send(Command::Pause);
                }
                Stage::Local { player, paused, .. } => {
                    *paused = true;
                    player.pause();
                }
                Stage::Starting(Starting { position_ms, .. }) | Stage::Silencing { position_ms, .. } => {
                    let position_ms = *position_ms;
                    self.hold_at(position_ms);
                }
            },
            Command::Seek(ms) => match &mut session.stage {
                Stage::Held { position_ms } | Stage::Silencing { position_ms, .. } => *position_ms = ms,
                Stage::Starting(_) => self.start_current(ms, true),
                Stage::OnSpeaker { reached_ms, .. } => {
                    *reached_ms = ms;
                    self.spotify.send(Command::Seek(ms));
                }
                Stage::Local { player, .. } => player.seek(Duration::from_millis(u64::from(ms))),
            },
            Command::Next => {
                // Past the end, Spotify's autoplay goes on after one of its songs
                let on_speaker = matches!(session.stage, Stage::OnSpeaker { .. });
                if on_speaker && session.queue.upcoming(1).is_empty() {
                    self.end_session();
                    self.spotify.send(Command::Next);
                } else {
                    self.move_on(false);
                }
            }
            Command::Previous => {
                if shown.position_ms() > RESTARTS_AFTER {
                    self.session_command(Command::Seek(0));
                } else {
                    session.queue.back();
                    self.start_current(0, false);
                }
            }
            Command::Shuffle(on) => session.queue.set_shuffle(on),
            Command::Repeat(repeat) => session.queue.repeat = repeat,
            Command::PlayNext(tracks) => {
                let tracks = self.queueable(tracks);
                self.edit_queue(|q| q.play_next(tracks));
            }
            Command::AddToQueue(tracks) => {
                let tracks = self.queueable(tracks);
                self.edit_queue(|q| q.add_to_queue(tracks));
            }
            Command::InsertQueued { tracks, at } => {
                let tracks = self.queueable(tracks);
                self.edit_queue(|q| q.insert_manual(at, tracks));
            }
            Command::Place { tracks, front } => {
                let tracks = self.queueable(tracks);
                self.edit_queue(|q| if front { q.play_next(tracks) } else { q.add_to_queue(tracks) });
                if self.session.as_ref().is_some_and(|s| s.current().is_none()) {
                    self.session_command(Command::PlayQueued(0));
                }
            }
            Command::RemoveQueuedMany(rows) => self.edit_queue(|q| q.remove_many(rows)),
            Command::MoveQueued { from, to } => self.edit_queue(|q| q.move_upcoming(from, to)),
            Command::MoveQueuedMany { from, to } => self.edit_queue(|q| q.move_many_to_manual(from, to)),
            Command::ClearQueue => self.edit_queue(|q| q.clear_manual()),
            Command::PlayQueued(row) => {
                if row < session.queue.upcoming(ROWS).len() {
                    for _ in 0..=row {
                        session.queue.advance(false);
                    }
                    self.start_current(0, true);
                }
            }
            Command::Undo => {
                let Some(mut previous) = session.undo.pop() else { return };
                if same_spot(&previous, &session.queue) {
                    previous.keep_modes_of(&session.queue);
                    session.queue = previous;
                } else {
                    session.undo.clear();
                }
            }
            Command::Transfer(to) => {
                let ours = shown.devices.iter().any(|d| d.ours && d.id == to);
                if ours {
                    return;
                }
                // Spotify moves the song it has; a file, or a song it
                // hasn't got to yet, stays
                let snap = self.connect.snapshot();
                let has = snap.cluster.as_ref().and_then(|c| c.playback.as_ref()).map(|p| p.track.uri.as_str());
                let spotify_has_it = session.current().is_some_and(|t| !is_local(&t.uri) && has == Some(&t.uri));
                if spotify_has_it {
                    self.end_session();
                    self.forward(Command::Transfer(to));
                } else {
                    self.error = Some(ELSEWHERE.into());
                }
            }
            // Handled before they get here, or Spotify Connect's alone
            Command::PlayContext { .. }
            | Command::PlayIn { .. }
            | Command::PlayHere { .. }
            | Command::Volume(_)
            | Command::SpeakerVolume(_)
            | Command::SilenceSpeaker { .. }
            | Command::RenameSpeaker { .. }
            | Command::Stop
            | Command::Shutdown => {}
        }
    }

    // --- What shows ----------------------------------------------------

    fn publish(&mut self) {
        let mut s = self.spotify.state();
        let elsewhere = s.device.as_ref().is_some_and(|d| !d.ours);
        // This Mac's volume is the speaker's, when there is one
        if s.speaker_name.is_some() && !elsewhere && self.session.is_none() {
            self.local.volume.set(s.volume);
        } else if s.speaker_name.is_none() && !elsewhere {
            s.volume = self.local.volume.get();
        }
        s.queue_settled += self.received_queue_edits - self.forwarded_queue_edits;
        s.answers_queue = true;
        s.queue_refused = self.queue_refused.unwrap_or(s.queue_refused);
        s.error_as_is = true;
        if let Some(session) = &self.session {
            s = self.session_state(session, s);
        } else {
            self.local.songs.resolve_all(&mut s.upcoming);
            for t in s.track.iter_mut().chain(s.last.iter_mut()) {
                self.local.songs.resolve(t);
            }
        }
        if self.error.is_some() {
            s.error = self.error.clone();
        }
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = s;
        (self.on_change)();
    }

    fn session_state(&self, session: &Session, spotify: PlayerState) -> PlayerState {
        let mut s = PlayerState {
            track: session.current().cloned(),
            volume: self.local.volume.get(),
            shuffle: session.queue.shuffle,
            repeat: session.queue.repeat,
            context_uri: session.queue.context_uri.clone(),
            upcoming: session.queue.upcoming(ROWS),
            can_undo: session.undo.last().is_some_and(|q| same_spot(q, &session.queue)),
            here: session.current().is_some(),
            devices: spotify.devices.clone(),
            answers_queue: true,
            error_as_is: true,
            queue_settled: spotify.queue_settled,
            queue_refused: spotify.queue_refused,
            rename: spotify.rename.clone(),
            speaker_name: spotify.speaker_name.clone(),
            speaker_activity: spotify.speaker_activity,
            plays_here: spotify.plays_here,
            last: spotify.last.clone().filter(|_| session.current().is_none()),
            ..Default::default()
        };
        s.item = s.track.as_ref().map(|t| Item::of(&t.uri));
        s.manual = session.queue.manual_len().min(s.upcoming.len());
        s.editable = session.queue.upcoming_len().min(s.upcoming.len());
        for d in &mut s.devices {
            d.active = d.ours && s.item.is_some();
        }
        s.device = s.devices.iter().find(|d| d.active).cloned();
        let now = Instant::now();
        match &session.stage {
            Stage::Held { position_ms } => s.with_position(*position_ms, now),
            Stage::Starting(Starting { position_ms, .. }) | Stage::Silencing { position_ms, .. } => {
                (s.playing, s.loading) = (true, true);
                s.with_position(*position_ms, now)
            }
            Stage::OnSpeaker { reached_ms, .. } => {
                // Spotify's word on it, once it's about this song
                if spotify.is_current(session.current().map_or("", |t| &t.uri)) {
                    (s.playing, s.loading, s.offline) = (spotify.playing, spotify.loading, spotify.offline);
                    s.error = spotify.error.clone();
                    s.with_position(spotify.position_ms(), now)
                } else {
                    s.playing = true;
                    s.with_position(*reached_ms, now)
                }
            }
            Stage::Local { player, paused, loading, .. } => {
                (s.playing, s.loading) = (!paused, *loading && !paused);
                s.with_position(player.position().as_millis() as u32, now)
            }
        }
    }
}

/// `command` with only Spotify's songs in it (None: there are none)
fn without_files(command: Command) -> Option<Command> {
    let only_spotify = |tracks: Vec<Track>| -> Option<Vec<Track>> {
        let tracks: Vec<Track> = tracks.into_iter().filter(|t| !is_local(&t.uri)).collect();
        (!tracks.is_empty()).then_some(tracks)
    };
    Some(match command {
        Command::PlayNext(tracks) => Command::PlayNext(only_spotify(tracks)?),
        Command::AddToQueue(tracks) => Command::AddToQueue(only_spotify(tracks)?),
        Command::InsertQueued { tracks, at } => Command::InsertQueued { tracks: only_spotify(tracks)?, at },
        Command::Place { tracks, front } => Command::Place { tracks: only_spotify(tracks)?, front },
        command => command,
    })
}

#[cfg(test)]
mod tests;
