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
//! | Another device's volume | a volume request to that device ([`volume`]) |
//! | Soloist's volume, its sign-in state, "ready" and its device id | Soloist's local WebSocket and log ([`crate::soloist`]) |
//!
//! Nothing here sends a command on its own: every [`Connect::send`],
//! [`Connect::transfer`] and [`Connect::set_volume`] comes from something the owner did.

pub mod cluster;
pub mod command;
pub mod fake;
pub mod link;
pub mod own;
pub mod player;
pub mod queue;
pub mod view;
pub mod volume;

use crate::model::Track;
use cluster::Cluster;
use command::Command;
use link::{Link, Push};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
    /// The push channel is up and the controller registered: the cluster
    /// is current. When it isn't, the cluster is the last one heard.
    pub online: bool,
    /// When the channel went down, or the first try to open it failed
    /// (None while online, and before the first try)
    pub offline_since: Option<Instant>,
    /// The last failure (registering, a command), until something works
    pub error: Option<String>,
    /// The command endpoint that failed last (`"set_queue"`), if a command did
    pub refused: Option<&'static str>,
    /// Songs looked up so far, by URI
    pub tracks: Arc<HashMap<String, Track>>,
    /// Bumped on every change
    pub version: u64,
    /// Bumped on every cluster that arrives (not on song lookups)
    pub pushes: u64,
    /// Markify is asking Spotify Connect whether it's still there (see
    /// [`Timing`]): plays and queue edits wait for the answer
    pub checking: bool,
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
    /// Registrations and checks, on their own thread (never the push
    /// channel's: librespot's HTTP client has no timeout)
    regs: Mutex<Option<Sender<Reg>>>,
    reach: Mutex<Reach>,
    timing: Mutex<Timing>,
    /// Registrations (PUTs) on their way
    in_flight: AtomicUsize,
    /// The quit's DELETE has gone out
    bye_sent: AtomicBool,
    liked_alias: Mutex<LikedAlias>,
    volumes: volume::Volumes,
}

/// Spotify's own name for the account's Liked Songs. Spotify may report
/// Liked Songs under a playlist URI of its own (the cluster's context,
/// recently played, Soloist's state), never `spotify:user:…:collection`,
/// and nothing in what it sends says that playlist is Liked Songs. Markify
/// learns it when a play it sent as the account's collection comes back
/// under another name (see [`Connect::learn_liked_alias`]), and keeps it
/// across launches.
#[derive(Default)]
struct LikedAlias {
    uri: Option<String>,
    /// Where it's kept (None: this run only)
    file: Option<std::path::PathBuf>,
}

/// Spotify's name for Liked Songs as the log shows it: the playlist's id
/// is the account's own
const ALIAS_SHOWN: &str = "spotify:playlist:… (Liked Songs)";

/// Looks like a playlist URI Spotify could use for Liked Songs
fn alias_shaped(uri: &str) -> bool {
    uri.strip_prefix("spotify:playlist:").is_some_and(|id| !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// How Markify finds out that Spotify Connect is (still) there.
///
/// Nothing is sent while idle. As librespot does, Markify registers when
/// the dealer gives it a connection id (a new one means it reconnected:
/// "back online") and otherwise relies on the dealer's own ping and
/// reconnect. A Wi-Fi drop can still leave a channel that looks open but
/// carries nothing (the dealer pings every 30 s), so before a play or a
/// queue edit after a quiet spell, and right after a failed command,
/// Markify asks once: registering again answers with the cluster.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// Quiet this long, a play or a queue edit checks first ([`CHECK_AFTER`])
    pub quiet: Duration,
    /// The longest a registration or a check is waited for
    pub timeout: Duration,
    /// No answer: check again after this, doubling up to `retry_max`
    pub retry: Duration,
    pub retry_max: Duration,
}

pub const CHECK_AFTER: Duration = Duration::from_secs(30);

impl Default for Timing {
    fn default() -> Timing {
        Timing { quiet: CHECK_AFTER, timeout: Duration::from_secs(5), retry: Duration::from_secs(5), retry_max: Duration::from_secs(60) }
    }
}

/// At quit, how long the DELETE waits for a registration on its way (one
/// that answers later is taken off again)
const QUIT_WAIT: Duration = Duration::from_secs(1);

/// What the registration thread knows about reaching Spotify Connect
struct Reach {
    /// The dealer connection the controller is (to be) registered under
    connection: Option<String>,
    /// Registered under `connection`
    registered: bool,
    /// When anything last came through (a push, a registration's answer)
    heard: Instant,
    /// A check is on its way
    checking: bool,
    /// No answer: when to check again, and the wait after that
    retry_at: Option<Instant>,
    backoff: Duration,
    /// Spotify said to wait (429, Retry-After) until then
    not_before: Option<Instant>,
    /// A check's answer (server time) and when it came: a push older than
    /// it that arrives soon after lagged behind it, and isn't taken
    race: Option<(i64, Instant)>,
}

/// Work for the registration thread
enum Reg {
    /// The dealer (re)connected under this id: register with it
    Register(String),
    /// Ask Spotify Connect whether it's still there
    Check(&'static str),
}

/// How a registration went
enum Answer {
    Cluster(Vec<u8>),
    /// Spotify answered, but not with the cluster (a 4xx; a 429 says how
    /// long to wait)
    Refused(anyhow::Error, Option<Duration>),
    /// No answer, or a 5xx
    Nothing(String),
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

    /// Spotify's own name for Liked Songs, once learned (see [`LikedAlias`])
    pub fn liked_alias(&self) -> Option<String> {
        self.inner.liked_alias.lock().unwrap_or_else(|e| e.into_inner()).uri.clone()
    }

    /// `uri` is the account's Liked Songs: Markify's spelling, Spotify's
    /// apps' (`spotify:user:…:collection`), or Spotify's alias for it
    pub fn is_liked(&self, uri: &str) -> bool {
        cluster::same_context(uri, crate::model::LIKED_SONGS) || self.liked_alias().as_deref() == Some(uri)
    }

    /// Keep the alias in `file` across launches, and take up one kept there
    pub fn keep_liked_alias(&self, file: std::path::PathBuf) {
        let kept = std::fs::read_to_string(&file).ok().map(|s| s.trim().to_string()).filter(|u| alias_shaped(u));
        let mut a = self.inner.liked_alias.lock().unwrap_or_else(|e| e.into_inner());
        if a.uri.is_none() {
            if kept.is_some() {
                log::info!("[connect] Spotify's name for Liked Songs, kept from before: {ALIAS_SHOWN}");
            }
            a.uri = kept;
        }
        a.file = Some(file);
    }

    /// A play sent as the account's collection plays under `uri`: that's
    /// Spotify's name for Liked Songs. True if it's news.
    pub fn learn_liked_alias(&self, uri: &str) -> bool {
        if !alias_shaped(uri) {
            return false;
        }
        let mut a = self.inner.liked_alias.lock().unwrap_or_else(|e| e.into_inner());
        if a.uri.as_deref() == Some(uri) {
            return false;
        }
        log::info!("[connect] Spotify plays Liked Songs as {ALIAS_SHOWN}: kept as its name for Liked Songs");
        a.uri = Some(uri.to_string());
        if let Some(file) = &a.file {
            let tmp = file.with_extension(format!("tmp-{}", std::process::id()));
            let saved = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&tmp, format!("{uri}\n"))).and_then(|_| std::fs::rename(&tmp, file));
            if let Err(e) = saved {
                let _ = std::fs::remove_file(&tmp);
                log::warn!("[connect] couldn't keep Spotify's name for Liked Songs in {}: {e}", file.display());
            }
        }
        true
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
                offline_since: None,
                error: None,
                refused: None,
                tracks: Arc::new(HashMap::new()),
                version: 0,
                pushes: 0,
                checking: false,
            }),
            changed: Condvar::new(),
            listeners: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
            jobs: Mutex::new(None),
            lookups: Mutex::new(None),
            regs: Mutex::new(None),
            reach: Mutex::new(Reach {
                connection: None,
                registered: false,
                heard: Instant::now(),
                checking: false,
                retry_at: None,
                backoff: Timing::default().retry,
                not_before: None,
                race: None,
            }),
            timing: Mutex::new(Timing::default()),
            in_flight: AtomicUsize::new(0),
            bye_sent: AtomicBool::new(false),
            liked_alias: Mutex::new(LikedAlias::default()),
            volumes: volume::Volumes::default(),
        });
        let (regs_tx, regs) = channel::<Reg>();
        *inner.regs.lock().unwrap_or_else(|e| e.into_inner()) = Some(regs_tx);
        let registrar = inner.clone();
        std::thread::Builder::new()
            .name("markify-connect-reg".into())
            .spawn(move || registrar.registrar(regs))
            .expect("spawn the Connect registration thread");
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
        let volumes = inner.clone();
        std::thread::Builder::new()
            .name("markify-connect-vol".into())
            .spawn(move || volumes.volumes.run(&volumes.link, &volumes.me, || volumes.timing().timeout, |to, how| volumes.volume_done(to, how)))
            .expect("spawn the Connect volume thread");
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

    /// How long the push channel may stay quiet before a play or a queue
    /// edit checks that Spotify Connect is still there ([`CHECK_AFTER`];
    /// tests shorter)
    pub fn check_after(&self, d: Duration) {
        self.inner.timing.lock().unwrap_or_else(|e| e.into_inner()).quiet = d;
    }

    /// All of [`Timing`] (tests)
    pub fn set_timing(&self, t: Timing) {
        *self.inner.timing.lock().unwrap_or_else(|e| e.into_inner()) = t;
        self.inner.reach().backoff = t.retry;
    }

    /// Before a play or a queue edit: if nothing has come through for
    /// [`Timing::quiet`], ask Spotify Connect whether it's still there, on
    /// the registration thread. [`Snapshot::checking`] is set until it
    /// answers (or the timeout). True if a check started.
    pub fn check_if_quiet(&self) -> bool {
        self.inner.request_check(true, "quiet before a play or queue edit")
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

    /// Set the volume (0..=1) of device `to`, one that isn't Markify's own.
    /// Call it as often as the slider moves (see [`volume`]). False if it
    /// won't go: Spotify refused that device before, or asked to wait.
    pub fn set_volume(&self, to: &str, volume: f32) -> bool {
        self.inner.volumes.want(to, volume::wire(volume))
    }

    /// How the last volume asked of `device` went
    pub fn volume_sent(&self, device: &str) -> volume::Sent {
        self.inner.volumes.sent(device)
    }

    /// The cluster is current: the channel is up and the controller
    /// registered, so what shows is what Spotify says now
    pub fn knows(&self) -> bool {
        let s = self.inner.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        s.online && s.cluster.is_some()
    }

    /// Stop watching and take the controller off the account, waiting
    /// for the DELETE to come back
    pub fn shutdown(&self) {
        if let Some(h) = self.begin_shutdown() {
            let _ = h.join();
        }
    }

    /// Stop watching, and send the DELETE that takes the controller off
    /// the account on its own thread, at once: the caller can stop other
    /// things while it's on its way, then join it. None if already done.
    pub fn begin_shutdown(&self) -> Option<std::thread::JoinHandle<()>> {
        if self.inner.stop.swap(true, Ordering::SeqCst) {
            return None;
        }
        self.inner.volumes.stop();
        // Nothing learned late is kept: after a sign-out the file is gone
        self.inner.liked_alias.lock().unwrap_or_else(|e| e.into_inner()).file = None;
        self.inner.jobs.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.inner.lookups.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.inner.regs.lock().unwrap_or_else(|e| e.into_inner()).take();
        let inner = self.inner.clone();
        std::thread::Builder::new()
            .name("markify-connect-bye".into())
            .spawn(move || {
                // A registration on its way lands first (no new one starts
                // now); one that answers after this is taken off again
                let until = Instant::now() + QUIT_WAIT;
                while inner.in_flight.load(Ordering::SeqCst) > 0 && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(10));
                }
                inner.bye_sent.store(true, Ordering::SeqCst);
                if let Err(e) = inner.link.unregister(&inner.me) {
                    log::debug!("[connect] unregister: {e:#}");
                }
            })
            .ok()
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
                let mut summary = command.summary();
                if let Some(alias) = self.liked_alias.lock().unwrap_or_else(|e| e.into_inner()).uri.as_deref() {
                    summary = summary.replace(alias, ALIAS_SHOWN);
                }
                log::info!("[connect] > {} to {to}{summary}", command.endpoint());
                (command.endpoint(), self.link.command(&self.me, to, &command.body(&command::command_id())))
            }
            Job::Transfer { to } => {
                log::info!("[connect] > transfer to {to}");
                ("transfer", self.link.transfer(&self.me, to, &command::transfer_body()))
            }
        };
        match result {
            Ok(()) => self.update(|s| {
                s.refused = None;
                if s.error.take().is_some() {
                    return true;
                }
                false
            }),
            Err(e) => {
                log::warn!("[connect] {what}: {e:#}");
                // Maybe the network went: find out now, not on the next ping
                self.request_check(false, "a command failed");
                self.update(|s| {
                    s.error = Some(format!("Spotify didn't take the {} ({e})", what.replace('_', " ")));
                    s.refused = Some(what);
                    true
                });
            }
        }
    }

    /// A volume request finished. One Spotify refused shows on the slider,
    /// not as an error.
    fn volume_done(&self, to: &str, how: volume::Outcome) {
        const WHAT: &str = "volume";
        let failed = match how {
            volume::Outcome::Failed(why) => {
                self.request_check(false, "a volume request failed");
                Some(why)
            }
            _ => None,
        };
        log::debug!("[connect] volume for {to}: {:?}", self.volumes.sent(to));
        self.update(|s| {
            match failed {
                Some(why) => {
                    s.error = Some(format!("Couldn't change the volume ({why})"));
                    s.refused = Some(WHAT);
                }
                // A play that failed still says so
                None if s.refused == Some(WHAT) => (s.error, s.refused) = (None, None),
                None => {}
            }
            true
        });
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

    fn reach(&self) -> std::sync::MutexGuard<'_, Reach> {
        self.reach.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn timing(&self) -> Timing {
        *self.timing.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn online(&self) -> bool {
        self.snapshot.lock().unwrap_or_else(|e| e.into_inner()).online
    }

    /// Open the push channel and follow the cluster; again, with backoff,
    /// whenever it closes. Ends at shutdown. Nothing here waits on the
    /// network but the channel itself: registrations go to their thread.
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
                        // Never reached (offline from launch) counts as offline too
                        if !s.online && s.offline_since.is_none() {
                            s.offline_since = Some(Instant::now());
                        }
                        true
                    });
                }
            }
            {
                let mut r = self.reach();
                r.connection = None;
                r.registered = false;
                r.retry_at = None;
            }
            self.update(|s| {
                let was = std::mem::replace(&mut s.online, false);
                if was {
                    s.offline_since = Some(Instant::now());
                }
                was
            });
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
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return "shut down".into();
            }
            let push = channel.pushes.recv_timeout(Duration::from_millis(100));
            if push.is_ok() {
                self.reach().heard = Instant::now();
            }
            match push {
                Ok(Push::ConnectionId(id)) => {
                    log::info!("[connect] dealer connected; registering the controller");
                    {
                        let mut r = self.reach();
                        r.connection = Some(id.clone());
                        r.registered = false;
                        r.retry_at = None;
                        r.race = None;
                    }
                    self.send_reg(Reg::Register(id));
                }
                Ok(Push::Cluster(bytes)) => match Cluster::parse_update(&bytes) {
                    Ok(c) if self.lagged(&c) => {
                        log::debug!("[connect] a push older than the check's answer just before it is not taken");
                        self.came_through();
                    }
                    Ok(c) => {
                        self.apply(c);
                        self.came_through();
                    }
                    Err(e) => log::warn!("[connect] unreadable cluster update: {e}"),
                },
                Ok(Push::Closed(why)) => return why,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return "the channel ended".into(),
            }
        }
    }

    /// A push that raced a check's answer and lost: older than that answer
    /// (server time), and within a check's timeout of it. Equal or missing
    /// times, a later push, or one after a new connection: taken.
    fn lagged(&self, c: &Cluster) -> bool {
        let window = self.timing().timeout;
        self.reach().race.is_some_and(|(ms, at)| at.elapsed() < window && c.server_ms > 0 && c.server_ms < ms)
    }

    /// A cluster came through on the channel while a check had marked
    /// Markify offline: the channel works, so the cluster is current again
    fn came_through(&self) {
        if self.online() {
            return;
        }
        {
            let mut r = self.reach();
            if !r.registered {
                return;
            }
            r.retry_at = None;
            r.backoff = self.timing().retry;
        }
        self.update(|s| {
            if s.online {
                return false;
            }
            log::info!("[connect] pushes come through again");
            s.online = true;
            s.offline_since = None;
            s.error = None;
            true
        });
    }

    fn send_reg(&self, reg: Reg) -> bool {
        match self.regs.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            Some(tx) => tx.send(reg).is_ok(),
            None => false,
        }
    }

    /// Ask Spotify Connect whether it's still there (see [`Timing`]):
    /// only while online and registered, one at a time, not while Spotify
    /// asked to wait, and with `quiet_only`, only after a quiet spell.
    /// True if a check started.
    fn request_check(&self, quiet_only: bool, why: &'static str) -> bool {
        let quiet = self.timing().quiet;
        {
            let mut r = self.reach();
            let online = self.online();
            let waiting = r.not_before.is_some_and(|t| Instant::now() < t);
            let quiet_enough = !quiet_only || r.heard.elapsed() >= quiet;
            if self.stop.load(Ordering::SeqCst) || r.checking || !r.registered || !online || waiting || !quiet_enough {
                return false;
            }
            r.checking = true;
        }
        self.update(|s| {
            s.checking = true;
            true
        });
        if !self.send_reg(Reg::Check(why)) {
            self.end_check();
            return false;
        }
        true
    }

    fn end_check(&self) {
        self.reach().checking = false;
        self.update(|s| std::mem::replace(&mut s.checking, false));
    }

    /// The registration thread: registers under each new connection id
    /// (again, with backoff, until it works), runs the checks asked for,
    /// and while Spotify Connect doesn't answer, checks again with backoff.
    /// Ends at shutdown.
    fn registrar(self: Arc<Self>, regs: std::sync::mpsc::Receiver<Reg>) {
        // A registration waiting for its retry: the connection id, when,
        // and the wait after that
        let mut pending: Option<(String, Instant, Duration)> = None;
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return;
            }
            let due = [pending.as_ref().map(|p| p.1), self.reach().retry_at].into_iter().flatten().min();
            let tick = Duration::from_millis(100);
            let wait = due.map_or(tick, |d| d.saturating_duration_since(Instant::now())).min(tick);
            match regs.recv_timeout(wait) {
                Ok(Reg::Register(id)) => pending = Some((id, Instant::now(), BACKOFF_MIN)),
                Ok(Reg::Check(why)) => self.check(why),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if self.stop.load(Ordering::SeqCst) {
                return;
            }
            if let Some((id, at, wait)) = pending.clone() {
                if self.reach().connection.as_deref() != Some(id.as_str()) {
                    // Closed, or a newer connection: that one registers
                    pending = None;
                } else if Instant::now() >= at {
                    pending = self.register(&id).err().map(|later| {
                        let wait = wait.max(later.unwrap_or_default());
                        (id, Instant::now() + wait, (wait * 2).min(BACKOFF_MAX))
                    });
                }
            }
            let retry = {
                let mut r = self.reach();
                let due = r.retry_at.is_some_and(|t| Instant::now() >= t) && !r.checking && r.registered;
                if due {
                    r.checking = true;
                    r.retry_at = None;
                }
                due
            };
            if retry {
                self.update(|s| {
                    s.checking = true;
                    true
                });
                self.check("no answer before");
            }
        }
    }

    /// PUT the registration under `connection_id`, waiting at most
    /// [`Timing::timeout`]. It runs on a thread of its own, since
    /// librespot's HTTP client has no timeout: one that never answers is
    /// left behind. None starts once quitting began, and one that answers
    /// after the quit's DELETE went out is taken off again.
    fn put(self: &Arc<Self>, connection_id: &str) -> Answer {
        let timeout = self.timing().timeout;
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        if self.stop.load(Ordering::SeqCst) {
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            return Answer::Nothing("quitting".into());
        }
        let (tx, rx) = channel();
        let inner = self.clone();
        let id = connection_id.to_string();
        let spawned = std::thread::Builder::new().name("markify-connect-put".into()).spawn(move || {
            let r = inner.link.register(&id, &inner.me, &link::observer_request_bytes());
            inner.in_flight.fetch_sub(1, Ordering::SeqCst);
            if r.is_ok() && inner.bye_sent.load(Ordering::SeqCst) {
                log::info!("[connect] a registration answered after the quit's DELETE; taking the controller off again");
                if let Err(e) = inner.link.unregister(&inner.me) {
                    log::debug!("[connect] unregister: {e:#}");
                }
            }
            let _ = tx.send(r);
        });
        if let Err(e) = spawned {
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            return Answer::Nothing(format!("can't start the request: {e}"));
        }
        match rx.recv_timeout(timeout) {
            Ok(Ok(bytes)) => Answer::Cluster(bytes),
            Ok(Err(e)) if link::answered(&e) => {
                let wait = e.downcast_ref::<crate::api::RateLimited>().map(|r| r.retry_after);
                Answer::Refused(e, wait)
            }
            Ok(Err(e)) => Answer::Nothing(format!("{e:#}")),
            Err(_) => Answer::Nothing(format!("no answer in {timeout:?}")),
        }
    }

    /// Ask Spotify Connect whether it's still there: register again (the
    /// answer is the cluster). No answer marks the cluster stale and
    /// checks again later (see [`Timing`]); a refusal (a 4xx, a 429) is
    /// an answer, so it isn't offline.
    fn check(self: &Arc<Self>, why: &str) {
        let Some(id) = self.reach().connection.clone() else {
            self.end_check();
            return;
        };
        log::info!("[connect] checking that Spotify Connect is there ({why})");
        let asked = Instant::now();
        let answer = self.put(&id);
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        let t = self.timing();
        let mut r = self.reach();
        if r.connection.as_deref() != Some(id.as_str()) {
            // A newer connection registers on its own
            drop(r);
            self.end_check();
            return;
        }
        match answer {
            Answer::Cluster(bytes) => {
                r.heard = Instant::now();
                r.retry_at = None;
                r.backoff = t.retry;
                r.not_before = None;
                match Cluster::parse(&bytes) {
                    Ok(c) => {
                        r.race = Some((c.server_ms, Instant::now()));
                        drop(r);
                        self.apply(c);
                    }
                    Err(e) => {
                        drop(r);
                        log::warn!("[connect] unreadable cluster from the check: {e}");
                    }
                }
                self.update(|s| {
                    if s.online {
                        return false;
                    }
                    log::info!("[connect] Spotify Connect answers again");
                    s.online = true;
                    s.offline_since = None;
                    s.error = None;
                    true
                });
            }
            Answer::Refused(e, wait) => {
                log::info!("[connect] the check ({why}) was refused, so Spotify is there: {e:#}");
                if let Some(w) = wait {
                    r.not_before = Some(Instant::now() + w);
                }
                // Still offline from before: Spotify answers, but the
                // registration didn't take; try again later
                if !self.online() {
                    let wait = r.backoff.max(wait.unwrap_or_default());
                    r.retry_at = Some(Instant::now() + wait);
                    r.backoff = (r.backoff * 2).min(t.retry_max);
                }
                drop(r);
            }
            Answer::Nothing(e) if r.heard > asked => {
                // Pushes came through meanwhile: the channel works
                log::info!("[connect] the check ({why}) got no answer ({e}), but pushes came through meanwhile");
                drop(r);
            }
            Answer::Nothing(e) => {
                let wait = r.backoff.max(r.not_before.map_or(Duration::ZERO, |t| t.saturating_duration_since(Instant::now())));
                r.retry_at = Some(Instant::now() + wait);
                r.backoff = (r.backoff * 2).min(t.retry_max);
                drop(r);
                self.update(|s| {
                    let was = std::mem::replace(&mut s.online, false);
                    if was {
                        log::warn!("[connect] no answer from Spotify Connect ({why}: {e}): offline until it answers");
                        s.offline_since = Some(Instant::now());
                    } else {
                        log::info!("[connect] still no answer from Spotify Connect ({e}); again in {wait:?}");
                    }
                    was
                });
            }
        }
        self.end_check();
    }

    /// Register under a new connection id. Err: it didn't take, with how
    /// long Spotify asked to wait, if it did.
    fn register(self: &Arc<Self>, connection_id: &str) -> Result<(), Option<Duration>> {
        let (e, wait) = match self.put(connection_id) {
            Answer::Cluster(bytes) => {
                {
                    let mut r = self.reach();
                    if r.connection.as_deref() != Some(connection_id) || self.stop.load(Ordering::SeqCst) {
                        return Ok(());
                    }
                    r.registered = true;
                    r.race = None;
                    r.heard = Instant::now();
                    r.retry_at = None;
                    r.backoff = self.timing().retry;
                    r.not_before = None;
                }
                match Cluster::parse(&bytes) {
                    Ok(c) => self.apply(c),
                    Err(e) => log::warn!("[connect] unreadable cluster from the registration: {e}"),
                }
                self.update(|s| {
                    s.online = true;
                    s.offline_since = None;
                    s.error = None;
                    true
                });
                return Ok(());
            }
            Answer::Refused(e, wait) => (format!("{e:#}"), wait),
            Answer::Nothing(e) => (e, None),
        };
        log::warn!("[connect] registering the controller: {e}");
        self.update(|s| {
            s.error = Some(format!("Spotify Connect didn't take Markify's controller ({e})"));
            true
        });
        Err(wait)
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
pub(crate) mod tests;
