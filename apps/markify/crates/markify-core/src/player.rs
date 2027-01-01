//! The player: a queue, a backend that makes sound (or doesn't), and a state
//! snapshot the UI reads whenever it hears that something changed.
//!
//! **Plug point for live playback:** implement [`Backend`] (load, play,
//! pause, seek, stop, volume) and report what happens through the
//! [`EventSink`] it is given. The queue, shuffle, repeat, undo and
//! everything the UI sees stay here. [`SimBackend`] is the silent stand-in
//! for fixture runs and tests.
//!
//! Commands go to one worker thread, which drives the backend and listens
//! to what it reports (playing, paused, the track ended). The UI never waits
//! on it: it sends commands and re-reads [`Player::state`] when the change
//! callback fires.

use crate::model::Track;
use crate::queue::{Queue, Repeat};
use crate::soloist::SpeakerName;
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
    /// What's loaded (playing or paused), by URI, whether or not its
    /// details are known yet. None: nothing is loaded anywhere.
    pub item: Option<Item>,
    /// The loaded item's details, once known (looked up, or named by
    /// Spotify Connect). None while a lookup is on its way, even though
    /// something is loaded: check `item` for that.
    pub track: Option<Track>,
    pub playing: bool,
    pub loading: bool,
    /// Position when `at` was taken; see [`PlayerState::position_ms`]
    pub(crate) position_ms: u32,
    pub(crate) at: Option<Instant>,
    /// The volume of whatever plays: another device's, or Markify's own
    pub volume: f32,
    /// `volume` is another device's and can't be changed: the device or
    /// Spotify doesn't take it, or Spotify Connect is out of reach
    pub volume_fixed: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub context_uri: Option<String>,
    pub upcoming: Vec<Track>,
    /// How many of `upcoming` were queued by hand
    pub manual: usize,
    /// How many of `upcoming` can be moved or removed; with repeat on, the
    /// rows past it are the context wrapping back to its start
    pub editable: usize,
    /// How many rows at the end of `upcoming` are Spotify's autoplay (after
    /// the album or playlist ends; Spotify Connect playback only)
    pub autoplay: usize,
    /// The device playing (Spotify Connect playback; None: nothing active,
    /// or the local player)
    pub device: Option<DeviceChoice>,
    /// Devices playback can move to (the device picker)
    pub devices: Vec<DeviceChoice>,
    /// ⌘Z would change something: there's an edit to undo, made while this
    /// song was playing (undo never changes the song)
    pub can_undo: bool,
    pub error: Option<String>,
    /// What shows may be out of date: Spotify Connect can't be reached.
    /// The position stands still.
    pub offline: bool,
    /// Markify's own device is the active one and has played since it
    /// became active, in this session (what media keys may act on). The
    /// local player: always.
    pub here: bool,
    /// What's loaded isn't known yet (Spotify Connect is still connecting,
    /// or can't be reached): whether a play resumes or starts something,
    /// and whether queueing starts playback, is the player's to decide once
    /// it knows ([`Command::Resume`], [`Command::Place`]). The local
    /// player: never.
    pub unknown: bool,
    /// `error` is a whole line for the owner, to show as it is
    pub error_as_is: bool,
    /// Queue edits are confirmed by Spotify, not done on the spot: a "queued"
    /// note waits for [`PlayerState::queue_settled`]. The local player: no.
    pub answers_queue: bool,
    /// How many queue edits ([`Command::is_queue_edit`]) are settled, counted
    /// from the start: shown in Spotify's queue, or dropped (an error says so)
    pub queue_settled: u64,
    /// The last queue edit was refused, and `error` says why
    pub queue_refused: bool,
    /// Nothing active: the account's last song, which Spotify keeps and
    /// [`Command::Play`] picks up where it stopped, in its album or
    /// playlist. The local player: never.
    pub last: Option<Track>,
    /// What Spotify's device list calls this Mac's speaker right now. Not
    /// yet a name just chosen, if [`Command::RenameSpeaker`] left it for the
    /// speaker's next start. The local player: none.
    pub speaker_name: Option<SpeakerName>,
    /// Another name for it that Spotify's device list doesn't have yet
    pub rename: Option<Rename>,
    /// What this Mac's speaker does, as far as it and Spotify say
    pub speaker_activity: SpeakerActivity,
    /// How many [`Command::PlayHere`] were received: an `error` seen with
    /// fewer isn't about the last one
    pub plays_here: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SpeakerActivity {
    #[default]
    Silent,
    /// A song was sent to it, and doesn't play yet
    SongOnItsWay,
    Playing,
}

/// Where a [`Command::RenameSpeaker`] stands
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rename {
    /// The speaker is starting again to take the name
    UnderWay(SpeakerName),
    /// It takes the name the next time it starts
    Waiting { name: SpeakerName, restart_now: RestartNow },
}

/// What starting this Mac's speaker again right now would do
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestartNow {
    /// It could cut off a song, playing here or about to
    CutsOffASong,
    CutsNothingOff,
    /// It isn't running (no key, expired)
    IsImpossible,
}

/// What's loaded, as Spotify names it
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub uri: String,
    pub kind: ItemKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Track,
    Episode,
    /// A local file, an ad, anything else
    Other,
}

impl Item {
    pub fn of(uri: &str) -> Item {
        let kind = if uri.starts_with("spotify:track:") {
            ItemKind::Track
        } else if uri.starts_with("spotify:episode:") {
            ItemKind::Episode
        } else {
            ItemKind::Other
        };
        Item { uri: uri.to_string(), kind }
    }
}

impl PlayerState {
    /// The position now, run forward from the last report while playing
    pub fn position_ms(&self) -> u32 {
        let mut ms = self.position_ms;
        if self.playing && !self.loading && !self.offline {
            if let Some(at) = self.at {
                ms = ms.saturating_add(at.elapsed().as_millis() as u32);
            }
        }
        match &self.track {
            Some(t) => ms.min(t.duration_ms as u32),
            None => ms,
        }
    }

    /// The same state with its position set: `position_ms` at `at`, run
    /// forward from there while playing. For drawing playback the player
    /// doesn't own (another device's).
    pub fn with_position(mut self, position_ms: u32, at: Instant) -> PlayerState {
        self.position_ms = position_ms;
        self.at = Some(at);
        self
    }

    pub fn fraction(&self) -> f32 {
        match &self.track {
            Some(t) if t.duration_ms > 0 => self.position_ms() as f32 / t.duration_ms as f32,
            _ => 0.,
        }
    }

    pub fn is_current(&self, uri: &str) -> bool {
        self.item.as_ref().is_some_and(|i| i.uri == uri) || self.track.as_ref().is_some_and(|t| t.uri == uri)
    }

    /// Something is loaded, here or on another device, known or not: a
    /// play resumes it rather than starting something else
    pub fn loaded(&self) -> bool {
        self.item.is_some() || self.track.is_some()
    }
}

/// A Spotify Connect device, for the bar and the picker
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceChoice {
    pub id: String,
    pub name: String,
    pub kind: crate::connect::cluster::DeviceKind,
    pub active: bool,
    /// Markify's own speaker (its Soloist)
    pub ours: bool,
}

#[derive(Clone, Debug)]
pub enum Command {
    /// Play `tracks` from `index`, from the given context
    PlayContext { context_uri: Option<String>, tracks: Vec<Track>, index: usize },
    /// Play `track` in `context_uri`, the album or playlist it was last
    /// played from, found there by its URI (the bar's Resume when Spotify
    /// keeps no last session). `liked_at`: where the song is in the
    /// owner's Liked Songs, when Markify knows; if the context is Liked
    /// Songs (under any of its names) the song goes by that place and its
    /// URI, as a Liked Songs row does.
    PlayIn { context_uri: String, track: Box<Track>, liked_at: Option<usize> },
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Seek(u32),
    Volume(f32),
    Shuffle(bool),
    Repeat(Repeat),
    /// "Play next": to the front of the queue, in order
    PlayNext(Vec<Track>),
    /// "Add to queue": to the back of the hand-made queue, in order
    AddToQueue(Vec<Track>),
    /// Take these out of `PlayerState::upcoming` (indices into it)
    RemoveQueuedMany(Vec<usize>),
    /// Reorder `PlayerState::upcoming`: the track at `from` ends up at `to`
    MoveQueued { from: usize, to: usize },
    /// Queue by hand at `at` in "Next in queue" (a drop between two rows):
    /// one edit, so one undo
    InsertQueued { tracks: Vec<Track>, at: usize },
    /// Lift these out of `PlayerState::upcoming` and put them, in order, at
    /// `to` in "Next in queue" (0: the front; usize::MAX: its end). One edit.
    MoveQueuedMany { from: Vec<usize>, to: usize },
    /// Jump to `PlayerState::upcoming[i]`, dropping what came before it
    PlayQueued(usize),
    /// Empty "Next in queue", what was queued by hand (the current track,
    /// and the album or playlist after it, play on)
    ClearQueue,
    /// Undo the last queue edit (play next, add, remove, move, clear)
    Undo,
    Stop,
    /// Play these Spotify songs, in this order, on this Mac's speaker,
    /// whichever device is active: the first from `position_ms`. Only the
    /// mixed player sends it ([`crate::local_files::mixed_player`]), which
    /// keeps the queue, shuffle and repeat itself.
    PlayHere { tracks: Vec<Track>, position_ms: u32 },
    /// Pause this Mac's speaker, and take back a play it hasn't started.
    /// Another device plays on. `restart`: it didn't obey, so start it
    /// again, which stops it for sure.
    SilenceSpeaker { restart: bool },
    /// This Mac's speaker's volume, whichever device plays
    SpeakerVolume(f32),
    /// Move playback to this Connect device (the device picker; Spotify
    /// Connect playback only)
    Transfer(String),
    /// Play what's loaded (space, the play buttons, ⌘K Play); with nothing
    /// loaded, `otherwise` (what the app would start), else Play
    Resume { otherwise: Option<Box<Command>> },
    /// Queue `tracks` at the front (`front`) or the back; with nothing
    /// loaded, start playing the queue instead
    Place { tracks: Vec<Track>, front: bool },
    /// Call this Mac's speaker `name` in Spotify's device list. That starts
    /// the speaker again, so while a song may be playing on it, or on its way
    /// there, the name waits for its next start (at the latest when Markify
    /// next opens), unless `even_if_playing`. The last song or device pressed
    /// while it starts again waits for it. Only tells the speaker: keep the
    /// name with
    /// [`crate::soloist::KeptSpeakerName::choose`]. The local player: nothing.
    RenameSpeaker { name: SpeakerName, even_if_playing: bool },
    Shutdown,
}

impl Command {
    /// Changes the queue (and leaves an undo step)
    pub fn is_queue_edit(&self) -> bool {
        matches!(
            self,
            Command::PlayNext(_)
                | Command::AddToQueue(_)
                | Command::Place { .. }
                | Command::RemoveQueuedMany(_)
                | Command::MoveQueued { .. }
                | Command::InsertQueued { .. }
                | Command::MoveQueuedMany { .. }
                | Command::ClearQueue
        )
    }
}

pub(crate) enum Input {
    Command(Command),
    Backend(BackendEvent),
    /// Something outside changed (the cluster, the speaker)
    Wake,
    /// From the local song with this number
    LocalSong(u64, markify_local_files::player::PlayerEvent),
}

#[derive(Clone)]
pub struct Player {
    tx: Sender<Input>,
    state: Arc<Mutex<PlayerState>>,
    /// Hears once the worker has stopped and dropped its backend
    stopped: Arc<Mutex<Receiver<()>>>,
}

impl Player {
    /// Start the worker. `make_backend` gets the sink its events go to;
    /// `on_change` runs (on the worker thread) after every state change.
    pub fn start(
        make_backend: impl FnOnce(EventSink) -> Box<dyn Backend> + Send + 'static,
        on_change: impl Fn() + Send + 'static,
    ) -> Player {
        Player::spawn(move |rx, tx, state| {
            let sink: EventSink = Box::new(move |e| {
                let _ = tx.send(Input::Backend(e));
            });
            let backend = make_backend(sink);
            // run() takes the worker, so the backend is dropped (an engine
            // process stopped) before this returns
            Worker { backend, queue: Queue::new(seed()), undo: Vec::new(), state, on_change: Box::new(on_change) }.run(rx);
        })
    }

    /// A player whose worker is `run`: it gets the inputs, a sender for
    /// more (to wake itself), and the state to publish. The local queue's
    /// worker above, or Spotify Connect's (`crate::connect::player`).
    pub(crate) fn spawn(
        run: impl FnOnce(Receiver<Input>, Sender<Input>, Arc<Mutex<PlayerState>>) + Send + 'static,
    ) -> Player {
        let (tx, rx) = channel();
        let state = Arc::new(Mutex::new(PlayerState { volume: 0.7, ..Default::default() }));
        let worker_state = state.clone();
        let wake = tx.clone();
        let (stopped_tx, stopped) = channel();
        std::thread::Builder::new()
            .name("markify-player".into())
            .spawn(move || {
                run(rx, wake, worker_state);
                let _ = stopped_tx.send(());
            })
            .expect("spawn player");
        Player { tx, state, stopped: Arc::new(Mutex::new(stopped)) }
    }

    /// Stop playback and drop the backend, waiting up to `wait` for it.
    /// The app calls this on quit, so an engine process doesn't outlive
    /// it. True when the backend is gone.
    pub fn shutdown(&self, wait: Duration) -> bool {
        self.send(Command::Shutdown);
        let stopped = self.stopped.lock().unwrap_or_else(|e| e.into_inner());
        stopped.recv_timeout(wait).is_ok()
    }

    pub fn send(&self, command: Command) {
        let _ = self.tx.send(Input::Command(command));
    }

    pub fn state(&self) -> PlayerState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

pub(crate) fn seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1)
}

struct Worker {
    backend: Box<dyn Backend>,
    queue: Queue,
    /// Queues as they were before each edit, newest last
    undo: Vec<Queue>,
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
                Ok(Input::Wake | Input::LocalSong(..)) | Err(RecvTimeoutError::Timeout) => {}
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
        s.item = s.track.as_ref().map(|t| Item::of(&t.uri));
        s.here = true;
        s.shuffle = self.queue.shuffle;
        s.repeat = self.queue.repeat;
        s.context_uri = self.queue.context_uri.clone();
        s.upcoming = self.queue.upcoming(50);
        s.manual = self.queue.manual_len();
        s.editable = self.queue.upcoming_len().min(s.upcoming.len());
        s.can_undo = self.undo.last().is_some_and(|q| same_spot(q, &self.queue));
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

    /// A queue edit the owner can undo
    fn edit_queue(&mut self, f: impl FnOnce(&mut Queue)) {
        let before = self.queue.clone();
        f(&mut self.queue);
        // An edit that changed nothing (a move onto itself, rows it can't
        // reach) leaves no undo step: ⌘Z would say "Undone" and do nothing
        if self.queue != before {
            self.undo.push(before);
            if self.undo.len() > 30 {
                self.undo.remove(0);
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
                // Edits made around the old context can't come back over
                // the new one (even when it starts on the same song)
                self.undo.clear();
                self.queue.start(context_uri, tracks, index);
                self.load_current(true);
            }
            Command::PlayIn { context_uri, track, .. } => {
                self.command(Command::PlayContext { context_uri: Some(context_uri), tracks: vec![*track], index: 0 })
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
            Command::PlayNext(tracks) => self.edit_queue(|q| q.play_next(tracks)),
            Command::AddToQueue(tracks) => self.edit_queue(|q| q.add_to_queue(tracks)),
            Command::RemoveQueuedMany(indices) => self.edit_queue(|q| q.remove_many(indices)),
            Command::MoveQueued { from, to } => self.edit_queue(|q| q.move_upcoming(from, to)),
            Command::InsertQueued { tracks, at } => self.edit_queue(|q| q.insert_manual(at, tracks)),
            Command::MoveQueuedMany { from, to } => self.edit_queue(|q| q.move_many_to_manual(from, to)),
            Command::ClearQueue => self.edit_queue(|q| q.clear_manual()),
            Command::Resume { otherwise } => match otherwise.filter(|_| !self.state().loaded()) {
                Some(c) => self.command(*c),
                None => self.command(Command::Play),
            },
            Command::Place { tracks, front } => {
                let loaded = self.state().loaded();
                self.command(if front { Command::PlayNext(tracks) } else { Command::AddToQueue(tracks) });
                if !loaded {
                    self.command(Command::PlayQueued(0));
                }
            }
            Command::PlayQueued(i) => {
                for _ in 0..=i {
                    if self.queue.advance(false).is_none() {
                        break;
                    }
                }
                self.load_current(true);
            }
            Command::Undo => {
                if let Some(mut previous) = self.undo.pop() {
                    // The track playing now stays: undo is about what's next
                    if same_spot(&previous, &self.queue) {
                        std::mem::swap(&mut self.queue, &mut previous);
                        // Undo is about what's next, not the modes: shuffle
                        // and repeat set since the edit stay as they are
                        self.queue.keep_modes_of(&previous);
                        self.publish_queue();
                    } else {
                        self.undo.clear();
                        self.publish_queue();
                    }
                }
            }
            Command::Stop => {
                self.backend.stop();
                self.queue.clear();
                self.undo.clear();
                self.update(|s| {
                    s.track = None;
                    s.playing = false;
                    s.loading = false;
                    s.position_ms = 0;
                    s.upcoming.clear();
                    s.manual = 0;
                    s.editable = 0;
                    s.can_undo = false;
                });
            }
            Command::PlayHere { tracks, .. } => self.command(Command::PlayContext { context_uri: None, tracks, index: 0 }),
            Command::SpeakerVolume(v) => self.command(Command::Volume(v)),
            // Spotify Connect's; the local queue has one device
            Command::SilenceSpeaker { .. } | Command::Transfer(_) | Command::RenameSpeaker { .. } | Command::Shutdown => {}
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
            // Playing or paused on the current song is a healthy engine: an
            // earlier error no longer describes it
            BackendEvent::Playing { uri, position_ms } if is_current(&uri) => self.update(|s| {
                s.loading = false;
                s.error = None;
                s.playing = true;
                s.position_ms = position_ms;
                s.at = Some(Instant::now());
            }),
            BackendEvent::Paused { uri, position_ms } if is_current(&uri) => self.update(|s| {
                s.loading = false;
                s.error = None;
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

/// Whether an undo snapshot belongs where the queue is now: the same song
/// in the same context
pub(crate) fn same_spot(a: &Queue, b: &Queue) -> bool {
    // Nothing playing is no spot: an edit made then can't come back later
    a.current().is_some() && a.current().map(|t| &t.uri) == b.current().map(|t| &t.uri) && a.context_uri == b.context_uri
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
            album: AlbumRef { uri: String::new(), name: String::new(), art: Art::None, artists: Vec::new() },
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
        // Queue edits and undo
        player.send(Command::AddToQueue(vec![track(7, 1000)]));
        player.send(Command::PlayNext(vec![track(8, 1000)]));
        let s = wait_for(&player, |s| s.manual == 2);
        assert_eq!(s.upcoming[0].name, "T8");
        let rest = s.upcoming.len() - 2;
        player.send(Command::ClearQueue);
        wait_for(&player, |s| s.manual == 0 && s.upcoming.len() == rest);
        player.send(Command::Undo);
        wait_for(&player, |s| s.upcoming.len() == 3 && s.manual == 2);
        // A drop mid-queue and a multi-row move are one undo each
        player.send(Command::InsertQueued { tracks: vec![track(5, 1000), track(6, 1000)], at: 1 });
        let s = wait_for(&player, |s| s.manual == 4);
        assert_eq!(s.upcoming.iter().take(4).map(|t| t.name.as_str()).collect::<Vec<_>>(), ["T8", "T5", "T6", "T7"]);
        player.send(Command::MoveQueuedMany { from: vec![0, 3], to: usize::MAX });
        let s = wait_for(&player, |s| s.upcoming[0].name == "T5");
        assert_eq!(s.upcoming.iter().take(4).map(|t| t.name.as_str()).collect::<Vec<_>>(), ["T5", "T6", "T8", "T7"]);
        player.send(Command::Undo);
        wait_for(&player, |s| s.upcoming[0].name == "T8" && s.manual == 4);
        player.send(Command::Undo);
        let s = wait_for(&player, |s| s.upcoming[0].name == "T8" && s.manual == 2);
        assert!(s.can_undo, "the add and play-next are still there to undo");
        player.send(Command::PlayQueued(1));
        wait_for(&player, |s| s.is_current("spotify:track:7") && s.manual == 0);
        // A new song: the edits made under the old one can't be undone
        assert!(!player.state().can_undo);
        player.send(Command::Volume(1.5));
        wait_for(&player, |s| s.volume == 1.0);
        player.send(Command::Shutdown);
    }

    #[test]
    fn undo_keeps_the_repeat_and_shuffle_set_since() {
        let player = Player::start(|sink| Box::new(SimBackend::new(sink)), || {});
        player.send(Command::PlayContext { context_uri: None, tracks: (1..6).map(|i| track(i, 60_000)).collect(), index: 0 });
        wait_for(&player, |s| s.is_current("spotify:track:1"));
        player.send(Command::AddToQueue(vec![track(9, 1000)]));
        wait_for(&player, |s| s.manual == 1);
        player.send(Command::Repeat(Repeat::All));
        player.send(Command::Shuffle(true));
        wait_for(&player, |s| s.shuffle && s.repeat == Repeat::All);
        player.send(Command::Undo);
        let s = wait_for(&player, |s| s.manual == 0);
        assert_eq!(s.repeat, Repeat::All);
        assert!(s.shuffle);
        player.send(Command::Shutdown);
    }

    /// Shuffle toggled `flips` times after an edit, then ⌘Z: the songs
    /// shown before the undo are the songs after it, in the same order
    fn undo_after_shuffling(flips: usize) {
        let player = Player::start(|sink| Box::new(SimBackend::new(sink)), || {});
        player.send(Command::PlayContext { context_uri: None, tracks: (1..15).map(|i| track(i, 60_000)).collect(), index: 0 });
        wait_for(&player, |s| s.is_current("spotify:track:1"));
        player.send(Command::AddToQueue(vec![track(99, 1000)]));
        wait_for(&player, |s| s.manual == 1);
        for i in 0..flips {
            let on = i % 2 == 0;
            player.send(Command::Shuffle(on));
            wait_for(&player, |s| s.shuffle == on);
        }
        let before = wait_for(&player, |s| s.manual == 1);
        let shown: Vec<String> = before.upcoming.iter().skip(1).map(|t| t.uri.clone()).collect();
        player.send(Command::Undo);
        let after = wait_for(&player, |s| s.manual == 0);
        let now: Vec<String> = after.upcoming.iter().map(|t| t.uri.clone()).collect();
        assert_eq!(shown, now, "undo after {flips} shuffle toggles reordered what's next");
        player.send(Command::Shutdown);
    }

    #[test]
    fn undo_keeps_the_order_shuffle_showed() {
        for flips in [1, 2, 3, 5] {
            undo_after_shuffling(flips);
        }
    }

    #[test]
    fn undoing_a_removed_context_song_brings_it_back_under_shuffle() {
        let player = Player::start(|sink| Box::new(SimBackend::new(sink)), || {});
        player.send(Command::PlayContext { context_uri: None, tracks: (1..8).map(|i| track(i, 60_000)).collect(), index: 0 });
        wait_for(&player, |s| s.is_current("spotify:track:1"));
        let full = wait_for(&player, |s| s.upcoming.len() == 6).upcoming.len();
        player.send(Command::RemoveQueuedMany(vec![2]));
        wait_for(&player, |s| s.upcoming.len() == full - 1);
        player.send(Command::Shuffle(true));
        wait_for(&player, |s| s.shuffle);
        player.send(Command::Undo);
        let s = wait_for(&player, |s| s.upcoming.len() == full);
        assert!(s.shuffle);
        player.send(Command::Shutdown);
    }

    #[test]
    fn an_edit_that_changes_nothing_leaves_nothing_to_undo() {
        let player = Player::start(|sink| Box::new(SimBackend::new(sink)), || {});
        player.send(Command::PlayContext { context_uri: None, tracks: vec![track(1, 60_000), track(2, 60_000)], index: 0 });
        wait_for(&player, |s| s.is_current("spotify:track:1"));
        player.send(Command::MoveQueued { from: 0, to: 0 });
        player.send(Command::MoveQueuedMany { from: vec![], to: 0 });
        player.send(Command::RemoveQueuedMany(vec![7]));
        player.send(Command::Volume(0.5));
        let s = wait_for(&player, |s| s.volume == 0.5);
        assert!(!s.can_undo);
        player.send(Command::Shutdown);
    }

    #[test]
    fn nothing_playing_has_nothing_to_undo() {
        let player = Player::start(|sink| Box::new(SimBackend::new(sink)), || {});
        // Queued with nothing loaded, played, and let run out
        player.send(Command::PlayNext(vec![track(1, 200)]));
        player.send(Command::PlayQueued(0));
        wait_for(&player, |s| s.is_current("spotify:track:1"));
        let s = wait_for(&player, |s| s.track.is_none() && !s.playing);
        assert!(!s.can_undo, "nothing == nothing isn't an edit to undo");
        // Stop drops the edits too
        player.send(Command::PlayContext { context_uri: None, tracks: vec![track(2, 60_000)], index: 0 });
        wait_for(&player, |s| s.is_current("spotify:track:2"));
        player.send(Command::AddToQueue(vec![track(3, 1000)]));
        wait_for(&player, |s| s.can_undo);
        player.send(Command::Stop);
        let s = wait_for(&player, |s| s.track.is_none());
        assert!(!s.can_undo);
        player.send(Command::Shutdown);
    }

    #[test]
    fn a_new_context_starting_on_the_same_song_drops_the_old_undo() {
        let player = Player::start(|sink| Box::new(SimBackend::new(sink)), || {});
        let album = Some("spotify:album:a".to_string());
        player.send(Command::PlayContext { context_uri: album, tracks: vec![track(1, 60_000), track(2, 60_000)], index: 0 });
        wait_for(&player, |s| s.is_current("spotify:track:1"));
        player.send(Command::AddToQueue(vec![track(7, 1000)]));
        wait_for(&player, |s| s.manual == 1 && s.can_undo);
        // The same song again, from Liked Songs
        let liked = Some("spotify:collection:tracks".to_string());
        player.send(Command::PlayContext { context_uri: liked.clone(), tracks: vec![track(1, 60_000), track(3, 60_000)], index: 0 });
        let s = wait_for(&player, |s| s.context_uri == liked && s.is_current("spotify:track:1"));
        assert!(!s.can_undo);
        player.send(Command::Undo);
        player.send(Command::Volume(0.5));
        let s = wait_for(&player, |s| s.volume == 0.5);
        assert_eq!(s.context_uri, liked, "⌘Z doesn't bring the album back");
        assert!(s.upcoming.iter().all(|t| t.name != "T2"), "the album's songs don't come back as next");
        player.send(Command::Shutdown);
    }

    #[test]
    fn a_healthy_state_clears_an_earlier_error() {
        use std::sync::{Arc, Mutex};
        // Keep a handle on the engine's event sink to report an error by hand
        let tap: Arc<Mutex<Option<Arc<EventSink>>>> = Arc::new(Mutex::new(None));
        let tap2 = tap.clone();
        let player = Player::start(
            move |sink| {
                let sink: Arc<EventSink> = Arc::new(sink);
                *tap2.lock().unwrap() = Some(sink.clone());
                Box::new(SimBackend::new(Box::new(move |e| sink(e))))
            },
            || {},
        );
        player.send(Command::PlayContext { context_uri: None, tracks: vec![track(0, 60_000)], index: 0 });
        wait_for(&player, |s| s.playing && s.is_current("spotify:track:0"));
        let sink = tap.lock().unwrap().clone().expect("the backend was made");
        sink(BackendEvent::Error("audio device went away".into()));
        wait_for(&player, |s| s.error.is_some());
        // The engine recovers: paused, then playing, on the same song
        player.send(Command::Pause);
        wait_for(&player, |s| !s.playing && s.error.is_none());
        sink(BackendEvent::Error("again".into()));
        wait_for(&player, |s| s.error.is_some());
        player.send(Command::Play);
        wait_for(&player, |s| s.playing && s.error.is_none());
        // A report about another song doesn't clear it
        sink(BackendEvent::Error("third".into()));
        sink(BackendEvent::Playing { uri: "spotify:track:5".into(), position_ms: 0 });
        std::thread::sleep(Duration::from_millis(50));
        assert!(player.state().error.is_some());
        player.send(Command::Shutdown);
    }

    #[test]
    fn shutdown_drops_the_backend_before_returning() {
        use std::sync::atomic::{AtomicBool, Ordering};
        struct Watched(SimBackend, Arc<AtomicBool>);
        impl Drop for Watched {
            fn drop(&mut self) {
                self.1.store(true, Ordering::SeqCst);
            }
        }
        impl Backend for Watched {
            fn load(&mut self, track: &Track, play: bool, position_ms: u32) {
                self.0.load(track, play, position_ms)
            }
            fn preload(&mut self, track: &Track) {
                self.0.preload(track)
            }
            fn play(&mut self) {
                self.0.play()
            }
            fn pause(&mut self) {
                self.0.pause()
            }
            fn seek(&mut self, position_ms: u32) {
                self.0.seek(position_ms)
            }
            fn stop(&mut self) {
                self.0.stop()
            }
            fn set_volume(&mut self, volume: f32) {
                self.0.set_volume(volume)
            }
            fn tick(&mut self) {
                self.0.tick()
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let flag = dropped.clone();
        let player = Player::start(move |sink| Box::new(Watched(SimBackend::new(sink), flag)), || {});
        player.send(Command::PlayContext { context_uri: None, tracks: vec![track(0, 60_000)], index: 0 });
        wait_for(&player, |s| s.playing);
        assert!(player.shutdown(Duration::from_secs(2)));
        assert!(dropped.load(Ordering::SeqCst));
    }
}
