//! Markify's player driving the Soloist backend against the mock Soloist:
//! everything offline, on a fast clock.

use super::backend::{Endpoint, SoloistBackend, SoloistOptions};
use super::mock::MockSoloist;
use super::process::{Health, ProcessConfig, Supervisor};
use super::protocol::Status;
use super::tracker::{MOVED_AWAY, NOT_PAIRED, RESTARTED, TAKEN_OVER};
use crate::model::{AlbumRef, Art, Track};
use crate::player::{BackendEvent, Command, Player, PlayerState};
use crate::queue::Repeat;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn track(i: usize, ms: u64) -> Track {
    Track {
        uri: format!("spotify:track:t{i}"),
        name: format!("T{i}"),
        artists: vec![],
        album: AlbumRef { uri: String::new(), name: String::new(), art: Art::None },
        duration_ms: ms,
        explicit: false,
        track_number: i as u32,
        disc_number: 1,
        playable: true,
    }
}

struct Rig {
    player: Player,
    mock: MockSoloist,
    events: Arc<Mutex<Vec<BackendEvent>>>,
}

fn rig(logged_in: bool, silent: bool) -> Rig {
    rig_on(MockSoloist::start(logged_in), silent)
}

/// The player on a mock set up beforehand
fn rig_on(mock: MockSoloist, silent: bool) -> Rig {
    let events = Arc::new(Mutex::new(Vec::new()));
    let log = events.clone();
    let port = mock.port;
    let player = Player::start(
        move |sink| {
            let options = SoloistOptions {
                endpoint: Endpoint::Port(port),
                silent,
                volume: 0.5,
                tap: Some(Arc::new(move |e: &BackendEvent| log.lock().unwrap().push(e.clone()))),
                sign_in_grace_ms: 300.,
            };
            Box::new(SoloistBackend::new(options, sink))
        },
        || {},
    );
    Rig { player, mock, events }
}

impl Rig {
    fn wait(&self, what: &str, f: impl Fn(&PlayerState, &MockSoloist) -> bool) -> PlayerState {
        let until = Instant::now() + Duration::from_secs(8);
        loop {
            let s = self.player.state();
            if f(&s, &self.mock) {
                return s;
            }
            assert!(
                Instant::now() < until,
                "timed out waiting for {what}\nstate: {s:?}\ncommands: {:?}\nevents: {:?}",
                self.mock.commands(),
                self.events.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn count(&self, name: &str) -> usize {
        self.mock.commands().iter().filter(|c| *c == name).count()
    }

    fn play(&self, tracks: Vec<Track>) {
        self.player.send(Command::PlayContext { context_uri: None, tracks, index: 0 });
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.player.send(Command::Shutdown);
    }
}

#[test]
fn plays_a_context_gaplessly_through_soloists_queue() {
    let r = rig(true, true);
    for i in 0..3 {
        r.mock.set_duration(&format!("spotify:track:t{i}"), 1_200);
    }
    r.play((0..3).map(|i| track(i, 1_200)).collect());
    r.wait("t0 playing", |s, m| s.playing && s.is_current("spotify:track:t0") && m.now_playing().1 == Status::Playing);
    r.wait("t1", |s, _| s.is_current("spotify:track:t1"));
    r.wait("t2", |s, _| s.is_current("spotify:track:t2"));
    r.wait("the end", |s, _| s.track.is_none() && !s.playing);
    // One `play` for the first track; the others came from Soloist's queue
    assert_eq!(r.count("play"), 1, "{:?}", r.mock.commands());
    assert_eq!(r.count("add_to_queue"), 2, "{:?}", r.mock.commands());
    assert_eq!(r.count("skip_next"), 0);
    let ev = r.events.lock().unwrap().clone();
    assert!(ev.contains(&BackendEvent::EndOfTrack { uri: "spotify:track:t0".into() }));
    assert!(ev.iter().any(|e| matches!(e, BackendEvent::Position { .. })), "position syncs reach the player");
    assert!(!ev.iter().any(|e| matches!(e, BackendEvent::Error(_))), "no errors on a normal start: {ev:?}");
}

#[test]
fn pause_resume_seek_and_next() {
    let r = rig(true, true);
    r.mock.set_duration("spotify:track:t0", 60_000);
    r.mock.set_duration("spotify:track:t1", 60_000);
    r.play(vec![track(0, 60_000), track(1, 60_000)]);
    r.wait("playing", |s, _| s.playing && s.is_current("spotify:track:t0"));
    std::thread::sleep(Duration::from_millis(300));
    let p = r.player.state().position_ms();
    assert!((150..1500).contains(&p), "position runs on between syncs: {p}");

    r.player.send(Command::Pause);
    r.wait("paused", |s, m| !s.playing && m.now_playing().1 == Status::Paused);
    // Soloist's own position for the pause lands a moment after the status
    std::thread::sleep(Duration::from_millis(100));
    let at = r.player.state().position_ms();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(r.player.state().position_ms(), at, "paused time stands still");

    r.player.send(Command::Play);
    r.wait("resumed", |s, m| s.playing && m.now_playing().1 == Status::Playing);
    let plays: Vec<_> = r.mock.messages().into_iter().filter(|m| m["command"] == "play").collect();
    assert!(plays.last().unwrap().get("uri").is_none(), "resume is a plain play: {plays:?}");

    r.player.send(Command::Seek(30_000));
    r.wait("seeked", |s, m| s.position_ms() >= 30_000 && m.now_playing().2 >= 30_000.);

    r.player.send(Command::Next);
    r.wait("next", |s, m| s.is_current("spotify:track:t1") && m.now_playing().0.as_deref() == Some("spotify:track:t1"));
}

#[test]
fn silent_holds_the_volume_at_zero() {
    let r = rig(true, true);
    r.play(vec![track(0, 60_000)]);
    r.wait("playing", |s, _| s.playing);
    r.player.send(Command::Volume(1.0));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(r.mock.volume(), 0);
    // Volume 0 went out before the first play
    let cmds = r.mock.commands();
    let vol = cmds.iter().position(|c| c == "set_volume").expect("a set_volume");
    let play = cmds.iter().position(|c| c == "play").expect("a play");
    assert!(vol < play, "{cmds:?}");
    let volumes: Vec<_> =
        r.mock.messages().into_iter().filter(|m| m["command"] == "set_volume").map(|m| m["volume"].clone()).collect();
    assert!(volumes.iter().all(|v| v == 0), "{volumes:?}");
}

#[test]
fn audible_follows_markify_volume() {
    let r = rig(true, false);
    r.play(vec![track(0, 60_000)]);
    r.wait("playing", |s, _| s.playing);
    r.player.send(Command::Volume(0.25));
    r.wait("volume", |_, m| m.volume() == 25);
}

#[test]
fn not_paired_says_so_then_plays_after_login() {
    let r = rig(false, true);
    r.play(vec![track(0, 60_000)]);
    r.wait("the pairing error", |s, _| s.error.as_deref() == Some(NOT_PAIRED));
    assert_eq!(r.count("play"), 0);
    r.mock.log_in();
    r.wait("playing after login", |_, m| m.now_playing().0.as_deref() == Some("spotify:track:t0"));
    r.wait("reported", |s, _| s.playing && s.is_current("spotify:track:t0"));
}

#[test]
fn soloist_errors_reach_the_player() {
    let r = rig(true, true);
    r.mock.fail_on("spotify:track:t0");
    r.play(vec![track(0, 60_000)]);
    r.wait("the error", |s, _| s.error.as_deref().is_some_and(|e| e.contains("track unavailable")));
}

#[test]
fn reconnects_and_resumes_after_a_drop() {
    let r = rig(true, true);
    r.mock.set_duration("spotify:track:t0", 60_000);
    r.play(vec![track(0, 60_000)]);
    r.wait("playing", |s, m| s.playing && m.now_playing().1 == Status::Playing);
    let before = r.count("get_auth_state");
    r.mock.kick();
    r.wait("a new connection", |_, m| m.commands().iter().filter(|c| *c == "get_auth_state").count() > before);
    // Soloist kept playing: Markify picks it up again without restarting the track
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.count("play"), 1, "{:?}", r.mock.commands());
    assert!(r.player.state().playing);
}

#[test]
fn another_app_taking_over_stops_markify_driving() {
    let r = rig(true, true);
    r.mock.set_duration("spotify:track:t0", 60_000);
    r.play(vec![track(0, 60_000), track(1, 60_000)]);
    r.wait("playing", |s, m| s.playing && m.now_playing().0.as_deref() == Some("spotify:track:t0"));
    r.mock.play_from_elsewhere("spotify:track:phone");
    r.wait("the takeover", |s, _| s.error.as_deref() == Some(TAKEN_OVER) && !s.playing);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.mock.now_playing().0.as_deref(), Some("spotify:track:phone"), "Markify didn't fight it");
}

#[test]
fn moving_to_another_device_is_reported() {
    let r = rig(true, true);
    r.mock.set_duration("spotify:track:t0", 60_000);
    r.play(vec![track(0, 60_000)]);
    r.wait("playing", |s, m| s.playing && m.now_playing().1 == Status::Playing);
    r.mock.deactivate();
    r.wait("moved", |s, _| s.error.as_deref() == Some(MOVED_AWAY) && !s.playing);
}

#[test]
fn an_expired_soloist_is_explained() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("markify-soloist-expired-backend-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("soloist");
    std::fs::write(&bin, "#!/bin/sh\nif [ \"$1\" = setup-api-key ]; then cat >/dev/null; exit 0; fi\nexit 10\n")
        .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = ProcessConfig {
        bin,
        data_dir: dir.join("data"),
        cache_dir: dir.join("cache"),
        device_name: "Markify Test".into(),
        initial_volume: 0,
        cache_mb: 100,
        keys: Arc::new("k".to_string()),
        verify_signature: false,
    };
    let sup = Supervisor::start(config);
    assert_eq!(sup.wait_ready(Duration::from_secs(10)), Health::Expired);
    let s2 = sup.clone();
    let player = Player::start(
        move |sink| {
            Box::new(SoloistBackend::new(
                SoloistOptions { endpoint: Endpoint::Supervised(s2), silent: true, volume: 0., tap: None, sign_in_grace_ms: 300. },
                sink,
            ))
        },
        || {},
    );
    player.send(Command::PlayContext { context_uri: None, tracks: vec![track(0, 1000)], index: 0 });
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let s = player.state();
        if s.error.as_deref().is_some_and(|e| e.contains("expired") && e.contains("playback update")) {
            break;
        }
        assert!(Instant::now() < until, "{s:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    player.send(Command::Shutdown);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(sup.health(), Health::Stopped, "the backend stopped Soloist when it went away");
    let _ = std::fs::remove_dir_all(&dir);
}

impl Rig {
    fn errors(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                BackendEvent::Error(m) => Some(m.clone()),
                _ => None,
            })
            .collect()
    }
}

// Regressions found by the verifier (2026-12-05)

/// B1: a load sent before Soloist's first answer waited for it instead of
/// saying "not signed in" (which stayed on screen while the track played).
/// Deterministic: the connection is up, Soloist still silent, when the load
/// goes out.
#[test]
fn a_load_before_soloists_first_answer_waits_for_it() {
    let mock = MockSoloist::start(true);
    mock.answer_after(Duration::from_millis(1_500));
    let r = rig_on(mock, true);
    r.mock.set_duration("spotify:track:t0", 60_000);
    // Connected (the WebSocket opens at once), nothing answered yet
    std::thread::sleep(Duration::from_millis(600));
    r.play(vec![track(0, 60_000)]);
    let s = r.wait("playing", |s, m| s.playing && !s.loading && m.now_playing().1 == Status::Playing);
    assert_eq!(s.error, None);
    assert!(r.errors().is_empty(), "{:?}", r.errors());
    assert_eq!(r.count("play"), 1);
}

/// B2: repeat one plays the same track again and again through Soloist's
/// queue, and the player keeps up
#[test]
fn repeat_one_keeps_playing_the_track() {
    let r = rig(true, true);
    r.mock.set_duration("spotify:track:t0", 1_000);
    r.player.send(Command::Repeat(Repeat::One));
    r.play(vec![track(0, 1_000), track(1, 1_000)]);
    r.wait("three plays of t0", |_, m| m.starts().len() >= 3);
    let s = r.wait("playing t0", |s, m| {
        s.playing && !s.loading && s.is_current("spotify:track:t0") && m.now_playing().1 == Status::Playing
    });
    assert!(s.error.is_none(), "{s:?}");
    assert!(r.mock.starts().iter().all(|u| u == "spotify:track:t0"), "{:?}", r.mock.starts());
    assert_eq!(r.count("play"), 1, "the repeats came from Soloist's queue: {:?}", r.mock.commands());
    assert!(r.errors().is_empty(), "{:?}", r.errors());
    // Markify's repeat, not Spotify's: that stays off
    assert_eq!(r.mock.repeat(), (false, false));
    assert_eq!(r.count("set_repeat_track"), 1, "{:?}", r.mock.commands());
}

/// Repeat all on the Soloist path: after the last track the first one plays
/// again, through Soloist's queue, with Spotify's own repeat off
#[test]
fn repeat_all_wraps_to_the_first_track() {
    let r = rig(true, true);
    r.mock.set_duration("spotify:track:t0", 1_000);
    r.mock.set_duration("spotify:track:t1", 1_000);
    r.player.send(Command::Repeat(Repeat::All));
    r.play(vec![track(0, 1_000), track(1, 1_000)]);
    r.wait("round two", |_, m| m.starts().len() >= 4);
    assert_eq!(
        r.mock.starts()[..4],
        ["spotify:track:t0", "spotify:track:t1", "spotify:track:t0", "spotify:track:t1"]
    );
    r.wait("still playing", |s, m| s.playing && m.now_playing().1 == Status::Playing);
    assert_eq!(r.count("play"), 1, "the wrap came from Soloist's queue: {:?}", r.mock.commands());
    assert_eq!(r.count("set_repeat_context"), 1, "{:?}", r.mock.commands());
    assert_eq!(r.mock.repeat(), (false, false));
    assert!(r.errors().is_empty(), "{:?}", r.errors());
}

/// Spotify's repeat left on from earlier: Markify's one-track start would
/// loop forever (on a phone that takes over, too). Markify turns it off
/// before it starts the track, so the track ends
#[test]
fn spotify_repeat_on_doesnt_loop_a_single_track() {
    let r = rig(true, true);
    assert_eq!(r.mock.repeat(), (true, false), "the mock starts with repeat on");
    r.mock.set_duration("spotify:track:t0", 800);
    r.play(vec![track(0, 800)]);
    r.wait("playing", |s, m| s.playing && m.now_playing().1 == Status::Playing);
    r.wait("the end", |s, _| s.track.is_none() && !s.playing);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.mock.starts(), ["spotify:track:t0"], "played once: {:?}", r.mock.commands());
    assert_eq!(r.mock.now_playing().1, Status::Idle);
    assert_eq!(r.mock.repeat(), (false, false));
    // Both off before the play, once each
    let cmds = r.mock.commands();
    let at = |n: &str| cmds.iter().position(|c| c == n).unwrap_or_else(|| panic!("no {n}: {cmds:?}"));
    assert!(at("set_repeat_context") < at("play") && at("set_repeat_track") < at("play"), "{cmds:?}");
    assert_eq!((r.count("set_repeat_context"), r.count("set_repeat_track")), (1, 1));
    assert!(r.errors().is_empty(), "{:?}", r.errors());
}

/// The owner's phone turns repeat on while Markify plays: Markify leaves it
#[test]
fn repeat_from_the_phone_is_left_alone() {
    let r = rig(true, true);
    r.mock.set_duration("spotify:track:t0", 60_000);
    r.play(vec![track(0, 60_000)]);
    r.wait("playing", |s, m| s.playing && m.now_playing().1 == Status::Playing && m.repeat() == (false, false));
    r.mock.repeat_from_elsewhere(true, true);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(r.mock.repeat(), (true, true));
    assert_eq!((r.count("set_repeat_context"), r.count("set_repeat_track")), (1, 1), "{:?}", r.mock.commands());
    assert!(r.player.state().playing);
}

/// B3: the same track twice in a row, then the next one
#[test]
fn the_same_track_twice_in_a_row() {
    let r = rig(true, true);
    r.mock.set_duration("spotify:track:t0", 1_000);
    r.mock.set_duration("spotify:track:t1", 1_000);
    r.play(vec![track(0, 1_000), track(0, 1_000), track(1, 1_000)]);
    r.wait("the end", |s, m| s.track.is_none() && !s.playing && m.starts().len() >= 3);
    assert_eq!(r.mock.starts(), ["spotify:track:t0", "spotify:track:t0", "spotify:track:t1"]);
    assert!(r.errors().is_empty(), "{:?}", r.errors());
}

/// B4: Previous at the start of the first track restarts it, and doesn't
/// queue the next track a second time
#[test]
fn previous_at_the_start_restarts_without_queueing_twice() {
    let r = rig(true, true);
    for i in 0..3 {
        r.mock.set_duration(&format!("spotify:track:t{i}"), 1_500);
    }
    r.play((0..3).map(|i| track(i, 1_500)).collect());
    // 1.5 s tracks: the next one is queued in Soloist right away
    r.wait("t1 queued", |s, _| s.playing && r.count("add_to_queue") == 1);
    std::thread::sleep(Duration::from_millis(400));
    r.player.send(Command::Previous);
    r.wait("restarted", |_, m| {
        m.messages().iter().any(|v| v["command"] == "seek" && v["position_ms"] == 0) && m.now_playing().2 < 300.
    });
    r.wait("the end", |s, m| s.track.is_none() && !s.playing && m.starts().len() >= 3);
    assert_eq!(r.mock.starts(), ["spotify:track:t0", "spotify:track:t1", "spotify:track:t2"]);
    assert_eq!(r.count("add_to_queue"), 2, "{:?}", r.mock.commands());
}

/// B4: replaying the row that's playing starts it over
#[test]
fn replaying_the_current_track_starts_it_over() {
    let r = rig(true, true);
    r.mock.set_duration("spotify:track:t0", 60_000);
    r.play(vec![track(0, 60_000)]);
    r.wait("playing", |s, m| s.playing && m.now_playing().2 > 1_000.);
    r.play(vec![track(0, 60_000)]);
    r.wait("from the top", |s, m| s.playing && m.now_playing().2 < 500. && s.position_ms() < 500);
    assert_eq!(r.mock.starts().len(), 1, "restarted in place: {:?}", r.mock.commands());
}

/// After Soloist restarts (a crash), Markify doesn't take playback back:
/// it says so and waits for Play
#[test]
fn a_restarted_soloist_isnt_taken_over_again() {
    let r = rig(true, true);
    r.mock.set_duration("spotify:track:t0", 60_000);
    r.play(vec![track(0, 60_000)]);
    r.wait("playing", |s, m| s.playing && m.now_playing().1 == Status::Playing);
    let plays = r.count("play");
    r.mock.restart();
    r.wait("told", |s, _| s.error.as_deref() == Some(RESTARTED) && !s.playing);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.count("play"), plays, "{:?}", r.mock.commands());
    assert_eq!(r.mock.now_playing().0, None);
    // Play picks it up again
    r.player.send(Command::Play);
    r.wait("playing again", |s, m| s.playing && m.now_playing().0.as_deref() == Some("spotify:track:t0"));
}

/// Silent runs: a volume change from another app is put back to 0
#[test]
fn silent_puts_an_outside_volume_change_back() {
    let r = rig(true, true);
    r.play(vec![track(0, 60_000)]);
    r.wait("playing", |s, m| s.playing && m.now_playing().1 == Status::Playing);
    r.mock.volume_from_elsewhere(60);
    r.wait("back to 0", |_, m| m.volume() == 0);
}

/// Next right after the preload went out, before Soloist confirmed it
/// with queue_changed: Markify skips to the queued entry instead of playing
/// the track and leaving the entry to play again
#[test]
fn next_right_after_the_preload_uses_the_queued_entry() {
    let r = rig(true, true);
    r.mock.quiet_queue();
    r.mock.set_duration("spotify:track:t0", 1_500);
    r.mock.set_duration("spotify:track:t1", 1_500);
    r.mock.set_duration("spotify:track:t2", 1_500);
    r.play((0..3).map(|i| track(i, 1_500)).collect());
    r.wait("t1 queued", |s, _| s.playing && r.count("add_to_queue") == 1);
    r.player.send(Command::Next);
    r.wait("the end", |s, m| s.track.is_none() && !s.playing && m.starts().len() >= 3);
    assert_eq!(r.mock.starts(), ["spotify:track:t0", "spotify:track:t1", "spotify:track:t2"]);
    assert_eq!(r.count("skip_next"), 1, "{:?}", r.mock.commands());
    assert_eq!(r.count("play"), 1, "{:?}", r.mock.commands());
}

/// A queue snapshot Soloist built just before it handled our add_to_queue
/// (so without our entry) doesn't make Markify forget the entry
#[test]
fn a_queue_from_before_our_add_keeps_the_entry() {
    let r = rig(true, true);
    r.mock.quiet_queue();
    r.mock.stale_queue();
    r.mock.set_duration("spotify:track:t0", 1_500);
    r.mock.set_duration("spotify:track:t1", 1_500);
    r.mock.set_duration("spotify:track:t2", 1_500);
    r.play((0..3).map(|i| track(i, 1_500)).collect());
    r.wait("t1 queued", |s, _| s.playing && r.count("add_to_queue") == 1);
    // The stale queue and the answer have arrived before Next
    std::thread::sleep(Duration::from_millis(100));
    r.player.send(Command::Next);
    r.wait("the end", |s, m| s.track.is_none() && !s.playing && m.starts().len() >= 3);
    assert_eq!(r.mock.starts(), ["spotify:track:t0", "spotify:track:t1", "spotify:track:t2"]);
    assert_eq!(r.count("skip_next"), 1, "{:?}", r.mock.commands());
}

/// After a reconnect, something else playing on Soloist is a takeover (not
/// "Soloist restarted"), and Markify leaves it alone
#[test]
fn after_a_reconnect_another_apps_track_is_a_takeover() {
    let r = rig(true, true);
    r.mock.set_duration("spotify:track:t0", 60_000);
    r.mock.set_duration("spotify:track:phone", 60_000);
    r.play(vec![track(0, 60_000)]);
    r.wait("playing", |s, m| s.playing && m.now_playing().1 == Status::Playing);
    let plays = r.count("play");
    // The connection drops; meanwhile the phone plays something on Soloist
    r.mock.answer_after(Duration::from_millis(500));
    r.mock.kick();
    std::thread::sleep(Duration::from_millis(100));
    r.mock.play_from_elsewhere("spotify:track:phone");
    r.wait("the takeover", |s, _| s.error.as_deref() == Some(TAKEN_OVER) && !s.playing);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.count("play"), plays, "{:?}", r.mock.commands());
    assert_eq!(r.mock.now_playing().0.as_deref(), Some("spotify:track:phone"));
}
