//! Markify's Soloist as the speaker: a Spotify Connect device the app
//! plays on through [`crate::connect`]. This only keeps it running and
//! connected, holds its volume, and says whether it can play (signed in,
//! its device id, what's wrong). It never plays, pauses, seeks or queues
//! anything: that's Spotify Connect's job.
//!
//! The volume goes out on every (re)connect, before anything else, once
//! Soloist says it's signed in. Silent (the default, unless
//! `MARKIFY_AUDIO=1`): it's held at 0, and a change from another Spotify
//! app is put back.
//!
//! **Drop the speaker when the app quits**: dropping it stops Soloist.

use super::backend::{OnChange, Shared, SoloistOptions};
use super::tracker::{now, NOT_PAIRED};
use crate::player::BackendEvent;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often the status is looked at for changes nothing announces (the
/// sign-in grace running out, the device id appearing in Soloist's log)
const WATCH: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeakerStatus {
    /// Soloist's Spotify Connect device id
    pub device_id: Option<String>,
    /// None until Soloist answers (signed out counts after the grace)
    pub logged_in: Option<bool>,
    /// Why it can't play: Soloist is stuck (no key, expired, failing), or
    /// it's still signed out past the grace ([`NOT_PAIRED`])
    pub problem: Option<String>,
    /// 0..=1, as last set or reported
    pub volume: f32,
    /// The local WebSocket is up
    pub connected: bool,
}

pub struct Speaker {
    shared: Arc<Shared>,
}

impl Speaker {
    /// Start (or connect to) Soloist. `on_change` is called, from a
    /// background thread, whenever [`Speaker::status`] changes.
    pub fn start(options: SoloistOptions, on_change: impl Fn() + Send + Sync + 'static) -> Speaker {
        let (poke_tx, poke) = channel::<()>();
        let poke_tx = Mutex::new(poke_tx);
        let poke_fn: OnChange = Arc::new(move || {
            let _ = poke_tx.lock().unwrap_or_else(|e| e.into_inner()).send(());
        });
        let sink = Box::new(|e: BackendEvent| {
            if let BackendEvent::Error(m) = e {
                log::warn!("[soloist] {m}");
            }
        });
        let shared = Shared::start(options, sink, Some(poke_fn));
        let watched = shared.clone();
        std::thread::Builder::new()
            .name("markify-speaker".into())
            .spawn(move || {
                let mut last = status_of(&watched);
                while !watched.stopping() {
                    if let Err(RecvTimeoutError::Disconnected) = poke.recv_timeout(WATCH) {
                        break;
                    }
                    watched.with(|t| (t.tick(now()), vec![], ()));
                    let status = status_of(&watched);
                    if status != last && !watched.stopping() {
                        last = status;
                        on_change();
                    }
                }
            })
            .expect("spawn the speaker watcher");
        Speaker { shared }
    }

    pub fn status(&self) -> SpeakerStatus {
        status_of(&self.shared)
    }

    /// 0..=1; silent holds 0
    pub fn set_volume(&self, volume: f32) {
        let v = if self.shared.silent { 0.0 } else { volume };
        self.shared.with(|t| (vec![], t.set_volume(v), ()));
        self.shared.changed();
    }
}

fn status_of(shared: &Shared) -> SpeakerStatus {
    let (logged_in, volume, ws_id) = {
        let t = shared.tracker();
        (t.signed_in(), t.volume(), t.device_id().map(str::to_owned))
    };
    let device_id =
        ws_id.or_else(|| shared.supervisor.as_ref().and_then(|s| s.device_id())).or_else(|| shared.device_id.clone());
    let problem = shared.health_problem().or_else(|| (logged_in == Some(false)).then(|| NOT_PAIRED.to_string()));
    SpeakerStatus {
        device_id,
        logged_in,
        problem,
        volume: volume.map_or(0., |v| f32::from(v) / 100.),
        connected: shared.connected(),
    }
}

/// The Connect player's view of it
impl crate::connect::player::Speaker for Speaker {
    fn state(&self) -> crate::connect::player::SpeakerState {
        let s = self.status();
        crate::connect::player::SpeakerState { device_id: s.device_id, problem: s.problem, volume: s.volume }
    }
    fn set_volume(&mut self, volume: f32) {
        Speaker::set_volume(self, volume);
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.shared.shut_down();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::soloist::backend::Endpoint;
    use crate::soloist::mock::MockSoloist;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    fn speaker(mock: &MockSoloist, silent: bool, volume: f32) -> (Speaker, Arc<AtomicUsize>) {
        let changes = Arc::new(AtomicUsize::new(0));
        let counter = changes.clone();
        let options = SoloistOptions {
            endpoint: Endpoint::Port(mock.port),
            silent,
            volume,
            tap: None,
            sign_in_grace_ms: 300.,
            device_id: Some("d3adb33f".into()),
        };
        let speaker = Speaker::start(options, move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        (speaker, changes)
    }

    fn wait(what: &str, f: impl Fn() -> bool, show: impl Fn() -> String) {
        let until = Instant::now() + Duration::from_secs(8);
        while !f() {
            assert!(Instant::now() < until, "timed out waiting for {what}: {}", show());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn connects_signs_in_and_never_plays() {
        let mock = MockSoloist::start(true);
        let (s, changes) = speaker(&mock, true, 0.);
        wait(
            "signed in",
            || s.status().connected && s.status().logged_in == Some(true),
            || format!("{:?}", s.status()),
        );
        let status = s.status();
        assert_eq!(status.device_id.as_deref(), Some("d3adb33f"));
        assert_eq!(status.problem, None);
        assert!(changes.load(Ordering::SeqCst) > 0, "on_change was called");
        std::thread::sleep(Duration::from_millis(200));
        let cmds = mock.commands();
        assert!(!cmds.iter().any(|c| ["play", "pause", "seek"].contains(&c.as_str())), "{cmds:?}");
        drop(s);
        std::thread::sleep(Duration::from_millis(100));
    }

    #[test]
    fn silent_holds_the_volume_at_zero() {
        let mock = MockSoloist::start(true);
        let (s, _) = speaker(&mock, true, 0.7);
        wait("volume 0", || mock.volume() == 0, || format!("{:?}", mock.commands()));
        // The volume goes first, once Soloist says it's signed in
        let cmds = mock.commands();
        assert_eq!(cmds.iter().position(|c| c == "set_volume"), Some(1), "{cmds:?}");
        s.set_volume(0.8);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!((mock.volume(), s.status().volume), (0, 0.));
        // Another Spotify app turns it up: put back
        mock.volume_from_elsewhere(60);
        wait("back to 0", || mock.volume() == 0, || format!("{:?}", mock.commands()));
        assert_eq!(s.status().volume, 0.);
    }

    #[test]
    fn set_volume_when_not_silent() {
        let mock = MockSoloist::start(true);
        let (s, _) = speaker(&mock, false, 0.5);
        wait("the starting volume", || mock.volume() == 50, || format!("{:?}", mock.commands()));
        s.set_volume(0.25);
        wait("the new volume", || mock.volume() == 25, || format!("{:?}", mock.commands()));
        // Soloist's echo of it reaches the status a moment later
        wait("the status", || s.status().volume == 0.25, || format!("{:?}", s.status()));
        // Changed from elsewhere: noted, not fought
        mock.volume_from_elsewhere(60);
        wait("noted", || s.status().volume == 0.6, || format!("{:?}", s.status()));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(mock.volume(), 60);
    }

    #[test]
    fn not_paired_after_the_grace_says_so() {
        let mock = MockSoloist::start(false);
        let (s, changes) = speaker(&mock, true, 0.);
        wait("connected", || s.status().connected, || format!("{:?}", s.status()));
        // Within the grace: not believed yet
        assert_eq!((s.status().logged_in, s.status().problem), (None, None));
        wait("not paired", || s.status().logged_in == Some(false), || format!("{:?}", s.status()));
        assert_eq!(s.status().problem.as_deref(), Some(NOT_PAIRED));
        let seen = changes.load(Ordering::SeqCst);
        // Chosen in the Spotify app: signed in, the volume goes out
        mock.log_in();
        wait("signed in", || s.status().logged_in == Some(true), || format!("{:?}", s.status()));
        assert_eq!(s.status().problem, None);
        assert!(changes.load(Ordering::SeqCst) > seen);
        wait("volume 0", || mock.volume() == 0, || format!("{:?}", mock.commands()));
    }
}
