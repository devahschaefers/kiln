//! Live tests against the owner's account: only with `MARKIFY_LIVE=1`.
//!
//! ```text
//! MARKIFY_LIVE=1 cargo test -p markify-core --test live -- --test-threads=1 --nocapture
//! ```
//!
//! Read-only and silent. Playback tests are few and short (they may show in
//! the owner's listening history) and use the null sink. The device tests
//! additionally need `MARKIFY_AUDIO=1` and only ever send digital silence
//! (software volume 0 *and* the sink's silence guard).

use markify_core::api::Live;
use markify_core::live_player::{self, LiveConfig, Output, SinkStats};
use markify_core::player::{BackendEvent, Command, Player};
use markify_core::{Source, Track};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// "In Rainbows", track 1 ("15 Step", 3:57): a stable catalog album
const ALBUM: &str = "spotify:album:5vkqYmiPBYLaalcmjujWxK";

fn live() -> Option<Live> {
    if std::env::var("MARKIFY_LIVE").as_deref() != Ok("1") {
        eprintln!("skipped: set MARKIFY_LIVE=1 to run live tests");
        return None;
    }
    Some(Live::connect().expect("log in with the cached credentials"))
}

fn audio() -> bool {
    std::env::var("MARKIFY_AUDIO").as_deref() == Ok("1")
}

#[test]
fn whoami_is_premium() {
    let Some(live) = live() else { return };
    let me = live.me().unwrap();
    assert!(!me.id.is_empty());
    assert_eq!(me.product.as_deref(), Some("premium"));
    assert!(live.session().is_premium());
    assert!(me.country.is_some());
    live.session().shutdown();
}

#[test]
fn library_counts() {
    let Some(live) = live() else { return };
    let liked = live.liked_songs().unwrap();
    assert!(!liked.is_empty(), "Liked Songs");
    assert!(liked.iter().all(|s| s.added_at > 0), "every liked song has added_at");
    assert!(liked.windows(2).all(|w| w[0].added_at >= w[1].added_at), "newest first");
    let albums = live.saved_albums().unwrap();
    let artists = live.followed_artists().unwrap();
    let playlists = live.playlists().unwrap();
    assert!(!playlists.is_empty());
    let first = live.playlist(&playlists[0].uri).unwrap();
    assert!(!first.tracks.is_empty() || first.track_count == 0);
    let recent = live.recently_played().unwrap();
    let mixes = live.made_for_you().unwrap();
    eprintln!(
        "liked {}, albums {}, artists {}, playlists {}, recent {}, made for you {}",
        liked.len(),
        albums.len(),
        artists.len(),
        playlists.len(),
        recent.len(),
        mixes.len()
    );
    assert!(!mixes.is_empty(), "made for you");
    let r = live.search("radiohead").unwrap();
    assert!(!r.tracks.is_empty() && !r.artists.is_empty());
    let album = live.album(ALBUM).unwrap();
    assert_eq!(album.tracks.len(), 10);
    live.session().shutdown();
}

/// The device opens and takes audio in real time: two seconds of digital
/// silence written straight to the real sink (no Spotify audio involved)
#[test]
fn device_takes_silence_in_real_time() {
    if !audio() || std::env::var("MARKIFY_LIVE").as_deref() != Ok("1") {
        eprintln!("skipped: needs MARKIFY_LIVE=1 and MARKIFY_AUDIO=1");
        return;
    }
    let stats = Arc::new(SinkStats::default());
    let mut sink = live_player::open_silent_device(stats.clone());
    assert!(stats.opened.load(Ordering::Relaxed), "device: {:?}", stats.open_error.lock().unwrap());
    let report = live_player::write_silence(&mut *sink, Duration::from_secs(2));
    eprintln!("{report:?}");
    assert_eq!(stats.peak(), 0.0);
    assert!((stats.audio_seconds() - 2.0).abs() < 0.01, "took {}", stats.audio_seconds());
    // The device buffers about half a second; the rest is real time
    assert!(report.wall >= Duration::from_millis(1300), "too fast for real time: {report:?}");
    assert!(report.wall <= Duration::from_millis(3500), "too slow: {report:?}");
}

struct Run {
    player: Player,
    stats: Arc<SinkStats>,
    events: Arc<Mutex<Vec<(Duration, BackendEvent)>>>,
    started: Instant,
}

fn start(live: &Live, output: Output, tracks: Vec<Track>) -> Run {
    let events = Arc::new(Mutex::new(Vec::new()));
    let started = Instant::now();
    let log = events.clone();
    let tap: live_player::EventTap = Arc::new(move |e: &BackendEvent| {
        log.lock().unwrap().push((started.elapsed(), e.clone()));
    });
    let config = LiveConfig {
        output,
        // Digital silence on a real device: volume 0 before the first
        // sample, and the guard zeroes whatever reaches the device
        volume: if output == Output::Device { 0.0 } else { 0.7 },
        force_silent: output == Output::Device,
        tap: Some(tap),
        ..Default::default()
    };
    let (player, stats) = live_player::start(live.session(), config, || {});
    player.send(Command::PlayContext { context_uri: Some(ALBUM.into()), tracks, index: 0 });
    Run { player, stats, events, started }
}

impl Run {
    fn wait(&self, what: &str, secs: u64, f: impl Fn(&[(Duration, BackendEvent)]) -> bool) {
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            if f(&self.events.lock().unwrap()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("timed out waiting for {what}; events: {:#?}", self.events.lock().unwrap());
    }

    fn count(&self, f: impl Fn(&BackendEvent) -> bool) -> usize {
        self.events.lock().unwrap().iter().filter(|(_, e)| f(e)).count()
    }

    fn finish(self) {
        self.player.send(Command::Stop);
        self.player.send(Command::Shutdown);
        std::thread::sleep(Duration::from_millis(300));
        eprintln!("{} events over {:.1}s", self.events.lock().unwrap().len(), self.started.elapsed().as_secs_f32());
    }
}

/// Plays at most ~10 s of one album (null sink by default; the real device
/// at volume 0 with MARKIFY_AUDIO=1): position advances in real time,
/// pause/resume, seek and next each produce their events. When Spotify
/// refuses this account the audio key (librespot#1649), the test checks
/// that the player says so at once instead of downloading and skipping.
#[test]
fn plays_pauses_seeks_and_skips() {
    let Some(live) = live() else { return };
    let tracks = live.album(ALBUM).unwrap().tracks;
    let first = tracks[0].uri.clone();
    let second = tracks[1].uri.clone();
    let output = if audio() { Output::Device } else { Output::Null };

    if !live_player::audio_key_granted(live.session(), &first).unwrap() {
        eprintln!("Spotify refuses this account's audio keys: checking the player fails fast and cleanly");
        let run = start(&live, output, tracks);
        run.wait("the key error", 10, |ev| {
            ev.iter().any(|(_, e)| matches!(e, BackendEvent::Error(m) if m == live_player::KEY_REFUSED))
        });
        std::thread::sleep(Duration::from_secs(2));
        let s = run.player.state();
        assert!(s.is_current(&first), "stays on the first track instead of skipping through the album");
        assert!(!s.playing, "not pretending to play");
        assert_eq!(run.count(|e| matches!(e, BackendEvent::Loading { .. })), 0, "nothing was downloaded");
        assert_eq!(run.stats.frames.load(Ordering::Relaxed), 0);
        run.finish();
        live.session().shutdown();
        return;
    }

    let run = start(&live, output, tracks);
    run.wait("playing", 15, |ev| {
        ev.iter().any(|(_, e)| matches!(e, BackendEvent::Playing { uri, .. } if *uri == first))
    });
    let t0 = Instant::now();
    let p0 = run.player.state().position_ms();
    std::thread::sleep(Duration::from_secs(2));
    let advanced = run.player.state().position_ms() - p0;
    assert!((1500..=2600).contains(&advanced), "position advanced {advanced} ms in 2 s");
    run.wait("a position report", 3, |ev| ev.iter().any(|(_, e)| matches!(e, BackendEvent::Position { .. })));

    run.player.send(Command::Pause);
    run.wait("paused", 3, |ev| ev.iter().any(|(_, e)| matches!(e, BackendEvent::Paused { .. })));
    let frames = run.stats.frames.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(800));
    assert!(run.stats.frames.load(Ordering::Relaxed) - frames < 44_100 / 2, "the sink stops taking audio when paused");

    let playing_before = run.count(|e| matches!(e, BackendEvent::Playing { .. }));
    run.player.send(Command::Play);
    run.wait("resumed", 3, |_| run.count(|e| matches!(e, BackendEvent::Playing { .. })) > playing_before);

    run.player.send(Command::Seek(60_000));
    run.wait("the seek", 5, |ev| {
        ev.iter().any(|(_, e)| matches!(e, BackendEvent::Position { position_ms, .. } | BackendEvent::Playing { position_ms, .. } if (59_000..63_000).contains(position_ms)))
    });

    run.player.send(Command::Next);
    run.wait("the next track", 10, |ev| {
        ev.iter().any(|(_, e)| matches!(e, BackendEvent::Playing { uri, .. } if *uri == second))
    });
    assert!(run.player.state().is_current(&second));

    // The sink took audio at real-time speed overall
    let (audio, running) = (run.stats.audio_seconds(), run.stats.running_seconds());
    eprintln!(
        "sink {:?}: {audio:.2}s of audio over {running:.2}s running; peak {}",
        *run.stats.kind.lock().unwrap(),
        run.stats.peak()
    );
    assert!(audio > 2.0 && audio < running + 1.0, "audio {audio} vs running {running}");
    if output == Output::Device {
        assert!(run.stats.opened.load(Ordering::Relaxed));
        assert_eq!(run.stats.peak(), 0.0, "software volume 0 made every sample silent before the guard");
    }
    assert!(t0.elapsed() < Duration::from_secs(15), "kept short");
    run.finish();
    live.session().shutdown();
}
