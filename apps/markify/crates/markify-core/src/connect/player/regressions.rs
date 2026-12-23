//! Regressions from the tester's reports (2026-12-05, and round two on
//! 2026-12-06), one or more per defect, built on its probes: the player
//! against the pretend Spotify, with knobs for a dealer that can't be
//! reached, a push channel that lags, a device that ignores the queue
//! revision and a slow DELETE.

use super::super::fake::{FakeSpeaker, FakeSpotify, Request, PHONE_ID, SOLOIST_ID};
use super::super::link::{Channel, Link, Push};
use super::super::tests::{album, resolver, song};
use super::super::{link, Options};
use super::*;
use crate::player::ItemKind;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const WAIT: Duration = Duration::from_secs(8);
const UUID: &str = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0";

/// The fake with knobs: the dealer can be made unreachable (open fails,
/// HTTP still works), cluster pushes can lag, `set_queue` can ignore the
/// revision (as librespot's receiver does), the DELETE can be slow
#[derive(Clone)]
struct Knobs {
    fake: FakeSpotify,
    dealer_down: Arc<AtomicBool>,
    push_delay_ms: Arc<AtomicUsize>,
    /// Cluster pushes to leave out (Spotify coalesces updates)
    swallow: Arc<AtomicUsize>,
    ignore_revision: Arc<AtomicBool>,
    /// add_to_queue: 0 as usual, 1 it lands but the answer is lost, 2 it
    /// doesn't land and fails
    add_mode: Arc<AtomicUsize>,
    /// The push channel stays open but nothing comes through (Wi-Fi gone
    /// under a websocket that doesn't know yet)
    silent: Arc<AtomicBool>,
    /// HTTP requests (registering, commands) fail
    http_down: Arc<AtomicBool>,
    unregister_ms: Arc<AtomicUsize>,
    /// When the DELETE started
    unregister_at: Arc<Mutex<Option<Instant>>>,
    /// Registering hangs this long, then fails (dead TCP, no HTTP timeout)
    hang_ms: Arc<AtomicUsize>,
    /// Registering answers 429 (Retry-After 59 s)
    rate_limited: Arc<AtomicBool>,
    /// Registering is slow (ms) but works
    slow_register_ms: Arc<AtomicUsize>,
    /// set_queue numbers queued songs afresh (librespot's set_next_tracks)
    renumber: Arc<AtomicBool>,
    /// Into the open channel (a dealer reconnect's new connection id)
    inject: Arc<Mutex<Option<std::sync::mpsc::Sender<Push>>>>,
    /// When each registration was asked for, and its connection id
    registers: Arc<Mutex<Vec<(Instant, String)>>>,
    /// The only connection id Spotify still knows (None: any)
    valid_conn: Arc<Mutex<Option<String>>>,
}

impl Knobs {
    fn new(fake: &FakeSpotify) -> Knobs {
        Knobs {
            fake: fake.clone(),
            dealer_down: Arc::default(),
            push_delay_ms: Arc::default(),
            swallow: Arc::default(),
            ignore_revision: Arc::default(),
            add_mode: Arc::default(),
            silent: Arc::default(),
            http_down: Arc::default(),
            unregister_ms: Arc::default(),
            unregister_at: Arc::default(),
            hang_ms: Arc::default(),
            rate_limited: Arc::default(),
            slow_register_ms: Arc::default(),
            renumber: Arc::default(),
            inject: Arc::default(),
            registers: Arc::default(),
            valid_conn: Arc::default(),
        }
    }

    fn puts(&self) -> usize {
        self.registers.lock().unwrap().len()
    }

    fn connect(&self) -> Connect {
        Connect::start(Arc::new(self.clone()), Options { device_id: link::observer_id(), resolve: Some(resolver()) })
    }
}

impl Link for Knobs {
    fn open(&self) -> anyhow::Result<Channel> {
        if self.dealer_down.load(Ordering::SeqCst) {
            return Err(anyhow::anyhow!("dealer unreachable"));
        }
        let inner = self.fake.open()?;
        let (tx, rx) = std::sync::mpsc::channel::<Push>();
        *self.inject.lock().unwrap() = Some(tx.clone());
        let delay = self.push_delay_ms.clone();
        let swallow = self.swallow.clone();
        let silent = self.silent.clone();
        std::thread::spawn(move || {
            let inner = inner;
            while let Ok(p) = inner.pushes.recv() {
                if matches!(p, Push::Cluster(_)) && swallow.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok() {
                    continue;
                }
                if silent.load(Ordering::SeqCst) {
                    continue;
                }
                let d = delay.load(Ordering::SeqCst);
                if d > 0 && matches!(p, Push::Cluster(_)) {
                    std::thread::sleep(Duration::from_millis(d as u64));
                }
                if tx.send(p).is_err() {
                    break;
                }
            }
        });
        Ok(Channel { pushes: rx, closed: Arc::new(AtomicBool::new(false)) })
    }
    fn register(&self, c: &str, d: &str, r: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.registers.lock().unwrap().push((Instant::now(), c.to_string()));
        let hang = self.hang_ms.load(Ordering::SeqCst);
        if hang > 0 {
            std::thread::sleep(Duration::from_millis(hang as u64));
            return Err(anyhow::anyhow!("operation timed out (after {hang} ms)"));
        }
        if self.rate_limited.load(Ordering::SeqCst) {
            return Err(crate::api::RateLimited { retry_after: Duration::from_secs(59) }.into());
        }
        if self.dealer_down.load(Ordering::SeqCst) || self.http_down.load(Ordering::SeqCst) {
            return Err(anyhow::anyhow!("unreachable"));
        }
        if let Some(v) = self.valid_conn.lock().unwrap().as_ref() {
            if v != c {
                return Err(link::Refused { status: 404, path: format!("/connect-state/v1/devices/{d} (connection {c})") }.into());
            }
        }
        let slow = self.slow_register_ms.load(Ordering::SeqCst);
        if slow > 0 {
            std::thread::sleep(Duration::from_millis(slow as u64));
        }
        self.fake.register(c, d, r)
    }
    fn command(&self, f: &str, t: &str, b: &Value) -> anyhow::Result<()> {
        if self.http_down.load(Ordering::SeqCst) {
            return Err(anyhow::anyhow!("the network is down"));
        }
        let mut b = b.clone();
        if self.renumber.load(Ordering::SeqCst) && b["command"]["endpoint"] == "set_queue" {
            for t in b["command"]["next_tracks"].as_array_mut().into_iter().flatten() {
                if t["provider"] == "queue" || t["metadata"]["is_queued"] == "true" {
                    t["uid"] = Value::String(String::new());
                }
            }
        }
        if self.ignore_revision.load(Ordering::SeqCst) && b["command"]["endpoint"] == "set_queue" {
            let current = self.fake.cluster().player_state.queue_revision.clone();
            b["command"]["queue_revision"] = Value::String(current);
        }
        if b["command"]["endpoint"] == "add_to_queue" {
            match self.add_mode.load(Ordering::SeqCst) {
                1 => {
                    self.fake.command(f, t, &b)?;
                    return Err(anyhow::anyhow!("timed out reading the answer"));
                }
                2 => return Err(anyhow::anyhow!("connection reset")),
                _ => {}
            }
        }
        self.fake.command(f, t, &b)
    }
    fn transfer(&self, f: &str, t: &str, b: &Value) -> anyhow::Result<()> {
        self.fake.transfer(f, t, b)
    }
    fn set_volume(&self, from: &str, to: &str, volume: u16) -> anyhow::Result<()> {
        self.fake.set_volume(from, to, volume)
    }
    fn unregister(&self, d: &str) -> anyhow::Result<()> {
        *self.unregister_at.lock().unwrap() = Some(Instant::now());
        std::thread::sleep(Duration::from_millis(self.unregister_ms.load(Ordering::SeqCst) as u64));
        self.fake.unregister(d)
    }
    fn username(&self) -> Option<String> {
        self.fake.username()
    }
}

fn wait_state(p: &Player, what: impl Fn(&PlayerState) -> bool) -> PlayerState {
    wait_state_for(p, WAIT, what)
}

/// A play that restarts Soloist waits up to [`SETTLE`] + [`REVIVE_WAIT`]
const REVIVING: Duration = Duration::from_secs(16);

fn wait_state_for(p: &Player, wait: Duration, what: impl Fn(&PlayerState) -> bool) -> PlayerState {
    let until = Instant::now() + wait;
    loop {
        let s = p.state();
        if what(&s) {
            return s;
        }
        assert!(
            Instant::now() < until,
            "timed out; item {:?} device {:?} devices {:?} error {:?}",
            s.item,
            s.device,
            s.devices.iter().map(|d| (&d.name, d.ours)).collect::<Vec<_>>(),
            s.error
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_commands(fake: &FakeSpotify, n: usize) -> Vec<(String, String)> {
    let until = Instant::now() + WAIT;
    loop {
        let c = fake.commands();
        if c.len() >= n {
            return c;
        }
        assert!(Instant::now() < until, "expected {n} commands, got {c:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn short(uris: &[String]) -> Vec<String> {
    uris.iter().map(|u| u.rsplit(':').next().unwrap().to_string()).collect()
}

fn songs(uris: &[String]) -> Vec<Track> {
    uris.iter().map(|u| song(u)).collect()
}

fn play_album(i: usize) -> Command {
    Command::PlayContext { context_uri: Some("spotify:album:a".into()), tracks: songs(&album(6)), index: i }
}

// ---- High 1: Soloist's UUID and its cluster id ----------------------

fn first_command(fake: &FakeSpotify) -> (Vec<(String, String)>, Duration) {
    let t = Instant::now();
    let until = t + WAIT;
    while fake.commands().is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(2));
    }
    (fake.commands(), t.elapsed())
}

/// Soloist registers under the UUID its ready line gives (the owner's Mac,
/// 2026-12-06). With nothing active, every way of starting goes to the
/// UUID at once (not the other Mac, also called Markify); media keys and
/// Stop reach it. The tester's probe `h1_exact_uuid_plays_promptly`.
#[test]
fn soloists_uuid_is_its_cluster_id() {
    type Mk = fn() -> Command;
    let cases: [(&str, Mk); 3] = [
        ("double-click", || play_album(0)),
        ("space", || Command::Resume { otherwise: Some(Box::new(play_album(1))) }),
        ("add to queue, nothing loaded", || Command::Place { tracks: songs(&["spotify:track:z1".into()]), front: false }),
    ];
    for (name, mk) in cases {
        let fake = FakeSpotify::new();
        fake.add_context("spotify:album:a", album(6));
        fake.remove_device(SOLOIST_ID);
        fake.add_device(UUID, crate::soloist::DEVICE_NAME);
        fake.add_device(OTHER_MAC, crate::soloist::DEVICE_NAME);
        let speaker = FakeSpeaker::on(&fake, UUID, UUID);
        // Up and running: it has said it holds nothing (a Resume waits for that)
        speaker.state.lock().unwrap().holds = Some(None);
        let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
        let s = wait_state(&player, |s| s.devices.len() >= 4 && !s.unknown);
        assert_eq!(picker_ours(&s), [UUID], "{name}");
        player.send(mk());
        let (sent, after) = first_command(&fake);
        assert_eq!(sent, [("play".to_string(), UUID.to_string())], "{name}");
        assert!(after < Duration::from_millis(500), "{name}: {after:?}");
        if name == "double-click" {
            let s = wait_state(&player, |s| s.device.as_ref().is_some_and(|d| d.ours) && s.here);
            assert!(s.playing);
            player.send(Command::Stop);
            wait_commands(&fake, 2);
            assert_eq!(fake.commands()[1], ("pause".to_string(), UUID.to_string()));
        }
        player.shutdown(WAIT);
    }

    // Soloist registers 1.5 s after the press (at launch): the play waits
    // for it, then goes there
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.remove_device(SOLOIST_ID);
    let speaker = FakeSpeaker::on(&fake, UUID, UUID);
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    wait_state(&player, |s| !s.unknown);
    player.send(play_album(0));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(fake.commands().is_empty());
    fake.add_device(UUID, crate::soloist::DEVICE_NAME);
    fake.queue_from_outside("spotify:track:poke"); // a push, as registering sends
    assert_eq!(first_command(&fake).0, [("play".to_string(), UUID.to_string())]);
    assert_eq!(player.state().error, None);
    player.shutdown(WAIT);

    // Soloist says it in capitals, the cluster in lower case: the same
    // device, and commands use the cluster's spelling
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.remove_device(SOLOIST_ID);
    fake.add_device(UUID, crate::soloist::DEVICE_NAME);
    let speaker = FakeSpeaker::on(&fake, UUID, &UUID.to_ascii_uppercase());
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    let s = wait_state(&player, |s| !s.unknown && s.devices.len() >= 2);
    assert_eq!(picker_ours(&s), [UUID]);
    player.send(play_album(0));
    assert_eq!(first_command(&fake).0, [("play".to_string(), UUID.to_string())]);
    player.shutdown(WAIT);
}

// ---- High 2: something loaded that Markify can't show (yet) ---------

/// The phone plays a podcast: it counts as loaded (so space resumes it and
/// "Add to queue" queues rather than replacing it), and shows its title and
/// show from the cluster
#[test]
fn an_episode_on_the_phone_is_loaded_and_shown_from_the_cluster() {
    let fake = FakeSpotify::new();
    let eps: Vec<String> = (1..=3).map(|i| format!("spotify:episode:e{i}")).collect();
    fake.add_context("spotify:show:pod", eps);
    fake.describe("spotify:episode:e1", &[("title", "Episode one"), ("album_title", "The Show")]);
    fake.play_on(PHONE_ID, "spotify:show:pod", 0, 600_000, true);
    let connect = Connect::start(Arc::new(fake.clone()), Options { device_id: link::observer_id(), resolve: Some(resolver()) });
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    let s = wait_state(&player, |s| s.device.is_some());
    assert!(s.loaded());
    assert_eq!(s.item.as_ref().map(|i| (i.uri.as_str(), i.kind)), Some(("spotify:episode:e1", ItemKind::Episode)));
    let t = s.track.expect("shown");
    assert_eq!((t.name.as_str(), t.artist_names().as_str()), ("Episode one", "The Show"));
    assert_eq!(s.device.unwrap().id, PHONE_ID);
    assert!(s.playing);
    // "Add to queue" with something loaded: queued on the phone, nothing skipped
    player.send(Command::AddToQueue(vec![song("spotify:track:z1")]));
    wait_commands(&fake, 1);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(fake.commands(), [("add_to_queue".to_string(), PHONE_ID.to_string())]);
    assert_eq!(fake.current().as_deref(), Some("spotify:episode:e1"), "still the episode");
    // Space: resumes what's loaded (pause, then play: resume, not a new play)
    player.send(Command::Toggle);
    wait_state(&player, |_| !fake.is_playing());
    wait_state(&player, |s| !s.playing && s.loaded());
    std::thread::sleep(Duration::from_millis(100));
    player.send(Command::Toggle);
    let eps: Vec<String> = wait_commands(&fake, 3).into_iter().map(|c| c.0).collect();
    assert_eq!(eps[1..], ["pause", "resume"]);
    player.shutdown(WAIT);
}

/// A new album started on the phone, its songs not looked up yet: what's
/// loaded and where it plays show at once; the details follow
#[test]
fn the_lookup_gap_still_shows_what_is_loaded_and_where() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.add_context("spotify:album:b", (1..=4).map(|i| format!("spotify:track:b{i}")).collect());
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let slow: crate::connect::Resolve = Arc::new(|uris: &[String]| {
        std::thread::sleep(Duration::from_millis(700));
        uris.iter().map(|u| song(u)).collect()
    });
    let connect = Connect::start(Arc::new(fake.clone()), Options { device_id: link::observer_id(), resolve: Some(slow) });
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.track.is_some());
    fake.play_on(PHONE_ID, "spotify:album:b", 0, 0, true);
    let s = wait_state(&player, |s| s.item.as_ref().is_some_and(|i| i.uri == "spotify:track:b1"));
    assert!(s.loaded() && s.device.as_ref().is_some_and(|d| d.id == PHONE_ID), "loaded and on the phone, before the lookup");
    let mut blank = 0;
    for _ in 0..30 {
        let s = player.state();
        if !s.loaded() || s.device.is_none() {
            blank += 1;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(blank, 0);
    wait_state(&player, |s| s.track.as_ref().is_some_and(|t| t.uri == "spotify:track:b1" && !t.name.is_empty()));
    player.shutdown(WAIT);
}

// ---- High 3: a play with the cluster unknown or stale ---------------

/// The dealer can't be reached at launch while the phone plays: a play
/// waits for a current cluster, then says it can't, and nothing reaches
/// Soloist
#[test]
fn a_play_with_no_cluster_waits_then_fails_visibly() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.play_on(PHONE_ID, "spotify:album:a", 1, 30_000, true);
    let k = Knobs::new(&fake);
    k.dealer_down.store(true, Ordering::SeqCst);
    let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    player.send(Command::Play);
    player.send(Command::AddToQueue(vec![song("spotify:track:z1")]));
    player.send(Command::PlayQueued(0));
    player.send(play_album(4));
    let s = wait_state(&player, |s| s.error.as_ref().is_some_and(|e| e.contains("nothing played")));
    assert!(!s.loaded());
    std::thread::sleep(Duration::from_millis(300));
    assert!(fake.commands().is_empty(), "nothing sent: {:?}", fake.commands());
    assert_eq!(fake.active().as_deref(), Some(PHONE_ID), "the phone keeps playing");
    player.shutdown(WAIT);
}

/// The dealer comes back while a play waits: it goes where playback is (the
/// phone), not to Soloist
#[test]
fn a_waiting_play_goes_where_playback_is_once_known() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.play_on(PHONE_ID, "spotify:album:a", 1, 30_000, true);
    let k = Knobs::new(&fake);
    k.dealer_down.store(true, Ordering::SeqCst);
    let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    std::thread::sleep(Duration::from_millis(100));
    player.send(play_album(4));
    std::thread::sleep(Duration::from_millis(200));
    k.dealer_down.store(false, Ordering::SeqCst);
    // The next open (after the 1 s backoff) registers
    assert_eq!(wait_commands(&fake, 1), [("play".to_string(), PHONE_ID.to_string())]);
    assert_eq!(fake.active().as_deref(), Some(PHONE_ID));
    player.shutdown(WAIT);
}

/// Stale: Markify saw nothing playing, then lost the dealer; meanwhile the
/// phone starts. Markify shows it's offline, and a play doesn't take over.
#[test]
fn a_stale_cluster_is_marked_and_a_play_does_not_take_over() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    let k = Knobs::new(&fake);
    let connect = k.connect();
    connect.wait_for(WAIT, |s| s.online).expect("online");
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.devices.len() == 3);
    k.dealer_down.store(true, Ordering::SeqCst);
    fake.drop_channels();
    c2.wait_for(WAIT, |s| !s.online).expect("offline");
    fake.play_on(PHONE_ID, "spotify:album:a", 1, 30_000, true);
    let s = wait_state(&player, |s| s.offline);
    assert!(!s.loaded());
    player.send(play_album(4));
    wait_state(&player, |s| s.error.is_some());
    std::thread::sleep(Duration::from_millis(200));
    assert!(fake.commands().is_empty());
    assert_eq!(fake.active().as_deref(), Some(PHONE_ID));
    player.shutdown(WAIT);
}

// ---- High 4: back-to-back queue edits -------------------------------

/// Two removals, the second made on the first's result before Spotify's
/// answer arrives (400 ms dealer lag), against a device that checks the
/// queue revision and one that ignores it (librespot): both songs the
/// owner picked go, nothing else, no error
#[test]
fn back_to_back_removals_remove_the_songs_shown() {
    for ignore in [false, true] {
        let fake = FakeSpotify::new();
        fake.add_context("spotify:album:a", album(8));
        fake.play_on(SOLOIST_ID, "spotify:album:a", 0, 0, true);
        let k = Knobs::new(&fake);
        k.ignore_revision.store(ignore, Ordering::SeqCst);
        let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
        wait_state(&player, |s| s.upcoming.len() == 7);
        k.push_delay_ms.store(400, Ordering::SeqCst);
        // Remove a2 (row 0); the panel then shows a3 a4 …, and a4 is row 1
        player.send(Command::RemoveQueuedMany(vec![0]));
        let s = wait_state(&player, |s| s.upcoming.first().is_some_and(|t| t.uri.ends_with("a3")));
        assert_eq!(short(&s.upcoming.iter().map(|t| t.uri.clone()).collect::<Vec<_>>())[1], "a4");
        player.send(Command::RemoveQueuedMany(vec![1]));
        let s = wait_state(&player, |s| s.upcoming.len() == 5);
        assert_eq!(short(&s.upcoming.iter().map(|t| t.uri.clone()).collect::<Vec<_>>()), ["a3", "a5", "a6", "a7", "a8"], "shown at once");
        let until = Instant::now() + WAIT;
        while short(&fake.next_uris()) != ["a3", "a5", "a6", "a7", "a8"] {
            assert!(Instant::now() < until, "ignore_revision={ignore}: Spotify has {:?}", short(&fake.next_uris()));
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(900));
        let s = player.state();
        assert_eq!(s.error, None, "ignore_revision={ignore}");
        assert_eq!(short(&s.upcoming.iter().map(|t| t.uri.clone()).collect::<Vec<_>>()), ["a3", "a5", "a6", "a7", "a8"]);
        assert!(fake.commands().iter().all(|c| c.0 == "set_queue"));
        player.shutdown(WAIT);
    }
}

/// A song queued from the phone between two edits isn't lost, and each
/// edit still means the songs it was made on
#[test]
fn an_outside_change_between_two_edits_survives_both() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(8));
    fake.play_on(SOLOIST_ID, "spotify:album:a", 0, 0, true);
    let k = Knobs::new(&fake);
    let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.upcoming.len() == 7);
    k.push_delay_ms.store(300, Ordering::SeqCst);
    player.send(Command::RemoveQueuedMany(vec![0])); // a2
    std::thread::sleep(Duration::from_millis(50));
    fake.queue_from_outside("spotify:track:p1");
    // The panel still shows a3 a4 a5 … (the phone's song hasn't arrived):
    // move a5 (row 2) before a3 (row 0)
    player.send(Command::MoveQueued { from: 2, to: 0 });
    // The phone's song stays queued first; a5 goes before a3 (in the
    // album, by Markify's queue rules: it was dropped past the queued ones)
    let want = ["p1", "a5", "a3", "a4", "a6", "a7", "a8"];
    let until = Instant::now() + WAIT;
    while short(&fake.next_uris()) != want {
        assert!(Instant::now() < until, "Spotify has {:?}", short(&fake.next_uris()));
        std::thread::sleep(Duration::from_millis(20));
    }
    let s = wait_state(&player, |s| short(&s.upcoming.iter().map(|t| t.uri.clone()).collect::<Vec<_>>()) == want);
    assert_eq!(s.manual, 1);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(player.state().error, None, "the refused (stale) set_queue went again and isn't the owner's business");
    player.shutdown(WAIT);
}

// ---- Medium 5: the app's and the CLI's controllers -------------------

/// The CLI quitting takes only its own controller off the account
#[test]
fn the_cli_quitting_leaves_the_apps_controller() {
    let fake = FakeSpotify::new();
    let dir = std::env::temp_dir().join(format!("markify-ids-{}-{}", std::process::id(), super::super::command::command_id()));
    let (app_id, cli_id) = (link::install_observer_id(&dir, link::Role::App), link::install_observer_id(&dir, link::Role::Cli));
    let app = Connect::start(Arc::new(fake.clone()), Options { device_id: app_id.clone(), resolve: None });
    app.wait_for(WAIT, |s| s.online).unwrap();
    let cli = Connect::start(Arc::new(fake.clone()), Options { device_id: cli_id.clone(), resolve: None });
    cli.wait_for(WAIT, |s| s.online).unwrap();
    cli.shutdown();
    let devices = fake.cluster().device;
    assert!(devices.contains_key(&app_id), "the app's controller is still registered");
    assert!(!devices.contains_key(&cli_id));
    assert_eq!(fake.requests().last(), Some(&Request::Unregister { device_id: cli_id }));
    app.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- Medium 6: a stale picture -------------------------------------

/// The dealer drops while the phone plays: the state says it's offline
/// and the position stops where it was
#[test]
fn offline_marks_the_state_and_stops_the_clock() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.play_on(PHONE_ID, "spotify:album:a", 1, 30_000, true);
    let k = Knobs::new(&fake);
    let connect = k.connect();
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    let s = wait_state(&player, |s| s.track.is_some());
    assert!(!s.offline);
    k.dealer_down.store(true, Ordering::SeqCst);
    fake.drop_channels();
    c2.wait_for(WAIT, |s| !s.online).unwrap();
    let s = wait_state(&player, |s| s.offline);
    let p0 = s.position_ms();
    std::thread::sleep(Duration::from_millis(600));
    let s = player.state();
    assert!(s.offline);
    assert_eq!(s.position_ms(), p0, "the clock stands still");
    // Back: current again, the clock runs
    k.dealer_down.store(false, Ordering::SeqCst);
    let s = wait_state(&player, |s| !s.offline && s.track.is_some());
    let p1 = s.position_ms();
    std::thread::sleep(Duration::from_millis(300));
    assert!(player.state().position_ms() > p1);
    player.shutdown(WAIT);
}

// ---- Medium 7: media keys and a paused Markify ----------------------

/// At launch Markify's own device is the active one but paused (from an
/// earlier session): media keys mustn't reach it until it has played in
/// this one. Once it plays, they do; once the phone takes over, not.
#[test]
fn a_paused_markify_from_before_is_not_here_until_it_plays() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.play_on(SOLOIST_ID, "spotify:album:a", 2, 10_000, false);
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    let connect = Connect::start(Arc::new(fake.clone()), Options { device_id: link::observer_id(), resolve: Some(resolver()) });
    let player = start(connect, Some(speaker.make()), || {});
    let s = wait_state(&player, |s| s.device.as_ref().is_some_and(|d| d.ours));
    assert!(!s.here, "paused since before: media keys don't reach it");
    player.send(Command::Play);
    let s = wait_state(&player, |s| s.here);
    assert!(s.playing);
    player.send(Command::Pause);
    let s = wait_state(&player, |s| !s.playing);
    assert!(s.here, "paused here by the owner: still here");
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let s = wait_state(&player, |s| s.device.as_ref().is_some_and(|d| d.id == PHONE_ID));
    assert!(!s.here);
    player.shutdown(WAIT);
}

// ---- Low -------------------------------------------------------------

/// Quit: the DELETE goes out at once, before Soloist is stopped, and the
/// shutdown wait covers its round trip
#[test]
fn quitting_sends_the_delete_first_and_waits_for_it() {
    let fake = FakeSpotify::new();
    let k = Knobs::new(&fake);
    k.unregister_ms.store(600, Ordering::SeqCst);
    let connect = k.connect();
    connect.wait_for(WAIT, |s| s.online).unwrap();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    let t = Instant::now();
    assert!(player.shutdown(Duration::from_secs(2)), "done within the bound");
    let sent = k.unregister_at.lock().unwrap().expect("a DELETE");
    assert!(sent.duration_since(t) < Duration::from_millis(300), "sent first thing: {:?}", sent.duration_since(t));
    assert!(t.elapsed() >= Duration::from_millis(600), "waited for its answer");
    assert_eq!(fake.requests().last(), Some(&Request::Unregister { device_id: link::observer_id() }));
    assert!(fake.commands().is_empty());
}

// ==== Round two (tester, 2026-12-06) =====================================

const OTHER_MAC: &str = "othermac0000000000000000000000000markify";

fn picker_ours(s: &PlayerState) -> Vec<String> {
    s.devices.iter().filter(|d| d.ours).map(|d| d.id.clone()).collect()
}

// ---- H1: the owner's other Mac is never this Mac's speaker -------------

/// This Mac's Soloist isn't in the cluster (starting, crashed, expired)
/// and the owner's other Mac, also called Markify, is: it's left alone.
/// A play with nothing active doesn't go there; it fails, saying so.
#[test]
fn the_owners_other_mac_is_never_taken_for_this_one() {
    // Nothing active: a play waits for this Mac's speaker, then fails
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.remove_device(SOLOIST_ID);
    fake.add_device(OTHER_MAC, crate::soloist::DEVICE_NAME);
    let speaker = FakeSpeaker::on(&fake, UUID, UUID);
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    let s = wait_state(&player, |s| s.devices.len() >= 3);
    assert!(picker_ours(&s).is_empty(), "the name proves nothing");
    let t = Instant::now();
    player.send(play_album(0));
    // This Mac's Soloist is restarted, and never shows
    let s = wait_state_for(&player, REVIVING, |s| s.error.is_some());
    assert!(s.error.as_deref().unwrap().contains("Can't find this Mac's speaker"), "{:?}", s.error);
    assert!(t.elapsed() >= REGISTER, "waited for it to register");
    assert_eq!(speaker.restarts(), 1, "restarted once for the play");
    assert!(fake.commands().is_empty(), "nothing went to the other Mac: {:?}", fake.commands());
    player.shutdown(WAIT);

    // The other Mac plays at launch: not ours, media keys don't reach it,
    // and Stop (signing out here) leaves it playing
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.remove_device(SOLOIST_ID);
    fake.add_device(OTHER_MAC, crate::soloist::DEVICE_NAME);
    fake.play_on(OTHER_MAC, "spotify:album:a", 1, 10_000, true);
    let speaker = FakeSpeaker::on(&fake, UUID, UUID);
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    let s = wait_state(&player, |s| s.device.is_some());
    std::thread::sleep(Duration::from_millis(300));
    let s2 = player.state();
    assert!(!s.device.as_ref().unwrap().ours && !s2.device.as_ref().unwrap().ours && !s2.here);
    player.send(Command::Stop);
    std::thread::sleep(Duration::from_millis(400));
    assert!(fake.commands().is_empty() && fake.is_playing(), "{:?}", fake.commands());
    player.shutdown(WAIT);

    // This Mac's Soloist has expired: a play says so at once
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.remove_device(SOLOIST_ID);
    fake.add_device(OTHER_MAC, crate::soloist::DEVICE_NAME);
    let speaker = FakeSpeaker::on(&fake, UUID, UUID);
    speaker.state.lock().unwrap().problem = Some("Soloist's build has expired".into());
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    wait_state(&player, |s| s.devices.len() >= 3);
    player.send(play_album(0));
    let s = wait_state(&player, |s| s.error.is_some());
    assert_eq!(s.error.as_deref(), Some("Soloist's build has expired"));
    std::thread::sleep(Duration::from_millis(300));
    assert!(fake.commands().is_empty(), "{:?}", fake.commands());
    player.shutdown(WAIT);
}

// ---- H3: queue edits never replay against another queue ----------------

/// Undo while offline; the phone moves Markify to another album meanwhile.
/// Back online, album A's "next" never lands on album B, and the owner is
/// told the queue didn't change.
#[test]
fn an_offline_undo_never_lands_on_another_album() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(8));
    fake.add_context("spotify:album:b", (1..=6).map(|i| format!("spotify:track:b{i}")).collect());
    fake.play_on(SOLOIST_ID, "spotify:album:a", 0, 0, true);
    let k = Knobs::new(&fake);
    let connect = k.connect();
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.upcoming.len() == 7);
    player.send(Command::RemoveQueuedMany(vec![0]));
    wait_state(&player, |s| s.can_undo && s.upcoming.len() == 6);
    wait_commands(&fake, 1);
    std::thread::sleep(Duration::from_millis(300));
    let before = fake.commands().len();
    k.dealer_down.store(true, Ordering::SeqCst);
    fake.drop_channels();
    c2.wait_for(WAIT, |s| !s.online).unwrap();
    player.send(Command::Undo);
    fake.play_on(SOLOIST_ID, "spotify:album:b", 0, 0, true);
    std::thread::sleep(Duration::from_millis(1000));
    k.dealer_down.store(false, Ordering::SeqCst);
    c2.wait_for(Duration::from_secs(15), |s| s.online).unwrap();
    let s = wait_state(&player, |s| s.error.is_some());
    assert!(s.error.as_deref().unwrap().starts_with(QUEUE_LOST), "{:?}", s.error);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(&fake.commands()[before..], &[], "nothing sent");
    assert_eq!(short(&fake.next_uris()), ["b2", "b3", "b4", "b5", "b6"]);
    player.shutdown(WAIT);
}

/// Play next and a removal while offline, and Spotify can't be reached for
/// longer than a play would wait: dropped and said, never sent later
#[test]
fn offline_queue_edits_are_dropped_not_replayed_later() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(8));
    fake.add_context("spotify:album:b", (1..=6).map(|i| format!("spotify:track:b{i}")).collect());
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let k = Knobs::new(&fake);
    let connect = k.connect();
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.upcoming.len() == 7);
    k.dealer_down.store(true, Ordering::SeqCst);
    fake.drop_channels();
    c2.wait_for(WAIT, |s| !s.online).unwrap();
    player.send(Command::PlayNext(songs(&["spotify:track:z1".into(), "spotify:track:z2".into()])));
    player.send(Command::RemoveQueuedMany(vec![0]));
    let t = Instant::now();
    let s = wait_state(&player, |s| s.error.is_some());
    assert!(t.elapsed() >= FRESH - Duration::from_millis(100));
    assert_eq!(s.error.as_deref(), Some("Couldn't change the queue: not connected to Spotify Connect"));
    assert!(!s.upcoming.iter().any(|t| t.uri.ends_with("z1")), "not shown as queued");
    fake.play_on(PHONE_ID, "spotify:album:b", 2, 0, true);
    k.dealer_down.store(false, Ordering::SeqCst);
    c2.wait_for(Duration::from_secs(15), |s| s.online).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(fake.commands().is_empty(), "{:?}", fake.commands());
    assert_eq!(short(&fake.next_uris()), ["b4", "b5", "b6"]);
    player.shutdown(WAIT);
}

/// An edit made online but not sent yet (the one before it hasn't been
/// answered) when the song changes: it was made against the old "next",
/// so it's dropped and said. Spotify's next update already shows the new
/// album (it coalesced the one answering the first edit).
#[test]
fn an_edit_waiting_its_turn_is_dropped_when_the_song_changes() {
    for ignore in [false, true] {
        let fake = FakeSpotify::new();
        fake.add_context("spotify:album:a", album(8));
        fake.add_context("spotify:album:b", (1..=6).map(|i| format!("spotify:track:b{i}")).collect());
        fake.play_on(SOLOIST_ID, "spotify:album:a", 0, 0, true);
        let k = Knobs::new(&fake);
        k.ignore_revision.store(ignore, Ordering::SeqCst);
        let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
        wait_state(&player, |s| s.upcoming.len() == 7);
        k.swallow.store(1, Ordering::SeqCst);
        player.send(Command::RemoveQueuedMany(vec![0]));
        wait_commands(&fake, 1);
        player.send(Command::RemoveQueuedMany(vec![0]));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(fake.commands().len(), 1, "the second waits its turn");
        fake.play_on(SOLOIST_ID, "spotify:album:b", 0, 0, true);
        let s = wait_state(&player, |s| s.error.is_some());
        assert_eq!(s.error.as_deref(), Some(QUEUE_LOST));
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(fake.commands().iter().filter(|c| c.0 == "set_queue").count(), 1, "ignore={ignore}: {:?}", fake.commands());
        assert_eq!(short(&fake.next_uris()), ["b2", "b3", "b4", "b5", "b6"], "album B untouched");
        assert!(!s.can_undo);
        player.shutdown(WAIT);
    }
}

// ---- M4/M5: decisions before the first cluster -------------------------

/// "Add to queue" before the first cluster, while the phone plays: the
/// app can't know nothing's loaded, so the player decides once it knows.
/// The song is queued on the phone, which keeps its song.
#[test]
fn add_to_queue_before_the_first_cluster_queues_behind_the_phone() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.play_on(PHONE_ID, "spotify:album:a", 1, 30_000, true);
    let k = Knobs::new(&fake);
    k.dealer_down.store(true, Ordering::SeqCst);
    let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    std::thread::sleep(Duration::from_millis(100));
    assert!(player.state().unknown, "the app is told it can't decide");
    player.send(Command::Place { tracks: vec![song("spotify:track:z1")], front: false });
    std::thread::sleep(Duration::from_millis(300));
    k.dealer_down.store(false, Ordering::SeqCst);
    wait_commands(&fake, 1);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(fake.commands(), [("add_to_queue".to_string(), PHONE_ID.to_string())]);
    assert_eq!(fake.current().as_deref(), Some("spotify:track:a2"), "the phone's song plays on");
    assert_eq!(short(&fake.next_uris())[0], "z1");
    player.shutdown(WAIT);

    // Nothing anywhere: the same press starts the song here
    let fake = FakeSpotify::new();
    let k = Knobs::new(&fake);
    k.dealer_down.store(true, Ordering::SeqCst);
    let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    player.send(Command::Place { tracks: vec![song("spotify:track:z1")], front: false });
    std::thread::sleep(Duration::from_millis(300));
    k.dealer_down.store(false, Ordering::SeqCst);
    assert_eq!(wait_commands(&fake, 1), [("play".to_string(), SOLOIST_ID.to_string())]);
    wait_state(&player, |s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("z1")));
    player.shutdown(WAIT);
}

/// Space (or the bar's play, ⌘K Play) before the first cluster: the app
/// sends what it would start with nothing loaded; once the cluster says
/// the phone has something loaded, that's resumed instead (or left
/// playing), and the recent songs never replace it
#[test]
fn space_before_the_first_cluster_resumes_the_phone() {
    let recent = || Some(Box::new(Command::PlayContext { context_uri: None, tracks: songs(&["spotify:track:r1".into(), "spotify:track:r2".into()]), index: 0 }));
    for phone_playing in [true, false] {
        let fake = FakeSpotify::new();
        fake.add_context("spotify:album:a", album(6));
        fake.play_on(PHONE_ID, "spotify:album:a", 1, 30_000, phone_playing);
        let k = Knobs::new(&fake);
        k.dealer_down.store(true, Ordering::SeqCst);
        let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
        std::thread::sleep(Duration::from_millis(100));
        player.send(Command::Resume { otherwise: recent() });
        std::thread::sleep(Duration::from_millis(300));
        k.dealer_down.store(false, Ordering::SeqCst);
        wait_state(&player, |s| s.device.is_some());
        std::thread::sleep(Duration::from_millis(800));
        let expect: Vec<(String, String)> = if phone_playing { vec![] } else { vec![("resume".into(), PHONE_ID.into())] };
        assert_eq!(fake.commands(), expect);
        assert_eq!(fake.current().as_deref(), Some("spotify:track:a2"));
        assert!(fake.is_playing());
        player.shutdown(WAIT);
    }
    // Nothing loaded anywhere: what the app chose plays here
    let fake = FakeSpotify::new();
    let k = Knobs::new(&fake);
    k.dealer_down.store(true, Ordering::SeqCst);
    let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    player.send(Command::Resume { otherwise: recent() });
    std::thread::sleep(Duration::from_millis(300));
    k.dealer_down.store(false, Ordering::SeqCst);
    assert_eq!(wait_commands(&fake, 1), [("play".to_string(), SOLOIST_ID.to_string())]);
    wait_state(&player, |s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("r1")));
    player.shutdown(WAIT);
}

/// Hammering space, ⌘K Play and double-clicks while there's no cluster:
/// once it comes, one play goes out (the last one pressed)
#[test]
fn hammering_play_before_the_cluster_sends_one() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    let k = Knobs::new(&fake);
    k.dealer_down.store(true, Ordering::SeqCst);
    let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    for i in 0..30 {
        player.send(match i % 3 {
            0 => Command::Play,
            1 => Command::Resume { otherwise: None },
            _ => play_album(i % 6),
        });
    }
    std::thread::sleep(Duration::from_millis(500));
    k.dealer_down.store(false, Ordering::SeqCst);
    wait_commands(&fake, 1);
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(fake.commands(), [("play".to_string(), SOLOIST_ID.to_string())]);
    wait_state(&player, |s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("a6")));
    player.shutdown(WAIT);
}

/// A play waiting for the cluster, then the owner presses pause: nothing
/// goes out once the cluster comes. Without the pause, Play resumes the
/// phone that has the song loaded (paused); it doesn't start one here.
#[test]
fn a_waiting_play_is_cancelled_by_pause_or_resumes_the_phone() {
    for pause in [true, false] {
        let fake = FakeSpotify::new();
        fake.add_context("spotify:album:a", album(6));
        fake.play_on(PHONE_ID, "spotify:album:a", 1, 30_000, false);
        let k = Knobs::new(&fake);
        k.dealer_down.store(true, Ordering::SeqCst);
        let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
        std::thread::sleep(Duration::from_millis(100));
        player.send(Command::Play);
        std::thread::sleep(Duration::from_millis(100));
        if pause {
            player.send(Command::Pause);
            std::thread::sleep(Duration::from_millis(200));
            let s = player.state();
            assert!(!s.loading && s.error.is_none(), "{s:?}");
        }
        k.dealer_down.store(false, Ordering::SeqCst);
        wait_state(&player, |s| s.device.is_some());
        std::thread::sleep(Duration::from_millis(1000));
        if pause {
            assert!(fake.commands().is_empty() && !fake.is_playing(), "{:?}", fake.commands());
        } else {
            assert_eq!(fake.commands(), [("resume".to_string(), PHONE_ID.to_string())]);
            assert_eq!(fake.current().as_deref(), Some("spotify:track:a2"));
        }
        player.shutdown(WAIT);
    }
}

// ---- M6: one "Add to queue" lands once -----------------------------------

/// "Add to queue" while a song queued from the phone is on its way, with
/// the push channel lagging: Spotify's revision moves without the song,
/// but add_to_queue isn't sent again (it would land twice)
#[test]
fn one_add_to_queue_lands_once_when_the_queue_changes_elsewhere() {
    for delay in [150usize, 400] {
        let fake = FakeSpotify::new();
        fake.add_context("spotify:album:a", album(8));
        fake.play_on(SOLOIST_ID, "spotify:album:a", 0, 0, true);
        let k = Knobs::new(&fake);
        let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
        wait_state(&player, |s| s.upcoming.len() == 7);
        k.push_delay_ms.store(delay, Ordering::SeqCst);
        fake.queue_from_outside("spotify:track:p1");
        std::thread::sleep(Duration::from_millis(20));
        player.send(Command::AddToQueue(vec![song("spotify:track:z1")]));
        std::thread::sleep(Duration::from_millis(3000));
        let next = short(&fake.next_uris());
        assert_eq!(fake.commands().iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["add_to_queue"], "lag {delay}");
        assert_eq!(next.iter().filter(|u| *u == "z1").count(), 1, "lag {delay}: {next:?}");
        let s = player.state();
        assert_eq!(s.upcoming.iter().filter(|t| t.uri.ends_with("z1")).count(), 1);
        assert_eq!(s.error, None);
        player.shutdown(WAIT);
    }
}

// ---- Low: offline ---------------------------------------------------------

/// Going offline while the phone plays isn't an error (no "Couldn't play"
/// toast): it shows as offline, paused, on no device. Space then says
/// nothing played, as a whole line.
#[test]
fn going_offline_is_shown_as_offline_not_as_an_error() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.play_on(PHONE_ID, "spotify:album:a", 1, 30_000, true);
    let k = Knobs::new(&fake);
    let connect = k.connect();
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.track.is_some() && s.playing);
    k.dealer_down.store(true, Ordering::SeqCst);
    fake.drop_channels();
    c2.wait_for(WAIT, |s| !s.online && s.error.is_some()).unwrap();
    let s = wait_state(&player, |s| s.offline);
    std::thread::sleep(Duration::from_millis(300));
    let s2 = player.state();
    for s in [&s, &s2] {
        assert_eq!(s.error, None, "offline isn't an error");
        assert!(!s.playing && s.device.is_none(), "paused, on no device");
        assert!(s.loaded() && s.unknown, "still shows the song; what's loaded isn't known");
    }
    let t = Instant::now();
    player.send(Command::Resume { otherwise: None });
    let s = wait_state(&player, |s| s.error.is_some());
    assert!(t.elapsed() >= FRESH - Duration::from_millis(100));
    assert_eq!(s.error.as_deref(), Some("Not connected to Spotify Connect, so nothing played"));
    assert!(s.error_as_is);
    player.send(Command::Next);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(player.state().error.as_deref(), Some("Not connected to Spotify Connect"));
    assert!(fake.commands().is_empty());
    player.shutdown(WAIT);
}

/// Spotify Connect can't be reached from launch: offline shows from the
/// first failed try, without an error
#[test]
fn offline_from_launch_is_offline() {
    let fake = FakeSpotify::new();
    let k = Knobs::new(&fake);
    k.dealer_down.store(true, Ordering::SeqCst);
    let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    let s = wait_state(&player, |s| s.offline);
    assert_eq!(s.error, None);
    assert!(s.unknown);
    player.shutdown(WAIT);
}

// ==== Round three (tester, 2026-12-06, 43454c4) =========================

fn panel(s: &PlayerState) -> Vec<String> {
    short(&s.upcoming.iter().map(|t| t.uri.clone()).collect::<Vec<_>>())
}

/// Offline, the owner removes row 1 (a3), plays row 1, moves row 0, or
/// presses a page's play button; meanwhile the phone went on to the next
/// song. Back within 3 s: the rows pointed at a queue that's gone, so
/// nothing is sent and the owner is told. The page's play (Toggle) means
/// play: the phone, already playing, isn't paused. The tester's probe
/// `h3_waiting_row_commands_replay_on_a_moved_queue`.
#[test]
fn waiting_row_commands_never_land_on_a_moved_queue() {
    for (name, cmd) in [
        ("remove row 1", Command::RemoveQueuedMany(vec![1])),
        ("play row 1", Command::PlayQueued(1)),
        ("move row 0 to 3", Command::MoveQueued { from: 0, to: 3 }),
        ("page play (Toggle)", Command::Toggle),
    ] {
        let fake = FakeSpotify::new();
        fake.add_context("spotify:album:a", album(8));
        fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
        let k = Knobs::new(&fake);
        let connect = k.connect();
        let c2 = connect.clone();
        let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
        wait_state(&player, |s| s.upcoming.len() == 7);
        k.dealer_down.store(true, Ordering::SeqCst);
        fake.drop_channels();
        c2.wait_for(WAIT, |s| !s.online).unwrap();
        let s = wait_state(&player, |s| s.offline);
        assert_eq!(panel(&s), ["a2", "a3", "a4", "a5", "a6", "a7", "a8"], "{name}: the panel as pressed");
        fake.play_on(PHONE_ID, "spotify:album:a", 1, 0, true); // the phone went on to a2
        std::thread::sleep(Duration::from_millis(300));
        player.send(cmd);
        std::thread::sleep(Duration::from_millis(100));
        k.dealer_down.store(false, Ordering::SeqCst);
        c2.wait_for(Duration::from_secs(5), |s| s.online).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        assert!(fake.commands().is_empty(), "{name}: {:?}", fake.commands());
        assert_eq!(fake.current().as_deref(), Some("spotify:track:a2"), "{name}");
        assert!(fake.is_playing(), "{name}");
        assert_eq!(short(&fake.next_uris()), ["a3", "a4", "a5", "a6", "a7", "a8"], "{name}");
        let want = if name.starts_with("page") { None } else { Some(QUEUE_LOST) };
        assert_eq!(player.state().error.as_deref(), want, "{name}");
        player.shutdown(WAIT);
    }
    // The queue didn't move meanwhile: the rows still mean what they
    // showed, and the edit goes through
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(8));
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let k = Knobs::new(&fake);
    let connect = k.connect();
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.upcoming.len() == 7);
    k.dealer_down.store(true, Ordering::SeqCst);
    fake.drop_channels();
    c2.wait_for(WAIT, |s| !s.online).unwrap();
    wait_state(&player, |s| s.offline);
    player.send(Command::RemoveQueuedMany(vec![1]));
    std::thread::sleep(Duration::from_millis(100));
    k.dealer_down.store(false, Ordering::SeqCst);
    c2.wait_for(Duration::from_secs(5), |s| s.online).unwrap();
    wait_commands(&fake, 1);
    let until = Instant::now() + WAIT;
    while short(&fake.next_uris()) != ["a2", "a4", "a5", "a6", "a7", "a8"] {
        assert!(Instant::now() < until, "{:?}", fake.next_uris());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(player.state().error, None);
    player.shutdown(WAIT);
}

/// Undo applies only to "next" exactly as the edit left it. Remove a2,
/// let the album move on, queue a song from the phone, and come back to
/// a1 (the album again, so the same uid): ⌘Z isn't offered, and pressed
/// anyway it sends nothing (it would restore an old queue and lose q1).
/// The tester's probe `h3_undo_after_coming_back_to_the_same_song`.
#[test]
fn undo_never_restores_a_queue_that_changed_since() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(8));
    fake.play_on(SOLOIST_ID, "spotify:album:a", 0, 0, true);
    let player = start(Knobs::new(&fake).connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.upcoming.len() == 7);
    player.send(Command::RemoveQueuedMany(vec![0]));
    wait_state(&player, |s| s.can_undo && s.upcoming.len() == 6);
    std::thread::sleep(Duration::from_millis(500));
    assert!(player.state().can_undo, "right after: yes");
    fake.play_on(SOLOIST_ID, "spotify:album:a", 3, 0, true);
    let s = wait_state(&player, |s| s.upcoming.len() == 4);
    assert!(!s.can_undo);
    fake.queue_from_outside("spotify:track:q1");
    fake.play_on(SOLOIST_ID, "spotify:album:a", 0, 0, true);
    wait_state(&player, |s| s.track.as_ref().is_some_and(|t| t.uri.ends_with(":a1")));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!player.state().can_undo, "back on a1: not offered");
    let n = fake.commands().len();
    let next = fake.next_uris();
    player.send(Command::Undo);
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(&fake.commands()[n..], &[], "nothing sent");
    assert_eq!(fake.next_uris(), next, "q1 stays");
    player.shutdown(WAIT);

    // A song queued from the phone right after the edit, same song: the
    // same, since undoing would take it out too
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(8));
    fake.play_on(SOLOIST_ID, "spotify:album:a", 0, 0, true);
    let player = start(Knobs::new(&fake).connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.upcoming.len() == 7);
    player.send(Command::RemoveQueuedMany(vec![0]));
    wait_state(&player, |s| s.can_undo && s.upcoming.len() == 6);
    std::thread::sleep(Duration::from_millis(300));
    fake.queue_from_outside("spotify:track:q1");
    wait_state(&player, |s| !s.can_undo && s.upcoming.len() == 7);
    player.shutdown(WAIT);
}

/// add_to_queue whose answer is lost though it landed: once Spotify's
/// queue shows the song, no "didn't take" error. One that didn't land
/// does say so (after the wait to see it). The tester's probe
/// `m6_add_to_queue_answer_lost`.
#[test]
fn a_lost_answer_to_an_add_that_landed_is_not_an_error() {
    for (mode, landed) in [(1usize, true), (2, false)] {
        let fake = FakeSpotify::new();
        fake.add_context("spotify:album:a", album(8));
        fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
        let k = Knobs::new(&fake);
        k.add_mode.store(mode, Ordering::SeqCst);
        let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
        wait_state(&player, |s| s.upcoming.len() == 7);
        player.send(Command::AddToQueue(vec![song("spotify:track:z1")]));
        let mut errors = vec![];
        let t = Instant::now();
        while t.elapsed() < OPTIMISTIC + Duration::from_millis(1500) {
            let e = player.state().error;
            if errors.last() != Some(&e) {
                errors.push(e);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let z1 = short(&fake.next_uris()).iter().filter(|u| *u == "z1").count();
        if landed {
            assert_eq!(z1, 1);
            assert_eq!(errors, [None], "never said it failed");
            assert_eq!(panel(&player.state())[0], "z1");
        } else {
            assert_eq!(z1, 0);
            assert!(errors.last().unwrap().as_deref().is_some_and(|e| e.contains("didn't take the add to queue")), "{errors:?}");
        }
        player.shutdown(WAIT);
    }
}

/// A queue edit counts as settled once Spotify's queue shows it: the
/// "queued" note waits for that, and an edit that waited and was dropped
/// settles with an error
#[test]
fn queue_edits_settle_once_spotify_shows_them() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(8));
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let k = Knobs::new(&fake);
    let connect = k.connect();
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    let s = wait_state(&player, |s| s.upcoming.len() == 7);
    assert!(s.answers_queue);
    assert_eq!(s.queue_settled, 0);
    k.push_delay_ms.store(400, Ordering::SeqCst);
    player.send(Command::AddToQueue(vec![song("spotify:track:z1")]));
    std::thread::sleep(Duration::from_millis(150));
    let s = player.state();
    assert_eq!((s.queue_settled, panel(&s).contains(&"z1".to_string())), (0, true), "shown, not settled yet");
    wait_state(&player, |s| s.queue_settled == 1);
    assert!(short(&fake.next_uris()).contains(&"z1".to_string()));
    // Offline: it waits, then is dropped with an error and settles
    k.push_delay_ms.store(0, Ordering::SeqCst);
    k.dealer_down.store(true, Ordering::SeqCst);
    fake.drop_channels();
    c2.wait_for(WAIT, |s| !s.online).unwrap();
    player.send(Command::PlayNext(vec![song("spotify:track:z2")]));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(player.state().queue_settled, 1);
    let s = wait_state(&player, |s| s.queue_settled == 2);
    assert!(s.error.as_deref().is_some_and(|e| e.starts_with(QUEUE_LOST)), "{:?}", s.error);
    player.shutdown(WAIT);
}

/// Wi-Fi drops under a channel that looks open (librespot's dealer
/// reconnects by itself and says nothing). Idle, nothing is sent: no
/// registration again, whatever the quiet. The next play or queue edit
/// after a quiet spell asks Spotify Connect first, gets no answer, and
/// shows offline, so the edit gets the waiting and the error, not a
/// guess. Back, a check with backoff gets the cluster as it is now. The
/// tester's finding 9 of round two, and 7 of round four (idle PUTs).
#[test]
fn a_channel_gone_silent_is_found_out_by_the_next_edit() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(8));
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let k = Knobs::new(&fake);
    let connect = k.connect();
    connect.set_timing(fast(Duration::from_millis(300)));
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.playing && s.upcoming.len() == 7);
    let registered = k.puts();
    k.silent.store(true, Ordering::SeqCst);
    k.http_down.store(true, Ordering::SeqCst);
    // Idle for ten quiet spells: nothing goes out, nothing changes
    std::thread::sleep(Duration::from_millis(3000));
    assert_eq!(k.puts(), registered, "no registration while idle");
    assert!(c2.snapshot().online);
    let t = Instant::now();
    player.send(Command::PlayNext(vec![song("spotify:track:z1")]));
    let s = wait_state(&player, |s| s.offline);
    assert!(t.elapsed() < Duration::from_millis(1500), "{:?}", t.elapsed());
    assert!(!s.playing && s.device.is_none());
    let s = wait_state(&player, |s| s.error.is_some());
    assert_eq!(s.error.as_deref(), Some("Couldn't change the queue: not connected to Spotify Connect"));
    assert!(fake.commands().is_empty(), "{:?}", fake.commands());
    // Meanwhile the phone moved on; back, Markify shows where it is now
    fake.play_on(PHONE_ID, "spotify:album:a", 3, 0, true);
    k.silent.store(false, Ordering::SeqCst);
    k.http_down.store(false, Ordering::SeqCst);
    let s = wait_state(&player, |s| !s.offline && s.track.as_ref().is_some_and(|t| t.uri.ends_with(":a4")));
    assert!(s.playing);
    assert!(fake.commands().is_empty(), "{:?}", fake.commands());
    player.shutdown(WAIT);
}

/// Short timings for tests: `quiet`, a 1 s timeout, retries from 200 ms
/// doubling to 1.6 s
fn fast(quiet: Duration) -> super::super::Timing {
    super::super::Timing { quiet, timeout: Duration::from_secs(1), retry: Duration::from_millis(200), retry_max: Duration::from_millis(1600) }
}

/// A command that fails while the channel looks fine: Markify checks at
/// once rather than after the quiet spell
#[test]
fn a_failed_command_checks_the_channel_at_once() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(8));
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let k = Knobs::new(&fake);
    let connect = k.connect();
    connect.check_after(Duration::from_secs(60));
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.playing);
    k.silent.store(true, Ordering::SeqCst);
    k.http_down.store(true, Ordering::SeqCst);
    let t = Instant::now();
    player.send(Command::Next);
    wait_state(&player, |s| s.offline);
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    player.shutdown(WAIT);
}

// ---- Round four (2026-12-06, a6759a1), from the tester's probe5 ---------

fn wait_until(what: &str, f: impl Fn() -> bool) {
    let until = Instant::now() + WAIT;
    while !f() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The phone plays the album; Markify registered and current
fn on_the_phone(playing: bool) -> (FakeSpotify, Knobs) {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(8));
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, playing);
    let k = Knobs::new(&fake);
    (fake, k)
}

/// Soloist never said its id (a ready line in a shape Markify doesn't
/// know): a play fails visibly, with the same words as when its id isn't
/// in the cluster, and nothing is sent. Probe5 `p1_no_id_fails_visibly`.
#[test]
fn no_id_from_soloist_says_this_macs_speaker_isnt_found() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.remove_device(SOLOIST_ID);
    fake.add_device(UUID, crate::soloist::DEVICE_NAME);
    fake.add_device(OTHER_MAC, crate::soloist::DEVICE_NAME);
    let speaker = FakeSpeaker::new(SpeakerState { device_id: None, volume: 0.5, active: None, holds: None, problem: None, signed_out: false, starting: false });
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    wait_state(&player, |s| !s.unknown && s.devices.len() >= 3);
    for c in [play_album(0), Command::Resume { otherwise: Some(Box::new(play_album(1))) }] {
        player.send(c);
        std::thread::sleep(Duration::from_millis(50));
        let s = wait_state_for(&player, REVIVING, |s| s.error.is_some() && !s.loading);
        assert_eq!(s.error.as_deref(), Some("Can't find this Mac's speaker in Spotify Connect, so nothing played"));
        assert!(fake.commands().is_empty(), "{:?}", fake.commands());
    }
    player.shutdown(WAIT);
}

/// Offline, the owner plays row 1, moves row 0, or presses a page's play;
/// the queue doesn't move meanwhile. Back, each goes through as pressed.
/// Probe5 `p3_waiting_row_commands_unchanged_go_through` (the moved cases
/// are `waiting_row_commands_never_land_on_a_moved_queue`).
#[test]
fn waiting_commands_on_an_unchanged_queue_go_through() {
    type Mk = fn() -> Command;
    let cases: [(&str, Mk, &str, &[&str], bool); 4] = [
        ("play row 1", || Command::PlayQueued(1), "skip_next", &["a4", "a5", "a6", "a7", "a8"], false),
        ("move row 0 to 3", || Command::MoveQueued { from: 0, to: 3 }, "set_queue", &["a3", "a4", "a5", "a2", "a6", "a7", "a8"], false),
        ("page play (Toggle)", || Command::Toggle, "resume", &["a2", "a3", "a4", "a5", "a6", "a7", "a8"], true),
        ("page play (Resume)", || Command::Resume { otherwise: None }, "resume", &["a2", "a3", "a4", "a5", "a6", "a7", "a8"], true),
    ];
    for (name, cmd, endpoint, next, playing) in cases {
        let (fake, k) = on_the_phone(false);
        let connect = k.connect();
        let c2 = connect.clone();
        let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
        wait_state(&player, |s| s.upcoming.len() == 7);
        k.dealer_down.store(true, Ordering::SeqCst);
        fake.drop_channels();
        c2.wait_for(WAIT, |s| !s.online).unwrap();
        wait_state(&player, |s| s.offline);
        player.send(cmd());
        std::thread::sleep(Duration::from_millis(100));
        k.dealer_down.store(false, Ordering::SeqCst);
        c2.wait_for(Duration::from_secs(5), |s| s.online).unwrap();
        let sent = wait_commands(&fake, 1);
        assert_eq!(sent.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), [endpoint], "{name}");
        wait_until(name, || short(&fake.next_uris()) == next && fake.is_playing() == playing);
        assert_eq!(player.state().error, None, "{name}");
        player.shutdown(WAIT);
    }
}

/// Back-to-back queue edits that each check first (a quiet spell of 0):
/// none is lost or doubled, whether the push answering each lags or not.
/// Probe5 `p3_identical_refresh_keeps_edits`.
#[test]
fn edits_that_check_first_are_neither_lost_nor_doubled() {
    for lag in [0usize, 400] {
        let (fake, k) = on_the_phone(true);
        let connect = k.connect();
        connect.set_timing(fast(Duration::ZERO));
        let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
        wait_state(&player, |s| s.upcoming.len() == 7);
        k.push_delay_ms.store(lag, Ordering::SeqCst);
        let before = k.puts();
        player.send(Command::RemoveQueuedMany(vec![0]));
        std::thread::sleep(Duration::from_millis(30));
        player.send(Command::RemoveQueuedMany(vec![1]));
        std::thread::sleep(Duration::from_millis(30));
        player.send(Command::PlayNext(vec![song("spotify:track:z1")]));
        let s = wait_state(&player, |s| s.queue_settled == 3);
        let want = ["z1", "a3", "a5", "a6", "a7", "a8"];
        wait_until("Spotify's queue", || short(&fake.next_uris()) == want);
        assert_eq!(panel(&s), want, "lag {lag}");
        assert_eq!(s.error, None, "lag {lag}");
        assert!(k.puts() > before, "they checked first");
        assert!(fake.commands().iter().all(|c| c.0 == "set_queue"), "{:?}", fake.commands());
        player.shutdown(WAIT);
    }
}

/// Right as Spotify Connect comes back, the bar shows pause (the phone
/// plays) and the owner presses it: it pauses, never resumes. And while
/// a check before it is out, a toggle stays a toggle. Probe5
/// `p4_toggle_behind_a_waiting_command`.
#[test]
fn a_toggle_behind_a_waiting_command_or_a_check_pauses() {
    let (fake, k) = on_the_phone(true);
    let connect = k.connect();
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.playing);
    k.dealer_down.store(true, Ordering::SeqCst);
    fake.drop_channels();
    c2.wait_for(WAIT, |s| !s.online).unwrap();
    player.send(Command::PlayNext(vec![song("spotify:track:z1")]));
    k.dealer_down.store(false, Ordering::SeqCst);
    c2.wait_for(Duration::from_secs(5), |s| s.online).unwrap();
    player.send(Command::Toggle);
    wait_until("paused", || !fake.is_playing());
    std::thread::sleep(Duration::from_millis(300));
    assert!(!fake.is_playing());
    assert!(!fake.commands().iter().any(|c| c.0 == "resume"), "{:?}", fake.commands());
    player.shutdown(WAIT);
    // A check is out (slow) when the toggle comes
    let (fake, k) = on_the_phone(true);
    let connect = k.connect();
    connect.set_timing(fast(Duration::ZERO));
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.playing);
    k.slow_register_ms.store(300, Ordering::SeqCst);
    player.send(Command::Toggle);
    wait_until("paused", || !fake.is_playing());
    assert_eq!(fake.commands().iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["pause"]);
    player.shutdown(WAIT);
}

/// Undo in every ordinary case: remove, play next, add, move; with songs
/// queued from the phone beforehand or not; on a player that keeps queued
/// songs' uids and on one that numbers them afresh on every set_queue
/// (librespot). Probe5 `p5_undo_normal_cases`.
#[test]
fn undo_works_when_the_player_renumbers_queued_songs() {
    type Mk = fn() -> Command;
    let cases: [(&str, Mk); 4] = [
        ("remove row 0", || Command::RemoveQueuedMany(vec![0])),
        ("play next z1", || Command::PlayNext(vec![song("spotify:track:z1")])),
        ("add to queue z1", || Command::AddToQueue(vec![song("spotify:track:z1")])),
        ("move 0->3", || Command::MoveQueued { from: 0, to: 3 }),
    ];
    for renumber in [false, true] {
        for (name, edit) in cases {
            for prequeued in [false, true] {
                let what = format!("{name}, renumber {renumber}, queued before {prequeued}");
                let fake = FakeSpotify::new();
                fake.add_context("spotify:album:a", album(8));
                fake.play_on(SOLOIST_ID, "spotify:album:a", 0, 0, true);
                if prequeued {
                    fake.queue_from_outside("spotify:track:p1");
                    fake.queue_from_outside("spotify:track:p2");
                }
                let k = Knobs::new(&fake);
                k.renumber.store(renumber, Ordering::SeqCst);
                let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
                let n0 = if prequeued { 9 } else { 7 };
                wait_state(&player, |s| s.upcoming.len() == n0);
                let before = short(&fake.next_uris());
                player.send(edit());
                wait_until(&what, || short(&fake.next_uris()) != before);
                let s = wait_state(&player, |s| s.queue_settled == 1);
                assert!(s.can_undo, "{what}: Undo offered");
                player.send(Command::Undo);
                wait_until(&what, || short(&fake.next_uris()) == before);
                std::thread::sleep(Duration::from_millis(300));
                assert_eq!(short(&fake.next_uris()), before, "{what}");
                assert_eq!(player.state().error, None, "{what}");
                player.shutdown(WAIT);
            }
        }
    }
}

/// A queue note settles once Spotify shows the edit, however late the
/// push; offline, it settles only together with the error. Probe5
/// `p6_queue_settled_timing`.
#[test]
fn queue_notes_settle_with_spotify_or_with_the_error() {
    for lag in [0usize, 150, 400] {
        let (_fake, k) = on_the_phone(true);
        let player = start(k.connect(), Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
        wait_state(&player, |s| s.upcoming.len() == 7);
        k.push_delay_ms.store(lag, Ordering::SeqCst);
        for c in [Command::PlayNext(vec![song("spotify:track:z1")]), Command::AddToQueue(vec![song("spotify:track:z2")])] {
            let base = player.state().queue_settled;
            let t = Instant::now();
            player.send(c);
            let s = wait_state(&player, |s| s.queue_settled > base);
            assert!(t.elapsed() >= Duration::from_millis(lag as u64), "lag {lag}: settled after {:?}", t.elapsed());
            assert_eq!(s.error, None);
        }
        player.shutdown(WAIT);
    }
    let (fake, k) = on_the_phone(true);
    let connect = k.connect();
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.upcoming.len() == 7);
    k.dealer_down.store(true, Ordering::SeqCst);
    fake.drop_channels();
    c2.wait_for(WAIT, |s| !s.online).unwrap();
    let base = player.state().queue_settled;
    player.send(Command::PlayNext(vec![song("spotify:track:z1")]));
    let until = Instant::now() + WAIT;
    loop {
        let s = player.state();
        let settled = s.queue_settled > base;
        assert_eq!(settled, s.error.is_some(), "settled only with the error ({:?})", s.error);
        if settled {
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    player.shutdown(WAIT);
}

/// Idle, Markify sends nothing: one registration at the start, none
/// after, however short the quiet spell (it used to PUT NEW_DEVICE every
/// 30 s: 2,880 a day). Probe5 `p9_idle_put_rate`.
#[test]
fn idle_registers_once_and_sends_nothing_after() {
    let (fake, k) = on_the_phone(false);
    let connect = k.connect();
    connect.set_timing(fast(Duration::from_millis(200)));
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| !s.unknown);
    std::thread::sleep(Duration::from_millis(3000));
    assert_eq!(k.puts(), 1);
    assert!(c2.snapshot().online);
    let regs = fake.requests().iter().filter(|r| matches!(r, Request::Register { .. })).count();
    assert_eq!(regs, 1);
    player.shutdown(WAIT);
}

/// No answer: Markify checks again with backoff (5, 10, 20, 40, 60 s; here
/// scaled down), not every few seconds. A 429 is Spotify answering: not
/// offline, and nothing more is sent until its Retry-After is over.
/// Probe5 `p9_offline_retry_cadence_and_429`.
#[test]
fn no_answer_backs_off_and_a_429_is_an_answer() {
    let (_fake, k) = on_the_phone(true);
    let connect = k.connect();
    connect.set_timing(fast(Duration::ZERO));
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.playing);
    k.silent.store(true, Ordering::SeqCst);
    k.http_down.store(true, Ordering::SeqCst);
    let p0 = k.puts();
    player.send(Command::PlayNext(vec![song("spotify:track:z1")]));
    wait_state(&player, |s| s.offline);
    std::thread::sleep(Duration::from_millis(6500));
    let gaps: Vec<u128> = {
        let r = k.registers.lock().unwrap();
        r[p0..].windows(2).map(|w| (w[1].0 - w[0].0).as_millis()).collect()
    };
    // 200, 400, 800, 1600, 1600 ms
    let want = [200u128, 400, 800, 1600, 1600];
    assert!(gaps.len() >= 4 && gaps.len() <= 6, "{gaps:?}");
    for (g, w) in gaps.iter().zip(want) {
        assert!(*g >= w - 20 && *g < w + 400, "{gaps:?}");
    }
    player.shutdown(WAIT);
    // 429
    let (fake, k) = on_the_phone(true);
    let connect = k.connect();
    connect.set_timing(fast(Duration::ZERO));
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.playing && s.upcoming.len() == 7);
    k.rate_limited.store(true, Ordering::SeqCst);
    let p0 = k.puts();
    player.send(Command::PlayNext(vec![song("spotify:track:z1")]));
    wait_until("z1 queued", || short(&fake.next_uris()).first().map(String::as_str) == Some("z1"));
    player.send(Command::PlayNext(vec![song("spotify:track:z2")]));
    wait_until("z2 queued", || short(&fake.next_uris()).first().map(String::as_str) == Some("z2"));
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(k.puts() - p0, 1, "one check, then Retry-After");
    assert!(c2.snapshot().online);
    let s = player.state();
    assert!(!s.offline && s.error.is_none(), "{:?}", s.error);
    player.shutdown(WAIT);
}

/// A check that hangs (dead TCP: no HTTP timeout) never holds up the
/// push channel: the network back, the phone's new song shows at once,
/// and since pushes came through, Markify never shows offline. Quitting
/// while one hangs is quick and leaves nothing registered. Probe5
/// `p9_hanging_check`.
#[test]
fn a_hanging_check_never_holds_up_the_pushes() {
    let (fake, k) = on_the_phone(true);
    let connect = k.connect();
    connect.set_timing(fast(Duration::ZERO));
    let c2 = connect.clone();
    let me = c2.device_id().to_string();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.playing && s.upcoming.len() == 7);
    k.silent.store(true, Ordering::SeqCst);
    k.hang_ms.store(6000, Ordering::SeqCst);
    player.send(Command::PlayNext(vec![song("spotify:track:z1")]));
    wait_until("the check", || c2.snapshot().checking);
    std::thread::sleep(Duration::from_millis(200));
    // Network back while the check still hangs
    k.silent.store(false, Ordering::SeqCst);
    let t = Instant::now();
    fake.play_on(PHONE_ID, "spotify:album:a", 3, 0, true);
    wait_state(&player, |s| s.track.as_ref().is_some_and(|t| t.uri.ends_with(":a4")));
    assert!(t.elapsed() < Duration::from_millis(500), "the push waited for the check: {:?}", t.elapsed());
    assert!(c2.snapshot().checking, "the check still hangs");
    k.hang_ms.store(0, Ordering::SeqCst);
    // The check gives up after 1 s; pushes came through, so not offline,
    // and the edit then goes through
    let until = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < until {
        assert!(!player.state().offline);
        std::thread::sleep(Duration::from_millis(10));
    }
    wait_until("z1 queued", || short(&fake.next_uris()).first().map(String::as_str) == Some("z1"));
    // Quit while one hangs (it then fails)
    k.hang_ms.store(2000, Ordering::SeqCst);
    player.send(Command::PlayNext(vec![song("spotify:track:z2")]));
    wait_until("the check", || c2.snapshot().checking);
    let t = Instant::now();
    assert!(player.shutdown(Duration::from_secs(3)));
    assert!(t.elapsed() < Duration::from_millis(1500), "{:?}", t.elapsed());
    std::thread::sleep(Duration::from_millis(2200));
    assert!(!fake.cluster().device.contains_key(&me), "nothing left registered");
}

/// Spotify forgot the connection id (the dealer reconnected): the check is
/// refused with a 404, which is an answer, so not offline. The new id
/// arrives and Markify registers with it. Probe5 `p9_stale_connection_id`.
#[test]
fn a_refused_check_is_not_offline_and_a_new_connection_registers() {
    let (fake, k) = on_the_phone(true);
    let connect = k.connect();
    connect.set_timing(fast(Duration::ZERO));
    let c2 = connect.clone();
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.playing && s.upcoming.len() == 7);
    *k.valid_conn.lock().unwrap() = Some("fake-connection-NEW".into());
    player.send(Command::PlayNext(vec![song("spotify:track:z1")]));
    let until = Instant::now() + Duration::from_millis(800);
    while Instant::now() < until {
        assert!(!player.state().offline);
        std::thread::sleep(Duration::from_millis(10));
    }
    wait_until("z1 queued", || short(&fake.next_uris()).first().map(String::as_str) == Some("z1"));
    let p0 = k.puts();
    if let Some(tx) = k.inject.lock().unwrap().as_ref() {
        tx.send(Push::ConnectionId("fake-connection-NEW".into())).unwrap();
    }
    wait_until("registered with the new id", || k.registers.lock().unwrap()[p0..].iter().any(|r| r.1 == "fake-connection-NEW"));
    assert!(c2.wait_for(WAIT, |s| s.online && s.error.is_none()).is_some());
    assert!(!player.state().offline);
    player.shutdown(WAIT);
}

/// Offline after a check, a new dealer connection id is "back online":
/// Markify registers with it at once, without waiting for its backoff.
#[test]
fn a_new_connection_id_is_back_online() {
    let (fake, k) = on_the_phone(true);
    let connect = k.connect();
    connect.set_timing(super::super::Timing { retry: Duration::from_secs(60), retry_max: Duration::from_secs(60), ..fast(Duration::ZERO) });
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.playing && s.upcoming.len() == 7);
    k.silent.store(true, Ordering::SeqCst);
    k.http_down.store(true, Ordering::SeqCst);
    player.send(Command::PlayNext(vec![song("spotify:track:z1")]));
    wait_state(&player, |s| s.offline);
    fake.play_on(PHONE_ID, "spotify:album:a", 2, 0, true);
    k.silent.store(false, Ordering::SeqCst);
    k.http_down.store(false, Ordering::SeqCst);
    let t = Instant::now();
    if let Some(tx) = k.inject.lock().unwrap().as_ref() {
        tx.send(Push::ConnectionId("fake-connection-2b".into())).unwrap();
    }
    let s = wait_state(&player, |s| !s.offline && s.track.as_ref().is_some_and(|t| t.uri.ends_with(":a3")));
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(s.playing);
    player.shutdown(WAIT);
}

/// Quit while a check's registration is on its way: it lands before the
/// DELETE (which waits for it up to a second), or, slower than that, is
/// taken off again when it answers. Either way nothing is left
/// registered. Probe5 `p9_check_races_the_quit_delete` (10 of 10 before).
#[test]
fn a_check_on_its_way_at_quit_never_outlives_the_delete() {
    for slow in [300usize, 1500] {
        for run in 0..if slow < 1000 { 5 } else { 2 } {
            let (fake, k) = on_the_phone(true);
            let connect = k.connect();
            connect.set_timing(super::super::Timing { timeout: Duration::from_secs(3), ..fast(Duration::ZERO) });
            let c2 = connect.clone();
            let me = c2.device_id().to_string();
            let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
            wait_state(&player, |s| s.playing);
            k.slow_register_ms.store(slow, Ordering::SeqCst);
            let p0 = k.puts();
            player.send(Command::PlayNext(vec![song("spotify:track:z1")]));
            wait_until("the check", || k.puts() > p0);
            player.shutdown(Duration::from_secs(3));
            std::thread::sleep(Duration::from_millis(slow as u64 + 300));
            assert!(!fake.cluster().device.contains_key(&me), "slow {slow} run {run}: still registered");
            let last = fake.requests().iter().rev().find_map(|r| match r {
                Request::Register { .. } => Some("PUT"),
                Request::Unregister { .. } => Some("DELETE"),
                _ => None,
            });
            assert_eq!(last, Some("DELETE"), "slow {slow} run {run}");
        }
    }
}

// ---- Round five (2026-12-07, d965292), from the tester's probe6 ---------

fn now_playing(s: &PlayerState) -> String {
    s.track.as_ref().map(|t| short(std::slice::from_ref(&t.uri))[0].clone()).unwrap_or_default()
}

fn endpoints(fake: &FakeSpotify) -> Vec<String> {
    fake.commands().into_iter().map(|(e, _)| e).collect()
}

/// Space is decided when pressed, from what the bar shows: two presses
/// while a check is out pause and then play, as without a check, and a
/// third (a pause) takes back the play still waiting. Probe6
/// `p6_toggles_during_check`.
#[test]
fn toggles_during_a_check_mean_what_the_bar_showed() {
    type Case = (&'static str, usize, bool, &'static [&'static str]);
    let cases: [Case; 4] = [
        // presses, check out, phone playing after, commands
        ("x2 no check", 2, false, &["pause", "resume"]),
        ("x2 with a check", 2, true, &["pause", "resume"]),
        ("x3 no check", 3, false, &["pause", "resume", "pause"]),
        ("x3 with a check", 3, true, &["pause", "pause"]),
    ];
    for (name, presses, checking, want) in cases {
        let (fake, k) = on_the_phone(true);
        let connect = k.connect();
        connect.set_timing(fast(if checking { Duration::ZERO } else { Duration::from_secs(600) }));
        let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
        wait_state(&player, |s| s.playing && s.upcoming.len() == 7);
        k.slow_register_ms.store(400, Ordering::SeqCst);
        for _ in 0..presses {
            player.send(Command::Toggle);
            std::thread::sleep(Duration::from_millis(60));
        }
        let until = Instant::now() + WAIT;
        while endpoints(&fake).len() < want.len() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(endpoints(&fake), want, "{name}");
        assert_eq!(fake.is_playing(), presses % 2 == 0, "{name}");
        assert_eq!(player.state().error, None, "{name}");
        player.shutdown(WAIT);
    }
}

/// A check's answer stamped a day ahead (clock skew between Spotify's
/// servers) holds off older pushes only for a check's timeout; then
/// Markify follows the phone again. A new connection's registration is
/// taken at once. Probe6 `p6_cluster_timestamps`.
#[test]
fn a_future_check_answer_never_freezes_the_display() {
    let (fake, k) = on_the_phone(true);
    let connect = k.connect();
    connect.set_timing(fast(Duration::ZERO));
    let player = start(connect, Some(super::super::fake::speaker(SOLOIST_ID, 0.5)), || {});
    wait_state(&player, |s| s.playing && s.upcoming.len() == 7);
    let p0 = k.puts();
    fake.freeze_clock(fake.cluster().server_timestamp_ms + 86_400_000);
    player.send(Command::PlayNext(vec![song("spotify:track:z1")]));
    wait_until("the check", || k.puts() > p0);
    wait_until("z1", || short(&fake.next_uris()).first().map(String::as_str) == Some("z1"));
    fake.thaw_clock();
    // Past the check's timeout, a push older than its answer is taken
    std::thread::sleep(Duration::from_millis(1100));
    fake.play_on(PHONE_ID, "spotify:album:a", 6, 0, true);
    let t = Instant::now();
    wait_state(&player, |s| now_playing(s) == "a7");
    assert!(t.elapsed() < Duration::from_millis(300), "{:?}", t.elapsed());
    // Again, then a reconnect: its registration's answer shows at once
    let p0 = k.puts();
    fake.freeze_clock(fake.cluster().server_timestamp_ms + 86_400_000);
    player.send(Command::PlayNext(vec![song("spotify:track:z2")]));
    wait_until("the check", || k.puts() > p0);
    wait_until("z2", || short(&fake.next_uris()).first().map(String::as_str) == Some("z2"));
    fake.thaw_clock();
    let r0 = k.registers.lock().unwrap().len();
    fake.drop_channels();
    fake.play_on(PHONE_ID, "spotify:album:a", 7, 0, true);
    wait_until("registered again", || k.registers.lock().unwrap().len() > r0);
    let t = Instant::now();
    wait_state(&player, |s| now_playing(s) == "a8");
    assert!(t.elapsed() < Duration::from_millis(300), "{:?}", t.elapsed());
    player.shutdown(WAIT);
}

// ---- Soloist dropped out of Spotify Connect (owner's Mac, 2026-12-10) ----
//
// The Mac changed networks; Markify reconnected, Soloist kept running but
// never registered again and said nothing. A play said "Can't find this
// Mac's speaker in Spotify Connect, so nothing played" until Markify was
// relaunched.

/// Soloist was in the cluster, then dropped out: a play restarts it at
/// once, waits for it to register again, and plays there
#[test]
fn a_play_brings_back_a_soloist_that_dropped_out() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    speaker.comes_back_after(Duration::from_millis(800));
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    wait_state(&player, |s| !s.unknown && picker_ours(s) == [SOLOIST_ID]);
    fake.remove_device(SOLOIST_ID);
    wait_state(&player, |s| picker_ours(s).is_empty());
    std::thread::sleep(SETTLE + Duration::from_millis(200));
    assert_eq!(speaker.restarts(), 0, "nothing restarts it before STRAY unless a play needs it");
    let t = Instant::now();
    player.send(play_album(2));
    let sent = wait_commands(&fake, 1);
    assert_eq!(sent, [("play".to_string(), SOLOIST_ID.to_string())]);
    assert_eq!(speaker.restarts(), 1);
    assert!(t.elapsed() < Duration::from_secs(3), "restarted at once, not after the register wait: {:?}", t.elapsed());
    let s = wait_state(&player, |s| s.device.as_ref().is_some_and(|d| d.ours) && !s.loading);
    assert_eq!(s.error, None);
    player.shutdown(WAIT);
}

/// Right at launch Soloist isn't in the cluster for a moment: a play
/// waits for it to register and doesn't restart it
#[test]
fn a_play_at_launch_does_not_restart_a_soloist_still_registering() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.remove_device(SOLOIST_ID);
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    wait_state(&player, |s| !s.unknown);
    player.send(play_album(0));
    std::thread::sleep(Duration::from_millis(1000));
    fake.add_device(SOLOIST_ID, crate::soloist::DEVICE_NAME);
    assert_eq!(wait_commands(&fake, 1), [("play".to_string(), SOLOIST_ID.to_string())]);
    assert_eq!(speaker.restarts(), 0);
    player.shutdown(WAIT);
}

/// With nothing pressed, a Soloist out of the cluster for STRAY is
/// restarted, and comes back; nothing is played
#[test]
fn a_soloist_out_of_the_cluster_is_restarted_without_a_press() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    speaker.comes_back_after(Duration::from_millis(300));
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    wait_state(&player, |s| !s.unknown && picker_ours(s) == [SOLOIST_ID]);
    fake.remove_device(SOLOIST_ID);
    let gone = Instant::now();
    wait_state(&player, |s| picker_ours(s).is_empty());
    while speaker.restarts() == 0 && gone.elapsed() < STRAY + Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(speaker.restarts(), 1);
    assert!(gone.elapsed() >= STRAY, "{:?}", gone.elapsed());
    wait_state(&player, |s| picker_ours(s) == [SOLOIST_ID]);
    assert!(fake.commands().is_empty(), "{:?}", fake.commands());
    player.shutdown(WAIT);
}

/// Offline, Soloist isn't restarted: what's missing is Markify's own
/// connection, and Soloist's view isn't known
#[test]
fn offline_soloist_is_not_restarted() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    let k = Knobs::new(&fake);
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    let player = start(k.connect(), Some(speaker.make()), || {});
    wait_state(&player, |s| !s.unknown && picker_ours(s) == [SOLOIST_ID]);
    fake.remove_device(SOLOIST_ID);
    wait_state(&player, |s| picker_ours(s).is_empty());
    k.dealer_down.store(true, Ordering::SeqCst);
    fake.drop_channels();
    wait_state(&player, |s| s.offline);
    std::thread::sleep(SETTLE + Duration::from_secs(1));
    player.send(play_album(0));
    let s = wait_state(&player, |s| s.error.is_some() && !s.loading);
    assert_eq!(s.error.as_deref(), Some("Not connected to Spotify Connect, so nothing played"));
    assert_eq!(speaker.restarts(), 0);
    player.shutdown(WAIT);
}

/// The owner's case: Soloist dropped out a while ago and nothing came
/// through since, so the play first checks that Spotify Connect is there.
/// The check doesn't reset how long Soloist has been missing: the play
/// still restarts it at once.
#[test]
fn a_play_after_a_quiet_spell_restarts_soloist_at_once() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    speaker.comes_back_after(Duration::from_millis(500));
    let connect = Knobs::new(&fake).connect();
    connect.set_timing(fast(Duration::ZERO));
    let player = start(connect, Some(speaker.make()), || {});
    wait_state(&player, |s| !s.unknown && picker_ours(s) == [SOLOIST_ID]);
    fake.remove_device(SOLOIST_ID);
    wait_state(&player, |s| picker_ours(s).is_empty());
    std::thread::sleep(SETTLE + Duration::from_millis(200));
    let t = Instant::now();
    player.send(play_album(1));
    assert_eq!(wait_commands(&fake, 1), [("play".to_string(), SOLOIST_ID.to_string())]);
    assert_eq!(speaker.restarts(), 1);
    assert!(t.elapsed() < Duration::from_millis(2500), "restarted at once, not SETTLE after the check: {:?}", t.elapsed());
    player.shutdown(WAIT);
}

// ---- Soloist signed out (owner's Mac, 2026-12-15 to 22) ----
//
// The restart above came while the network was still down: Soloist's one
// login failed, and signed out counted as a problem only the owner could
// fix, so nothing restarted it again and nothing played for a week.

fn sign_out(speaker: &FakeSpeaker) {
    let mut s = speaker.state.lock().unwrap();
    s.problem = Some(crate::soloist::tracker::LOGIN_FAILED.into());
    s.signed_out = true;
}

/// A play restarts a signed-out Soloist at once, and plays there
#[test]
fn a_play_brings_back_a_signed_out_soloist() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.remove_device(SOLOIST_ID);
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    sign_out(&speaker);
    speaker.comes_back_after(Duration::from_millis(800));
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    wait_state(&player, |s| !s.unknown);
    std::thread::sleep(SETTLE + Duration::from_millis(200));
    assert_eq!(speaker.restarts(), 0);
    player.send(play_album(2));
    assert_eq!(wait_commands(&fake, 1), [("play".to_string(), SOLOIST_ID.to_string())]);
    assert_eq!(speaker.restarts(), 1);
    let s = wait_state(&player, |s| s.device.as_ref().is_some_and(|d| d.ours) && !s.loading);
    assert_eq!(s.error, None);
    player.shutdown(WAIT);
}

/// With nothing pressed it's restarted too. If it stays signed out, a play
/// says why instead of waiting for good.
#[test]
fn a_signed_out_soloist_is_restarted_without_a_press() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.remove_device(SOLOIST_ID);
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    sign_out(&speaker);
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    wait_state(&player, |s| !s.unknown);
    let t = Instant::now();
    while speaker.restarts() == 0 && t.elapsed() < STRAY + Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(speaker.restarts(), 1);
    player.send(play_album(0));
    let s = wait_state(&player, |s| s.error.is_some() && !s.loading);
    assert_eq!(s.error.as_deref(), Some(crate::soloist::tracker::LOGIN_FAILED));
    assert!(fake.commands().is_empty(), "{:?}", fake.commands());
    player.shutdown(WAIT);
}

/// Signing out: the player is told to stop and shut down, in one go. The
/// recovery above, due any moment, must not start Soloist again behind it,
/// and another device plays on.
#[test]
fn signing_out_leaves_soloist_stopped_and_other_devices_alone() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.remove_device(SOLOIST_ID);
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    wait_state(&player, |s| s.device.as_ref().is_some_and(|d| d.id == PHONE_ID));
    // Soloist's sign-in ends as the account's does
    sign_out(&speaker);
    player.send(Command::Stop);
    assert!(player.shutdown(WAIT), "stopped");
    std::thread::sleep(STRAY + Duration::from_secs(1));
    assert_eq!(speaker.restarts(), 0);
    assert!(fake.commands().is_empty(), "{:?}", fake.commands());
    assert!(fake.is_playing(), "the phone plays on");
    // Late commands go nowhere
    player.send(play_album(0));
    std::thread::sleep(Duration::from_millis(200));
    assert!(fake.commands().is_empty());
}

/// A problem a restart can't fix (expired, no key) still fails at once
#[test]
fn a_soloist_with_a_real_problem_is_not_restarted() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.remove_device(SOLOIST_ID);
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    speaker.state.lock().unwrap().problem = Some("expired".into());
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    wait_state(&player, |s| !s.unknown);
    std::thread::sleep(SETTLE + Duration::from_millis(200));
    player.send(play_album(0));
    let s = wait_state(&player, |s| s.error.is_some());
    assert_eq!(s.error.as_deref(), Some("expired"));
    assert_eq!(speaker.restarts(), 0);
    player.shutdown(WAIT);
}

/// Soloist takes a while to start (Markify's own cluster is current long
/// before): the time it spends starting doesn't count as missing, so a
/// play pressed once it's up waits for it to register instead of
/// restarting it
#[test]
fn a_soloist_still_starting_is_not_counted_missing() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.remove_device(SOLOIST_ID);
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    speaker.state.lock().unwrap().starting = true;
    let player = start(Knobs::new(&fake).connect(), Some(speaker.make()), || {});
    wait_state(&player, |s| !s.unknown);
    std::thread::sleep(SETTLE + Duration::from_millis(500));
    speaker.state.lock().unwrap().starting = false;
    player.send(play_album(0));
    std::thread::sleep(Duration::from_millis(800));
    fake.add_device(SOLOIST_ID, crate::soloist::DEVICE_NAME);
    assert_eq!(wait_commands(&fake, 1), [("play".to_string(), SOLOIST_ID.to_string())]);
    assert_eq!(speaker.restarts(), 0);
    player.shutdown(WAIT);
}
