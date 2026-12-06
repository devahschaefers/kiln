//! Spotify Connect, as a controller: Markify watches the account's
//! cluster (every device, the active one, what it plays and what plays
//! next) and sends player commands, the way Spotify's own desktop and web
//! apps do. Soloist stays the speaker that makes the sound.
//!
//! * [`cluster`]: the pushed state, parsed into Markify's model.
//! * [`command`]: player commands as the JSON a device receives.
//! * [`link`]: the wire, behind [`link::Link`]: [`link::LiveLink`] over
//!   librespot-core's dealer and Markify's spclient, or
//!   [`fake::FakeSpotify`] in tests and fixture runs.
//! * [`Connect`] (here): registers the hidden controller, keeps the
//!   latest cluster, reconnects with backoff, resolves the songs it names,
//!   and sends commands in order.
//! * [`view`]: a cluster as the UI's `PlayerState`.
//! * [`queue`]: the queue panel's edits as a new `next_tracks`.
//! * [`player`]: the app's [`crate::player::Player`] over all of the above,
//!   with Soloist ([`crate::soloist::speaker`]) as its own speaker.
//!
//! ## Who owns what
//!
//! | What | Path |
//! |---|---|
//! | What plays, where, the queue, shuffle, repeat | the cluster, pushed on the dealer |
//! | Play, pause, resume, next, previous, seek, shuffle, repeat, queue edits | player commands to the active device (or Soloist's, to start) |
//! | Moving playback between devices | a transfer, only from the device picker |
//! | Soloist's volume, its sign-in state, "ready" and its device id | Soloist's local WebSocket and log ([`crate::soloist`]) |
//!
//! Nothing here sends a command on its own: every [`Connect::send`] and
//! [`Connect::transfer`] comes from something the owner did.

pub mod cluster;
pub mod command;
pub mod fake;
pub mod link;
pub mod player;
pub mod queue;
pub mod view;

use crate::model::Track;
use cluster::Cluster;
use command::Command;
use link::{Link, Push};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Looks songs up by URI (blocking; called off the UI thread). Songs it
/// can't find are left out.
pub type Resolve = Arc<dyn Fn(&[String]) -> Vec<Track> + Send + Sync>;

/// Reconnect backoff: first wait, and the most it grows to
pub const BACKOFF_MIN: Duration = Duration::from_secs(1);
pub const BACKOFF_MAX: Duration = Duration::from_secs(60);
/// A channel that stayed up this long resets the backoff
const HEALTHY: Duration = Duration::from_secs(30);
/// Songs looked up per cluster: the current one and this many next
pub const RESOLVE_NEXT: usize = 60;

pub struct Options {
    /// Markify's controller id ([`link::observer_id`])
    pub device_id: String,
    pub resolve: Option<Resolve>,
}

/// What the latest push said, with what's known about its songs
#[derive(Clone)]
pub struct Snapshot {
    pub cluster: Option<Cluster>,
    /// When it arrived here (positions run forward from it)
    pub received: Instant,
    /// The push channel is up and the controller registered
    pub online: bool,
    /// The last failure (registering, a command), until something works
    pub error: Option<String>,
    /// Songs looked up so far, by URI
    pub tracks: Arc<HashMap<String, Track>>,
    /// Bumped on every change
    pub version: u64,
    /// Bumped on every cluster that arrives (not on song lookups)
    pub pushes: u64,
}

impl Snapshot {
    /// The playing song's position as of [`Snapshot::received`]
    pub fn position_ms(&self) -> u32 {
        match &self.cluster {
            Some(c) => match &c.playback {
                Some(p) => p.position_at(if c.server_ms > 0 { c.server_ms } else { p.timestamp_ms }),
                None => 0,
            },
            None => 0,
        }
    }
}

type Listener = Arc<dyn Fn() + Send + Sync>;

struct Inner {
    link: Arc<dyn Link>,
    me: String,
    resolve: Option<Resolve>,
    snapshot: Mutex<Snapshot>,
    changed: Condvar,
    listeners: Mutex<Vec<Listener>>,
    stop: AtomicBool,
    jobs: Mutex<Option<Sender<Job>>>,
    lookups: Mutex<Option<Sender<Vec<String>>>>,
}

enum Job {
    Command { to: String, command: Command },
    Transfer { to: String },
}

/// The controller. Cheap to clone; every clone is the same controller.
#[derive(Clone)]
pub struct Connect {
    inner: Arc<Inner>,
}

impl Connect {
    /// Liked Songs as a context Spotify plays: `spotify:user:<username>:collection`,
    /// the spelling its own apps send. Spotify refuses a play of
    /// `spotify:collection:tracks` (HTTP 403, seen live 2026-12-06).
    pub fn liked_context(&self) -> Option<String> {
        self.inner.link.username().map(|u| format!("spotify:user:{u}:collection"))
    }

    pub fn start(link: Arc<dyn Link>, options: Options) -> Connect {
        let inner = Arc::new(Inner {
            link,
            me: options.device_id,
            resolve: options.resolve,
            snapshot: Mutex::new(Snapshot {
                cluster: None,
                received: Instant::now(),
                online: false,
                error: None,
                tracks: Arc::new(HashMap::new()),
                version: 0,
                pushes: 0,
            }),
            changed: Condvar::new(),
            listeners: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
            jobs: Mutex::new(None),
            lookups: Mutex::new(None),
        });
        let (jobs_tx, jobs) = channel::<Job>();
        *inner.jobs.lock().unwrap_or_else(|e| e.into_inner()) = Some(jobs_tx);
        let weak = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("markify-connect-cmd".into())
            .spawn(move || {
                for job in jobs {
                    let Some(inner) = weak.upgrade() else { return };
                    inner.run(job);
                }
            })
            .expect("spawn the Connect command thread");
        if inner.resolve.is_some() {
            let (tx, rx) = channel::<Vec<String>>();
            *inner.lookups.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
            let weak = Arc::downgrade(&inner);
            std::thread::Builder::new()
                .name("markify-connect-songs".into())
                .spawn(move || {
                    while let Ok(mut uris) = rx.recv() {
                        // Only the latest wish matters
                        while let Ok(more) = rx.try_recv() {
                            uris = more;
                        }
                        let Some(inner) = weak.upgrade() else { return };
                        inner.look_up(uris);
                    }
                })
                .expect("spawn the Connect song lookup");
        }
        let watcher = inner.clone();
        std::thread::Builder::new()
            .name("markify-connect".into())
            .spawn(move || watcher.watch())
            .expect("spawn the Connect watcher");
        Connect { inner }
    }

    /// Markify's controller id
    pub fn device_id(&self) -> &str {
        &self.inner.me
    }

    pub fn snapshot(&self) -> Snapshot {
        self.inner.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// `f` runs (on a Connect thread) after every change
    pub fn subscribe(&self, f: impl Fn() + Send + Sync + 'static) {
        self.inner.listeners.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::new(f));
    }

    /// Wait until `what` holds for the snapshot (tests, the CLI)
    pub fn wait_for(&self, timeout: Duration, what: impl Fn(&Snapshot) -> bool) -> Option<Snapshot> {
        let until = Instant::now() + timeout;
        let mut s = self.inner.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if what(&s) {
                return Some(s.clone());
            }
            let left = until.checked_duration_since(Instant::now())?;
            s = self.inner.changed.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// Send a player command to device `to`, after the ones before it. Only
    /// for something the owner did (a click, a key).
    pub fn send(&self, to: &str, command: Command) {
        self.inner.queue(Job::Command { to: to.to_string(), command });
    }

    /// Move playback to `to` (the device picker, nothing else)
    pub fn transfer(&self, to: &str) {
        self.inner.queue(Job::Transfer { to: to.to_string() });
    }

    /// Stop watching and take the controller off the account
    pub fn shutdown(&self) {
        if self.inner.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        self.inner.jobs.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.inner.lookups.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Err(e) = self.inner.link.unregister(&self.inner.me) {
            log::debug!("[connect] unregister: {e:#}");
        }
    }
}

impl Inner {
    fn queue(&self, job: Job) {
        if let Some(tx) = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.send(job);
        }
    }

    fn run(&self, job: Job) {
        let (what, result) = match &job {
            Job::Command { to, command } => {
                log::info!("[connect] > {} to {to}", command.endpoint());
                (command.endpoint(), self.link.command(&self.me, to, &command.body(&command::command_id())))
            }
            Job::Transfer { to } => {
                log::info!("[connect] > transfer to {to}");
                ("transfer", self.link.transfer(&self.me, to, &command::transfer_body()))
            }
        };
        match result {
            Ok(()) => self.update(|s| {
                if s.error.take().is_some() {
                    return true;
                }
                false
            }),
            Err(e) => {
                log::warn!("[connect] {what}: {e:#}");
                self.update(|s| {
                    s.error = Some(format!("Spotify didn't take the {} ({e})", what.replace('_', " ")));
                    true
                });
            }
        }
    }

    /// Change the snapshot; tell everyone if `f` says it changed
    fn update(&self, f: impl FnOnce(&mut Snapshot) -> bool) {
        let changed = {
            let mut s = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
            let changed = f(&mut s);
            if changed {
                s.version += 1;
            }
            changed
        };
        if changed {
            self.changed.notify_all();
            let listeners = self.listeners.lock().unwrap_or_else(|e| e.into_inner()).clone();
            for l in listeners {
                l();
            }
        }
    }

    /// Open the push channel, register, follow the cluster; again, with
    /// backoff, whenever it closes. Ends at shutdown.
    fn watch(self: Arc<Self>) {
        let mut backoff = BACKOFF_MIN;
        while !self.stop.load(Ordering::Relaxed) {
            let opened = Instant::now();
            match self.link.open() {
                Ok(channel) => {
                    let why = self.follow(&channel);
                    log::info!("[connect] push channel closed: {why}");
                }
                Err(e) => {
                    log::warn!("[connect] can't open the push channel: {e:#}");
                    self.update(|s| {
                        s.error = Some(format!("Can't reach Spotify Connect ({e})"));
                        true
                    });
                }
            }
            self.update(|s| std::mem::replace(&mut s.online, false));
            if opened.elapsed() >= HEALTHY {
                backoff = BACKOFF_MIN;
            }
            if self.pause(backoff) {
                return;
            }
            backoff = (backoff * 2).min(BACKOFF_MAX);
        }
    }

    /// Sleep `d` unless stopped first (true: stopped)
    fn pause(&self, d: Duration) -> bool {
        let until = Instant::now() + d;
        while Instant::now() < until {
            if self.stop.load(Ordering::Relaxed) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50).min(until - Instant::now()));
        }
        self.stop.load(Ordering::Relaxed)
    }

    /// Read one channel until it closes; why it closed
    fn follow(&self, channel: &link::Channel) -> String {
        // A registration waiting for its retry: the connection id and when
        let mut pending: Option<(String, Instant, Duration)> = None;
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return "shut down".into();
            }
            if let Some((id, at, wait)) = pending.clone() {
                if Instant::now() >= at {
                    pending = match self.register(&id) {
                        Ok(()) => None,
                        Err(()) => Some((id, Instant::now() + wait, (wait * 2).min(BACKOFF_MAX))),
                    };
                }
            }
            match channel.pushes.recv_timeout(Duration::from_millis(100)) {
                Ok(Push::ConnectionId(id)) => {
                    log::info!("[connect] dealer connected; registering the controller");
                    pending = match self.register(&id) {
                        Ok(()) => None,
                        Err(()) => Some((id, Instant::now() + BACKOFF_MIN, BACKOFF_MIN * 2)),
                    };
                }
                Ok(Push::Cluster(bytes)) => match Cluster::parse_update(&bytes) {
                    Ok(c) => self.apply(c),
                    Err(e) => log::warn!("[connect] unreadable cluster update: {e}"),
                },
                Ok(Push::Closed(why)) => return why,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return "the channel ended".into(),
            }
        }
    }

    fn register(&self, connection_id: &str) -> Result<(), ()> {
        match self.link.register(connection_id, &self.me, &link::observer_request_bytes()) {
            Ok(bytes) => {
                match Cluster::parse(&bytes) {
                    Ok(c) => self.apply(c),
                    Err(e) => log::warn!("[connect] unreadable cluster from the registration: {e}"),
                }
                self.update(|s| {
                    s.online = true;
                    s.error = None;
                    true
                });
                Ok(())
            }
            Err(e) => {
                log::warn!("[connect] registering the controller: {e:#}");
                self.update(|s| {
                    s.error = Some(format!("Spotify Connect didn't take Markify's controller ({e})"));
                    true
                });
                Err(())
            }
        }
    }

    fn apply(&self, cluster: Cluster) {
        if log::log_enabled!(log::Level::Debug) {
            log::debug!("[connect] < cluster: active {:?}, changed {:?}", cluster.active_device_id, cluster.changed);
        }
        let wanted = wanted_songs(&cluster);
        self.update(|s| {
            s.cluster = Some(cluster);
            s.received = Instant::now();
            s.pushes += 1;
            true
        });
        let missing: Vec<String> = {
            let s = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
            wanted.into_iter().filter(|u| !s.tracks.contains_key(u)).collect()
        };
        if !missing.is_empty() {
            if let Some(tx) = self.lookups.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.send(missing);
            }
        }
    }

    fn look_up(&self, uris: Vec<String>) {
        let Some(resolve) = &self.resolve else { return };
        let found = resolve(&uris);
        if found.is_empty() {
            return;
        }
        self.update(|s| {
            let mut tracks = (*s.tracks).clone();
            // A bounded cache: start over past a few thousand songs
            if tracks.len() > 4_000 {
                tracks.clear();
            }
            for t in found {
                tracks.insert(t.uri.clone(), t);
            }
            s.tracks = Arc::new(tracks);
            true
        });
    }
}

/// The songs a cluster names that are worth looking up: the current one,
/// the one before it, and the first of "next"
fn wanted_songs(c: &Cluster) -> Vec<String> {
    let Some(p) = &c.playback else { return Vec::new() };
    let mut uris = vec![p.track.uri.clone()];
    uris.extend(p.prev.iter().rev().filter(|e| e.is_playable_item()).take(1).map(|e| e.uri.clone()));
    uris.extend(p.next.iter().filter(|e| e.is_playable_item()).take(RESOLVE_NEXT).map(|e| e.uri.clone()));
    let mut seen = std::collections::HashSet::new();
    uris.retain(|u| u.starts_with("spotify:track:") && seen.insert(u.clone()));
    uris
}

#[cfg(test)]
mod tests;
