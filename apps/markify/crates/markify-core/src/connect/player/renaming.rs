//! Another name for this Mac's speaker: it takes one only as it starts, so
//! when is it started again?

use super::super::fake::{FakeSpeaker, FakeSpotify, Request, PHONE_ID, SOLOIST_ID, SPEAKER_NAME};
use super::super::link::{Channel, Link};
use super::super::tests::{album, resolver, song};
use super::super::{link, Options};
use super::rename_restart::{NOT_BACK, QUEUED_GONE, RESTARTING};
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

/// Soloist's id after a restart, if it isn't the one it had
const NEW_ID: &str = "5010157000000000000000000000000000000002";
const ALBUM: &str = "spotify:album:a";
/// Longer than the player takes to look again
const A_WHILE: Duration = Duration::from_millis(400);

/// Each case on its own thread: they mostly wait
fn side_by_side<C: Send>(cases: impl IntoIterator<Item = C>, check: impl Fn(C) + Sync) {
    std::thread::scope(|scope| {
        for case in cases {
            scope.spawn(|| check(case));
        }
    });
}

fn click(index: usize) -> Command {
    Command::PlayContext { context_uri: Some(ALBUM.into()), tracks: album(6).iter().map(|uri| song(uri)).collect(), index }
}

fn last_played(index: usize) -> Command {
    Command::PlayIn { context_uri: ALBUM.into(), track: Box::new(song(&album(6)[index])), liked_at: None }
}

impl Rig {
    /// The rename's restart has begun, and lasts until `comes_up_as`
    fn restarting(active: Option<(&str, bool)>) -> Rig {
        let rig = Rig::new(active);
        rig.begin_restart();
        rig
    }

    fn begin_restart(&self) {
        *self.speaker.comes_back.lock().unwrap() = None;
        assert!(self.restarts_for("Den", true));
        self.wait(|s| s.rename == Some(Rename::UnderWay(name("Den"))));
    }

    fn press(&self, command: Command) {
        self.player.send(command);
    }

    /// Plays and transfers Spotify was sent: what, and to which device
    fn sent(&self) -> Vec<(String, String)> {
        let requests = self.fake.requests().into_iter();
        requests
            .filter_map(|r| match r {
                Request::Command { to, body, .. } => Some((body["command"]["endpoint"].as_str().unwrap_or("").to_string(), to)),
                Request::Transfer { to, .. } => Some(("transfer".into(), to)),
                _ => None,
            })
            .collect()
    }

    fn comes_back(&self, id: &str) {
        self.speaker.comes_up_as(id);
        self.wait(|s| s.rename.is_none() && s.speaker_name == Some(name("Den")));
    }

    /// Back, but Spotify's device list doesn't have it
    fn up_but_unlisted(&self, id: &str) {
        let mut speaker = self.speaker.state.lock().unwrap();
        (speaker.name, speaker.next_name, speaker.stopping) = (name("Den"), None, false);
        (speaker.starting, speaker.signed_in, speaker.holds, speaker.device_id) = (false, true, Some(None), Some(id.into()));
    }

    fn sends_nothing(&self, why: &str) {
        std::thread::sleep(A_WHILE);
        assert_eq!(self.sent(), [], "{why}");
    }

    fn plays_on(&self, id: &str, song: usize) {
        let there = |s: &PlayerState| s.device.as_ref().is_some_and(|d| d.id == id) && self.fake.current().as_deref() == Some(album(6)[song].as_str());
        self.wait(|s| !s.loading && s.playing && there(s));
    }
}

/// Whatever starts a song here, whether Soloist keeps its id or not: it
/// shows at once, nothing goes out until Soloist is back, and then it goes
/// once, to the id Soloist says it has
#[test]
fn a_press_during_the_restart_goes_to_the_speaker_once_its_back() {
    let otherwise = || Command::Resume { otherwise: Some(Box::new(last_played(4))) };
    type Press<'a> = (&'a str, Option<(&'a str, bool)>, Command, usize);
    let presses = || -> Vec<Press> {
        vec![
            ("a song, nothing active", None, click(3), 3),
            ("a song, one paused here", Some((SOLOIST_ID, false)), click(3), 3),
            ("a song, one cut off here", Some((SOLOIST_ID, true)), click(3), 3),
            ("the last one played", None, last_played(4), 4),
            ("play, one paused here", Some((SOLOIST_ID, false)), Command::Play, 0),
            ("space, one paused here", Some((SOLOIST_ID, false)), Command::Toggle, 0),
            ("space, nothing active", None, otherwise(), 4),
            ("a queue row", Some((SOLOIST_ID, false)), Command::PlayQueued(1), 2),
        ]
    };
    let cases = [SOLOIST_ID, NEW_ID].into_iter().flat_map(|id| presses().into_iter().map(move |press| (id, press)));
    side_by_side(cases, |(id, (what, active, press, plays))| {
        let rig = Rig::restarting(active);
        rig.press(press);
        let shown = rig.wait(|s| s.loading);
        assert!(shown.playing, "{what}");
        assert_eq!(shown.item.map(|i| i.uri), Some(album(6)[plays].clone()), "{what}");
        rig.sends_nothing(what);
        if id == NEW_ID && active.is_none() {
            rig.fake.remove_device(SOLOIST_ID);
        }
        rig.comes_back(id);
        rig.plays_on(id, plays);
        std::thread::sleep(A_WHILE);
        assert_eq!(rig.sent(), [("play".to_string(), id.to_string())], "{what}");
    });
}

#[test]
fn songs_queued_with_nothing_playing_start_once_its_back() {
    let rig = Rig::restarting(None);
    rig.press(Command::Place { tracks: vec![song("spotify:track:a5"), song("spotify:track:a6")], front: false });
    rig.wait(|s| s.loading && s.upcoming.len() == 2);
    rig.sends_nothing("it's restarting");
    rig.comes_back(NEW_ID);
    rig.wait(|s| s.playing && !s.loading);
    assert_eq!(rig.sent(), [("play".to_string(), NEW_ID.to_string())]);
    assert_eq!(rig.fake.current().as_deref(), Some("spotify:track:a5"));
}

#[test]
fn a_move_to_this_mac_goes_to_the_speaker_once_its_back() {
    for id in [SOLOIST_ID, NEW_ID] {
        let rig = Rig::restarting(Some((PHONE_ID, true)));
        rig.press(Command::Transfer(SOLOIST_ID.into()));
        rig.wait(|s| s.loading);
        rig.sends_nothing("it's restarting");
        rig.comes_back(id);
        rig.plays_on(id, 0);
        assert_eq!(rig.sent(), [("transfer".to_string(), id.to_string())]);
    }
}

/// Spotify may still list the speaker under its old id, with its session
#[test]
fn nothing_goes_to_the_id_it_had() {
    let rig = Rig::restarting(Some((SOLOIST_ID, false)));
    rig.press(Command::Play);
    rig.comes_back(NEW_ID);
    rig.plays_on(NEW_ID, 0);
    assert!(rig.sent().iter().all(|(_, to)| to == NEW_ID), "{:?}", rig.sent());
}

/// The speaker is up, but Spotify Connect doesn't have it yet
#[test]
fn a_held_press_waits_until_spotify_lists_the_speaker() {
    let rig = Rig::restarting(None);
    rig.fake.remove_device(SOLOIST_ID);
    rig.press(click(3));
    rig.wait(|s| s.loading);
    rig.up_but_unlisted(NEW_ID);
    rig.sends_nothing("Spotify doesn't list it");
    rig.fake.add_device(NEW_ID, "Den");
    rig.wait(|s| s.playing && !s.loading);
    assert_eq!(rig.sent(), [("play".to_string(), NEW_ID.to_string())]);
}

/// Someone plays something, or it moves, after the press: that counts
#[test]
fn a_held_press_is_dropped_once_something_else_is_started() {
    type Change = fn(&Rig);
    type Case = (&'static str, Option<(&'static str, bool)>, Command, Change);
    let cases: [Case; 6] = [
        ("the phone starts a song", None, click(3), |r| r.fake.play_on(PHONE_ID, ALBUM, 1, 0, true)),
        ("the phone takes this Mac's over", Some((SOLOIST_ID, false)), Command::Play, |r| r.fake.play_on(PHONE_ID, ALBUM, 0, 0, true)),
        ("the phone moves to another song", Some((PHONE_ID, true)), Command::Transfer(SOLOIST_ID.into()), |r| r.fake.play_on(PHONE_ID, ALBUM, 1, 0, true)),
        ("the phone is paused", Some((PHONE_ID, true)), Command::Transfer(SOLOIST_ID.into()), |r| r.fake.play_on(PHONE_ID, ALBUM, 0, 0, false)),
        ("the phone stops", Some((PHONE_ID, true)), Command::Transfer(SOLOIST_ID.into()), |r| r.fake.stop_everything()),
        ("another song is loaded here from the phone", Some((SOLOIST_ID, false)), click(3), |r| r.fake.play_on(SOLOIST_ID, ALBUM, 5, 0, false)),
    ];
    let cases = cases.into_iter().flat_map(|case| [SOLOIST_ID, NEW_ID].map(|id| (id, case.clone())));
    side_by_side(cases, |(id, (what, active, press, change))| {
        let rig = Rig::restarting(active);
        rig.press(press);
        rig.wait(|s| s.loading);
        change(&rig);
        let shown = rig.wait(|s| !s.loading);
        assert_eq!(shown.error, None, "{what}");
        rig.comes_back(id);
        rig.sends_nothing(what);
    });
}

/// The phone starts a song on the new Soloist before Spotify shows it
#[test]
fn a_held_press_is_dropped_if_the_speaker_comes_back_with_a_song() {
    let rig = Rig::restarting(Some((SOLOIST_ID, false)));
    rig.press(click(3));
    rig.wait(|s| s.loading);
    {
        let mut speaker = rig.speaker.state.lock().unwrap();
        (speaker.name, speaker.next_name) = (name("Den"), None);
        (speaker.stopping, speaker.starting, speaker.signed_in) = (false, false, true);
        speaker.holds = Some(Some("spotify:track:a6".into()));
    }
    assert_eq!(rig.wait(|s| !s.loading).error, None, "not the time limit");
    rig.comes_back(SOLOIST_ID);
    rig.sends_nothing("the song there counts");
}

/// What the restart does to this Mac's own session isn't somebody's doing
#[test]
fn the_session_here_ending_drops_no_press() {
    for id in [SOLOIST_ID, NEW_ID] {
        let rig = Rig::restarting(Some((SOLOIST_ID, true)));
        rig.press(click(3));
        rig.wait(|s| s.loading);
        rig.fake.stop_everything();
        rig.fake.remove_device(SOLOIST_ID);
        rig.sends_nothing("it's restarting");
        assert!(rig.player.state().loading);
        rig.comes_back(id);
        rig.plays_on(id, 3);
    }
}

#[test]
fn the_latest_press_wins() {
    let to_this_mac = || Command::Transfer(SOLOIST_ID.into());
    let rig = Rig::restarting(None);
    rig.press(click(3));
    rig.press(click(5));
    rig.comes_back(NEW_ID);
    rig.plays_on(NEW_ID, 5);
    assert_eq!(rig.sent().len(), 1);

    let rig = Rig::restarting(Some((SOLOIST_ID, false)));
    rig.press(click(3));
    rig.press(to_this_mac());
    rig.comes_back(SOLOIST_ID);
    rig.wait(|s| !s.loading);
    std::thread::sleep(A_WHILE);
    assert_eq!(rig.sent(), [("transfer".to_string(), SOLOIST_ID.to_string())]);

    // A song clicked while the phone plays goes to the phone, at once
    let rig = Rig::restarting(Some((PHONE_ID, true)));
    rig.press(to_this_mac());
    rig.press(click(3));
    rig.plays_on(PHONE_ID, 3);
    rig.comes_back(SOLOIST_ID);
    std::thread::sleep(A_WHILE);
    assert_eq!(rig.sent(), [("play".to_string(), PHONE_ID.to_string())]);
}

/// A click that already waited for the speaker to be listed when the rename
/// began waits for the restart instead, and gives way to a later one
#[test]
fn a_press_from_before_the_restart_waits_too_and_gives_way() {
    for later in [None, Some(5)] {
        let rig = Rig::new(None);
        rig.fake.remove_device(SOLOIST_ID);
        rig.wait(|s| !s.devices.iter().any(|d| d.ours));
        rig.press(click(3));
        rig.wait(|s| s.loading);
        rig.begin_restart();
        if let Some(index) = later {
            rig.press(click(index));
        }
        rig.sends_nothing("it's restarting");
        rig.comes_back(NEW_ID);
        rig.plays_on(NEW_ID, later.unwrap_or(3));
        std::thread::sleep(A_WHILE);
        assert_eq!(rig.sent().len(), 1);
    }
}

/// Space or Pause takes the press back, and doesn't start the song from
/// before
#[test]
fn space_and_pause_take_a_held_press_back() {
    let sessions = [None, Some((SOLOIST_ID, false)), Some((SOLOIST_ID, true)), Some((PHONE_ID, false))];
    let cases = [Command::Toggle, Command::Pause].into_iter().flat_map(|cancel| sessions.map(|active| (cancel.clone(), active)));
    side_by_side(cases, |(cancel, active)| {
        let rig = Rig::restarting(active);
        let on_the_phone = active == Some((PHONE_ID, false));
        rig.press(if on_the_phone { Command::Transfer(SOLOIST_ID.into()) } else { click(3) });
        rig.wait(|s| s.loading);
        rig.press(cancel.clone());
        let shown = rig.wait(|s| !s.loading);
        assert!(!shown.playing, "{cancel:?} {active:?}");
        rig.comes_back(NEW_ID);
        rig.sends_nothing("taken back");
    });
    // Space again after that: play, as the bar shows
    let rig = Rig::restarting(Some((SOLOIST_ID, false)));
    for _ in 0..3 {
        rig.press(Command::Toggle);
    }
    rig.comes_back(SOLOIST_ID);
    rig.plays_on(SOLOIST_ID, 0);
}

#[test]
fn signing_out_quitting_or_another_device_drops_a_held_press() {
    let rig = Rig::restarting(None);
    rig.press(click(3));
    rig.wait(|s| s.loading);
    rig.press(Command::Stop);
    assert_eq!(rig.wait(|s| !s.loading).error, None, "not the time limit");
    rig.speaker.comes_up_as(SOLOIST_ID);
    rig.sends_nothing("signed out");

    let rig = Rig::restarting(None);
    rig.press(click(3));
    rig.wait(|s| s.loading);
    assert!(rig.player.shutdown(WAIT));
    rig.speaker.comes_up_as(SOLOIST_ID);
    rig.sends_nothing("quit");

    let rig = Rig::restarting(Some((SOLOIST_ID, false)));
    rig.press(click(3));
    rig.press(Command::Transfer(PHONE_ID.into()));
    let shown = rig.wait(|s| !s.loading && s.device.as_ref().is_some_and(|d| d.id == PHONE_ID));
    assert_eq!(shown.error, None, "not the time limit");
    rig.comes_back(SOLOIST_ID);
    std::thread::sleep(A_WHILE);
    assert_eq!(rig.sent(), [("transfer".to_string(), PHONE_ID.to_string())]);
}

/// One limit from the first press on, whatever the wait is for and however
/// often something is pressed; then it says so
#[test]
fn a_speaker_that_doesnt_come_back_in_time_is_an_error() {
    // Down for good, or up but never listed by Spotify
    for up in [false, true] {
        let rig = Rig::restarting(None);
        let since = Instant::now();
        rig.fake.remove_device(SOLOIST_ID);
        rig.press(click(3));
        rig.wait(|s| s.loading);
        std::thread::sleep(Duration::from_millis(1200));
        if up {
            rig.up_but_unlisted(NEW_ID);
        }
        rig.press(click(4));
        let shown = rig.wait(|s| s.error.is_some());
        assert!(since.elapsed() < Duration::from_millis(3300), "{:?}", since.elapsed());
        assert_eq!(shown.error.as_deref(), Some(NOT_BACK));
        assert!(!shown.loading && !shown.playing);
        rig.speaker.comes_up_as(NEW_ID);
        rig.sends_nothing("too late");
    }
}

/// Signed out once it's back: that's what it says, without the wait
#[test]
fn a_speaker_that_comes_back_with_a_problem_says_so() {
    let rig = Rig::restarting(None);
    rig.press(click(3));
    rig.wait(|s| s.loading);
    {
        let mut speaker = rig.speaker.state.lock().unwrap();
        (speaker.name, speaker.next_name) = (name("Den"), None);
        (speaker.stopping, speaker.starting) = (false, false);
        speaker.problem = Some("signed out".into());
    }
    let shown = rig.wait(|s| s.error.is_some());
    assert_eq!((shown.error.as_deref(), shown.loading), (Some("signed out"), false));
}

/// A Soloist that has just started holds no song or queue to do these to
#[test]
fn what_needs_a_loaded_speaker_says_that_it_changed_nothing() {
    let transport = [Command::Next, Command::Previous, Command::Seek(5), Command::Shuffle(true), Command::Repeat(Repeat::One), Command::Undo];
    let queue = [Command::ClearQueue, Command::PlayNext(vec![song("spotify:track:a6")])];
    // Spotify may drop the session here once its speaker is gone
    let cases = transport.iter().chain(&queue).map(|press| (press, false)).chain(transport.iter().map(|press| (press, true)));
    side_by_side(cases, |(press, session_gone)| {
        let rig = Rig::restarting(Some((SOLOIST_ID, false)));
        if session_gone {
            rig.fake.stop_everything();
            rig.wait(|s| s.item.is_none());
        }
        rig.press(press.clone());
        let shown = rig.wait(|s| s.error.is_some());
        assert_eq!(shown.error.as_deref(), Some(RESTARTING), "{press:?}");
        rig.comes_back(SOLOIST_ID);
        rig.sends_nothing("said so");
    });
    // On the phone they go through
    let rig = Rig::restarting(Some((PHONE_ID, true)));
    rig.press(Command::Next);
    rig.wait(|s| s.item.as_ref().is_some_and(|i| i.uri == "spotify:track:a2"));
    assert_eq!(rig.sent(), [("skip_next".to_string(), PHONE_ID.to_string())]);
}

/// Another name while it restarts: it starts again for that one, and the
/// press waits on
#[test]
fn renamed_twice_the_press_still_goes() {
    let rig = Rig::restarting(None);
    rig.press(click(3));
    rig.wait(|s| s.loading);
    assert!(rig.restarts_for("Attic", false), "nothing plays there to be cut off");
    rig.wait(|s| s.rename == Some(Rename::UnderWay(name("Attic"))) && s.loading);
    rig.speaker.comes_up_as(NEW_ID);
    rig.plays_on(NEW_ID, 3);
    assert_eq!(rig.player.state().speaker_name, Some(name("Attic")));
    assert_eq!(rig.sent().len(), 1);
}

/// The old Soloist takes a while to stop, and still says it's fine, when the
/// owner goes back to its name: the press waits for the one that replaces it
#[test]
fn a_press_never_goes_to_the_speaker_that_is_stopping() {
    let cases = [Some(None), Some(Some(album(6)[0].clone()))].into_iter().flat_map(|holds| [true, false].map(|replaced| (holds.clone(), replaced)));
    side_by_side(cases, |(holds, replaced)| {
        let rig = Rig::restarting(Some((SOLOIST_ID, false)));
        {
            let mut speaker = rig.speaker.state.lock().unwrap();
            (speaker.starting, speaker.signed_in) = (false, true);
            (speaker.device_id, speaker.holds) = (Some(SOLOIST_ID.into()), Some(holds.clone().flatten()));
        }
        rig.press(click(3));
        rig.wait(|s| s.loading);
        assert!(rig.restarts_for(SPEAKER_NAME, false));
        if replaced {
            rig.sends_nothing("the old one is stopping");
            assert!(rig.player.state().loading);
            rig.speaker.comes_up_as(SOLOIST_ID);
        } else {
            // Named back before anything stopped it: it's the one that stays
            rig.speaker.state.lock().unwrap().stopping = false;
        }
        rig.plays_on(SOLOIST_ID, 3);
        assert_eq!(rig.sent().len(), 1, "{holds:?}, replaced: {replaced}");
    });
}

/// A second rename can't cut off what the phone started on the speaker
/// meanwhile. What's on the one that is being stopped anyway doesn't count.
#[test]
fn a_song_on_the_renamed_speaker_isnt_cut_off_by_another_name() {
    let rig = Rig::restarting(None);
    rig.fake.set_unreachable(true);
    rig.wait(|s| s.unknown);
    rig.up_but_unlisted(NEW_ID);
    rig.speaker.state.lock().unwrap().playing = true;
    assert!(!rig.restarts_for("Attic", false));

    let rig = Rig::restarting(Some((SOLOIST_ID, true)));
    rig.speaker.state.lock().unwrap().playing = true;
    assert!(rig.restarts_for("Attic", false));
}

/// A song clicked before Spotify Connect dropped, another one while it was
/// away, then the rename
#[test]
fn a_later_click_that_waits_for_spotify_beats_an_older_one() {
    let rig = Rig::new(None);
    rig.fake.remove_device(SOLOIST_ID);
    rig.wait(|s| !s.devices.iter().any(|d| d.ours));
    rig.press(click(3));
    rig.wait(|s| s.loading);
    rig.fake.set_unreachable(true);
    rig.wait(|s| s.unknown);
    rig.press(click(5));
    rig.begin_restart();
    rig.fake.set_unreachable(false);
    rig.wait(|s| !s.unknown);
    rig.comes_back(NEW_ID);
    rig.plays_on(NEW_ID, 5);
    assert_eq!(rig.sent().len(), 1);
}

/// Clicked while Spotify Connect can't be asked: it replaces the press that
/// was held before
#[test]
fn a_click_while_out_of_touch_replaces_the_held_press() {
    let rig = Rig::restarting(None);
    rig.press(click(3));
    rig.wait(|s| s.loading);
    rig.fake.set_unreachable(true);
    rig.wait(|s| s.unknown);
    rig.press(click(5));
    rig.speaker.comes_up_as(NEW_ID);
    rig.wait(|s| s.speaker_name == Some(name("Den")));
    rig.fake.set_unreachable(false);
    rig.plays_on(NEW_ID, 5);
    std::thread::sleep(A_WHILE);
    assert_eq!(rig.sent().len(), 1, "{:?}", rig.sent());
}

/// It would go with the list the held song replaces
#[test]
fn a_song_queued_behind_a_held_one_is_refused() {
    let later = || vec![song("spotify:track:later")];
    let adds = [Command::AddToQueue(later()), Command::PlayNext(later()), Command::Place { tracks: later(), front: false }];
    let cases = adds.into_iter().flat_map(|add| [None, Some((SOLOIST_ID, false))].map(|active| (add.clone(), active)));
    side_by_side(cases, |(add, active)| {
        let rig = Rig::restarting(active);
        // Spotify may drop the session here once its speaker is gone
        rig.fake.stop_everything();
        rig.wait(|s| s.item.is_none());
        rig.press(click(3));
        rig.wait(|s| s.loading);
        rig.press(add.clone());
        let shown = rig.wait(|s| s.error.is_some());
        assert_eq!((shown.error.as_deref(), shown.queue_refused), (Some(RESTARTING), true), "{add:?}");
        assert!(shown.upcoming.is_empty() && shown.loading, "{add:?}");
        rig.comes_back(NEW_ID);
        rig.plays_on(NEW_ID, 3);
        // Taken again once there's a queue
        rig.press(add);
        rig.wait(|s| !s.queue_refused && s.upcoming.iter().any(|t| t.uri == "spotify:track:later"));
    });
}

/// The row plays, and the owner hears that what they queued after it won't
#[test]
fn a_held_queue_row_says_when_songs_queued_after_it_are_gone() {
    for (row, gone) in [(0, true), (1, false)] {
        let rig = Rig::new(Some((SOLOIST_ID, false)));
        rig.press(Command::AddToQueue(vec![song("spotify:track:a5"), song("spotify:track:a6")]));
        rig.wait(|s| s.manual == 2 && s.queue_settled == 1);
        rig.begin_restart();
        rig.press(Command::PlayQueued(row));
        let shown = rig.wait(|s| s.loading);
        assert_eq!(shown.error.as_deref(), gone.then_some(QUEUED_GONE), "row {row}");
        rig.comes_back(NEW_ID);
        rig.plays_on(NEW_ID, 4 + row);
    }
}

/// A new name doesn't give a press that waits already more time, but its
/// restart has its own
#[test]
fn more_renames_dont_make_a_press_wait_longer() {
    let rig = Rig::restarting(None);
    let since = Instant::now();
    rig.press(click(3));
    rig.wait(|s| s.loading);
    std::thread::sleep(Duration::from_millis(1500));
    rig.restarts_for("Attic", false);
    let shown = rig.wait(|s| s.error.is_some());
    assert!(since.elapsed() < Duration::from_millis(3300), "{:?}", since.elapsed());
    assert_eq!((shown.error.as_deref(), shown.loading), (Some(NOT_BACK), false));
    assert_eq!(shown.rename, Some(Rename::UnderWay(name("Attic"))));
    // Pressed again, it waits for that restart
    rig.press(click(4));
    rig.wait(|s| s.loading && s.error.is_none());
    rig.speaker.comes_up_as(NEW_ID);
    rig.plays_on(NEW_ID, 4);
}

/// Not a rename's restart (the speaker is starting, as when the app opens):
/// a click goes out as it always has
#[test]
fn any_other_restart_holds_nothing() {
    let rig = Rig::new(Some((SOLOIST_ID, false)));
    {
        let mut speaker = rig.speaker.state.lock().unwrap();
        (speaker.starting, speaker.signed_in) = (true, false);
    }
    rig.press(click(3));
    rig.plays_on(SOLOIST_ID, 3);
    assert_eq!(rig.sent(), [("play".to_string(), SOLOIST_ID.to_string())]);
    assert_eq!(rig.player.state().rename, None);
}

/// No key, or an expired build: no speaker to restart, and none is waited for
#[test]
fn a_speaker_that_isnt_running_takes_the_name_when_it_starts() {
    let rig = Rig::new(None);
    *rig.speaker.comes_back.lock().unwrap() = None;
    {
        let mut speaker = rig.speaker.state.lock().unwrap();
        (speaker.starting, speaker.problem) = (true, Some("expired".into()));
        speaker.next_name = Some(name("Den"));
    }
    rig.press(Command::RenameSpeaker { name: name("Den"), even_if_playing: true });
    rig.wait(|s| s.rename == Some(Rename::Waiting { name: name("Den"), restart_now: RestartNow::IsImpossible }));
    std::thread::sleep(A_WHILE);
    assert!(matches!(rig.player.state().rename, Some(Rename::Waiting { .. })));
}

/// A name that waits says so, and whether a song is what it waits for
#[test]
fn a_waiting_name_shows_until_the_speaker_has_it() {
    let rig = Rig::new(Some((SOLOIST_ID, true)));
    assert!(!rig.restarts_for("Den", false));
    rig.wait(|s| s.rename == Some(Rename::Waiting { name: name("Den"), restart_now: RestartNow::CutsOffASong }));
    rig.press(Command::Pause);
    rig.wait(|s| s.rename == Some(Rename::Waiting { name: name("Den"), restart_now: RestartNow::CutsNothingOff }));
    // Back to the name it has: nothing waits any more
    assert!(rig.restarts_for(SPEAKER_NAME, false));
    rig.wait(|s| s.rename.is_none());
    assert_eq!(rig.player.state().speaker_name, Some(name(SPEAKER_NAME)));
}

/// Nothing tells the player that a song isn't coming any more, or that the
/// speaker paused
#[test]
fn what_a_name_waits_for_is_kept_up_to_date() {
    let waits = |restart_now| Some(Rename::Waiting { name: name("Den"), restart_now });
    let rig = Rig::new(Some((PHONE_ID, true)));
    rig.slow.store(true, Ordering::SeqCst);
    rig.press(Command::Transfer(SOLOIST_ID.into()));
    assert!(!rig.restarts_for("Den", false));
    rig.wait(|s| s.rename == waits(RestartNow::CutsOffASong));
    rig.wait(|s| s.rename == waits(RestartNow::CutsNothingOff));

    let rig = Rig::new(Some((SOLOIST_ID, false)));
    rig.speaker.state.lock().unwrap().playing = true;
    assert!(!rig.restarts_for("Den", false));
    rig.wait(|s| s.rename == waits(RestartNow::CutsOffASong));
    rig.speaker.state.lock().unwrap().playing = false;
    rig.wait(|s| s.rename == waits(RestartNow::CutsNothingOff));
}
