//! Markify's Soloist as the speaker: a Spotify Connect device the app
//! plays on through [`crate::connect`]. This only keeps it running and
//! connected, holds its volume and name, and says whether it can play (signed in,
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
use super::tracker::{not_paired, now, LOGIN_FAILED};
use super::SpeakerName;
use crate::player::BackendEvent;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often the status is looked at for changes nothing announces (the
/// sign-in grace running out, the device id appearing in Soloist's log)
const WATCH: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeakerStatus {
    /// What Spotify's device list calls it
    pub name: SpeakerName,
    /// The name it takes the next time it starts, if that's another one
    pub next_name: Option<SpeakerName>,
    /// It's to be stopped, and another Soloist takes its place
    pub stopping: bool,
    /// Soloist's Spotify Connect device id
    pub device_id: Option<String>,
    /// None until Soloist answers (signed out counts after the grace)
    pub logged_in: Option<bool>,
    /// Why it can't play: Soloist is stuck (no key, expired, failing), or
    /// its sign-in failed ([`LOGIN_FAILED`]), or it's still signed out past
    /// the grace ([`not_paired`])
    pub problem: Option<String>,
    /// The problem is only that it's signed out, with a sign-in to restore:
    /// a restart may sign it in. Never while it's still to be paired, where
    /// a restart could cut off the pairing.
    pub signed_out: bool,
    /// 0..=1, as last set or reported
    pub volume: f32,
    /// The local WebSocket is up
    pub connected: bool,
    /// Soloist says it's the account's active device
    pub active: Option<bool>,
    /// What Soloist holds, once it has said: the item loaded, or None
    pub holds: Option<Option<String>>,
}

pub struct Speaker {
    shared: Arc<Shared>,
}

/// Remove the cluster id an earlier build learned for Soloist
/// (`connect-device` next to Soloist's folder). Soloist registers under the
/// id in its ready line, so nothing is learned any more, and a stale one
/// must never be read back.
pub fn remove_learned_file() {
    remove_learned_in(&super::home());
}

fn remove_learned_in(dir: &std::path::Path) {
    let file = dir.join("connect-device");
    match std::fs::remove_file(&file) {
        Ok(()) => log::info!("[soloist] removed the device id an earlier Markify learned ({})", file.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => log::warn!("[soloist] can't remove {}: {e}", file.display()),
    }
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
                let mut warned: Option<String> = None;
                while !watched.stopping() {
                    if let Some(other) = foreign_ws_id(&watched) {
                        if warned.as_deref() != Some(other.as_str()) {
                            log::warn!(
                                "[soloist] its events name device {other:?}, not the id in its ready line ({:?}); not taken",
                                own_id(&watched)
                            );
                            warned = Some(other);
                        }
                    }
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

/// Soloist's Connect id: only the one in its ready line (or the one given
/// for a Soloist something else runs). An id in its WebSocket events is
/// never taken: one `device_changed` naming the phone would make the phone
/// Markify's own speaker.
fn own_id(shared: &Shared) -> Option<String> {
    shared.supervisor.as_ref().and_then(|s| s.device_id()).or_else(|| shared.device_id.clone())
}

/// An id Soloist's events name that isn't its own (for the log)
fn foreign_ws_id(shared: &Shared) -> Option<String> {
    let ws = shared.tracker().device_id().map(str::to_owned)?;
    match own_id(shared) {
        Some(own) if own.eq_ignore_ascii_case(&ws) => None,
        _ => Some(ws),
    }
}

/// What's wrong, and whether a restart may sign Soloist in (it has a sign-in
/// to restore: it tried one, or was `paired`). A failed login counts at
/// once: Soloist doesn't try again, so there's no grace to wait out.
fn problem_of(health: Option<String>, logged_in: Option<bool>, login_failed: bool, paired: impl Fn() -> bool, name: &SpeakerName) -> (Option<String>, bool) {
    match (health, logged_in) {
        (Some(h), _) => (Some(h), false),
        (None, Some(true)) => (None, false),
        (None, _) if login_failed => (Some(LOGIN_FAILED.into()), true),
        (None, Some(false)) => (Some(not_paired(name)), paired()),
        (None, None) => (None, false),
    }
}

fn status_of(shared: &Shared) -> SpeakerStatus {
    let (logged_in, volume, active, holds) = {
        let t = shared.tracker();
        (t.signed_in(), t.volume(), t.active(), t.holds().map(|h| h.map(str::to_string)))
    };
    let (device_id, name) = (own_id(shared), shared.speaker_name());
    let login_failed = shared.supervisor.as_ref().is_some_and(|s| s.login_failed());
    let (problem, signed_out) = problem_of(shared.health_problem(), logged_in, login_failed, || crate::engine::paired_marker().exists(), &name);
    SpeakerStatus {
        name,
        next_name: shared.supervisor.as_ref().and_then(|s| s.next_speaker_name()),
        stopping: shared.supervisor.as_ref().is_some_and(|s| s.stopping()),
        device_id,
        logged_in,
        problem,
        signed_out,
        volume: volume.map_or(0., |v| f32::from(v) / 100.),
        connected: shared.connected(),
        active,
        holds,
    }
}

/// The Connect player's view of it
impl crate::connect::player::Speaker for Speaker {
    fn state(&self) -> crate::connect::player::SpeakerState {
        let s = self.status();
        crate::connect::player::SpeakerState {
            name: s.name,
            next_name: s.next_name,
            stopping: s.stopping,
            device_id: s.device_id,
            problem: s.problem,
            signed_out: s.signed_out,
            signed_in: s.logged_in == Some(true),
            volume: s.volume,
            active: s.active,
            // Not in the status: only a rename asks, so starting or pausing
            // a song is no change to tell of
            playing: self.shared.tracker().playing(),
            holds: s.holds,
            starting: !s.connected,
        }
    }
    fn set_volume(&mut self, volume: f32) {
        Speaker::set_volume(self, volume);
    }
    fn rename(&mut self, name: SpeakerName, restart_now: bool) {
        if let Some(supervisor) = &self.shared.supervisor {
            supervisor.rename(name, restart_now);
        }
    }
    fn restart(&mut self) -> bool {
        self.shared.supervisor.as_ref().is_some_and(|s| s.restart())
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
    fn signed_out_is_told_apart_from_what_a_restart_cant_fix() {
        let stuck = || Some("expired".to_string());
        type Paired = fn() -> bool;
        let (yes, no): (Paired, Paired) = (|| true, || false);
        let den = SpeakerName::new("Den").unwrap();
        let problem_of = |health, logged_in, login_failed, paired: Paired| problem_of(health, logged_in, login_failed, paired, &den);
        assert_eq!(problem_of(stuck(), Some(false), true, yes), (stuck(), false));
        assert_eq!(problem_of(None, None, false, yes), (None, false), "within the grace");
        assert_eq!(problem_of(None, None, true, no), (Some(LOGIN_FAILED.into()), true));
        assert_eq!(problem_of(None, Some(false), true, yes), (Some(LOGIN_FAILED.into()), true));
        assert_eq!(problem_of(None, Some(false), false, yes), (Some(not_paired(&den)), true));
        assert_eq!(problem_of(None, Some(false), false, no), (Some(not_paired(&den)), false), "still to be paired: left alone");
        assert_eq!(problem_of(None, Some(true), true, yes), (None, false), "signed in after all, from a Spotify app");
    }

    /// A WebSocket event naming another device (the phone) never makes it
    /// Markify's own: only the ready-line id counts. The tester's round-4
    /// finding 1 (probe `p1_ws_id_outranks_the_ready_line`).
    #[test]
    fn an_id_in_soloists_events_is_never_taken() {
        use crate::connect::player::Speaker as _;
        let mock = MockSoloist::start(true);
        let (s, _) = speaker(&mock, true, 0.);
        wait("signed in", || s.status().logged_in == Some(true), || format!("{:?}", s.status()));
        for event in [
            serde_json::json!({"type": "device_changed", "is_active": true, "device_name": "Pixel 9", "device_id": "phone0000"}),
            serde_json::json!({"type": "auth_state", "logged_in": true, "is_active": true, "device_name": "Markify", "device_id": "phone0000"}),
        ] {
            mock.send_event(event);
            wait("the event", || s.shared.tracker().device_id() == Some("phone0000"), || format!("{:?}", s.status()));
            assert_eq!(s.status().device_id.as_deref(), Some("d3adb33f"));
            assert_eq!(s.state().device_id.as_deref(), Some("d3adb33f"));
            assert!(foreign_ws_id(&s.shared).is_some());
        }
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

    /// An earlier build's learned id is removed at launch, never read
    #[test]
    fn a_learned_id_from_an_earlier_build_is_removed() {
        let dir = std::env::temp_dir().join(format!("markify-learned-{}-{}", std::process::id(), crate::connect::command::command_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("connect-device");
        std::fs::write(&file, "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0 othermac0000000000000000000000000markify\n").unwrap();
        remove_learned_in(&dir);
        assert!(!file.exists());
        remove_learned_in(&dir); // none: fine
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn soloist_saying_it_is_active_reaches_the_player() {
        use crate::connect::player::Speaker as _;
        let mock = MockSoloist::start(true);
        let (s, _) = speaker(&mock, true, 0.);
        wait("signed in", || s.status().logged_in == Some(true), || format!("{:?}", s.status()));
        wait("is_active known", || s.state().active.is_some(), || format!("{:?}", s.status()));
        assert_eq!(s.state().active, Some(false), "nothing plays on it");
    }

    /// Whether it plays is there to ask, but wakes nobody when it changes
    #[test]
    fn a_song_starting_or_pausing_is_no_change_to_tell_of() {
        use crate::connect::player::Speaker as _;
        let mock = MockSoloist::start(true);
        let (s, changes) = speaker(&mock, true, 0.);
        wait("signed in", || s.status().logged_in == Some(true) && s.state().active.is_some(), || format!("{:?}", s.status()));
        std::thread::sleep(WATCH * 2);
        let seen = changes.load(Ordering::SeqCst);
        for (status, playing) in [("playing", true), ("paused", false)] {
            mock.send_event(serde_json::json!({"type": "playback_changed", "status": status}));
            wait(status, || s.state().playing == playing, || format!("{:?}", s.state()));
            std::thread::sleep(WATCH * 2);
        }
        assert_eq!(changes.load(Ordering::SeqCst), seen);
    }

    #[test]
    fn not_paired_after_the_grace_says_so() {
        let mock = MockSoloist::start(false);
        let (s, changes) = speaker(&mock, true, 0.);
        wait("connected", || s.status().connected, || format!("{:?}", s.status()));
        // Within the grace: not believed yet
        assert_eq!((s.status().logged_in, s.status().problem), (None, None));
        wait("not paired", || s.status().logged_in == Some(false), || format!("{:?}", s.status()));
        assert_eq!(s.status().problem, Some(not_paired(&SpeakerName::default())));
        let seen = changes.load(Ordering::SeqCst);
        // Chosen in the Spotify app: signed in, the volume goes out
        mock.log_in();
        wait("signed in", || s.status().logged_in == Some(true), || format!("{:?}", s.status()));
        assert_eq!(s.status().problem, None);
        // The watcher tells of it a moment after the status shows it
        wait("told", || changes.load(Ordering::SeqCst) > seen, || format!("{} changes", changes.load(Ordering::SeqCst)));
        wait("volume 0", || mock.volume() == 0, || format!("{:?}", mock.commands()));
    }
}
