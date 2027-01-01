//! Markify's player over Spotify Connect: the same [`Player`] the UI
//! already drives, but what plays, where, and what's next is Spotify's.
//! The state is the cluster (the active device's playback, its queue, its
//! shuffle and repeat), and each [`Command`] becomes a player command to
//! that device:
//!
//! | Markify | Spotify Connect |
//! |---|---|
//! | Play a song in an album, a playlist, Liked Songs | `play` of that context, `skip_to` the song (to the active device, else Markify's Soloist) |
//! | Play a list only Markify has (search, an artist's liked songs) | `play` with the list as the context's one page |
//! | Play / pause / next / previous / seek | `resume` / `pause` / `skip_next` / `skip_prev` / `seek_to` |
//! | Shuffle, repeat | `set_options` (or `set_shuffling_context`, `set_repeating_context` + `set_repeating_track`) |
//! | Add one song to the queue | `add_to_queue` |
//! | Play next, add several, reorder, remove, clear, undo | `set_queue` with the whole new "next" |
//! | Play a queued row | `skip_next` to that entry |
//! | The device picker | a transfer |
//! | Volume | the playing device's: another's through [`super::volume`], Markify's Soloist's over its local WebSocket |
//!
//! Every command comes from the owner (a click, a key, a media key while
//! Markify's own device plays). Nothing here sends one by itself: a
//! cluster update, a reconnect or a takeover only changes what shows.
//! When nothing is active, songs queued wait here until the owner plays.
//! A play only goes out once Markify knows what plays where: with the
//! cluster out of date (no push channel), it waits a moment, then says it
//! can't.

use super::cluster::{loggable, same_context, Cluster, Device, Entry, Playback, Provider};
use super::command::{Command as Cc, PlayContext, SkipTo};
use super::own::{self, Own};
use super::queue::{self, Edit, KeyedEdit};
use super::volume::Sent;
use super::{view, Connect, Snapshot, RESOLVE_NEXT};
use crate::model::{Track, LIKED_SONGS};
use crate::player::{Command, DeviceChoice, Input, Player, PlayerState, Rename, RestartNow, SpeakerActivity};
use crate::queue::Repeat;
use crate::soloist::SpeakerName;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What Markify's own speaker says about itself
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeakerState {
    /// What Spotify's device list calls it
    pub name: SpeakerName,
    /// Another name, which it takes the next time it starts
    pub next_name: Option<SpeakerName>,
    /// It's to be stopped, and another one started in its place: what it
    /// says of itself ends with it
    pub stopping: bool,
    /// The id it gives itself, once known: the cluster lists it under
    /// this id (see [`own`])
    pub device_id: Option<String>,
    /// Why it can't play (not set up, not paired, expired), if so
    pub problem: Option<String>,
    /// `problem` is only that it's signed out. Soloist tries its stored
    /// sign-in once, as it starts, so a restart may well fix it (it started
    /// while the network was down).
    pub signed_out: bool,
    /// It says it's signed in
    pub signed_in: bool,
    /// 0..=1
    pub volume: f32,
    /// It says it's the account's active device (Soloist's `is_active`);
    /// None until it says
    pub active: Option<bool>,
    /// It says it plays, or is about to
    pub playing: bool,
    /// What it holds, once it has said since it (re)connected: the item it
    /// has loaded, or None (a Soloist that just started holds nothing)
    pub holds: Option<Option<String>>,
    /// Still starting (Soloist not up and answering yet): it can't have
    /// registered, so its absence from the cluster doesn't count yet
    pub starting: bool,
}

impl SpeakerState {
    /// Up, or starting; not stopped by what a restart can't fix (no key,
    /// expired)
    fn runs(&self) -> bool {
        !(self.starting && self.problem.is_some())
    }

    /// Nothing wrong that restarting it couldn't fix
    fn restartable(&self) -> bool {
        self.problem.is_none() || self.signed_out
    }
}

/// Markify's own speaker (Soloist): its volume and whether it's ready.
/// It never plays anything by itself; Connect commands do.
pub trait Speaker: Send {
    fn state(&self) -> SpeakerState;
    fn set_volume(&mut self, volume: f32);
    /// Give it another name: now, which starts it again and stops what it
    /// plays, or else the next time it starts
    fn rename(&mut self, name: SpeakerName, restart_now: bool);
    /// Start it again so it registers in Spotify Connect afresh, under the
    /// same id (see [`Worker::revive`]). False if it can't be (not running).
    fn restart(&mut self) -> bool {
        false
    }
}

/// Builds the speaker; it calls `changed` when its state changes
pub type MakeSpeaker = Box<dyn FnOnce(Box<dyn Fn() + Send + Sync>) -> Box<dyn Speaker> + Send>;

/// How long a play waits for Markify's speaker to show in the cluster
const REGISTER: Duration = Duration::from_secs(5);

/// Markify's speaker missing from a current cluster this long has dropped
/// out (it isn't just registering): a play restarts it at once
const SETTLE: Duration = Duration::from_secs(3);

/// How long a play waits for Markify's speaker after restarting it (it
/// registers within a second or two)
const REVIVE_WAIT: Duration = Duration::from_secs(6);

/// Missing this long with nothing pressed, it's restarted anyway; again
/// after twice as long each time, up to [`STRAY_MAX`], while it stays out
const STRAY: Duration = Duration::from_secs(20);
const STRAY_MAX: Duration = Duration::from_secs(30 * 60);

/// How long a play waits for a current cluster (Spotify Connect just
/// starting, or reconnecting) before it says it can't
const FRESH: Duration = Duration::from_secs(3);

/// How long a command's guess at its effect shows before the cluster says
const OPTIMISTIC: Duration = Duration::from_secs(3);

/// How long Markify's own speaker has to start a play sent to it before
/// the log says it started nothing (and a Resume's play goes again, the
/// song on its own). Shorter in tests.
const STARTS: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(6) };

/// How long a Resume for this Mac's speaker waits for it to say what it
/// holds (it says within a moment of starting or reconnecting) before it
/// goes anyway. Shorter in tests.
const READY: Duration = if cfg!(test) { Duration::from_millis(1000) } else { Duration::from_secs(5) };

/// How long a song sent to this Mac's speaker may still turn up there. Long
/// past [`STARTS`]: a late song is rare, and one cut off by a rename is
/// worse than a name that waits. Shorter in tests.
const ARRIVES: Duration = if cfg!(test) { Duration::from_millis(2500) } else { Duration::from_secs(30) };

/// Start the player. `speaker` is None when there's no speaker on this Mac
/// (Soloist not set up): Markify can still control other devices.
pub fn start(connect: Connect, speaker: Option<MakeSpeaker>, on_change: impl Fn() + Send + 'static) -> Player {
    Player::spawn(move |rx, tx, state| {
        let wake = tx.clone();
        connect.subscribe(move || {
            let _ = wake.send(Input::Wake);
        });
        let speaker = speaker.map(|make| {
            let wake = Mutex::new(tx.clone());
            make(Box::new(move || {
                let _ = wake.lock().unwrap_or_else(|e| e.into_inner()).send(Input::Wake);
            }))
        });
        let volume = speaker.as_ref().map(|s| s.state().volume).unwrap_or(0.);
        Worker {
            connect,
            speaker,
            state,
            on_change: Box::new(on_change),
            guess: None,
            undo: Vec::new(),
            edits: Vec::new(),
            list: None,
            held: Vec::new(),
            known: HashMap::new(),
            volume,
            asked_volume: None,
            error: None,
            pending: None,
            waiting: None,
            received: 0,
            queue_refused: false,
            plays_here: 0,
            running_seq: 0,
            add_landed: false,
            own_said: None,
            unseen_since: None,
            revived: None,
            revive_gap: STRAY,
            played_here: false,
            sent_play: None,
            on_its_way_here: None,
            sent_liked: None,
            for_speaker: None,
            released: false,
            rename_restart: None,
            _tx: tx,
        }
        .run(rx);
    })
}

/// A command's expected effect, shown until the cluster answers
struct Guess {
    /// Pushes seen when it was made: a newer cluster replaces it
    pushes: u64,
    until: Instant,
    apply: Box<dyn Fn(&mut PlayerState) + Send>,
}

/// A queue edit on its way to Spotify. Edits go one round trip at a time:
/// the next is sent once Spotify has answered the last (its queue revision
/// moved on), computed from what Spotify then has, so a device that
/// checks the revision takes it and one that doesn't loses nothing.
struct PendingEdit {
    edit: KeyedEdit,
    /// For an insert: how many of each URI "next" holds once it landed
    inserted: HashMap<String, usize>,
    /// When it went out, the queue revision it went with, and the pushes
    /// seen then
    sent: Option<(Instant, String, u64)>,
    /// Times sent: Spotify moving on without it (a song queued elsewhere
    /// meanwhile, so the revision it went with was stale) sends it again,
    /// made on what Spotify then has
    tries: u8,
    /// It went as `add_to_queue`, which Spotify takes whatever the
    /// revision: never sent again (it would land twice)
    added: bool,
    /// The context and song it was made under: a change before it goes out
    /// drops it (it was made against another queue)
    under: Under,
    /// Which queue command it came from (see [`Worker::received`]; 0: none)
    seq: u64,
}

impl PendingEdit {
    fn new(edit: KeyedEdit, inserted: HashMap<String, usize>, p: &Playback, seq: u64) -> PendingEdit {
        PendingEdit { edit, inserted, sent: None, tries: 0, added: false, under: under(p), seq }
    }
}

/// One step of undo: the queue's "next" before an edit and right after
/// it, under a context and song. It applies only while "next" is still
/// what the edit left (uids repeat when an album plays again, and a song
/// queued from the phone since would be lost).
struct UndoStep {
    under: Under,
    before: Vec<Entry>,
    after: Vec<Entry>,
}

/// The same "next", entry by entry. A context's entry matches on its URI
/// and uid (an entry Spotify hasn't given a uid yet, on its URI). A queued
/// entry matches on its URI and place: a player may number queued songs
/// afresh on every `set_queue` (librespot's `set_next_tracks` does).
fn same_next(a: &[Entry], b: &[Entry]) -> bool {
    let same = |x: &Entry, y: &Entry| {
        let queued = x.provider == Provider::Queue || y.provider == Provider::Queue;
        let uid = if queued { x.provider == y.provider } else { x.uid.is_empty() || y.uid.is_empty() || x.uid == y.uid };
        x.uri == y.uri && uid
    };
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y))
}

/// What a queue edit was made under: the context and the song's uid
type Under = (Option<String>, String);

fn under(p: &Playback) -> Under {
    (p.context_uri.clone(), p.track.uid.clone())
}

/// What Markify says when queue edits couldn't go out
const QUEUE_LOST: &str = "Couldn't change the queue";

/// Commands that need to know what plays where (plays, queue edits) and
/// came while the cluster wasn't current: they run once it is, against
/// what it then says, or fail after [`FRESH`]
struct Waiting {
    commands: Vec<Waited>,
    since: Instant,
}

struct Waited {
    command: Command,
    /// What its rows pointed at when it was pressed
    aim: Option<Aim>,
    /// Which queue command it is (see [`Worker::received`])
    seq: Option<u64>,
}

/// What a command given as rows of the panel pointed at, when pressed
#[derive(Clone, Debug, PartialEq)]
enum Aim {
    /// Rows of Spotify's queue, under this context and song: each row's
    /// entry (URI, uid), None past the end
    Queue { under: Under, rows: Vec<(usize, Option<(String, String)>)> },
    /// Rows of Markify's own list (nothing was loaded anywhere)
    Held,
}

/// The panel rows a command points at (None: it names no rows)
fn rows_of(c: &Command, len: usize) -> Option<Vec<usize>> {
    Some(match c {
        Command::RemoveQueuedMany(rows) => rows.clone(),
        Command::PlayQueued(i) => vec![*i],
        Command::MoveQueued { from, to } => vec![*from, *to],
        Command::MoveQueuedMany { from, to } => from.iter().copied().chain([*to]).collect(),
        Command::InsertQueued { at, .. } => vec![*at],
        Command::ClearQueue => (0..len).collect(),
        _ => return None,
    })
}

/// Needs a current cluster to mean anything
fn needs_cluster(c: &Command) -> bool {
    matches!(
        c,
        Command::PlayContext { .. }
            | Command::PlayHere { .. }
            | Command::PlayIn { .. }
            | Command::Play
            | Command::Toggle
            | Command::Resume { .. }
            | Command::Place { .. }
            | Command::PlayQueued(_)
            | Command::PlayNext(_)
            | Command::AddToQueue(_)
            | Command::InsertQueued { .. }
            | Command::RemoveQueuedMany(_)
            | Command::MoveQueued { .. }
            | Command::MoveQueuedMany { .. }
            | Command::ClearQueue
            | Command::Undo
    )
}

/// Markify knows what plays where: the cluster is current, and no check
/// of it is out
fn current(snap: &Snapshot) -> bool {
    snap.online && snap.cluster.is_some() && !snap.checking
}

/// Whether a song may be playing on this Mac, by what Spotify and the
/// speaker each say. Either is enough: Spotify hears of a song later than
/// the speaker, and can't be matched to a speaker that hasn't said its id.
/// Paused is not playing.
fn may_play_here(snap: &Snapshot, speaker: &SpeakerState) -> bool {
    // What it plays is ending already
    if speaker.stopping {
        return false;
    }
    if speaker.playing {
        return true;
    }
    // Up, but it hasn't said whether it's the active device
    let hasnt_said = speaker.active.is_none() && !speaker.starting;
    if !current(snap) {
        return speaker.active == Some(true) || hasnt_said;
    }
    let cluster = snap.cluster.as_ref();
    if !cluster.and_then(|c| c.active_playback()).is_some_and(|p| p.is_running() || p.buffering) {
        return false;
    }
    let shown_here = match own::resolve(speaker.device_id.as_deref(), cluster) {
        Own::Found(id) => cluster.and_then(|c| c.active_device_id.as_deref()) == Some(id.as_str()),
        Own::Unseen => speaker.device_id.is_none() && hasnt_said,
    };
    shown_here || speaker.active == Some(true)
}

/// Picks up what played last (the bar's Resume, play, space): what it
/// sends to this Mac's speaker depends on what that holds
fn resumes(c: &Command) -> bool {
    matches!(c, Command::PlayIn { .. } | Command::Play | Command::Resume { .. })
}

/// Starts or resumes playback: the last one pressed is the one that counts
fn is_start(c: &Command) -> bool {
    matches!(
        c,
        Command::PlayContext { .. }
            | Command::PlayHere { .. }
            | Command::PlayIn { .. }
            | Command::Play
            | Command::Toggle
            | Command::Resume { .. }
            | Command::PlayQueued(_)
    )
}

/// How often a queue edit goes out before Markify gives up on it
const TRIES: u8 = 3;

/// How a play finds its song in the context
#[derive(Clone, Copy, Debug)]
enum Find {
    /// At the index given (and its URI), as a row click
    Index,
    /// By its URI alone (where it is in the context isn't known), or, in
    /// Liked Songs, at `liked_at` when known
    Uri { liked_at: Option<usize> },
}

/// A play waiting for Markify to know where playback is
struct PendingStart {
    command: Command,
    since: Instant,
}

/// Whether a play can go out now
enum Gate {
    Go,
    /// Not yet: the cluster isn't current (`fresh`), or Markify's own
    /// device hasn't shown in it
    Wait { fresh: bool },
    Fail(String),
}

struct Worker {
    connect: Connect,
    speaker: Option<Box<dyn Speaker>>,
    state: Arc<Mutex<PlayerState>>,
    on_change: Box<dyn Fn() + Send>,
    guess: Option<Guess>,
    /// "Next" before each queue edit, with the context and song uid it was
    /// made under (undo is about what's next, under the same song; uids
    /// repeat across contexts)
    undo: Vec<UndoStep>,
    /// Queue edits Spotify doesn't show yet, oldest first
    edits: Vec<PendingEdit>,
    /// The last list Markify started that Spotify has no URI for (search
    /// results, an artist's liked songs): its Markify context and songs
    list: Option<(Option<String>, Vec<String>)>,
    /// Songs queued while nothing is active
    held: Vec<Track>,
    /// Songs Markify handed over, by URI (shown before Spotify's lookup)
    known: HashMap<String, Track>,
    /// Markify's own speaker's
    volume: f32,
    /// The volume last asked of another device (its id), shown until the
    /// cluster has had time to say it (see [`Worker::elsewhere_volume`])
    asked_volume: Option<(String, f32)>,
    /// A local reason nothing happened (no device to play on)
    error: Option<String>,
    pending: Option<PendingStart>,
    /// Commands waiting for a current cluster
    waiting: Option<Waiting>,
    /// Queue edits received so far ([`Command::is_queue_edit`])
    received: u64,
    /// The last of them was refused ([`PlayerState::queue_refused`])
    queue_refused: bool,
    /// See [`PlayerState::plays_here`]
    plays_here: u64,
    /// The queue command being run (its number), for the edits it makes
    running_seq: u64,
    /// An add_to_queue whose answer failed showed up in Spotify's queue
    /// anyway: its error is stale
    add_landed: bool,
    /// What was last logged about finding Markify's own device
    own_said: Option<String>,
    /// Since when Markify's own device has been missing from a current
    /// cluster while its speaker says it's fine
    unseen_since: Option<Instant>,
    /// When its speaker was last restarted (see `revive`)
    revived: Option<Instant>,
    /// How long after a restart nothing pressed restarts it again
    revive_gap: Duration,
    /// Markify's own device has played since it became active
    played_here: bool,
    /// The last play sent: if it went to Markify's own device, its
    /// speaker should hold its song within [`STARTS`]
    sent_play: Option<SentPlay>,
    /// A song sent to this Mac's speaker, or moved to it, that Spotify
    /// doesn't show playing there yet
    on_its_way_here: Option<OnItsWay>,
    /// A play sent as the account's collection (Liked Songs), to learn the
    /// name Spotify then gives it (see [`Connect::learn_liked_alias`])
    sent_liked: Option<SentLiked>,
    /// A Resume held until this Mac's speaker says what it holds (see
    /// [`Worker::speaker_unready`])
    for_speaker: Option<PendingStart>,
    /// The held Resume is going out now: it doesn't wait again
    released: bool,
    /// The speaker is starting again for another name
    rename_restart: Option<RenameRestart>,
    _tx: Sender<Input>,
}

/// A play on its way (see [`Worker::watch_start`])
struct SentPlay {
    at: Instant,
    to: String,
    /// The song it starts
    song: String,
    /// It went to this Mac's speaker
    ours: bool,
    /// What it plays the song in, for the log
    context: String,
    /// A Resume's play of the song in its album or playlist: if this Mac's
    /// speaker hasn't started the song within [`STARTS`], the song goes
    /// again on its own, from this position (once: that play isn't retried)
    retry: Option<u32>,
}

/// See [`Worker::on_its_way_here`]
struct OnItsWay {
    since: Instant,
    /// Pushes seen when it went: only a newer cluster can show it
    pushes: u64,
}

/// A play of Liked Songs on its way: what the cluster then names its
/// context is Spotify's name for Liked Songs
struct SentLiked {
    at: Instant,
    to: String,
    song: String,
    /// The active playback's context and song when it went: an answer
    /// must differ (a push from before says nothing)
    before: Option<(Option<String>, String)>,
}

impl Worker {
    fn run(mut self, rx: Receiver<Input>) {
        self.publish();
        loop {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(Input::Command(Command::Shutdown)) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Input::Command(c)) => {
                    // Whatever the owner presses next is what counts: a
                    // Resume's play isn't tried again behind it
                    if !matches!(c, Command::Volume(_) | Command::RenameSpeaker { .. }) {
                        if let Some(p) = self.sent_play.as_mut() {
                            p.retry = None;
                        }
                    }
                    let c = self.pressed(c);
                    // After a quiet spell, a play or a queue edit first
                    // asks Spotify Connect whether it's still there, and
                    // waits for the answer (see `current`)
                    if needs_cluster(&c) {
                        self.connect.check_if_quiet();
                    }
                    self.command(c);
                    self.pump_edits();
                    self.publish();
                }
                Ok(Input::Wake) => {
                    self.watch_liked();
                    self.watch_start();
                    self.watch_rename_restart();
                    self.try_for_speaker();
                    self.try_waiting();
                    self.try_pending();
                    self.pump_edits();
                    self.publish();
                }
                Ok(Input::Backend(_) | Input::LocalSong(..)) => {}
                Err(RecvTimeoutError::Timeout) => {
                    self.watch_liked();
                    let retried = self.watch_start();
                    let due = retried
                        || self.volume_caught_up()
                        || self.guess.as_ref().is_some_and(|g| Instant::now() >= g.until)
                        || self.rename_restart.is_some()
                        || self.for_speaker.is_some()
                        || self.pending.is_some()
                        || self.waiting.is_some()
                        || !self.edits.is_empty()
                        || self.waiting_name_changed();
                    if due {
                        self.watch_rename_restart();
                        self.try_for_speaker();
                        self.try_waiting();
                        self.try_pending();
                        self.pump_edits();
                        self.publish();
                    } else if self.unseen_since.is_some() {
                        // Only the clock for restarting the speaker: nothing
                        // shown changes, so nothing is published (redrawn)
                        let snap = self.snapshot();
                        let own = self.own(snap.cluster.as_ref());
                        self.watch_own(&snap, &own);
                    }
                }
            }
        }
        // The DELETE goes out first; Soloist stops while it's on its way
        let bye = self.connect.begin_shutdown();
        // Dropping the speaker stops Soloist
        self.speaker.take();
        if let Some(h) = bye {
            let _ = h.join();
        }
    }

    /// A toggle means what the bar showed when it was pressed: pause if it
    /// showed playing, else play. Decided now, so a press that waits for a
    /// check keeps its meaning. While the speaker starts again for a name, it
    /// takes back a start that waits.
    fn pressed(&self, c: Command) -> Command {
        match c {
            Command::Toggle if self.state.lock().unwrap_or_else(|e| e.into_inner()).playing => Command::Pause,
            Command::Toggle if self.rename_restart.is_some() && self.start_waits() => Command::Pause,
            Command::Toggle => Command::Resume { otherwise: None },
            c => c,
        }
    }

    fn snapshot(&self) -> Snapshot {
        self.connect.snapshot()
    }

    /// Markify's own device in `c` (see [`own`]); logged when it changes
    fn own(&mut self, c: Option<&Cluster>) -> Own {
        let Some(sp) = self.speaker.as_ref() else { return Own::Unseen };
        let st = sp.state();
        let own = own::resolve(st.device_id.as_deref(), c);
        let note = match (&own, c, st.device_id.as_deref()) {
            (Own::Found(id), ..) => format!("Markify's device in the cluster: {id} (Soloist's own id)"),
            (Own::Unseen, None, _) => String::new(),
            (Own::Unseen, Some(_), None) => "Soloist hasn't said its device id: Markify can't find its own device".into(),
            (Own::Unseen, Some(c), Some(sid)) => {
                let named = own::namesakes(c, st.name.as_str());
                let listed: Vec<String> = c.devices.iter().map(|d| format!("{}{}", d.id, if d.hidden { " (hidden)" } else { "" })).collect();
                if named.is_empty() {
                    format!("Markify's device isn't in the cluster yet (Soloist's id {sid:?}); the cluster has {listed:?}")
                } else {
                    format!("Markify's device isn't in the cluster yet (Soloist's id {sid:?}); {named:?} called {:?} are other devices, left alone; the cluster has {listed:?}", st.name.as_str())
                }
            }
        };
        if !note.is_empty() && self.own_said.as_deref() != Some(note.as_str()) {
            match &own {
                Own::Unseen => log::warn!("[connect] {note}"),
                Own::Found(_) => log::info!("[connect] {note}"),
            }
            self.own_said = Some(note);
        }
        own
    }

    /// "Next" as it will be once Spotify takes the edits on their way
    fn next_shown(&self, p: &Playback) -> Vec<Entry> {
        self.edits.iter().fold(p.next.clone(), |next, e| e.edit.apply(&next, RESOLVE_NEXT))
    }

    /// Soloist says nothing when its own connection to Spotify dies (a
    /// network change, a Mac waking), and has no command to register
    /// again: it just stays out of the cluster. Restarting it brings it
    /// back under the same id within a second or two. A play that needs it
    /// restarts it at once; otherwise it's restarted after [`STRAY`], then
    /// less and less often while it stays out.
    fn watch_own(&mut self, snap: &Snapshot, own: &Own) {
        let speaker = self.speaker.as_ref().map(|s| s.state());
        // Up, with nothing wrong it knows of but being signed out (its one
        // try failed, perhaps offline: it never tries again). With no id
        // from it (its ready line went unread) a restart is tried too: it
        // reads it afresh.
        let fine = speaker.as_ref().is_some_and(|s| s.restartable() && !s.starting);
        // A check that's out (a play after a quiet spell) keeps the count:
        // the cluster it has is what there was, and the play that sent it
        // is the one that should restart the speaker at once
        let seen = snap.online && snap.cluster.is_some();
        match own {
            Own::Found(_) => {
                if self.revived.zip(self.unseen_since).is_some_and(|(r, u)| r >= u) {
                    log::info!("[connect] Markify's device is back in the cluster");
                }
                self.unseen_since = None;
                self.revive_gap = STRAY;
            }
            Own::Unseen if fine && seen => {
                let since = *self.unseen_since.get_or_insert_with(Instant::now);
                if !current(snap) {
                    return;
                }
                // Not while it says it's the active device (it may still be
                // playing what it has)
                let playing = speaker.is_some_and(|s| s.active == Some(true));
                let due = self.revived.map_or(since.elapsed() >= STRAY, |t| t.elapsed() >= self.revive_gap && since.elapsed() >= STRAY);
                if due && !playing && self.revive(&format!("not in Spotify Connect for {}s", since.elapsed().as_secs())) {
                    self.revive_gap = (self.revive_gap * 2).min(STRAY_MAX);
                }
            }
            // Offline, or the speaker has a problem of its own: nothing to tell
            Own::Unseen => self.unseen_since = None,
        }
    }

    /// A play is waiting for Markify's own device: if it has dropped out
    /// (missing past [`SETTLE`]), restart its speaker now, unless that was
    /// just done
    fn revive_for_play(&mut self) {
        let out = self.unseen_since.is_some_and(|t| t.elapsed() >= SETTLE);
        if out && !self.reviving() {
            self.revive("a play is waiting for it");
        }
    }

    /// A restart is still within its wait
    fn reviving(&self) -> bool {
        self.revived.is_some_and(|t| t.elapsed() < REVIVE_WAIT)
    }

    /// Restart Markify's speaker so it registers again (see `watch_own`)
    fn revive(&mut self, why: &str) -> bool {
        let Some(sp) = self.speaker.as_mut() else { return false };
        if !sp.restart() {
            return false;
        }
        log::warn!("[connect] Markify's device isn't in the cluster ({why}): restarting Soloist");
        self.revived = Some(Instant::now());
        true
    }

    fn publish(&mut self) {
        let snap = self.snapshot();
        let cluster = snap.cluster.as_ref();
        let own = self.own(cluster);
        self.watch_own(&snap, &own);
        self.watch_arrival(&snap, &own);
        // While it starts again for a name it has said no id yet: what's
        // active under the one it had is still this Mac
        let old_id = || self.rename_restart.as_ref().and_then(|r| r.old_id.as_deref());
        let own_id = own.id().or_else(old_id).map(str::to_string);
        let mut s = match view::now(&snap) {
            Some(now) => now.state,
            None => {
                let mut s = PlayerState::default();
                s.upcoming = self.held.clone();
                (s.manual, s.editable) = (self.held.len(), self.held.len());
                s.last = view::last(&snap).map(|mut t| {
                    fill(&mut t, &self.known);
                    t
                });
                s
            }
        };
        // Out of date: Spotify Connect dropped, or never answered
        let offline = !snap.online && (cluster.is_some() || snap.offline_since.is_some());
        s.offline = offline;
        s.unknown = !(snap.online && cluster.is_some());
        s.error_as_is = true;
        let choice = |d: &Device, active: bool| DeviceChoice {
            id: d.id.clone(),
            name: d.name.clone(),
            kind: d.kind,
            active,
            ours: own_id.as_deref() == Some(d.id.as_str()),
        };
        let playback = cluster.and_then(|c| c.active_playback());
        if let Some(c) = cluster {
            let active = c.active_device_id.as_deref();
            // Offline, where it plays (and whether) isn't known
            s.device = c.active().filter(|_| s.item.is_some() && !offline).map(|d| choice(d, true));
            s.devices = c.pickable().map(|d| choice(d, active == Some(d.id.as_str()))).collect();
        }
        if offline {
            s.playing = false;
        }
        // Markify's own device: has it played since it became active?
        let ours_active = s.device.as_ref().is_some_and(|d| d.ours);
        if !ours_active {
            if snap.online {
                self.played_here = false;
            }
        } else if playback.is_some_and(|p| p.is_running()) && snap.online {
            self.played_here = true;
        }
        s.here = ours_active && self.played_here;
        // Queue edits on their way: show them as they'll be
        if let Some(p) = playback.filter(|_| !self.edits.is_empty()) {
            view::show_next(&mut s, &snap, &self.next_shown(p));
        }
        // Songs Markify knows that Spotify's lookup hasn't answered yet
        if let Some(t) = s.track.as_mut() {
            fill(t, &self.known);
        }
        if s.track.is_none() {
            if let Some(t) = s.item.as_ref().and_then(|i| self.known.get(&i.uri)) {
                s.track = Some(t.clone());
            }
        }
        for t in &mut s.upcoming {
            fill(t, &self.known);
        }
        // Liked Songs under Spotify's own name for it: Markify's Liked
        // Songs (its page knows the session as its own)
        if s.context_uri.as_deref().is_some_and(|u| u != LIKED_SONGS && self.connect.is_liked(u)) {
            s.context_uri = Some(LIKED_SONGS.into());
        }
        // A list Markify started: name it as Markify does
        if let (Some((context, uris)), Some(i)) = (&self.list, &s.item) {
            let spotify_has_it = s.context_uri.as_deref().is_some_and(is_spotify_context);
            if !spotify_has_it && uris.contains(&i.uri) {
                s.context_uri = context.clone();
            }
        }
        // The slider is the playing device's; Markify's speaker's while
        // nothing plays
        match cluster.filter(|c| c.active_playback().is_some()).and_then(|c| c.active()).filter(|d| own_id.as_deref() != Some(d.id.as_str())) {
            Some(d) => {
                s.volume = self.elsewhere_volume(d);
                s.volume_fixed = offline || !self.takes_volume(d);
            }
            None if self.speaker.is_some() => s.volume = self.volume,
            None => {}
        }
        s.rename = self.rename();
        s.speaker_name = self.speaker.as_ref().map(|speaker| speaker.state().name);
        s.speaker_activity = self.speaker_activity(&snap, own_id.as_deref());
        s.plays_here = self.plays_here;
        s.can_undo = playback.is_some_and(|p| self.can_undo(p));
        // A queue edit Spotify refused goes again (see `pump_edits`): only
        // say so once Markify gives up on it
        let retrying = snap.refused == Some("set_queue") && !self.edits.is_empty();
        // An add_to_queue whose answer was lost may have landed anyway:
        // wait to see it in Spotify's queue before saying it didn't
        let seeing = snap.refused == Some("add_to_queue") && (self.add_landed || self.edits.iter().any(|e| e.added));
        // Offline shows as offline, not as an error; a command that failed
        // still says so
        let connection = offline && snap.refused.is_none();
        s.error = self.error.clone().or(snap.error.clone().filter(|_| !retrying && !seeing && !connection));
        // Queue edits settle once Spotify shows them (or they're dropped)
        s.answers_queue = true;
        let unsettled = self.edits.iter().map(|e| e.seq).chain(self.waiting.iter().flat_map(|w| w.commands.iter().filter_map(|c| c.seq))).filter(|&n| n > 0).min();
        s.queue_settled = unsettled.map_or(self.received, |n| n - 1);
        s.queue_refused = self.queue_refused;
        if self.start_waits() {
            s.loading = true;
        }
        if let Some(g) = &self.guess {
            if snap.pushes > g.pushes || Instant::now() >= g.until {
                self.guess = None;
            } else {
                (g.apply)(&mut s);
            }
        }
        self.show_held_press(&mut s);
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = s;
        (self.on_change)();
    }

    /// Another device's volume can be changed, as far as Markify knows
    fn takes_volume(&self, d: &Device) -> bool {
        !d.fixed_volume && self.connect.volume_sent(&d.id) != Sent::Refused
    }

    /// The volume asked for has gone, and the cluster has had time to say
    /// it (or it didn't go through): what the cluster says shows again
    fn volume_caught_up(&self) -> bool {
        self.asked_volume.as_ref().is_some_and(|(id, _)| match self.connect.volume_sent(id) {
            Sent::Sending => false,
            Sent::Taken(at) => at.elapsed() >= OPTIMISTIC,
            Sent::Never | Sent::Failed | Sent::Refused => true,
        })
    }

    /// The volume to show for another device `d`: the one the owner asked
    /// for while the cluster catches up (a drag's earlier values come back
    /// one by one, and would pull the slider back), else the cluster's
    fn elsewhere_volume(&mut self, d: &Device) -> f32 {
        if self.volume_caught_up() || self.asked_volume.as_ref().is_some_and(|(id, _)| *id != d.id) {
            self.asked_volume = None;
        }
        self.asked_volume.as_ref().map_or(d.volume, |(_, v)| *v)
    }

    fn guess(&mut self, apply: impl Fn(&mut PlayerState) + Send + 'static) {
        self.guess = Some(Guess { pushes: self.snapshot().pushes, until: Instant::now() + OPTIMISTIC, apply: Box::new(apply) });
    }

    /// `id` is this Mac's speaker, or could be: it hasn't said its id
    fn may_be_own(&self, id: &str) -> bool {
        self.speaker.as_ref().is_some_and(|s| s.state().device_id.is_none_or(|own| own.eq_ignore_ascii_case(id)))
    }

    /// A song has been sent to this Mac's speaker, or moved to it
    fn expect_song_here(&mut self) {
        self.on_its_way_here = Some(OnItsWay { since: Instant::now(), pushes: self.snapshot().pushes });
    }

    /// Spotify shows the song playing here, or it's not coming any more
    fn watch_arrival(&mut self, snap: &Snapshot, own: &Own) {
        let Some(song) = &self.on_its_way_here else { return };
        let cluster = snap.cluster.as_ref();
        let runs_here = own.id().is_some_and(|id| cluster.and_then(|c| c.active_device_id.as_deref()) == Some(id))
            && cluster.and_then(|c| c.active_playback()).is_some_and(|p| p.is_running());
        if runs_here && snap.pushes > song.pushes || song.since.elapsed() >= ARRIVES {
            self.on_its_way_here = None;
        }
    }

    fn speaker_activity(&self, snap: &Snapshot, own_id: Option<&str>) -> SpeakerActivity {
        let Some(speaker) = self.speaker.as_ref().map(|s| s.state()) else { return SpeakerActivity::Silent };
        // Spotify may say a while longer that the one before plays
        if self.rename_restart.as_ref().is_some_and(|r| r.nothing_runs(&speaker)) {
            return SpeakerActivity::Silent;
        }
        let cluster = snap.cluster.as_ref();
        let shown_playing = own_id.is_some_and(|id| cluster.and_then(|c| c.active_device_id.as_deref()) == Some(id))
            && cluster.and_then(|c| c.active_playback()).is_some_and(|p| p.is_running());
        if speaker.playing || shown_playing {
            SpeakerActivity::Playing
        } else if self.on_its_way_here.is_some() {
            SpeakerActivity::SongOnItsWay
        } else {
            SpeakerActivity::Silent
        }
    }

    /// Whether starting this Mac's speaker again could cut off a song, or
    /// one about to start here. In doubt it could: a song that stops
    /// without the owner's say is worse than a name that waits.
    fn restart_may_cut_off_a_song(&self) -> bool {
        let Some(speaker) = &self.speaker else { return false };
        // While it starts again for a name, a start waits for that anyway
        let start_waits = self.rename_restart.is_none() && self.start_waits();
        let on_its_way = self.on_its_way_here.as_ref().is_some_and(|song| song.since.elapsed() < ARRIVES);
        start_waits || on_its_way || may_play_here(&self.snapshot(), &speaker.state())
    }

    /// Where another name for the speaker stands
    fn rename(&self) -> Option<Rename> {
        if let Some(restart) = &self.rename_restart {
            return Some(Rename::UnderWay(restart.name.clone()));
        }
        let name = self.speaker.as_ref()?.state().next_name?;
        Some(Rename::Waiting { name, restart_now: self.restart_now() })
    }

    /// What's shown of a name that waits is out of date. Nothing tells of
    /// some of what it depends on: a song overdue, or Soloist pausing.
    fn waiting_name_changed(&self) -> bool {
        let shown = self.state.lock().unwrap_or_else(|e| e.into_inner()).rename.clone();
        shown.is_some() && shown != self.rename()
    }

    fn restart_now(&self) -> RestartNow {
        if !self.speaker.as_ref().is_some_and(|s| s.state().runs()) {
            RestartNow::IsImpossible
        } else if self.restart_may_cut_off_a_song() {
            RestartNow::CutsOffASong
        } else {
            RestartNow::CutsNothingOff
        }
    }

    fn send(&mut self, to: &str, c: Cc) {
        if self.may_be_own(to) {
            match &c {
                Cc::Play { .. } | Cc::Resume | Cc::SkipNext(_) | Cc::SkipPrev => self.expect_song_here(),
                Cc::Pause => self.on_its_way_here = None,
                _ => {}
            }
        }
        if let Cc::Play { context, skip_to, .. } = &c {
            let song = skip_to.uri.clone().unwrap_or_default();
            let cluster = self.snapshot().cluster;
            let ours = self.own(cluster.as_ref()).id() == Some(to);
            let shown = match context {
                PlayContext::Uri(u) => loggable(u),
                PlayContext::Tracks(t) => format!("a list of {} songs", t.len()),
            };
            self.sent_play = Some(SentPlay { at: Instant::now(), to: to.to_string(), song: song.clone(), ours, context: shown, retry: None });
            let liked = matches!(context, PlayContext::Uri(u) if same_context(u, LIKED_SONGS));
            self.sent_liked = liked.then(|| {
                let snap = self.snapshot();
                let before = snap.cluster.as_ref().and_then(|c| c.active_playback()).map(|p| (p.context_uri.clone(), p.track.uri.clone()));
                SentLiked { at: Instant::now(), to: to.to_string(), song, before }
            });
        }
        self.error = None;
        self.connect.send(to, c);
    }

    /// A play of Liked Songs sent as the account's collection: once the
    /// cluster shows it playing, the context it names is Spotify's name
    /// for Liked Songs, if that isn't one Markify knows
    fn watch_liked(&mut self) {
        let Some(sent) = self.sent_liked.as_ref() else { return };
        if sent.at.elapsed() >= STARTS {
            self.sent_liked = None;
            return;
        }
        let snap = self.snapshot();
        let Some(c) = snap.cluster.as_ref().filter(|_| snap.online) else { return };
        let Some(p) = c.active_playback().filter(|_| c.active_device_id.as_deref() == Some(sent.to.as_str())) else { return };
        let now = (p.context_uri.clone(), p.track.uri.clone());
        if p.track.uri != sent.song || sent.before.as_ref() == Some(&now) {
            return;
        }
        self.sent_liked = None;
        if let Some(uri) = now.0.filter(|u| !self.connect.is_liked(u)) {
            self.connect.learn_liked_alias(&uri);
        }
    }

    /// A play went to Markify's own device: once its speaker holds the
    /// song asked for, it started. If it doesn't within [`STARTS`], say so
    /// in the log (the owner's Resume: Soloist became active and played
    /// nothing, and nothing else said why), and a Resume's play in the
    /// song's context goes again as the song on its own, unless another
    /// device is active by then. True if it did.
    fn watch_start(&mut self) -> bool {
        let Some(sent) = self.sent_play.as_ref() else { return false };
        let Some(sp) = self.speaker.as_ref().map(|s| s.state()).filter(|_| sent.ours) else {
            self.sent_play = None;
            return false;
        };
        if sp.holds.as_ref().is_some_and(|h| h.as_deref() == Some(sent.song.as_str())) {
            self.sent_play = None;
            return false;
        }
        if sent.at.elapsed() < STARTS {
            return false;
        }
        let Some(mut sent) = self.sent_play.take() else { return false };
        let snap = self.snapshot();
        let cluster = snap.cluster.as_ref();
        // Another device took over since (the owner started something on
        // their phone): going again here would take it back from there
        let active = cluster.and_then(|c| c.active_device_id.as_deref());
        if sent.retry.is_some() && active.is_some_and(|a| a != sent.to) {
            sent.retry = None;
            log::info!("[connect] a Resume's play of {} in {} isn't tried again: another device is active now", sent.song, sent.context);
        }
        log::warn!(
            "[connect] this Mac's speaker took the play of {} in {} {} s ago but hasn't started it: it says it holds {:?}, active {:?}, problem {:?}; Spotify's active device {:?}, its song {:?}{}",
            sent.song,
            sent.context,
            sent.at.elapsed().as_secs(),
            sp.holds,
            sp.active,
            sp.problem,
            active,
            cluster.and_then(|c| c.playback.as_ref()).map(|p| p.track.uri.as_str()),
            if sent.retry.is_some() { "; playing the song on its own" } else { "" },
        );
        let Some(seek_ms) = sent.retry else { return false };
        let skip_to = SkipTo { index: None, uri: Some(sent.song.clone()), uid: None };
        self.send(&sent.to, Cc::Play { context: PlayContext::Tracks(vec![sent.song]), skip_to, seek_ms });
        self.guess(|s| (s.playing, s.loading) = (true, true));
        true
    }

    /// Why nothing can start here
    fn no_device(&self) -> String {
        let st = self.speaker.as_ref().map(|s| s.state());
        match st {
            Some(SpeakerState { problem: Some(p), .. }) => p,
            // Soloist runs, but nothing in the cluster is proven to be it
            // (or it never said its id)
            Some(_) => "Can't find this Mac's speaker in Spotify Connect, so nothing played".into(),
            None => "Set up playback: Markify's speaker (Spotify Soloist) isn't ready, and no other device is playing".into(),
        }
    }

    /// Whether a play can go out: only once Markify knows what plays
    /// where (a current cluster), and, to start here, once Markify's own
    /// device is in it. A play never goes to Soloist on a guess.
    fn gate(&mut self, snap: &Snapshot) -> Gate {
        if !current(snap) {
            return Gate::Wait { fresh: false };
        }
        let cluster = snap.cluster.as_ref();
        if cluster.and_then(|c| c.active_playback()).is_some() && cluster.and_then(|c| c.active()).is_some() {
            return Gate::Go;
        }
        match self.own(cluster) {
            Own::Found { .. } => Gate::Go,
            Own::Unseen if self.speaker.as_ref().is_some_and(|s| s.state().restartable()) => Gate::Wait { fresh: true },
            Own::Unseen => Gate::Fail(self.no_device()),
        }
    }

    /// As [`Worker::gate`], for [`Command::PlayHere`]: what's active
    /// elsewhere doesn't matter
    fn gate_here(&mut self, snap: &Snapshot) -> Gate {
        if !current(snap) {
            return Gate::Wait { fresh: false };
        }
        match self.own(snap.cluster.as_ref()) {
            Own::Found { .. } => Gate::Go,
            Own::Unseen if self.speaker.as_ref().is_some_and(|s| s.state().restartable()) => Gate::Wait { fresh: true },
            Own::Unseen => Gate::Fail(self.no_device()),
        }
    }

    fn gate_for(&mut self, command: &Command, snap: &Snapshot) -> Gate {
        match command {
            Command::PlayHere { .. } => self.gate_here(snap),
            _ => self.gate(snap),
        }
    }

    /// Commands that waited for a current cluster: run them against it, or
    /// say they couldn't
    fn try_waiting(&mut self) {
        let Some(w) = self.waiting.take() else { return };
        let snap = self.snapshot();
        if current(&snap) {
            for c in w.commands {
                // Rows mean what they pointed at when pressed, or nothing
                if let Some(aim) = &c.aim {
                    if !self.aim_holds(aim) {
                        log::warn!("[connect] a queue command that waited is dropped: what its rows pointed at changed ({aim:?})");
                        self.undo.clear();
                        self.error = Some(QUEUE_LOST.into());
                        continue;
                    }
                }
                self.dispatch(c.command, c.seq);
            }
        } else if w.since.elapsed() >= FRESH && !snap.checking {
            let started = w.commands.iter().any(|c| is_start(&c.command));
            log::warn!("[connect] {} command(s) dropped: no current cluster after {FRESH:?}", w.commands.len());
            self.error = Some(if started {
                "Not connected to Spotify Connect, so nothing played".into()
            } else {
                format!("{QUEUE_LOST}: not connected to Spotify Connect")
            });
        } else {
            self.waiting = Some(w);
        }
    }

    /// A start was pressed and hasn't gone out yet
    fn start_waits(&self) -> bool {
        self.for_speaker.is_some()
            || self.pending.is_some()
            || self.start_waits_for_cluster()
            || self.rename_restart.as_ref().is_some_and(|r| r.holds_a_press())
    }

    fn start_waits_for_cluster(&self) -> bool {
        self.waiting.as_ref().is_some_and(|w| w.commands.iter().any(|c| is_start(&c.command)))
    }

    /// Drop the plays that wait (for the cluster, or for Markify's own
    /// device); true if there were any
    fn take_back_starts(&mut self) -> bool {
        let waited = self.start_waits();
        self.drop_held_press();
        self.for_speaker = None;
        self.pending = None;
        if let Some(w) = self.waiting.as_mut() {
            w.commands.retain(|c| !is_start(&c.command));
        }
        if self.waiting.as_ref().is_some_and(|w| w.commands.is_empty()) {
            self.waiting = None;
        }
        waited
    }

    /// Hold `command` until the cluster is current (see [`Waiting`]),
    /// with what its rows point at now
    fn wait(&mut self, command: Command, seq: Option<u64>) {
        self.error = None;
        // A toggle was decided when pressed (see `pressed`). What it will
        // do shows at once while only a check holds it, so a second press
        // means the opposite.
        let snap = self.snapshot();
        if snap.online && snap.cluster.is_some() {
            match &command {
                Command::Pause => self.guess(|s| s.playing = false),
                Command::Resume { .. } => self.guess(|s| s.playing = true),
                _ => {}
            }
        }
        let aim = self.aim(&command);
        let w = self.waiting.get_or_insert_with(|| Waiting { commands: Vec::new(), since: Instant::now() });
        let starts = is_start(&command);
        if starts {
            w.commands.retain(|c| !is_start(&c.command));
        }
        w.commands.push(Waited { command, aim, seq });
        if starts {
            self.drop_held_press();
        }
    }

    /// What `command`'s rows point at in the panel as shown now
    fn aim(&self, command: &Command) -> Option<Aim> {
        let snap = self.snapshot();
        match snap.cluster.as_ref().and_then(|c| c.active_playback()) {
            Some(p) => {
                let next = self.next_shown(p);
                let shown = queue::rows(&next, RESOLVE_NEXT);
                let rows = rows_of(command, shown.len())?;
                let rows = rows.into_iter().map(|r| (r, shown.get(r).map(|&at| (next[at].uri.clone(), next[at].uid.clone())))).collect();
                Some(Aim::Queue { under: under(p), rows })
            }
            None => rows_of(command, self.held.len()).map(|_| Aim::Held),
        }
    }

    /// The rows still point at the same entries, under the same song
    fn aim_holds(&self, aim: &Aim) -> bool {
        let snap = self.snapshot();
        let playback = snap.cluster.as_ref().and_then(|c| c.active_playback());
        match (aim, playback) {
            (Aim::Held, p) => p.is_none(),
            (Aim::Queue { .. }, None) => false,
            (Aim::Queue { under: was, rows }, Some(p)) => {
                if *was != under(p) {
                    return false;
                }
                let next = self.next_shown(p);
                let shown = queue::rows(&next, RESOLVE_NEXT);
                rows.iter().all(|(r, entry)| shown.get(*r).map(|&at| (next[at].uri.clone(), next[at].uid.clone())) == *entry)
            }
        }
    }

    /// A Resume would go to this Mac's speaker (it's the active device, or
    /// nothing is), and the speaker hasn't said what it holds since it
    /// started or reconnected. A speaker with a problem of its own doesn't
    /// hold anything up: the play says why it can't.
    fn speaker_unready(&mut self, snap: &Snapshot) -> bool {
        let Some(st) = self.speaker.as_ref().map(|s| s.state()) else { return false };
        if st.holds.is_some() || st.problem.is_some() {
            return false;
        }
        let cluster = snap.cluster.as_ref();
        let playing_on = cluster.and_then(|c| c.active_playback()).and_then(|_| cluster.and_then(|c| c.active())).map(|d| d.id.clone());
        match playing_on {
            Some(id) => self.own(cluster).id() == Some(id.as_str()),
            None => true,
        }
    }

    /// The Resume held for this Mac's speaker: send it once the speaker
    /// says what it holds, or after [`READY`] anyway
    fn try_for_speaker(&mut self) {
        let Some(p) = self.for_speaker.take() else { return };
        let snap = self.snapshot();
        let ready = !self.speaker_unready(&snap);
        if !ready && p.since.elapsed() < READY {
            self.for_speaker = Some(p);
            return;
        }
        if ready {
            log::info!("[connect] this Mac's speaker said what it holds after {} ms: the Resume goes", p.since.elapsed().as_millis());
        } else {
            log::warn!("[connect] this Mac's speaker hasn't said what it holds after {READY:?}: the Resume goes anyway");
        }
        self.released = true;
        self.command(p.command);
        self.released = false;
    }

    /// A play that waited: send it once Markify knows enough, or say why not
    fn try_pending(&mut self) {
        let Some(p) = self.pending.take() else { return };
        let snap = self.snapshot();
        match self.gate_for(&p.command, &snap) {
            Gate::Go => self.dispatch(p.command, None),
            Gate::Wait { fresh } => {
                let waited = p.since.elapsed();
                if !fresh && waited >= FRESH && !snap.checking {
                    self.error = Some("Not connected to Spotify Connect, so nothing played".into());
                } else if fresh && waited >= REGISTER && !self.reviving() {
                    self.error = Some(self.no_device());
                } else {
                    if fresh {
                        self.revive_for_play();
                    }
                    self.pending = Some(p);
                }
            }
            Gate::Fail(why) => self.error = Some(why),
        }
    }

    /// A command from the app (queue edits are counted, see
    /// [`PlayerState::queue_settled`])
    fn command(&mut self, command: Command) {
        if matches!(command, Command::PlayHere { .. }) {
            self.plays_here += 1;
        }
        let seq = command.is_queue_edit().then(|| {
            self.queue_refused = false;
            self.received += 1;
            self.received
        });
        self.dispatch(command, seq);
    }

    fn dispatch(&mut self, command: Command, seq: Option<u64>) {
        self.running_seq = seq.unwrap_or(0);
        let snap = self.snapshot();
        // Plays and queue edits wait until Markify knows what plays where
        // (in order, behind any that already wait)
        let current = current(&snap);
        if needs_cluster(&command) && (!current || self.waiting.is_some()) {
            self.wait(command, seq);
            return;
        }
        // Offline, what plays where isn't known: a pause or a skip would go
        // to a device that may not be playing any more
        if !(snap.online && snap.cluster.is_some())
            && matches!(command, Command::Pause | Command::Next | Command::Previous | Command::Seek(_) | Command::Shuffle(_) | Command::Repeat(_))
        {
            // Pause still takes back a play that's waiting
            if matches!(command, Command::Pause) && self.take_back_starts() {
                self.error = None;
            } else if snap.cluster.is_some() {
                self.error = Some("Not connected to Spotify Connect".into());
            }
            return;
        }
        let command = if self.rename_restart.is_some() {
            match self.hold_for_rename(command, &snap) {
                Some(command) => command,
                None => return,
            }
        } else {
            command
        };
        // A pause while a check is out: the play waiting for it is taken
        // back too
        if matches!(command, Command::Pause) {
            self.take_back_starts();
        }
        // The last start pressed counts: a Resume held for the speaker
        // gives way
        if is_start(&command) && !self.released {
            self.for_speaker = None;
        }
        // A Resume for this Mac's speaker waits until it says what it
        // holds: what to send depends on it, and one sent to a Soloist
        // still starting may start nothing
        if resumes(&command) && !self.released && self.speaker_unready(&snap) {
            log::info!("[connect] a Resume waits for this Mac's speaker to say what it holds");
            self.error = None;
            self.for_speaker = Some(PendingStart { command, since: Instant::now() });
            return;
        }
        // A play waits until Markify knows where playback is
        if matches!(command, Command::PlayContext { .. } | Command::PlayHere { .. } | Command::PlayIn { .. } | Command::Play | Command::PlayQueued(_)) {
            let starts = match &command {
                Command::PlayQueued(_) => snap.cluster.as_ref().and_then(|c| c.active_playback()).is_none(),
                _ => true,
            };
            if starts {
                match self.gate_for(&command, &snap) {
                    Gate::Go => {}
                    Gate::Wait { fresh } => {
                        self.error = None;
                        if fresh {
                            self.revive_for_play();
                        }
                        let since = self.pending.take().map(|p| p.since).unwrap_or_else(Instant::now);
                        self.pending = Some(PendingStart { command, since });
                        return;
                    }
                    Gate::Fail(why) => {
                        self.error = Some(why);
                        return;
                    }
                }
            }
        }
        let cluster = snap.cluster.clone();
        let active = cluster.as_ref().and_then(|c| c.active().cloned()).filter(|_| cluster.as_ref().is_some_and(|c| c.active_playback().is_some()));
        let playback = cluster.as_ref().and_then(|c| c.active_playback().cloned());
        match command {
            Command::PlayContext { context_uri, tracks, index } => {
                self.play_list(context_uri, tracks, index, Find::Index, active.as_ref(), cluster.as_ref());
            }
            Command::PlayIn { context_uri, track, liked_at } => {
                log::info!("[connect] resume {} in {}, where it was last played", track.uri, loggable(&context_uri));
                self.play_list(Some(context_uri), vec![*track], 0, Find::Uri { liked_at }, active.as_ref(), cluster.as_ref());
            }
            Command::Play => match (&active, &playback) {
                (Some(d), Some(p)) => self.resume(d, p, cluster.as_ref(), &snap),
                _ => self.start_here(cluster.as_ref(), &snap),
            },
            Command::Pause => {
                self.pending = None;
                if let Some(w) = self.waiting.as_mut() {
                    w.commands.retain(|c| !is_start(&c.command));
                }
                if let Some(d) = &active {
                    self.send(&d.id.clone(), Cc::Pause);
                    let at = snap_position(&self.state);
                    self.guess(move |s| {
                        s.playing = false;
                        *s = std::mem::take(s).with_position(at, Instant::now());
                    });
                }
            }
            Command::Toggle => {
                let running = playback.as_ref().is_some_and(|p| p.is_running());
                self.command(if running { Command::Pause } else { Command::Play });
            }
            Command::Next => {
                if let Some(d) = &active {
                    self.send(&d.id.clone(), Cc::SkipNext(None));
                }
            }
            Command::Previous => {
                if let Some(d) = &active {
                    self.send(&d.id.clone(), Cc::SkipPrev);
                }
            }
            Command::Seek(ms) => {
                if let Some(d) = &active {
                    self.send(&d.id.clone(), Cc::SeekTo(ms));
                    self.guess(move |s| *s = std::mem::take(s).with_position(ms, Instant::now()));
                }
            }
            Command::Volume(v) => {
                let v = v.clamp(0., 1.);
                let own = self.own(cluster.as_ref());
                if let Some(d) = active.as_ref().filter(|d| own.id() != Some(d.id.as_str())) {
                    // Offline it may not be playing any more
                    if snap.online && self.takes_volume(d) && self.connect.set_volume(&d.id, v) {
                        self.asked_volume = Some((d.id.clone(), v));
                    }
                    return;
                }
                self.volume = v;
                if let Some(sp) = &mut self.speaker {
                    sp.set_volume(v);
                }
            }
            Command::PlayHere { tracks, position_ms } => {
                let Some(to) = self.own(cluster.as_ref()).id().map(str::to_string) else {
                    self.error = Some(self.no_device());
                    return;
                };
                let Some(first) = tracks.first() else { return };
                for t in &tracks {
                    self.known.insert(t.uri.clone(), t.clone());
                }
                self.held.clear();
                self.edits.clear();
                self.undo.clear();
                let skip_to = SkipTo { index: Some(0), uri: Some(first.uri.clone()), uid: None };
                let list = uris(&tracks);
                self.list = Some((None, list.clone()));
                self.send(&to, Cc::Play { context: PlayContext::Tracks(list), skip_to, seek_ms: position_ms });
                // The songs are in order already, and what repeats isn't
                // Spotify's to say
                let last = cluster.as_ref().and_then(|c| c.playback.as_ref());
                if last.is_some_and(|p| p.shuffle || p.repeat_context || p.repeat_track) {
                    if cluster.as_ref().and_then(|c| c.device(&to)).is_some_and(|d| d.set_options) {
                        self.send(&to, Cc::SetOptions { shuffle: Some(false), repeat_context: Some(false), repeat_track: Some(false) });
                    } else {
                        for c in [Cc::Shuffle(false), Cc::RepeatContext(false), Cc::RepeatTrack(false)] {
                            self.send(&to, c);
                        }
                    }
                }
            }
            Command::SilenceSpeaker { restart } => {
                self.take_back_starts();
                // It's being stopped already
                if self.rename_restart.is_some() {
                    return;
                }
                let Some(to) = self.own(cluster.as_ref()).id().map(str::to_string) else { return };
                let activity = self.speaker_activity(&snap, Some(&to));
                if activity == SpeakerActivity::Silent {
                    return;
                }
                if restart {
                    self.on_its_way_here = None;
                    self.revive("it has to stop playing and doesn't");
                } else {
                    self.send(&to, Cc::Pause);
                }
            }
            Command::SpeakerVolume(v) => {
                self.volume = v.clamp(0., 1.);
                if let Some(sp) = &mut self.speaker {
                    sp.set_volume(self.volume);
                }
            }
            Command::RenameSpeaker { name, even_if_playing } => {
                let restart_now = even_if_playing || !self.restart_may_cut_off_a_song();
                let Some(speaker) = &mut self.speaker else { return };
                let before = speaker.state();
                speaker.rename(name.clone(), restart_now);
                if restart_now {
                    self.rename_restart_began(name, before);
                }
            }
            Command::Shuffle(on) => {
                if let Some(d) = &active {
                    let c = if d.set_options {
                        Cc::SetOptions { shuffle: Some(on), repeat_context: None, repeat_track: None }
                    } else {
                        Cc::Shuffle(on)
                    };
                    self.send(&d.id.clone(), c);
                    self.guess(move |s| s.shuffle = on);
                }
            }
            Command::Repeat(r) => {
                if let Some(d) = &active {
                    let (context, track) = (r != Repeat::Off, r == Repeat::One);
                    if d.set_options {
                        self.send(&d.id.clone(), Cc::SetOptions { shuffle: None, repeat_context: Some(context), repeat_track: Some(track) });
                    } else {
                        self.send(&d.id.clone(), Cc::RepeatContext(context));
                        self.send(&d.id.clone(), Cc::RepeatTrack(track));
                    }
                    self.guess(move |s| s.repeat = r);
                }
            }
            Command::PlayNext(tracks) => self.edit(playback.as_ref(), tracks.clone(), Edit::Insert { uris: uris(&tracks), at: 0 }),
            Command::AddToQueue(tracks) => {
                self.edit(playback.as_ref(), tracks.clone(), Edit::Insert { uris: uris(&tracks), at: usize::MAX })
            }
            Command::InsertQueued { tracks, at } => self.edit(playback.as_ref(), tracks.clone(), Edit::Insert { uris: uris(&tracks), at }),
            Command::RemoveQueuedMany(rows) => self.edit(playback.as_ref(), vec![], Edit::Remove(rows)),
            Command::MoveQueued { from, to } => self.edit(playback.as_ref(), vec![], Edit::Move { from, to }),
            Command::MoveQueuedMany { from, to } => self.edit(playback.as_ref(), vec![], Edit::MoveToQueued { from, to }),
            Command::ClearQueue => self.edit(playback.as_ref(), vec![], Edit::ClearQueued),
            Command::PlayQueued(i) => match (&active, &playback) {
                (Some(d), Some(p)) => {
                    // The row as shown (edits on their way included)
                    let next = self.next_shown(p);
                    let rows = queue::rows(&next, RESOLVE_NEXT);
                    if let Some(&at) = rows.get(i) {
                        let entry = next[at].clone();
                        self.send(&d.id.clone(), Cc::SkipNext(Some(entry)));
                    }
                }
                _ => {
                    if i < self.held.len() {
                        let tracks: Vec<Track> = self.held.drain(i..).collect();
                        self.held.clear();
                        self.command(Command::PlayContext { context_uri: None, tracks, index: 0 });
                    }
                }
            },
            Command::Undo => {
                match &playback {
                    Some(p) if self.can_undo(p) => {
                        let step = self.undo.pop().expect("checked");
                        self.edits.push(PendingEdit::new(KeyedEdit::Replace(step.before), HashMap::new(), p, 0));
                    }
                    // "Next" changed since (the song, or a song queued
                    // elsewhere): undoing would undo more than the edit
                    _ if !self.undo.is_empty() => {
                        self.undo.clear();
                        self.error = Some(QUEUE_LOST.into());
                    }
                    _ => {}
                }
            }
            Command::Stop => {
                // Signing out: pause Markify's own playback, nobody else's
                let own = self.own(cluster.as_ref());
                if let Some(d) = active.filter(|d| own.id() == Some(d.id.as_str())) {
                    self.send(&d.id, Cc::Pause);
                }
                self.held.clear();
                self.pending = None;
                self.for_speaker = None;
                self.waiting = None;
                self.rename_restart = None;
            }
            Command::Transfer(to) => {
                self.error = None;
                if self.may_be_own(&to) {
                    self.expect_song_here();
                } else {
                    self.on_its_way_here = None;
                }
                self.connect.transfer(&to);
            }
            // Decided here, once the cluster says what's loaded
            Command::Resume { otherwise } => match (&active, &playback) {
                (Some(d), Some(p)) => {
                    if !p.is_running() {
                        self.resume(d, p, cluster.as_ref(), &snap);
                    }
                }
                _ => match otherwise.filter(|_| self.held.is_empty()) {
                    Some(c) => self.command(*c),
                    None => self.command(Command::Play),
                },
            },
            Command::Place { tracks, front } => {
                let loaded = active.is_some() && playback.is_some();
                self.command(if front { Command::PlayNext(tracks) } else { Command::AddToQueue(tracks) });
                if !loaded {
                    self.command(Command::PlayQueued(0));
                }
            }
            Command::Shutdown => {}
        }
    }

    /// Play `tracks` from `index`, in `context_uri` when Spotify knows it
    /// (else as the list itself), where playback is or else here. How the
    /// song is found there: see [`Find`].
    fn play_list(&mut self, context_uri: Option<String>, tracks: Vec<Track>, index: usize, find: Find, active: Option<&Device>, cluster: Option<&Cluster>) {
        self.pending = None;
        for t in &tracks {
            self.known.insert(t.uri.clone(), t.clone());
        }
        // Where playback is, as Spotify's apps do; else here
        let own = self.own(cluster);
        let Some(to) = active.map(|d| d.id.clone()).or_else(|| own.id().map(str::to_string)) else {
            self.error = Some(self.no_device());
            return;
        };
        let Some(track) = tracks.get(index).cloned() else { return };
        let uris: Vec<String> = tracks.iter().map(|t| t.uri.clone()).collect();
        // Liked Songs (under any of its names) goes as the account's
        // collection, as a Liked Songs row does; without a username it's
        // played as the list of its songs
        let liked = context_uri.as_deref().is_some_and(|u| self.connect.is_liked(u));
        let spotify_context = match context_uri.as_deref() {
            Some(_) if liked => self.connect.liked_context(),
            Some(u) if is_spotify_context(u) => Some(u.to_string()),
            _ => None,
        };
        let context = match spotify_context {
            Some(uri) => {
                self.list = None;
                PlayContext::Uri(uri)
            }
            None => {
                self.list = Some((context_uri.clone(), uris.clone()));
                PlayContext::Tracks(uris)
            }
        };
        self.held.clear();
        self.edits.clear();
        let at = match find {
            Find::Index => Some(index as u32),
            // In a context, by its URI unless where it is there is known
            Find::Uri { liked_at } => match &context {
                PlayContext::Uri(_) => liked_at.filter(|_| liked).map(|i| i as u32),
                PlayContext::Tracks(_) => Some(index as u32),
            },
        };
        let skip_to = SkipTo { index: at, uri: Some(track.uri.clone()), uid: None };
        // A Resume in the song's context: tried again as the song alone if
        // this Mac's speaker doesn't start it
        let retry = matches!(find, Find::Uri { .. }) && matches!(context, PlayContext::Uri(_));
        self.send(&to, Cc::Play { context, skip_to, seek_ms: 0 });
        if retry {
            self.arm_retry(0);
        }
        let shown = if liked { Some(LIKED_SONGS.to_string()) } else { context_uri };
        self.guess(move |s| {
            s.item = Some(crate::player::Item::of(&track.uri));
            s.track = Some(track.clone());
            s.context_uri = shown.clone();
            (s.playing, s.loading) = (true, true);
            *s = std::mem::take(s).with_position(0, Instant::now());
        });
    }

    /// Play with nothing active: the songs queued here, else the account's
    /// last song where it stopped, on Markify's own speaker
    fn start_here(&mut self, cluster: Option<&Cluster>, snap: &Snapshot) {
        if !self.held.is_empty() {
            let tracks = std::mem::take(&mut self.held);
            return self.command(Command::PlayContext { context_uri: None, tracks, index: 0 });
        }
        let Some(p) = cluster.and_then(|c| c.playback.clone()) else {
            log::info!("[connect] play with nothing active: Spotify keeps no last session, so nothing to pick up");
            return;
        };
        log::info!(
            "[connect] play with nothing active: Spotify's last session is {} ({:?}) in {}, {} at {} ms",
            p.track.uri,
            p.track.provider,
            p.context_uri.as_deref().map_or("no context".into(), loggable),
            if p.is_running() { "playing" } else { "paused" },
            snap.position_ms()
        );
        let own = self.own(cluster);
        let Some(to) = own.id().map(str::to_string) else {
            self.error = Some(self.no_device());
            return;
        };
        self.load_again(&to, &p, snap.position_ms());
    }

    /// Resume the paused session on the active device `d`. Spotify keeps
    /// Markify's own device active, paused, through a Soloist restart (the
    /// app quit and opened again, or [`Worker::revive`]), but the new
    /// Soloist holds nothing, and a resume makes it play nothing. Then the
    /// session is loaded on it again, where it stopped.
    fn resume(&mut self, d: &Device, p: &Playback, cluster: Option<&Cluster>, snap: &Snapshot) {
        if self.holds_nothing(d, cluster) {
            log::info!("[connect] Markify's device is active but Soloist holds nothing (it restarted): loading {} again", p.track.uri);
            self.load_again(&d.id, p, snap.position_ms());
        } else {
            self.send(&d.id, Cc::Resume);
            self.guess(|s| s.playing = true);
        }
    }

    /// `d` is Markify's own device, and its Soloist says it holds nothing
    fn holds_nothing(&mut self, d: &Device, cluster: Option<&Cluster>) -> bool {
        let empty = self.speaker.as_ref().is_some_and(|s| s.state().holds == Some(None));
        empty && self.own(cluster).id() == Some(d.id.as_str())
    }

    /// Play `p`'s song on `to` from `seek_ms`, in its album or playlist
    /// when it's from one. By URI, not the entry's uid: a uid is the old
    /// session's, and may name nothing in the context loaded afresh.
    fn load_again(&mut self, to: &str, p: &Playback, seek_ms: u32) {
        let song = PlayContext::Tracks(vec![p.track.uri.clone()]);
        // A song queued by hand or by autoplay isn't in the context (one
        // Spotify names no provider for is taken to be)
        let from_context = match &p.track.provider {
            Provider::Context => true,
            Provider::Other(s) => s.is_empty(),
            Provider::Queue | Provider::Autoplay => false,
        };
        let context = match p.context_uri.as_deref().filter(|u| from_context && (is_spotify_context(u) || self.connect.is_liked(u))) {
            Some(u) if self.connect.is_liked(u) => match self.connect.liked_context() {
                Some(liked) => PlayContext::Uri(liked),
                None => song,
            },
            Some(u) => PlayContext::Uri(u.to_string()),
            None => song,
        };
        let skip_to = SkipTo { index: None, uri: Some(p.track.uri.clone()), uid: None };
        let retry = matches!(context, PlayContext::Uri(_));
        self.send(to, Cc::Play { context, skip_to, seek_ms });
        if retry {
            self.arm_retry(seek_ms);
        }
        self.guess(|s| (s.playing, s.loading) = (true, true));
    }

    /// The play just sent resumes the owner's song in its context: if it
    /// went to this Mac's speaker and doesn't start, the song goes again
    /// on its own from `seek_ms` (see [`Worker::watch_start`])
    fn arm_retry(&mut self, seek_ms: u32) {
        if let Some(p) = self.sent_play.as_mut().filter(|p| p.ours) {
            p.retry = Some(seek_ms);
        }
    }

    /// A queue edit, made against "next" as the panel shows it (edits on
    /// their way included) and kept by identity: `set_queue` on the active
    /// device, or the songs held here while nothing is active
    fn edit(&mut self, playback: Option<&Playback>, tracks: Vec<Track>, edit: Edit) {
        for t in &tracks {
            self.known.insert(t.uri.clone(), t.clone());
        }
        let Some(p) = playback else {
            self.edit_held(tracks, edit);
            return;
        };
        let shown = self.next_shown(p);
        let keyed = KeyedEdit::from_rows(&shown, &edit, RESOLVE_NEXT);
        let next = keyed.apply(&shown, RESOLVE_NEXT);
        if next == shown {
            return;
        }
        let single_add = matches!(&edit, Edit::Insert { uris, at: usize::MAX } if uris.len() == 1);
        let refused = if single_add { p.restrictions.add_to_queue && p.restrictions.set_queue } else { p.restrictions.set_queue };
        if refused {
            let name = self.snapshot().cluster.and_then(|c| c.active().map(|d| d.name.clone())).unwrap_or_default();
            self.error = Some(format!("{name} doesn't take queue changes right now"));
            return;
        }
        self.undo.push(UndoStep { under: under(p), before: shown, after: next.clone() });
        if self.undo.len() > 30 {
            self.undo.remove(0);
        }
        let mut inserted = HashMap::new();
        if let KeyedEdit::Insert { uris, .. } = &keyed {
            for u in uris {
                inserted.insert(u.clone(), next.iter().filter(|e| &e.uri == u).count());
            }
        }
        self.edits.push(PendingEdit::new(keyed, inserted, p, self.running_seq));
    }

    /// The last edit can be undone: "next" is still exactly what it left
    fn can_undo(&self, p: &Playback) -> bool {
        self.undo.last().is_some_and(|step| step.under == under(p) && same_next(&self.next_shown(p), &step.after))
    }

    /// Send the queue edits that wait, once Spotify has answered the last
    /// one; forget the ones Spotify shows (or that it never took)
    fn pump_edits(&mut self) {
        if self.edits.is_empty() {
            return;
        }
        let snap = self.snapshot();
        let active = snap.cluster.as_ref().and_then(|c| c.active().cloned());
        let playback = snap.cluster.as_ref().and_then(|c| c.active_playback().cloned());
        // Offline: what they were made against may be long gone by the time
        // Spotify can be reached. The ones still to go are dropped, and the
        // owner told; none is ever sent later.
        let (Some(d), Some(p)) = (active.filter(|_| snap.online), playback) else {
            self.drop_edits(|_| true);
            self.edits.clear();
            return;
        };
        let now = Instant::now();
        let mut landed = false;
        self.edits.retain(|e| match &e.sent {
            Some((at, _, _)) => {
                let shows = e.edit.shows_in(&p.next, &e.inserted, RESOLVE_NEXT);
                landed |= shows && e.added;
                now.duration_since(*at) < OPTIMISTIC && !shows
            }
            None => true,
        });
        if landed {
            self.add_landed = true;
        }
        // Spotify answered with something else (its revision moved on, the
        // edit isn't there): send it again, made on what Spotify has now.
        // Not an add_to_queue: Spotify takes that whatever the revision, so
        // it may still be on its way, and a second would land twice.
        for e in &mut self.edits {
            if !e.added && matches!(&e.sent, Some((_, rev, _)) if *rev != p.queue_revision) && e.tries < TRIES {
                e.sent = None;
            }
        }
        // One made under another song or context: it was made against a
        // queue that isn't there any more
        let here = under(&p);
        self.drop_edits(|e| e.under != here);
        // One round trip at a time: wait while Spotify hasn't answered (the
        // revision hasn't moved; a device that keeps none: no push since)
        let waiting = self
            .edits
            .iter()
            .any(|e| matches!(&e.sent, Some((_, rev, pushes)) if *rev == p.queue_revision && (!rev.is_empty() || *pushes == snap.pushes)));
        if waiting || self.edits.iter().all(|e| e.sent.is_some()) || !snap.online {
            return;
        }
        let unsent: Vec<&PendingEdit> = self.edits.iter().filter(|e| e.sent.is_none()).collect();
        let lone_add = match (unsent.as_slice(), self.edits.len()) {
            ([e], 1) => match &e.edit {
                KeyedEdit::Insert { uris, at: queue::At::End } if uris.len() == 1 && !p.restrictions.add_to_queue => Some(uris[0].clone()),
                _ => None,
            },
            _ => None,
        };
        let c = match lone_add {
            Some(uri) => Cc::AddToQueue(uri),
            None => Cc::SetQueue { next: self.next_shown(&p), prev: p.prev.clone(), revision: p.queue_revision.clone() },
        };
        let added = matches!(c, Cc::AddToQueue(_));
        for e in self.edits.iter_mut().filter(|e| e.sent.is_none()) {
            e.sent = Some((now, p.queue_revision.clone(), snap.pushes));
            e.tries += 1;
            e.added = added;
        }
        if added {
            // A new add: an earlier one's stale error isn't its
            self.add_landed = false;
        }
        self.send(&d.id, c);
    }

    /// Drop the edits not sent yet that `stale` picks, telling the owner
    fn drop_edits(&mut self, stale: impl Fn(&PendingEdit) -> bool) {
        let unsent = self.edits.iter().filter(|e| e.sent.is_none() && stale(e)).count();
        self.edits.retain(|e| !(e.sent.is_none() && stale(e)));
        if unsent > 0 {
            log::warn!("[connect] {unsent} queue edit(s) dropped: made against a queue that's gone, or offline");
            self.undo.clear();
            self.error = Some(QUEUE_LOST.into());
        }
    }

    fn edit_held(&mut self, tracks: Vec<Track>, edit: Edit) {
        let h = &mut self.held;
        match edit {
            Edit::Insert { at, .. } => {
                let at = at.min(h.len());
                for (k, t) in tracks.into_iter().enumerate() {
                    h.insert(at + k, t);
                }
            }
            Edit::Remove(mut rows) => {
                rows.sort_unstable();
                rows.dedup();
                for r in rows.into_iter().rev() {
                    if r < h.len() {
                        h.remove(r);
                    }
                }
            }
            Edit::Move { from, to } if from < h.len() => {
                let t = h.remove(from);
                h.insert(to.min(h.len()), t);
            }
            Edit::MoveToQueued { mut from, to } => {
                from.sort_unstable();
                from.dedup();
                from.retain(|&r| r < h.len());
                let mut lifted: Vec<Track> = from.into_iter().rev().map(|r| h.remove(r)).collect();
                lifted.reverse();
                let at = to.min(h.len());
                for (k, t) in lifted.into_iter().enumerate() {
                    h.insert(at + k, t);
                }
            }
            Edit::ClearQueued => h.clear(),
            Edit::Move { .. } => {}
        }
    }
}

fn uris(tracks: &[Track]) -> Vec<String> {
    tracks.iter().map(|t| t.uri.clone()).collect()
}

fn snap_position(state: &Arc<Mutex<PlayerState>>) -> u32 {
    state.lock().unwrap_or_else(|e| e.into_inner()).position_ms()
}

/// A context Spotify can play by URI
pub fn is_spotify_context(uri: &str) -> bool {
    ["spotify:album:", "spotify:playlist:", "spotify:artist:", "spotify:show:"].iter().any(|p| uri.starts_with(p))
        || same_context(uri, "spotify:collection:tracks")
}

/// Replace a placeholder with the song Markify knows
fn fill(t: &mut Track, known: &HashMap<String, Track>) {
    if t.name.is_empty() || t.artists.is_empty() {
        if let Some(k) = known.get(&t.uri) {
            *t = k.clone();
        }
    }
}

mod rename_restart;
use rename_restart::RenameRestart;
pub(crate) use rename_restart::RESTARTING;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod regressions;
#[cfg(test)]
mod renaming;

#[cfg(test)]
mod volume;
