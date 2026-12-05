//! Which engine makes the sound.
//!
//! * **librespot** ([`crate::live_player`]) when Spotify hands this account
//!   audio keys. It's in-process and needs no setup, but Spotify refuses
//!   keys to some accounts (librespot#1649), this one included today.
//! * **Soloist** ([`crate::soloist`]): Spotify's official headless player,
//!   once it's set up (downloaded, API key in the Keychain, paired).
//! * Neither: [`Status::steps`] says what's left, for the "Set up playback"
//!   page. Browsing, search and the queue work regardless.
//!
//! `MARKIFY_ENGINE=librespot|soloist` forces one. [`check`] talks to
//! Spotify (about a second), so call it off the UI thread.

use crate::live_player::{EventTap, LiveBackend, LiveConfig, Output, SinkStats};
use crate::player::{Backend, BackendEvent, EventSink};
use crate::session::Session;
use crate::soloist::{self, backend::SoloistBackend, keychain, process::ProcessConfig};
use crate::Track;
use std::path::PathBuf;
use std::sync::Arc;

/// A catalog track to ask an audio key for
const PROBE: &str = "spotify:track:70LcF31zb1H0PyJoS1Sx1r";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Librespot,
    Soloist,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Engine::Librespot => "librespot",
            Engine::Soloist => "Spotify Soloist",
        }
    }
}

/// One thing playback still needs (the UI's "Set up playback" steps)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub title: String,
    pub detail: String,
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// What will play, if anything can
    pub engine: Option<Engine>,
    /// One sentence for the owner
    pub reason: String,
    /// Soloist's setup, in order (all done when Soloist is the engine)
    pub steps: Vec<Step>,
}

impl Status {
    pub fn ready(&self) -> bool {
        self.engine.is_some()
    }
}

/// Where Soloist's setup stands (no network: files and the Keychain)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoloistSetup {
    pub binary: Option<PathBuf>,
    pub has_key: bool,
    /// Seen signed in at least once (Markify notes it in its folder)
    pub paired: bool,
}

impl SoloistSetup {
    pub fn read() -> SoloistSetup {
        SoloistSetup {
            binary: soloist::find_binary(),
            has_key: keychain::get().is_some(),
            paired: paired_marker().exists(),
        }
    }

    pub fn complete(&self) -> bool {
        self.binary.is_some() && self.has_key && self.paired
    }

    pub fn steps(&self) -> Vec<Step> {
        vec![
            Step {
                title: "Get Spotify Soloist".into(),
                detail: "Spotify's official player for Mac. `markify-cli playback setup` downloads it from Spotify."
                    .into(),
                done: self.binary.is_some(),
            },
            Step {
                title: "Add your Soloist API key".into(),
                detail: format!(
                    "Generate one at {} (needs Premium). Markify keeps it in your Keychain.",
                    soloist::KEY_PAGE
                ),
                done: self.has_key,
            },
            Step {
                title: "Pair this Mac".into(),
                detail: format!(
                    "Once: in the Spotify app, open the device picker and choose \"{}\".",
                    soloist::DEVICE_NAME
                ),
                done: self.paired,
            },
        ]
    }
}

/// Markify notes here that its Soloist signed in (Soloist's own stored
/// session isn't documented, so Markify doesn't read its files)
pub fn paired_marker() -> PathBuf {
    soloist::home().join("paired")
}

/// Whether Spotify grants this account librespot's audio keys
pub fn librespot_works(session: &Session) -> bool {
    match crate::live_player::audio_key_granted(session, PROBE) {
        Ok(granted) => granted,
        Err(e) => {
            log::warn!("[engine] couldn't check audio keys: {e:#}");
            false
        }
    }
}

/// Pick the engine
pub fn check(session: &Session) -> Status {
    let setup = SoloistSetup::read();
    let forced = std::env::var("MARKIFY_ENGINE").ok();
    match forced.as_deref() {
        Some("librespot") => {
            return Status {
                engine: Some(Engine::Librespot),
                reason: "librespot (MARKIFY_ENGINE)".into(),
                steps: vec![],
            }
        }
        Some("soloist") if setup.binary.is_some() && setup.has_key => {
            return Status {
                engine: Some(Engine::Soloist),
                reason: "Spotify Soloist (MARKIFY_ENGINE)".into(),
                steps: setup.steps(),
            }
        }
        _ => {}
    }
    if forced.as_deref() != Some("soloist") && librespot_works(session) {
        return Status { engine: Some(Engine::Librespot), reason: "Playing through librespot.".into(), steps: vec![] };
    }
    decide(setup)
}

/// Without librespot: Soloist when it's set up enough to start. No
/// network, so the UI can ask it at launch before [`check`] answers.
pub fn decide(setup: SoloistSetup) -> Status {
    let steps = setup.steps();
    if setup.binary.is_some() && setup.has_key {
        let reason = if setup.paired {
            "Playing through Spotify Soloist.".into()
        } else {
            format!("Choose \"{}\" once in the Spotify app's device picker to finish.", soloist::DEVICE_NAME)
        };
        return Status { engine: Some(Engine::Soloist), reason, steps };
    }
    Status {
        engine: None,
        reason: "Spotify won't stream to Markify's built-in player for this account, so playback goes through Spotify Soloist, which needs a one-time setup.".into(),
        steps,
    }
}

/// Builds the backend for the player worker (the UI's `MakeBackend`)
pub type MakeBackend = Box<dyn FnOnce(EventSink) -> Box<dyn Backend> + Send>;

/// The backend for `status`. Silent unless `MARKIFY_AUDIO=1`. With no
/// engine, every play says what's missing instead.
pub fn backend(session: &Session, status: &Status, tap: Option<EventTap>) -> MakeBackend {
    let session = session.clone();
    match status.engine {
        Some(Engine::Librespot) => Box::new(move |sink| {
            let config = LiveConfig { tap, ..Default::default() };
            Box::new(LiveBackend::new(session, config, Arc::new(SinkStats::default()), sink))
        }),
        Some(Engine::Soloist) => {
            let Some(bin) = soloist::find_binary() else {
                // Gone since the check (an update in progress, deleted)
                let reason =
                    "Set up playback: Spotify Soloist isn't installed any more (run `markify-cli playback setup`)"
                        .to_string();
                return Box::new(move |sink| Box::new(NoEngine { sink, reason }));
            };
            Box::new(move |sink| {
                let mut options = soloist::backend::SoloistOptions::supervised(ProcessConfig::markify(bin));
                options.tap = tap;
                options.volume = if Output::from_env() == Output::Device { 0.7 } else { 0.0 };
                Box::new(SoloistBackend::new(options, sink))
            })
        }
        None => {
            let reason = format!("Set up playback: {}", status.reason);
            Box::new(move |sink| Box::new(NoEngine { sink, reason }))
        }
    }
}

/// No engine yet: say so on every play
struct NoEngine {
    sink: EventSink,
    reason: String,
}

impl Backend for NoEngine {
    fn load(&mut self, track: &Track, _play: bool, position_ms: u32) {
        // Paused first: a Paused clears the player's error, so the reason
        // has to come after it to stay on screen (as Soloist's 3604af1)
        (self.sink)(BackendEvent::Paused { uri: track.uri.clone(), position_ms });
        (self.sink)(BackendEvent::Error(self.reason.clone()));
    }
    fn play(&mut self) {
        (self.sink)(BackendEvent::Error(self.reason.clone()));
    }
    fn pause(&mut self) {}
    fn seek(&mut self, _position_ms: u32) {}
    fn stop(&mut self) {}
    fn set_volume(&mut self, _volume: f32) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(binary: bool, has_key: bool, paired: bool) -> SoloistSetup {
        SoloistSetup { binary: binary.then(|| PathBuf::from("/x/soloist")), has_key, paired }
    }

    #[test]
    fn soloist_once_it_can_start() {
        let s = decide(setup(false, false, false));
        assert_eq!(s.engine, None);
        assert_eq!(s.steps.iter().filter(|s| !s.done).count(), 3);
        assert!(decide(setup(true, false, false)).engine.is_none(), "no key yet");
        // Not paired yet: Soloist starts, so choosing it in Spotify finishes the setup
        let s = decide(setup(true, true, false));
        assert_eq!(s.engine, Some(Engine::Soloist));
        assert!(s.reason.contains("device picker"));
        let s = decide(setup(true, true, true));
        assert!(s.steps.iter().all(|s| s.done));
    }

    #[test]
    fn no_engine_explains_on_play() {
        use std::sync::Mutex;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let sink: EventSink = Box::new(move |e| log.lock().unwrap().push(e));
        let mut b = NoEngine { sink, reason: "Set up playback: x".into() };
        let t = crate::fixture::Fixture::generate(1).liked[0].clone();
        b.load(&t, true, 0);
        let seen = seen.lock().unwrap();
        assert!(matches!(seen[0], BackendEvent::Paused { .. }));
        assert_eq!(seen[1], BackendEvent::Error("Set up playback: x".into()));
    }

    /// Through the player: the reason is what the owner sees after a play
    #[test]
    fn no_engine_leaves_its_reason_on_the_player() {
        use crate::player::{Command, Player};
        let player = Player::start(|sink| Box::new(NoEngine { sink, reason: "Set up playback: x".into() }), || {});
        let tracks = crate::fixture::Fixture::generate(1).liked[..2].to_vec();
        player.send(Command::PlayContext { context_uri: None, tracks, index: 0 });
        let start = std::time::Instant::now();
        loop {
            let s = player.state();
            if s.error.is_some() {
                break;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(5), "timed out: {s:?}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // Settled: nothing later clears it
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(player.state().error.as_deref(), Some("Set up playback: x"));
        player.send(Command::Shutdown);
    }
}
