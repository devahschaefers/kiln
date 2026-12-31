//! [`Backend`] over Soloist: the supervisor keeps the process running, a
//! link thread keeps the WebSocket connected (reconnecting after restarts),
//! and the [`Tracker`] translates both ways. One track at a time: the
//! CLI's hand checks use it; the app plays through Spotify Connect and uses
//! [`super::speaker::Speaker`].
//!
//! Silent by default: unless [`SoloistOptions::silent`] is off (the app sets
//! it from `MARKIFY_AUDIO=1`), Soloist starts at volume 0 and every volume
//! change is held at 0.
//!
//! **Drop the backend when done** (the player worker does when it gets
//! `Command::Shutdown`): dropping it stops Soloist. If Markify crashes
//! instead, Soloist keeps running until the next start, which finds it by
//! its pid file and stops it before starting a new one.

use super::process::{Health, ProcessConfig, Supervisor};
use super::protocol::Cmd;
use super::tracker::{now, Tracker};
use super::SpeakerName;
use crate::live_player::{EventTap, Output};
use crate::model::Track;
use crate::player::{Backend, BackendEvent, EventSink};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Where to find Soloist's WebSocket
pub enum Endpoint {
    /// Markify runs (and supervises) Soloist
    Supervised(Supervisor),
    /// Something else runs it (tests: the mock server)
    Port(u16),
}

pub struct SoloistOptions {
    pub endpoint: Endpoint,
    /// Hold the volume at 0
    pub silent: bool,
    /// 0.0..=1.0 when not silent
    pub volume: f32,
    /// Sees every event the backend reports (logs, tests)
    pub tap: Option<EventTap>,
    /// How long Soloist may say it's signed out before Markify believes it
    /// (it says so while restoring its session)
    pub sign_in_grace_ms: f64,
    /// Soloist's Connect device id when something else runs it
    /// ([`Endpoint::Port`]); a supervised Soloist's comes from its log
    pub device_id: Option<String>,
}

impl SoloistOptions {
    /// Markify's own Soloist; silent unless `MARKIFY_AUDIO=1`
    pub fn supervised(config: ProcessConfig) -> SoloistOptions {
        SoloistOptions {
            endpoint: Endpoint::Supervised(Supervisor::start(config)),
            silent: Output::from_env() == Output::Null,
            volume: 0.0,
            tap: None,
            sign_in_grace_ms: super::tracker::SIGN_IN_GRACE_MS,
            device_id: None,
        }
    }
}

pub(super) type OnChange = Arc<dyn Fn() + Send + Sync>;

/// The tracker and the WebSocket link, shared by the link thread and its
/// owner ([`SoloistBackend`] or the speaker)
pub(super) struct Shared {
    tracker: Mutex<Tracker>,
    out: Mutex<Option<Sender<Cmd>>>,
    sink: EventSink,
    tap: Option<EventTap>,
    stop: AtomicBool,
    pub(super) supervisor: Option<Supervisor>,
    pub(super) silent: bool,
    pub(super) device_id: Option<String>,
    on_change: Option<OnChange>,
    /// Noted that Soloist signed in (for the setup status)
    paired_noted: AtomicBool,
}

type Step<T> = (Vec<BackendEvent>, Vec<Cmd>, T);

impl Shared {
    /// Set up the tracker from `options` and start the link thread
    pub(super) fn start(options: SoloistOptions, sink: EventSink, on_change: Option<OnChange>) -> Arc<Shared> {
        let mut tracker = Tracker::new();
        tracker.set_sign_in_grace(options.sign_in_grace_ms);
        if options.silent {
            tracker.hold_volume_at_zero();
        }
        tracker.set_volume(if options.silent { 0.0 } else { options.volume });
        let (supervisor, port) = match options.endpoint {
            Endpoint::Supervised(s) => (Some(s), None),
            Endpoint::Port(p) => (None, Some(p)),
        };
        let shared = Arc::new(Shared {
            tracker: Mutex::new(tracker),
            out: Mutex::new(None),
            sink,
            tap: options.tap,
            stop: AtomicBool::new(false),
            supervisor,
            silent: options.silent,
            device_id: options.device_id,
            on_change,
            paired_noted: AtomicBool::new(false),
        });
        let link = shared.clone();
        std::thread::Builder::new()
            .name("markify-soloist-link".into())
            .spawn(move || run_link(link, port))
            .expect("spawn the Soloist link");
        shared
    }

    pub(super) fn tracker(&self) -> MutexGuard<'_, Tracker> {
        self.tracker.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn send(&self, cmds: Vec<Cmd>) {
        if cmds.is_empty() {
            return;
        }
        if let Some(tx) = self.out.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            for c in cmds {
                let _ = tx.send(c);
            }
        }
    }

    fn emit(&self, events: Vec<BackendEvent>) {
        for e in events {
            if let Some(tap) = &self.tap {
                tap(&e);
            }
            (self.sink)(e);
        }
    }

    pub(super) fn changed(&self) {
        if let Some(f) = &self.on_change {
            f();
        }
    }

    pub(super) fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub(super) fn connected(&self) -> bool {
        self.out.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    /// What Spotify's device list calls Soloist (one something else runs
    /// isn't asked)
    pub(super) fn speaker_name(&self) -> SpeakerName {
        self.supervisor.as_ref().map(|s| s.speaker_name()).unwrap_or_default()
    }

    /// Why nothing can play right now, if Soloist itself is stuck
    pub(super) fn health_problem(&self) -> Option<String> {
        let h = self.supervisor.as_ref()?.health();
        h.is_stuck().then(|| h.message())
    }

    /// Run the tracker, then send and report what it says
    pub(super) fn with<T>(&self, f: impl FnOnce(&mut Tracker) -> Step<T>) -> T {
        let (events, cmds, value) = {
            let mut tracker = self.tracker();
            tracker.set_speaker_name(self.speaker_name());
            f(&mut tracker)
        };
        self.send(cmds);
        self.emit(self.explain(events));
        value
    }

    /// The tracker holds a load until Soloist says whether it's signed in.
    /// While Soloist can't start at all (no key, expired), say why instead
    /// of waiting quietly.
    fn explain(&self, mut events: Vec<BackendEvent>) -> Vec<BackendEvent> {
        if self.tracker().held() && !self.connected() {
            if let Some(problem) = self.health_problem() {
                events.push(BackendEvent::Error(problem));
            }
        }
        events
    }

    /// Stop the link and Soloist
    pub(super) fn shut_down(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(s) = &self.supervisor {
            s.shutdown();
        }
    }
}

/// Keep a connection to Soloist open until `stop`
fn run_link(shared: Arc<Shared>, fixed_port: Option<u16>) {
    let mut last_problem: Option<String> = None;
    while !shared.stopping() {
        let port = match (fixed_port, &shared.supervisor) {
            (Some(p), _) => p,
            (None, Some(sup)) => match sup.wait_ready(Duration::from_millis(500)) {
                Health::Running { port, .. } => port,
                h if h.is_stuck() => {
                    // Say it once (if something wants to play), then wait for a change
                    let msg = h.message();
                    if last_problem.as_ref() != Some(&msg) {
                        last_problem = Some(msg.clone());
                        if shared.tracker().wanted().is_some() {
                            shared.emit(vec![BackendEvent::Error(msg)]);
                        }
                        shared.changed();
                    }
                    sup.wait_change(&h, Duration::from_millis(500));
                    continue;
                }
                _ => continue,
            },
            (None, None) => return,
        };
        last_problem = None;
        let (tx, rx) = channel();
        for c in shared.tracker().connected() {
            let _ = tx.send(c);
        }
        *shared.out.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        shared.changed();
        let events = shared.clone();
        let result = super::client::run(port, &rx, &shared.stop, &mut |event| {
            if std::env::var_os("MARKIFY_SOLOIST_TRACE").is_some() {
                log::info!("[soloist] < {event:?}");
            } else {
                log::debug!("[soloist] < {event:?}");
            }
            let logged_in = events.with(|t| {
                let (e, c) = t.event(event, now());
                (e, c, t.logged_in())
            });
            // (Not once it's stopping: a sign-out deletes the note)
            if logged_in && !events.stopping() && events.supervisor.is_some() && !events.paired_noted.swap(true, Ordering::Relaxed) {
                let marker = crate::engine::paired_marker();
                if !marker.exists() {
                    let _ = std::fs::write(&marker, b"");
                }
            }
            events.changed();
        });
        *shared.out.lock().unwrap_or_else(|e| e.into_inner()) = None;
        shared.tracker().disconnected(now());
        shared.changed();
        if let Err(e) = result {
            log::info!("[soloist] link: {e:#}");
        }
        if shared.stopping() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

pub struct SoloistBackend {
    shared: Arc<Shared>,
}

impl SoloistBackend {
    pub fn new(options: SoloistOptions, sink: EventSink) -> SoloistBackend {
        SoloistBackend { shared: Shared::start(options, sink, None) }
    }
}

impl Backend for SoloistBackend {
    fn load(&mut self, track: &Track, play: bool, position_ms: u32) {
        if !track.playable || track.uri.starts_with("spotify:local:") {
            self.shared.emit(vec![BackendEvent::Unavailable { uri: track.uri.clone() }]);
            return;
        }
        let duration = track.duration_ms.min(u32::MAX as u64) as u32;
        self.shared.with(|t| {
            let (e, c) = t.load(&track.uri, duration, play, position_ms);
            (e, c, ())
        });
    }

    fn play(&mut self) {
        self.shared.with(|t| {
            let (e, c) = t.play();
            (e, c, ())
        });
    }

    fn pause(&mut self) {
        self.shared.with(|t| {
            let (e, c) = t.pause();
            (e, c, ())
        });
    }

    fn seek(&mut self, position_ms: u32) {
        self.shared.with(|t| {
            let (e, c) = t.seek(position_ms);
            (e, c, ())
        });
    }

    fn stop(&mut self) {
        self.shared.with(|t| (vec![], t.stop(), ()));
    }

    fn set_volume(&mut self, volume: f32) {
        let v = if self.shared.silent { 0.0 } else { volume };
        self.shared.with(|t| (vec![], t.set_volume(v), ()));
    }

    fn tick(&mut self) {
        self.shared.with(|t| (t.tick(now()), vec![], ()));
    }
}

impl Drop for SoloistBackend {
    fn drop(&mut self) {
        self.shared.shut_down();
    }
}
