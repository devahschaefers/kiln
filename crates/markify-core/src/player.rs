//! The player: a queue, a backend that makes sound (or doesn't), and a state
//! snapshot the UI reads whenever it hears that something changed.
//!
//! Commands go to one worker thread, which drives the backend and listens
//! to what it reports (playing, paused, the track ended). The UI never waits
//! on it: it sends commands and re-reads [`Player::state`] when the change
//! callback fires.

use crate::model::Track;
use crate::queue::{Queue, Repeat};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What a backend reports back
#[derive(Clone, Debug, PartialEq)]
pub enum BackendEvent {
    /// Fetching and decoding the track
    Loading { uri: String },
    Playing { uri: String, position_ms: u32 },
    Paused { uri: String, position_ms: u32 },
    /// A position report while playing (also after a seek)
    Position { uri: String, position_ms: u32 },
    /// Close to the end: a good moment to preload the next one
    EndingSoon { uri: String },
    EndOfTrack { uri: String },
    /// Can't be played (region, removed); the player skips it
    Unavailable { uri: String },
    Error(String),
}

pub type EventSink = Box<dyn Fn(BackendEvent) + Send + Sync>;

/// Something that turns a track URI into (possibly silent) audio
pub trait Backend: Send {
    fn load(&mut self, track: &Track, play: bool, position_ms: u32);
    fn preload(&mut self, _track: &Track) {}
    fn play(&mut self);
    fn pause(&mut self);
    fn seek(&mut self, position_ms: u32);
    fn stop(&mut self);
    /// 0.0..=1.0
    fn set_volume(&mut self, volume: f32);
    /// Called every few hundred ms by the worker (the simulated backend
    /// keeps its clock here)
    fn tick(&mut self) {}
}

#[derive(Clone, Debug, Default)]
pub struct PlayerState {
    pub track: Option<Track>,
    pub playing: bool,
    pub loading: bool,
    /// Position when `at` was taken; see [`PlayerState::position_ms`]
    position_ms: u32,
    at: Option<Instant>,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub context_uri: Option<String>,
    pub upcoming: Vec<Track>,
    /// How many of `upcoming` were queued by hand
    pub manual: usize,
    /// What [`Command::Undo`] would take back ("Add “…”", "Remove “…”")
    pub undo: Option<String>,
    pub error: Option<String>,
}

impl PlayerState {
    /// The position now, run forward from the last report while playing
    pub fn position_ms(&self) -> u32 {
        let mut ms = self.position_ms;
        if self.playing && !self.loading {
            if let Some(at) = self.at {
                ms = ms.saturating_add(at.elapsed().as_millis() as u32);
            }
        }
        match &self.track {
            Some(t) => ms.min(t.duration_ms as u32),
            None => ms,
        }
    }

    pub fn fraction(&self) -> f32 {
        match &self.track {
            Some(t) if t.duration_ms > 0 => self.position_ms() as f32 / t.duration_ms as f32,
            _ => 0.,
        }
    }

    pub fn is_current(&self, uri: &str) -> bool {
        self.track.as_ref().is_some_and(|t| t.uri == uri)
    }
}

pub enum Command {
    /// Play `tracks` from `index`, from the given context
    PlayContext { context_uri: Option<String>, tracks: Vec<Track>, index: usize },
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Seek(u32),
    Volume(f32),
    Shuffle(bool),
    Repeat(Repeat),
    Enqueue(Track),
    /// Play these now; the context carries on after them
    PlayNow(Vec<Track>),
    /// Queue at the front: right after the current track
    PlayNext(Vec<Track>),
    /// Queue at the back
    AddToQueue(Vec<Track>),
    /// Move an upcoming track (indices into [`PlayerState::upcoming`])
    MoveQueued { from: usize, to: usize },
    /// Take an upcoming track out
    RemoveQueued(usize),
    /// Take several upcoming tracks out as one undoable edit (indices into
    /// [`PlayerState::upcoming`], any order)
    RemoveQueuedMany(Vec<usize>),
    /// Play upcoming track `i` now, dropping the ones before it as Next
    /// would; undo puts them back after the current track
    PlayQueued(usize),
    /// Empty the hand-made queue
    ClearQueue,
    /// Take back the latest queue edit
    Undo,
    Stop,
    Shutdown,
}

enum Input {
    Command(Command),
    Backend(BackendEvent),
}

#[derive(Clone)]
pub struct Player {
    tx: Sender<Input>,
    state: Arc<Mutex<PlayerState>>,
}

impl Player {
    /// Start the worker. `make_backend` gets the sink its events go to;
    /// `on_change` runs (on the worker thread) after every state change.
    pub fn start(
        make_backend: impl FnOnce(EventSink) -> Box<dyn Backend> + Send + 'static,
        on_change: impl Fn() + Send + 'static,
    ) -> Player {
        let (tx, rx) = channel();
        let state = Arc::new(Mutex::new(PlayerState { volume: 0.7, ..Default::default() }));
        let events = tx.clone();
        let sink: EventSink = Box::new(move |e| {
            let _ = events.send(Input::Backend(e));
        });
        let worker_state = state.clone();
        std::thread::Builder::new()
            .name("markify-player".into())
            .spawn(move || {
                let backend = make_backend(sink);
                Worker { backend, queue: Queue::new(seed()), state: worker_state, on_change: Box::new(on_change) }.run(rx)
            })
            .expect("spawn player");
        Player { tx, state }
    }

    pub fn send(&self, command: Command) {
        let _ = self.tx.send(Input::Command(command));
    }

    pub fn state(&self) -> PlayerState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

fn seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1)
}

struct Worker {
    backend: Box<dyn Backend>,
    queue: Queue,
    state: Arc<Mutex<PlayerState>>,
    on_change: Box<dyn Fn() + Send>,
}

impl Worker {
    fn run(mut self, rx: Receiver<Input>) {
        loop {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Input::Command(Command::Shutdown)) => {
                    self.backend.stop();
                    return;
                }
                Ok(Input::Command(c)) => self.command(c),
                Ok(Input::Backend(e)) => self.event(e),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.backend.stop();
                    return;
                }
            }
            self.backend.tick();
        }
    }

    fn update(&self, f: impl FnOnce(&mut PlayerState)) {
        {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut s);
        }
        (self.on_change)();
    }

    /// Copy the queue's view into the snapshot
    fn sync_queue(&self, s: &mut PlayerState) {
        s.track = self.queue.current().cloned();
        s.shuffle = self.queue.shuffle;
        s.repeat = self.queue.repeat;
        s.context_uri = self.queue.context_uri.clone();
        s.upcoming = self.queue.upcoming(50);
        s.manual = self.queue.manual_len();
        s.undo = self.queue.undo_label().map(str::to_string);
    }

    fn load_current(&mut self, play: bool) {
        match self.queue.current().cloned() {
            Some(track) => {
                self.backend.load(&track, play, 0);
                self.update(|s| {
                    s.position_ms = 0;
                    s.at = Some(Instant::now());
                    s.playing = play;
                    s.loading = true;
                    s.error = None;
                });
            }
            None => {
                self.backend.stop();
                self.update(|s| {
                    s.playing = false;
                    s.loading = false;
                    s.position_ms = 0;
                });
            }
        }
        self.publish_queue();
    }

    fn publish_queue(&self) {
        {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            self.sync_queue(&mut s);
        }
        (self.on_change)();
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::PlayContext { context_uri, tracks, index } => {
                self.queue.start(context_uri, tracks, index);
                self.load_current(true);
            }
            Command::Play => {
                if self.state().track.is_some() {
                    self.backend.play();
                    self.update(|s| {
                        s.position_ms = s.position_ms();
                        s.at = Some(Instant::now());
                        s.playing = true;
                    });
                }
            }
            Command::Pause => {
                self.backend.pause();
                self.update(|s| {
                    s.position_ms = s.position_ms();
                    s.at = Some(Instant::now());
                    s.playing = false;
                });
            }
            Command::Toggle => {
                let playing = self.state().playing;
                self.command(if playing { Command::Pause } else { Command::Play });
            }
            Command::Next => {
                let play = self.state().playing || self.state().track.is_some();
                self.queue.advance(false);
                self.load_current(play);
            }
            Command::Previous => {
                // Past the first few seconds, Previous restarts the track
                if self.state().position_ms() > 3_000 {
                    self.command(Command::Seek(0));
                } else {
                    let play = self.state().track.is_some();
                    self.queue.back();
                    self.load_current(play);
                }
            }
            Command::Seek(ms) => {
                self.backend.seek(ms);
                self.update(|s| {
                    s.position_ms = ms;
                    s.at = Some(Instant::now());
                });
            }
            Command::Volume(v) => {
                let v = v.clamp(0., 1.);
                self.backend.set_volume(v);
                self.update(|s| s.volume = v);
            }
            Command::Shuffle(on) => {
                self.queue.set_shuffle(on);
                self.publish_queue();
            }
            Command::Repeat(r) => {
                self.queue.repeat = r;
                self.publish_queue();
            }
            Command::Enqueue(t) => {
                self.queue.enqueue(t);
                self.publish_queue();
            }
            Command::PlayNow(tracks) => {
                if !tracks.is_empty() {
                    self.queue.play_now(tracks);
                    self.load_current(true);
                }
            }
            Command::PlayNext(tracks) => {
                self.queue.play_next(tracks);
                self.publish_queue();
            }
            Command::AddToQueue(tracks) => {
                self.queue.add_to_end(tracks);
                self.publish_queue();
            }
            Command::MoveQueued { from, to } => {
                if self.queue.move_upcoming(from, to) {
                    self.publish_queue();
                }
            }
            Command::RemoveQueued(i) => {
                if self.queue.remove_upcoming(i).is_some() {
                    self.publish_queue();
                }
            }
            Command::RemoveQueuedMany(indices) => {
                if !self.queue.remove_upcoming_many(&indices).is_empty() {
                    self.publish_queue();
                }
            }
            Command::PlayQueued(i) => {
                if self.queue.jump(i).is_some() {
                    self.load_current(true);
                }
            }
            Command::ClearQueue => {
                self.queue.clear_manual();
                self.publish_queue();
            }
            Command::Undo => {
                if let Some(what) = self.queue.undo() {
                    log::info!("undo: {what}");
                    self.publish_queue();
                }
            }
            Command::Stop => {
                self.backend.stop();
                self.queue.clear();
                self.update(|s| {
                    s.track = None;
                    s.playing = false;
                    s.loading = false;
                    s.position_ms = 0;
                    s.upcoming.clear();
                    s.manual = 0;
                    s.undo = None;
                });
            }
            Command::Shutdown => {}
        }
    }

    fn state(&self) -> PlayerState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn event(&mut self, event: BackendEvent) {
        let current = self.queue.current().map(|t| t.uri.clone());
        let is_current = |uri: &str| current.as_deref() == Some(uri);
        match event {
            BackendEvent::Loading { uri } if is_current(&uri) => self.update(|s| s.loading = true),
            BackendEvent::Playing { uri, position_ms } if is_current(&uri) => self.update(|s| {
                s.loading = false;
                s.playing = true;
                s.position_ms = position_ms;
                s.at = Some(Instant::now());
            }),
            BackendEvent::Paused { uri, position_ms } if is_current(&uri) => self.update(|s| {
                s.loading = false;
                s.playing = false;
                s.position_ms = position_ms;
                s.at = Some(Instant::now());
            }),
            BackendEvent::Position { uri, position_ms } if is_current(&uri) => self.update(|s| {
                s.position_ms = position_ms;
                s.at = Some(Instant::now());
            }),
            BackendEvent::EndingSoon { uri } if is_current(&uri) => {
                if let Some(next) = self.queue.peek_next() {
                    self.backend.preload(&next);
                }
            }
            BackendEvent::EndOfTrack { uri } if is_current(&uri) => {
                self.queue.advance(true);
                self.load_current(true);
            }
            BackendEvent::Unavailable { uri } if is_current(&uri) => {
                log::warn!("unavailable, skipping: {uri}");
                self.queue.advance(false);
                self.load_current(true);
            }
            BackendEvent::Error(e) => {
                log::error!("player: {e}");
                self.update(|s| {
                    s.error = Some(e);
                    s.loading = false;
                });
            }
            // About a track we've since moved on from
            _ => {}
        }
    }
}

/// A backend that plays nothing and keeps time: fixture mode, and tests
pub struct SimBackend {
    sink: EventSink,
    track: Option<(String, u32)>,
    position_ms: u32,
    since: Option<Instant>,
    ending_sent: bool,
}

impl SimBackend {
    pub fn new(sink: EventSink) -> Self {
        SimBackend { sink, track: None, position_ms: 0, since: None, ending_sent: false }
    }

    fn position(&self) -> u32 {
        self.position_ms + self.since.map(|s| s.elapsed().as_millis() as u32).unwrap_or(0)
    }
}

impl Backend for SimBackend {
    fn load(&mut self, track: &Track, play: bool, position_ms: u32) {
        if !track.playable {
            (self.sink)(BackendEvent::Unavailable { uri: track.uri.clone() });
            return;
        }
        self.track = Some((track.uri.clone(), track.duration_ms as u32));
        self.position_ms = position_ms;
        self.since = play.then(Instant::now);
        self.ending_sent = false;
        let uri = track.uri.clone();
        (self.sink)(if play { BackendEvent::Playing { uri, position_ms } } else { BackendEvent::Paused { uri, position_ms } });
    }

    fn play(&mut self) {
        if let Some((uri, _)) = &self.track {
            if self.since.is_none() {
                self.since = Some(Instant::now());
            }
            (self.sink)(BackendEvent::Playing { uri: uri.clone(), position_ms: self.position() });
        }
    }

    fn pause(&mut self) {
        self.position_ms = self.position();
        self.since = None;
        if let Some((uri, _)) = &self.track {
            (self.sink)(BackendEvent::Paused { uri: uri.clone(), position_ms: self.position_ms });
        }
    }

    fn seek(&mut self, position_ms: u32) {
        self.position_ms = position_ms;
        if self.since.is_some() {
            self.since = Some(Instant::now());
        }
        if let Some((uri, _)) = &self.track {
            (self.sink)(BackendEvent::Position { uri: uri.clone(), position_ms });
        }
    }

    fn stop(&mut self) {
        self.track = None;
        self.since = None;
    }

    fn set_volume(&mut self, _volume: f32) {}

    fn tick(&mut self) {
        let Some((uri, duration)) = self.track.clone() else { return };
        let pos = self.position();
        if !self.ending_sent && pos + 10_000 >= duration {
            self.ending_sent = true;
            (self.sink)(BackendEvent::EndingSoon { uri: uri.clone() });
        }
        if pos >= duration {
            self.track = None;
            self.since = None;
            (self.sink)(BackendEvent::EndOfTrack { uri });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AlbumRef, Art};

    fn track(i: usize, ms: u64) -> Track {
        Track {
            uri: format!("spotify:track:{i}"),
            name: format!("T{i}"),
            artists: vec![],
            album: AlbumRef { uri: String::new(), name: String::new(), art: Art::None },
            duration_ms: ms,
            explicit: false,
            track_number: 1,
            disc_number: 1,
            playable: i != 99,
        }
    }

    fn wait_for(player: &Player, what: impl Fn(&PlayerState) -> bool) -> PlayerState {
        let start = Instant::now();
        loop {
            let s = player.state();
            if what(&s) {
                return s;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "timed out; state: {s:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn plays_through_a_context_on_the_simulated_backend() {
        let player = Player::start(|sink| Box::new(SimBackend::new(sink)), || {});
        player.send(Command::PlayContext { context_uri: None, tracks: vec![track(0, 300), track(99, 300), track(2, 300)], index: 0 });
        let s = wait_for(&player, |s| s.playing && s.is_current("spotify:track:0"));
        assert_eq!(s.upcoming.len(), 2);
        // Track 0 ends by itself, 99 is unavailable and skipped, 2 plays
        wait_for(&player, |s| s.is_current("spotify:track:2"));
        // Then the end: nothing playing
        wait_for(&player, |s| s.track.is_none() && !s.playing);
    }

    #[test]
    fn pause_seek_and_previous() {
        let player = Player::start(|sink| Box::new(SimBackend::new(sink)), || {});
        player.send(Command::PlayContext { context_uri: None, tracks: vec![track(0, 60_000), track(1, 60_000)], index: 1 });
        wait_for(&player, |s| s.playing && s.is_current("spotify:track:1"));
        player.send(Command::Pause);
        let s = wait_for(&player, |s| !s.playing);
        let at = s.position_ms();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(player.state().position_ms(), at, "paused time stands still");
        player.send(Command::Seek(30_000));
        wait_for(&player, |s| s.position_ms() == 30_000);
        // Past 3 s, previous restarts the track
        player.send(Command::Previous);
        wait_for(&player, |s| s.position_ms() == 0 && s.is_current("spotify:track:1"));
        player.send(Command::Previous);
        wait_for(&player, |s| s.is_current("spotify:track:0"));
        player.send(Command::Volume(1.5));
        wait_for(&player, |s| s.volume == 1.0);
        player.send(Command::Shutdown);
    }

    #[test]
    fn queue_edits_reach_the_state() {
        let player = Player::start(|sink| Box::new(SimBackend::new(sink)), || {});
        let ctx: Vec<Track> = (0..4).map(|i| track(i, 60_000)).collect();
        player.send(Command::PlayContext { context_uri: None, tracks: ctx, index: 0 });
        wait_for(&player, |s| s.playing && s.is_current("spotify:track:0"));
        player.send(Command::AddToQueue(vec![track(10, 60_000)]));
        player.send(Command::PlayNext(vec![track(11, 60_000)]));
        let names = |s: &PlayerState| s.upcoming.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        let s = wait_for(&player, |s| s.manual == 2);
        assert_eq!(names(&s), ["T11", "T10", "T1", "T2", "T3"]);
        assert_eq!(s.undo.as_deref(), Some("Play next “T11”"));
        player.send(Command::MoveQueued { from: 4, to: 0 });
        let s = wait_for(&player, |s| s.manual == 3);
        assert_eq!(names(&s), ["T3", "T11", "T10", "T1", "T2"]);
        player.send(Command::RemoveQueued(1));
        wait_for(&player, |s| s.manual == 2);
        player.send(Command::Undo);
        player.send(Command::Undo);
        let s = wait_for(&player, |s| s.manual == 2 && s.upcoming.len() == 5 && s.upcoming[0].name == "T11");
        assert_eq!(names(&s), ["T11", "T10", "T1", "T2", "T3"]);
        player.send(Command::ClearQueue);
        wait_for(&player, |s| s.manual == 0 && s.undo.as_deref() == Some("Clear 2 queued"));
        player.send(Command::PlayNow(vec![track(20, 60_000)]));
        let s = wait_for(&player, |s| s.playing && s.is_current("spotify:track:20"));
        assert_eq!(names(&s), ["T1", "T2", "T3"]);
        player.send(Command::Next);
        wait_for(&player, |s| s.is_current("spotify:track:1"));
        player.send(Command::Shutdown);
    }

    #[test]
    fn remove_many_and_play_queued() {
        let player = Player::start(|sink| Box::new(SimBackend::new(sink)), || {});
        let ctx: Vec<Track> = (0..5).map(|i| track(i, 60_000)).collect();
        player.send(Command::PlayContext { context_uri: None, tracks: ctx, index: 0 });
        wait_for(&player, |s| s.playing && s.is_current("spotify:track:0"));
        player.send(Command::AddToQueue(vec![track(10, 60_000), track(11, 60_000)]));
        let names = |s: &PlayerState| s.upcoming.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        wait_for(&player, |s| s.manual == 2);
        player.send(Command::RemoveQueuedMany(vec![3, 0]));
        let s = wait_for(&player, |s| s.manual == 1);
        assert_eq!(names(&s), ["T11", "T1", "T3", "T4"]);
        assert_eq!(s.undo.as_deref(), Some("Remove 2 tracks"));
        player.send(Command::PlayQueued(2));
        let s = wait_for(&player, |s| s.playing && s.is_current("spotify:track:3"));
        assert_eq!(names(&s), ["T4"]);
        assert_eq!(s.undo.as_deref(), Some("Skip to “T3”"));
        player.send(Command::Undo);
        let s = wait_for(&player, |s| s.upcoming.len() == 3);
        assert_eq!(names(&s), ["T11", "T1", "T4"]);
        assert!(s.is_current("spotify:track:3"));
        player.send(Command::Undo);
        let s = wait_for(&player, |s| s.upcoming.len() == 5);
        // T2's old slot is behind the current track now, so it comes back next
        assert_eq!(names(&s), ["T10", "T11", "T2", "T1", "T4"]);
        player.send(Command::Shutdown);
    }
}
