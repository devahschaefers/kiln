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
//! | Volume | Markify's Soloist, over its local WebSocket |
//!
//! Every command comes from the owner (a click, a key, a media key while
//! Markify's own device plays). Nothing here sends one by itself: a
//! cluster update, a reconnect or a takeover only changes what shows.
//! When nothing is active, songs queued wait here until the owner plays.

use super::cluster::{same_context, Cluster, Device, Entry};
use super::command::{Command as Cc, PlayContext, SkipTo};
use super::queue::{self, Edit};
use super::{view, Connect, Snapshot, RESOLVE_NEXT};
use crate::model::Track;
use crate::player::{Command, DeviceChoice, Input, Player, PlayerState};
use crate::queue::Repeat;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What Markify's own speaker says about itself
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeakerState {
    /// Its Spotify Connect device id, once known
    pub device_id: Option<String>,
    /// Why it can't play (not set up, not paired, expired), if so
    pub problem: Option<String>,
    /// 0..=1
    pub volume: f32,
}

/// Markify's own speaker (Soloist): its volume and whether it's ready.
/// It never plays anything by itself; Connect commands do.
pub trait Speaker: Send {
    fn state(&self) -> SpeakerState;
    fn set_volume(&mut self, volume: f32);
}

/// Builds the speaker; it calls `changed` when its state changes
pub type MakeSpeaker = Box<dyn FnOnce(Box<dyn Fn() + Send + Sync>) -> Box<dyn Speaker> + Send>;

/// How long a play waits for Markify's speaker to show in the cluster
const REGISTER: Duration = Duration::from_secs(5);

/// How long a command's guess at its effect shows before the cluster says
const OPTIMISTIC: Duration = Duration::from_secs(3);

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
            list: None,
            held: Vec::new(),
            known: HashMap::new(),
            volume,
            error: None,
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

struct Worker {
    connect: Connect,
    speaker: Option<Box<dyn Speaker>>,
    state: Arc<Mutex<PlayerState>>,
    on_change: Box<dyn Fn() + Send>,
    guess: Option<Guess>,
    /// "Next" before each queue edit, with the uid of the song it was made
    /// under (undo is about what's next, under the same song)
    undo: Vec<(String, Vec<Entry>)>,
    /// The last list Markify started that Spotify has no URI for (search
    /// results, an artist's liked songs): its Markify context and songs
    list: Option<(Option<String>, Vec<String>)>,
    /// Songs queued while nothing is active
    held: Vec<Track>,
    /// Songs Markify handed over, by URI (shown before Spotify's lookup)
    known: HashMap<String, Track>,
    volume: f32,
    /// A local reason nothing happened (no device to play on)
    error: Option<String>,
    _tx: Sender<Input>,
}

impl Worker {
    fn run(mut self, rx: Receiver<Input>) {
        self.publish();
        loop {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(Input::Command(Command::Shutdown)) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Input::Command(c)) => {
                    self.command(c);
                    self.publish();
                }
                Ok(Input::Wake) => self.publish(),
                Ok(Input::Backend(_)) => {}
                Err(RecvTimeoutError::Timeout) => {
                    if self.guess.as_ref().is_some_and(|g| Instant::now() >= g.until) {
                        self.publish();
                    }
                }
            }
        }
        self.connect.shutdown();
        // Dropping the speaker stops Soloist
        self.speaker.take();
    }

    fn snapshot(&self) -> Snapshot {
        self.connect.snapshot()
    }

    /// Markify's own device id: what its speaker says, else the visible
    /// device with its name
    fn own_id(&self, c: Option<&Cluster>) -> Option<String> {
        if let Some(id) = self.speaker.as_ref().and_then(|s| s.state().device_id) {
            return Some(id);
        }
        self.speaker.as_ref()?;
        c?.devices.iter().find(|d| !d.hidden && d.name == crate::soloist::DEVICE_NAME).map(|d| d.id.clone())
    }

    fn publish(&mut self) {
        let snap = self.snapshot();
        let cluster = snap.cluster.as_ref();
        let own = self.own_id(cluster);
        let mut s = match view::now(&snap) {
            Some(now) => now.state,
            None => {
                let mut s = PlayerState::default();
                s.upcoming = self.held.clone();
                (s.manual, s.editable) = (self.held.len(), self.held.len());
                s
            }
        };
        let choice = |d: &Device, active: bool| DeviceChoice {
            id: d.id.clone(),
            name: d.name.clone(),
            kind: d.kind,
            active,
            ours: own.as_deref() == Some(d.id.as_str()),
        };
        if let Some(c) = cluster {
            let active = c.active_device_id.as_deref();
            s.device = c.active().filter(|_| s.track.is_some()).map(|d| choice(d, true));
            s.devices = c.pickable().map(|d| choice(d, active == Some(d.id.as_str()))).collect();
        }
        // Songs Markify knows that Spotify's lookup hasn't answered yet
        if let Some(t) = s.track.as_mut() {
            fill(t, &self.known);
        }
        for t in &mut s.upcoming {
            fill(t, &self.known);
        }
        // A list Markify started: name it as Markify does
        if let (Some((context, uris)), Some(t)) = (&self.list, &s.track) {
            let spotify_has_it = s.context_uri.as_deref().is_some_and(is_spotify_context);
            if !spotify_has_it && uris.contains(&t.uri) {
                s.context_uri = context.clone();
            }
        }
        s.volume = self.speaker.as_ref().map(|_| self.volume).unwrap_or(s.volume);
        let current_uid = cluster.and_then(|c| c.active_playback()).map(|p| p.track.uid.clone());
        s.can_undo = current_uid.is_some() && self.undo.last().map(|(uid, _)| uid) == current_uid.as_ref();
        s.error = self.error.clone().or(snap.error.clone());
        if let Some(g) = &self.guess {
            if snap.pushes > g.pushes || Instant::now() >= g.until {
                self.guess = None;
            } else {
                (g.apply)(&mut s);
            }
        }
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = s;
        (self.on_change)();
    }

    fn guess(&mut self, apply: impl Fn(&mut PlayerState) + Send + 'static) {
        self.guess = Some(Guess { pushes: self.snapshot().pushes, until: Instant::now() + OPTIMISTIC, apply: Box::new(apply) });
    }

    fn send(&mut self, to: &str, c: Cc) {
        self.error = None;
        // Markify's speaker, just started, may not be in the cluster yet:
        // give it a moment to register before playing on it
        if c.starts_playback() && !self.snapshot().cluster.is_some_and(|cl| cl.device(to).is_some()) {
            let to = to.to_string();
            self.connect.wait_for(REGISTER, move |s| s.cluster.as_ref().is_some_and(|c| c.device(&to).is_some()));
        }
        self.connect.send(to, c);
    }

    /// Why nothing can start here
    fn no_device(&mut self) {
        let problem = self.speaker.as_ref().and_then(|s| s.state().problem);
        self.error = Some(problem.unwrap_or_else(|| {
            "Set up playback: Markify's speaker (Spotify Soloist) isn't ready, and no other device is playing".into()
        }));
    }

    fn command(&mut self, command: Command) {
        let snap = self.snapshot();
        let cluster = snap.cluster.clone();
        let active = cluster.as_ref().and_then(|c| c.active().cloned()).filter(|_| cluster.as_ref().is_some_and(|c| c.active_playback().is_some()));
        let playback = cluster.as_ref().and_then(|c| c.active_playback().cloned());
        match command {
            Command::PlayContext { context_uri, tracks, index } => {
                for t in &tracks {
                    self.known.insert(t.uri.clone(), t.clone());
                }
                // Where playback is, as Spotify's apps do; else here
                let Some(to) = active.as_ref().map(|d| d.id.clone()).or_else(|| self.own_id(cluster.as_ref())) else {
                    return self.no_device();
                };
                let Some(track) = tracks.get(index).cloned() else { return };
                let uris: Vec<String> = tracks.iter().map(|t| t.uri.clone()).collect();
                // Liked Songs goes as the account's collection; without a
                // username it's played as the list of its songs
                let spotify_context = context_uri.as_deref().filter(|u| is_spotify_context(u)).and_then(|u| {
                    if same_context(u, "spotify:collection:tracks") {
                        self.connect.liked_context()
                    } else {
                        Some(u.to_string())
                    }
                });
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
                let skip_to = SkipTo { index: Some(index as u32), uri: Some(track.uri.clone()), uid: None };
                self.send(&to, Cc::Play { context, skip_to, seek_ms: 0 });
                self.guess(move |s| {
                    s.track = Some(track.clone());
                    s.context_uri = context_uri.clone();
                    (s.playing, s.loading) = (true, true);
                    *s = std::mem::take(s).with_position(0, Instant::now());
                });
            }
            Command::Play => match (&active, &playback) {
                (Some(d), Some(_)) => {
                    self.send(&d.id.clone(), Cc::Resume);
                    self.guess(|s| s.playing = true);
                }
                _ => self.start_here(cluster.as_ref(), &snap),
            },
            Command::Pause => {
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
                self.volume = v;
                if let Some(sp) = &mut self.speaker {
                    sp.set_volume(v);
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
            Command::AddToQueue(tracks) if tracks.len() == 1 && active.is_some() => {
                let d = active.expect("checked");
                let t = tracks[0].clone();
                self.known.insert(t.uri.clone(), t.clone());
                self.send(&d.id, Cc::AddToQueue(t.uri.clone()));
                self.guess(move |s| {
                    s.upcoming.insert(s.manual, t.clone());
                    s.manual += 1;
                    s.editable += 1;
                });
            }
            Command::PlayNext(tracks) => self.edit(&active, playback.as_ref(), tracks.clone(), Edit::Insert { uris: uris(&tracks), at: 0 }),
            Command::AddToQueue(tracks) => {
                self.edit(&active, playback.as_ref(), tracks.clone(), Edit::Insert { uris: uris(&tracks), at: usize::MAX })
            }
            Command::InsertQueued { tracks, at } => self.edit(&active, playback.as_ref(), tracks.clone(), Edit::Insert { uris: uris(&tracks), at }),
            Command::RemoveQueuedMany(rows) => self.edit(&active, playback.as_ref(), vec![], Edit::Remove(rows)),
            Command::MoveQueued { from, to } => self.edit(&active, playback.as_ref(), vec![], Edit::Move { from, to }),
            Command::MoveQueuedMany { from, to } => self.edit(&active, playback.as_ref(), vec![], Edit::MoveToQueued { from, to }),
            Command::ClearQueue => self.edit(&active, playback.as_ref(), vec![], Edit::ClearQueued),
            Command::PlayQueued(i) => match (&active, &playback) {
                (Some(d), Some(p)) => {
                    let rows = queue::rows(&p.next, RESOLVE_NEXT);
                    if let Some(&at) = rows.get(i) {
                        let entry = p.next[at].clone();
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
                if let (Some(d), Some(p)) = (&active, &playback) {
                    if self.undo.last().is_some_and(|(uid, _)| *uid == p.track.uid) {
                        let (_, next) = self.undo.pop().expect("checked");
                        self.send(&d.id.clone(), Cc::SetQueue { next, prev: p.prev.clone(), revision: p.queue_revision.clone() });
                    } else {
                        self.undo.clear();
                    }
                }
            }
            Command::Stop => {
                // Signing out: pause Markify's own playback, nobody else's
                let own = self.own_id(cluster.as_ref());
                if let Some(d) = active.filter(|d| Some(&d.id) == own.as_ref()) {
                    self.send(&d.id, Cc::Pause);
                }
                self.held.clear();
            }
            Command::Transfer(to) => {
                self.error = None;
                self.connect.transfer(&to);
            }
            Command::Shutdown => {}
        }
    }

    /// Play with nothing active: the songs queued here, else the account's
    /// last song where it stopped, on Markify's own speaker
    fn start_here(&mut self, cluster: Option<&Cluster>, snap: &Snapshot) {
        if !self.held.is_empty() {
            let tracks = std::mem::take(&mut self.held);
            return self.command(Command::PlayContext { context_uri: None, tracks, index: 0 });
        }
        let Some(p) = cluster.and_then(|c| c.playback.clone()) else { return };
        let Some(to) = self.own_id(cluster) else { return self.no_device() };
        let context = match p.context_uri.as_deref().filter(|u| is_spotify_context(u)) {
            Some(u) => PlayContext::Uri(u.to_string()),
            None => PlayContext::Tracks(vec![p.track.uri.clone()]),
        };
        let skip_to = SkipTo { index: None, uri: Some(p.track.uri.clone()), uid: Some(p.track.uid.clone()).filter(|u| !u.is_empty()) };
        self.send(&to, Cc::Play { context, skip_to, seek_ms: snap.position_ms() });
        self.guess(|s| (s.playing, s.loading) = (true, true));
    }

    /// A queue edit: `set_queue` on the active device, or the songs held
    /// here while nothing is active
    fn edit(&mut self, active: &Option<Device>, playback: Option<&super::cluster::Playback>, tracks: Vec<Track>, edit: Edit) {
        for t in &tracks {
            self.known.insert(t.uri.clone(), t.clone());
        }
        let (Some(d), Some(p)) = (active, playback) else {
            self.edit_held(tracks, edit);
            return;
        };
        let next = queue::apply(&p.next, &edit, RESOLVE_NEXT);
        if next == p.next {
            return;
        }
        if p.restrictions.set_queue {
            self.error = Some(format!("{} doesn't take queue changes right now", d.name));
            return;
        }
        self.undo.push((p.track.uid.clone(), p.next.clone()));
        if self.undo.len() > 30 {
            self.undo.remove(0);
        }
        self.send(&d.id.clone(), Cc::SetQueue { next: next.clone(), prev: p.prev.clone(), revision: p.queue_revision.clone() });
        // Show the new order at once, with the songs already known
        let snap = self.snapshot();
        let known = self.known.clone();
        let rows: Vec<Track> = next
            .iter()
            .filter(|e| e.is_playable_item())
            .take(RESOLVE_NEXT)
            .map(|e| snap.tracks.get(&e.uri).or_else(|| known.get(&e.uri)).cloned().unwrap_or_else(|| bare(&e.uri)))
            .collect();
        let manual = queue::queued(&next);
        let editable = queue::editable(&next, RESOLVE_NEXT);
        self.guess(move |s| {
            s.upcoming = rows.clone();
            s.manual = manual;
            s.editable = editable;
            s.autoplay = rows.len() - editable;
            s.can_undo = true;
        });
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

/// A song shown before anyone has looked it up
fn bare(uri: &str) -> Track {
    Track {
        uri: uri.into(),
        name: String::new(),
        artists: vec![],
        album: crate::model::AlbumRef { uri: String::new(), name: String::new(), art: crate::model::Art::None, artists: Vec::new() },
        duration_ms: 0,
        explicit: false,
        track_number: 0,
        disc_number: 0,
        playable: true,
    }
}

/// Replace a placeholder with the song Markify knows
fn fill(t: &mut Track, known: &HashMap<String, Track>) {
    if t.name.is_empty() || t.artists.is_empty() {
        if let Some(k) = known.get(&t.uri) {
            *t = k.clone();
        }
    }
}

#[cfg(test)]
mod tests;
