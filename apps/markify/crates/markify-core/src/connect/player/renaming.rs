//! Another name for this Mac's speaker: it takes one only as it starts, so
//! when is it started again?

use super::super::fake::{FakeSpeaker, FakeSpotify, PHONE_ID, SOLOIST_ID, SPEAKER_NAME};
use super::super::link::{Channel, Link};
use super::super::tests::{album, resolver, song};
use super::super::{link, Options};
use super::*;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

const WAIT: Duration = Duration::from_secs(5);

/// Spotify, taking its time over plays and transfers while `slow`: they
/// are on their way, and nothing shows it yet
#[derive(Clone)]
struct SlowSpotify {
    fake: FakeSpotify,
    slow: Arc<AtomicBool>,
}

impl SlowSpotify {
    fn take_its_time(&self) {
        while self.slow.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Link for SlowSpotify {
    fn open(&self) -> anyhow::Result<Channel> {
        self.fake.open()
    }
    fn register(&self, connection_id: &str, device_id: &str, request: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.fake.register(connection_id, device_id, request)
    }
    fn command(&self, from: &str, to: &str, body: &Value) -> anyhow::Result<()> {
        self.take_its_time();
        self.fake.command(from, to, body)
    }
    fn transfer(&self, from: &str, to: &str, body: &Value) -> anyhow::Result<()> {
        self.take_its_time();
        self.fake.transfer(from, to, body)
    }
    fn set_volume(&self, from: &str, to: &str, volume: u16) -> anyhow::Result<()> {
        self.fake.set_volume(from, to, volume)
    }
    fn unregister(&self, device_id: &str) -> anyhow::Result<()> {
        self.fake.unregister(device_id)
    }
}

struct Rig {
    fake: FakeSpotify,
    slow: Arc<AtomicBool>,
    player: Player,
    speaker: FakeSpeaker,
}

impl Rig {
    /// `active`: the device with a song, and whether it plays or is paused
    fn new(active: Option<(&str, bool)>) -> Rig {
        let fake = FakeSpotify::new();
        fake.add_context("spotify:album:a", album(6));
        if let Some((device, playing)) = active {
            fake.play_on(device, "spotify:album:a", 0, 0, playing);
        }
        let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
        speaker.comes_back_after(Duration::ZERO);
        let spotify = SlowSpotify { fake: fake.clone(), slow: Arc::default() };
        let slow = spotify.slow.clone();
        let connect = Connect::start(Arc::new(spotify), Options { device_id: link::observer_id(), resolve: Some(resolver()) });
        let player = start(connect, Some(speaker.make()), || {});
        let rig = Rig { fake, slow, player, speaker };
        let shown = rig.wait(|s| s.speaker_name.is_some() && !s.unknown && s.device.as_ref().map(|d| (d.id.as_str(), s.playing)) == active);
        assert_eq!(shown.speaker_name, Some(name(SPEAKER_NAME)));
        rig
    }

    fn wait(&self, what: impl Fn(&PlayerState) -> bool) -> PlayerState {
        let until = Instant::now() + WAIT;
        loop {
            let s = self.player.state();
            if what(&s) {
                return s;
            }
            assert!(Instant::now() < until, "timed out: {s:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Send the rename, and return whether the speaker was to restart for it
    fn restarts_for(&self, new_name: &str, even_if_playing: bool) -> bool {
        self.player.send(Command::RenameSpeaker { name: name(new_name), even_if_playing });
        let until = Instant::now() + WAIT;
        loop {
            if let Some((given, restart_now)) = self.speaker.renames.lock().unwrap().pop() {
                assert_eq!(given.as_str(), new_name);
                return restart_now;
            }
            assert!(Instant::now() < until, "the speaker wasn't told");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.slow.store(false, Ordering::SeqCst);
        self.player.shutdown(WAIT);
    }
}

fn name(name: &str) -> SpeakerName {
    SpeakerName::new(name).unwrap()
}

#[test]
fn idle_paused_or_playing_elsewhere_it_restarts_at_once() {
    for active in [None, Some((SOLOIST_ID, false)), Some((PHONE_ID, true))] {
        let rig = Rig::new(active);
        assert!(rig.restarts_for("Den", false), "{active:?}");
        rig.wait(|s| s.speaker_name == Some(name("Den")) && s.devices.iter().any(|d| d.ours && d.name == "Den"));
        assert!(rig.fake.commands().is_empty(), "nothing is sent to Spotify for it: {:?}", rig.fake.commands());
    }
}

#[test]
fn a_song_playing_here_isnt_cut_off_unless_the_owner_says_so() {
    let rig = Rig::new(Some((SOLOIST_ID, true)));
    assert!(!rig.restarts_for("Den", false));
    let shown = rig.wait(|_| true);
    assert_eq!((shown.playing, shown.speaker_name), (true, Some(name(SPEAKER_NAME))), "still the old name");
    assert!(rig.restarts_for("Den", true));
}

/// The phone plays, and the owner picks this Mac. Until Spotify shows the
/// song here (or it's long overdue) a rename waits.
#[test]
fn a_song_on_its_way_from_another_device_isnt_cut_off() {
    let rig = Rig::new(Some((PHONE_ID, true)));
    rig.slow.store(true, Ordering::SeqCst);
    rig.player.send(Command::Transfer(SOLOIST_ID.into()));
    assert!(!rig.restarts_for("Den", false), "the transfer is on its way");
    rig.slow.store(false, Ordering::SeqCst);
    rig.wait(|s| s.here && s.playing);
    assert!(!rig.restarts_for("Den", false), "the song is here");
    rig.player.send(Command::Pause);
    rig.wait(|s| !s.playing);
    // Past the guess at the pause, by what Spotify shows
    while rig.fake.is_playing() {
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(200));
    assert!(rig.restarts_for("Den", false), "paused again: nothing is on its way any more");
}

/// Moved on to the phone, or never arriving: a rename doesn't wait
#[test]
fn a_song_that_isnt_coming_holds_no_rename_up() {
    let rig = Rig::new(Some((PHONE_ID, true)));
    rig.slow.store(true, Ordering::SeqCst);
    rig.player.send(Command::Transfer(SOLOIST_ID.into()));
    rig.player.send(Command::Transfer(PHONE_ID.into()));
    assert!(rig.restarts_for("Den", false), "it stays on the phone");
    rig.player.send(Command::Transfer(SOLOIST_ID.into()));
    assert!(!rig.restarts_for("Attic", false));
    std::thread::sleep(ARRIVES);
    assert!(rig.restarts_for("Attic", false), "long overdue");
}

/// A play sent here, and the song hasn't started when the bar's guess at it
/// ends
#[test]
fn a_song_slow_to_start_here_isnt_cut_off() {
    type Press = fn() -> Command;
    let presses: [(&str, Press); 2] = [
        ("a song", || Command::PlayContext { context_uri: Some("spotify:album:a".into()), tracks: album(6).iter().map(|uri| song(uri)).collect(), index: 2 }),
        ("play", || Command::Play),
    ];
    for (what, press) in presses {
        let rig = Rig::new(Some((SOLOIST_ID, false)));
        rig.speaker.state.lock().unwrap().holds = Some(Some("spotify:track:a1".into()));
        rig.slow.store(true, Ordering::SeqCst);
        rig.player.send(press());
        rig.wait(|s| s.playing);
        // Something else changes meanwhile: the guess gives way to it
        rig.fake.add_device("tv", "TV");
        rig.wait(|s| !s.playing);
        assert!(!rig.restarts_for("Den", false), "{what}");
    }
}

/// Soloist's id wasn't read, so Spotify's active device can't be matched to
/// it, but Soloist says the active device is itself
#[test]
fn a_song_here_isnt_cut_off_when_the_speakers_id_is_unknown() {
    for playing in [true, false] {
        let rig = Rig::new(Some((SOLOIST_ID, playing)));
        rig.speaker.state.lock().unwrap().device_id = None;
        assert_eq!(rig.restarts_for("Den", false), !playing, "playing: {playing}");
    }
}

/// What Spotify and the speaker each say, case by case
#[test]
fn may_play_here_when_it_cant_be_ruled_out() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    let shown = |on: Option<(&str, bool)>| {
        if let Some((device, playing)) = on {
            fake.play_on(device, "spotify:album:a", 0, 0, playing);
        }
        Snapshot {
            cluster: Some(Cluster::from_pb(&fake.cluster())),
            received: Instant::now(),
            online: true,
            offline_since: None,
            error: None,
            refused: None,
            tracks: Default::default(),
            version: 0,
            pushes: 1,
            checking: false,
        }
    };
    let up = |active| SpeakerState { device_id: Some(SOLOIST_ID.into()), active, ..Default::default() };
    let playing = |active| SpeakerState { playing: true, ..up(active) };
    let no_id = |active| SpeakerState { device_id: None, ..up(active) };
    let down = || SpeakerState { starting: true, ..Default::default() };

    let nothing = shown(None);
    assert!(!may_play_here(&nothing, &up(Some(false))));
    assert!(may_play_here(&nothing, &playing(Some(true))), "Spotify hasn't heard of it yet");

    let here = shown(Some((SOLOIST_ID, true)));
    assert!(may_play_here(&here, &up(Some(true))));
    assert!(may_play_here(&here, &up(None)));

    let paused = shown(Some((SOLOIST_ID, false)));
    assert!(!may_play_here(&paused, &up(Some(true))), "paused");
    assert!(!may_play_here(&paused, &no_id(Some(true))), "paused");
    assert!(may_play_here(&paused, &playing(Some(true))), "just resumed");

    let elsewhere = shown(Some((PHONE_ID, true)));
    assert!(!may_play_here(&elsewhere, &up(Some(false))));
    assert!(may_play_here(&elsewhere, &up(Some(true))), "they disagree");
    assert!(may_play_here(&elsewhere, &no_id(None)), "it might be this Mac");
    assert!(!may_play_here(&elsewhere, &down()), "nothing plays on a speaker that isn't up");

    // Out of Spotify Connect's reach, or it's being asked: what the
    // speaker itself says
    for (online, checking) in [(false, false), (true, true)] {
        let unknown = Snapshot { online, checking, ..paused.clone() };
        assert!(may_play_here(&unknown, &up(Some(true))));
        assert!(may_play_here(&unknown, &up(None)), "it hasn't said");
        assert!(!may_play_here(&unknown, &up(Some(false))));
        assert!(!may_play_here(&unknown, &down()));
    }
}
