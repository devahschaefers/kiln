//! Lists of Spotify's songs and files, against a pretend Spotify whose
//! songs really end and files that are really decoded, into no sound. What
//! sounded is taken from both ends, not from what the player says.

use super::super::output::Volume;
use super::*;
use crate::connect::fake::{FakeSpeaker, FakeSpotify, Request, PHONE_ID, SOLOIST_ID};
use crate::connect::tests::{song, start as connect_to};
use markify_local_files::player::StereoOutput;
use markify_local_files::silence::Silence;
use markify_local_files::synthetic::{write_mp3, Ears, SongTags};
use std::sync::atomic::{AtomicBool, Ordering};

mod renaming;

const WAIT: Duration = Duration::from_secs(12);
const MIX: &str = "spotify:playlist:mix";

/// Silence that says when it would be heard
struct Recorded {
    silence: Silence,
    heard_until: Arc<Mutex<Option<Instant>>>,
}

impl StereoOutput for Recorded {
    fn begin(&mut self, sample_rate: u32) -> anyhow::Result<()> {
        self.silence.begin(sample_rate)
    }
    fn write(&mut self, samples: &[f32]) -> anyhow::Result<()> {
        self.silence.write(samples)?;
        *self.heard_until.lock().unwrap() = Some(Instant::now() + self.silence.unheard());
        Ok(())
    }
    fn unheard(&self) -> Duration {
        self.silence.unheard()
    }
    fn discard(&mut self) {
        self.silence.discard();
        *self.heard_until.lock().unwrap() = None;
    }
}

impl Drop for Recorded {
    fn drop(&mut self) {
        *self.heard_until.lock().unwrap() = None;
    }
}

/// A Spotify playlist's songs, by its URI
type StoredPlaylists = Arc<Mutex<Vec<(String, Vec<Track>)>>>;

struct Rig {
    fake: FakeSpotify,
    player: Player,
    speaker: FakeSpeaker,
    volume: Volume,
    songs: LocalSongs,
    stored: StoredPlaylists,
    /// What sounded on this Mac, in order: song names' last parts
    sounded: Arc<Mutex<Vec<String>>>,
    overlapped: Arc<AtomicBool>,
    over: Arc<AtomicBool>,
    _folder: tempfile::TempDir,
}

/// The URI Spotify gives the file `n`
fn file_uri(n: &str) -> String {
    format!("spotify:local:Some+One:Tapes:File+{n}:2")
}

/// As a playlist's row comes from Spotify
fn file(n: &str) -> Track {
    Track { playable: false, name: format!("File {n}"), ..song(&file_uri(n)) }
}

fn spotify(n: &str) -> Track {
    Track { duration_ms: 1_500, ..song(&format!("spotify:track:{n}")) }
}

/// `"a 1 b"`: letters are Spotify's songs, digits files
fn list(names: &str) -> Vec<Track> {
    names.split(' ').map(|n| if n.starts_with(|c: char| c.is_ascii_digit()) { file(n) } else { spotify(n) }).collect()
}

fn name(uri: &str) -> String {
    let parts: Vec<&str> = uri.split(':').collect();
    if is_local(uri) { parts[4].replace("File+", "") } else { parts[2].to_string() }
}

impl Rig {
    fn new() -> Rig {
        Rig::with(FakeSpotify::new(), true)
    }

    fn with(fake: FakeSpotify, has_speaker: bool) -> Rig {
        let folder = tempfile::tempdir().unwrap();
        for n in ["1", "2", "3"] {
            write_mp3(&folder.path().join(format!("{n}.mp3")), Some(SongTags { artist: "Some One", album: "Tapes", title: &format!("File {n}") }), 2., 44_100, Ears::Stereo);
        }
        let songs = LocalSongs::new(folder.path().into(), None);
        songs.read();
        for n in ["a", "b", "c", "d", "x"] {
            fake.set_duration(&format!("spotify:track:{n}"), 1_500);
        }
        fake.play_through();
        let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
        let connect = connect_to(&fake);
        connect.wait_for(WAIT, |s| s.online).expect("online");
        let volume = Volume::new(0.5);
        let stored: StoredPlaylists = Arc::default();
        let heard_until: Arc<Mutex<Option<Instant>>> = Arc::default();
        let output: MakeOutput = {
            let heard_until = heard_until.clone();
            Arc::new(move || Box::new(Recorded { silence: Silence::default(), heard_until: heard_until.clone() }))
        };
        let songs_of: SongsOf = {
            let stored = stored.clone();
            Arc::new(move |uri| stored.lock().unwrap().iter().find(|(u, _)| u == uri).map(|(_, t)| t.clone()))
        };
        let local = LocalPlayback { songs: songs.clone(), output, volume: volume.clone(), songs_of };
        let player = start(connect, has_speaker.then(|| speaker.make()), local, || {});
        let (sounded, overlapped, over): (Arc<Mutex<Vec<String>>>, Arc<AtomicBool>, Arc<AtomicBool>) = Default::default();
        {
            let (fake, player, sounded, overlapped, over) = (fake.clone(), player.clone(), sounded.clone(), overlapped.clone(), over.clone());
            std::thread::spawn(move || {
                while !over.load(Ordering::SeqCst) {
                    let file_sounds = heard_until.lock().unwrap().is_some_and(|until| until > Instant::now());
                    let spotify_sounds = fake.active().is_some_and(|id| id != PHONE_ID) && fake.is_playing();
                    if file_sounds && spotify_sounds {
                        overlapped.store(true, Ordering::SeqCst);
                    }
                    let now = match (file_sounds, spotify_sounds) {
                        (true, _) => player.state().track.filter(|t| is_local(&t.uri)).map(|t| t.uri),
                        (_, true) => fake.current(),
                        _ => None,
                    };
                    if let Some(now) = now.map(|uri| name(&uri)) {
                        let mut sounded = sounded.lock().unwrap();
                        if sounded.last() != Some(&now) {
                            sounded.push(now);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(3));
                }
            });
        }
        Rig { fake, player, speaker, volume, songs, stored, sounded, overlapped, over, _folder: folder }
    }

    fn store(&self, uri: &str, tracks: Vec<Track>) {
        self.stored.lock().unwrap().push((uri.into(), tracks));
    }

    fn play(&self, names: &str, index: usize) {
        self.player.send(Command::PlayContext { context_uri: Some(MIX.into()), tracks: list(names), index });
    }

    fn wait(&self, what: impl Fn(&PlayerState) -> bool) -> PlayerState {
        let until = Instant::now() + WAIT;
        loop {
            let s = self.player.state();
            if what(&s) {
                return s;
            }
            assert!(
                Instant::now() < until,
                "timed out; {:?} playing {} loading {} at {} next {:?} error {:?}; sounded {:?}; sent {:?}",
                s.track.as_ref().map(|t| name(&t.uri)),
                s.playing,
                s.loading,
                s.position_ms(),
                names(&s),
                s.error,
                self.sounded(),
                self.fake.commands()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait until `n` plays (really: loaded and running)
    fn wait_playing(&self, n: &str) -> PlayerState {
        self.wait(|s| s.playing && !s.loading && s.track.as_ref().is_some_and(|t| name(&t.uri) == n))
    }

    fn sounded(&self) -> Vec<String> {
        self.sounded.lock().unwrap().clone()
    }

    /// What sounded is `want` (the last of it may only just have begun)
    fn wait_sounded<S: AsRef<str>>(&self, want: &[S]) {
        let want: Vec<&str> = want.iter().map(|n| n.as_ref()).collect();
        let until = Instant::now() + Duration::from_secs(1);
        while self.sounded() != want {
            assert!(Instant::now() < until, "{:?} sounded, not {want:?}", self.sounded());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn endpoints(&self) -> Vec<String> {
        self.fake.commands().into_iter().map(|(c, _)| c).collect()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.over.store(true, Ordering::SeqCst);
        self.player.shutdown(WAIT);
        if std::thread::panicking() {
            return;
        }
        assert!(!self.overlapped.load(Ordering::SeqCst), "a file and Spotify sounded at once: {:?}", self.sounded());
        // Nothing sent to Spotify, by any test here, names a file
        let sent = format!("{:?}", self.fake.requests());
        for secret in ["spotify:local", "Some+One", "Some One", "Tapes", ".mp3", &self.songs.folder().display().to_string()] {
            assert!(!sent.contains(secret), "{secret:?} was sent to Spotify");
        }
    }
}

fn names(s: &PlayerState) -> Vec<String> {
    s.upcoming.iter().map(|t| name(&t.uri)).collect()
}

#[test]
fn a_mixed_playlist_plays_through_on_this_mac() {
    let rig = Rig::new();
    // Autoplay is ready to jump in at the end of every run
    rig.fake.set_autoplay(vec!["spotify:track:x".into()]);
    rig.play("a b 1 2 c 3", 0);
    let s = rig.wait_playing("a");
    assert_eq!(names(&s), ["b", "1", "2", "c", "3"]);
    assert_eq!(s.context_uri.as_deref(), Some(MIX));
    assert!(s.here && s.device.as_ref().is_some_and(|d| d.ours));
    assert!(s.upcoming[1].playable, "a file that's here shows as one that plays");
    rig.wait_playing("3");
    // At the end the last song stays, paused at its start
    let s = rig.wait(|s| !s.playing);
    assert_eq!((name(&s.track.as_ref().unwrap().uri).as_str(), s.position_ms()), ("3", 0));
    rig.wait_sounded(&["a", "b", "1", "2", "c", "3"]);
    // … and plays again
    rig.player.send(Command::Play);
    rig.wait_playing("3");
}

#[test]
fn after_a_last_spotify_song_autoplay_goes_on_as_ever() {
    let rig = Rig::new();
    rig.fake.set_autoplay(vec!["spotify:track:x".into()]);
    rig.play("1 a", 0);
    rig.wait_playing("a");
    let s = rig.wait(|s| s.is_current("spotify:track:x") && s.playing);
    assert!(s.device.is_some_and(|d| d.ours));
    rig.wait_sounded(&["1", "a", "x"]);
}

#[test]
fn pause_seek_and_resume_work_on_both_kinds() {
    let rig = Rig::new();
    rig.fake.set_duration("spotify:track:a", 60_000);
    let mut tracks = list("1 a");
    tracks[1].duration_ms = 60_000;
    rig.player.send(Command::PlayContext { context_uri: None, tracks, index: 0 });
    rig.wait_playing("1");
    rig.player.send(Command::Pause);
    rig.wait(|s| !s.playing);
    // (Once the file's own thread has stopped it)
    std::thread::sleep(Duration::from_millis(100));
    let s = rig.player.state();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.player.state().position_ms(), s.position_ms(), "paused time stands still");
    rig.player.send(Command::Seek(1_000));
    rig.wait(|s| !s.playing && (990..1_010).contains(&s.position_ms()));
    rig.player.send(Command::Toggle);
    let s = rig.wait_playing("1");
    assert!(s.position_ms() >= 990, "on from there: {}", s.position_ms());
    // The song after it is Spotify's
    rig.wait_playing("a");
    rig.player.send(Command::Seek(30_000));
    rig.wait(|s| s.position_ms() >= 30_000);
    rig.player.send(Command::Toggle);
    rig.wait(|s| !s.playing && s.position_ms() >= 30_000);
    assert!(!rig.fake.is_playing());
    rig.player.send(Command::Toggle);
    rig.wait(|s| s.playing && s.is_current("spotify:track:a"));
    assert!(rig.fake.is_playing());
}

#[test]
fn next_and_previous_cross_over_and_back() {
    let rig = Rig::new();
    rig.play("a 1 b 2", 0);
    rig.wait_playing("a");
    for n in ["1", "b", "2"] {
        rig.player.send(Command::Next);
        rig.wait_playing(n);
    }
    for n in ["b", "1", "a"] {
        rig.player.send(Command::Previous);
        rig.wait_playing(n);
    }
    // Past the end: the last one stays, stopped
    rig.player.send(Command::PlayQueued(2));
    rig.wait_playing("2");
    rig.player.send(Command::Next);
    let s = rig.wait(|s| !s.playing);
    assert!(s.is_current(&file_uri("2")) && s.position_ms() == 0);
}

#[test]
fn hurried_skips_land_on_the_last_one() {
    let rig = Rig::new();
    rig.play("a 1 b 2 c 3", 0);
    for _ in 0..5 {
        rig.player.send(Command::Next);
    }
    rig.wait_playing("3");
    for _ in 0..4 {
        rig.player.send(Command::Previous);
        std::thread::sleep(Duration::from_millis(40));
    }
    rig.wait_playing("1");
}

#[test]
fn repeat_one_and_repeat_all() {
    let rig = Rig::new();
    rig.fake.set_autoplay(vec!["spotify:track:x".into()]);
    rig.play("1 a", 0);
    rig.wait_playing("1");
    rig.player.send(Command::Repeat(Repeat::One));
    let s = rig.wait(|s| s.position_ms() > 1_500);
    assert_eq!(s.repeat, Repeat::One);
    rig.wait(|s| s.playing && s.position_ms() < 500 && s.is_current(&file_uri("1")));
    rig.player.send(Command::Next);
    rig.wait_playing("a");
    rig.wait(|s| s.position_ms() > 1_000);
    rig.wait(|s| s.playing && !s.loading && s.position_ms() < 500 && s.is_current("spotify:track:a"));
    // All: round again, over the end
    rig.player.send(Command::Repeat(Repeat::All));
    rig.wait_playing("1");
    rig.wait_playing("a");
    assert!(!rig.sounded().contains(&"x".to_string()), "{:?}", rig.sounded());
}

#[test]
fn shuffle_plays_everything_once() {
    let rig = Rig::new();
    rig.play("a 1 b 2 c 3", 1);
    rig.wait_playing("1");
    rig.player.send(Command::Shuffle(true));
    let s = rig.wait(|s| s.shuffle);
    let mut due = vec!["1".to_string()];
    due.extend(names(&s));
    for n in &due[1..] {
        rig.wait_playing(n);
    }
    rig.wait_sounded(&due);
    due.sort();
    assert_eq!(due, ["1", "2", "3", "a", "b", "c"]);
}

#[test]
fn the_queue_can_be_edited_and_undone_while_spotify_plays() {
    let rig = Rig::new();
    rig.play("a b c 1", 0);
    rig.wait_playing("a");
    // Spotify has b lined up; now a file comes first
    rig.player.send(Command::PlayNext(list("2")));
    rig.player.send(Command::AddToQueue(list("d")));
    let s = rig.wait(|s| s.manual == 2);
    assert_eq!(names(&s), ["2", "d", "b", "c", "1"]);
    assert!(s.can_undo && s.queue_settled == 2);
    rig.player.send(Command::RemoveQueuedMany(vec![3]));
    rig.wait(|s| names(s) == ["2", "d", "b", "1"]);
    rig.player.send(Command::MoveQueued { from: 3, to: 2 });
    rig.wait(|s| names(s) == ["2", "d", "1", "b"]);
    rig.player.send(Command::Undo);
    rig.wait(|s| names(s) == ["2", "d", "b", "1"]);
    for n in ["2", "d", "b", "1"] {
        rig.wait_playing(n);
    }
    rig.wait_sounded(&["a", "2", "d", "b", "1"]);
}

#[test]
fn a_file_joins_what_spotify_plays_here() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", vec!["spotify:track:a".into(), "spotify:track:b".into(), "spotify:track:c".into()]);
    fake.set_duration("spotify:track:a", 1_500);
    let rig = Rig::with(fake, true);
    // An album of Spotify's alone is Spotify's: sent whole, as ever
    rig.player.send(Command::PlayContext { context_uri: Some("spotify:album:a".into()), tracks: list("a b c"), index: 0 });
    rig.wait_playing("a");
    assert_eq!(rig.fake.cluster().player_state.context_uri, "spotify:album:a");
    rig.player.send(Command::PlayNext(list("1")));
    let s = rig.wait(|s| s.manual == 1);
    assert_eq!(names(&s), ["1", "b", "c"]);
    assert_eq!(rig.endpoints(), ["play"], "the song playing isn't interrupted");
    rig.wait_playing("c");
    rig.wait_sounded(&["a", "1", "b", "c"]);
}

#[test]
fn queued_files_wait_when_nothing_plays() {
    let rig = Rig::new();
    rig.player.send(Command::AddToQueue(list("a")));
    rig.wait(|s| names(s) == ["a"]);
    rig.player.send(Command::AddToQueue(list("1")));
    let s = rig.wait(|s| names(s) == ["a", "1"]);
    assert!(!s.playing && !s.loaded());
    rig.player.send(Command::Resume { otherwise: None });
    rig.wait_playing("a");
    rig.wait_playing("1");
    // Placed with nothing loaded, it plays at once
    let rig = Rig::new();
    rig.player.send(Command::Place { tracks: list("2"), front: false });
    rig.wait_playing("2");
}

#[test]
fn playback_elsewhere_is_left_alone() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", (1..9).map(|i| format!("spotify:track:long{i}")).collect());
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let rig = Rig::with(fake, true);
    rig.wait(|s| s.playing && s.device.as_ref().is_some_and(|d| !d.ours));
    rig.play("a 1", 1);
    let s = rig.wait(|s| s.error.is_some());
    assert_eq!(s.error.as_deref(), Some(ELSEWHERE));
    rig.player.send(Command::PlayNext(list("1")));
    rig.player.send(Command::AddToQueue(list("2")));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.endpoints(), Vec::<String>::new(), "nothing was sent to the phone");
    assert!(rig.fake.is_playing() && rig.fake.active().as_deref() == Some(PHONE_ID));
    // One of Spotify's from the same list plays there, as ever
    rig.fake.add_context(MIX, vec!["spotify:track:a".into()]);
    rig.play("a 1", 0);
    rig.wait(|s| s.is_current("spotify:track:a") && s.device.as_ref().is_some_and(|d| !d.ours));
    assert_eq!(rig.fake.active().as_deref(), Some(PHONE_ID));
    assert!(rig.sounded().is_empty());
}

#[test]
fn a_phone_that_starts_playing_ends_a_file_and_is_not_touched() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", (1..9).map(|i| format!("spotify:track:long{i}")).collect());
    // The phone is active, paused: a file plays here all the same
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, false);
    let rig = Rig::with(fake, true);
    rig.wait(|s| s.device.is_some());
    rig.play("1 2", 0);
    rig.wait_playing("1");
    assert_eq!(rig.endpoints(), Vec::<String>::new());
    rig.fake.play_on(PHONE_ID, "spotify:album:a", 2, 0, true);
    let s = rig.wait(|s| s.device.as_ref().is_some_and(|d| !d.ours) && s.playing);
    assert!(s.is_current("spotify:track:long3"));
    std::thread::sleep(Duration::from_millis(400));
    assert!(rig.fake.is_playing());
    assert_eq!(rig.endpoints(), Vec::<String>::new());
    rig.wait_sounded(&["1"]);
}

#[test]
fn another_list_started_here_from_the_phone_takes_over() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", (1..9).map(|i| format!("spotify:track:long{i}")).collect());
    let rig = Rig::with(fake, true);
    rig.play("1 2", 0);
    rig.wait_playing("1");
    rig.fake.play_on(SOLOIST_ID, "spotify:album:a", 0, 0, true);
    let s = rig.wait(|s| s.is_current("spotify:track:long1") && s.playing);
    assert_eq!(s.context_uri.as_deref(), Some("spotify:album:a"));
    assert!(rig.fake.is_playing());
    // (They sound at once for the moment it takes to hear of it: nobody
    // but the phone could prevent that)
    rig.overlapped.store(false, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(400));
}

#[test]
fn files_play_without_a_speaker_and_without_spotify() {
    let rig = Rig::with(FakeSpotify::new(), false);
    rig.play("1 a b 2", 0);
    let s = rig.wait_playing("1");
    assert!(s.here && s.device.is_none() && s.volume == 0.5);
    // Its Spotify songs are passed over, and it says why
    let s = rig.wait_playing("2");
    assert!(s.error.is_some_and(|e| e.contains("Set up playback")));
    // The network goes: files go on
    rig.fake.set_unreachable(true);
    rig.wait(|s| !s.playing);
    rig.play("1 2", 0);
    let s = rig.wait_playing("1");
    assert!(!s.offline && !s.unknown && s.error.is_none());
    rig.wait_playing("2");
}

#[test]
fn a_picked_spotify_song_that_cannot_start_says_so_and_stops() {
    let rig = Rig::with(FakeSpotify::new(), false);
    rig.play("a 1", 0);
    let s = rig.wait(|s| s.error.is_some() && !s.loading);
    assert!(!s.playing && s.is_current("spotify:track:a"));
    assert!(rig.sounded().is_empty(), "nothing else is played instead");
}

#[test]
fn a_song_spotify_refuses_is_passed_over() {
    let rig = Rig::new();
    rig.play("1 a 2", 0);
    rig.wait_playing("1");
    rig.fake.refuse_commands(Some("HTTP 403: not on this plan"));
    let s = rig.wait_playing("2");
    assert!(s.error.is_some());
    rig.fake.refuse_commands(None);
}

#[test]
fn a_missing_file_is_passed_over_and_cannot_be_picked() {
    let rig = Rig::new();
    rig.play("1 9 2", 0);
    let s = rig.wait_playing("1");
    assert_eq!(names(&s), ["2"]);
    rig.play("1 9 2", 1);
    let s = rig.wait(|s| s.error.is_some());
    assert!(s.is_current(&file_uri("1")), "what played plays on");
    // Gone since: on to the next
    std::fs::remove_file(rig.songs.folder().join("2.mp3")).unwrap();
    rig.play("1 2 3", 0);
    rig.wait_playing("1");
    let s = rig.wait_playing("3");
    assert_eq!(s.error.as_deref(), Some("Couldn't play File 2"));
}

#[test]
fn volume_is_this_macs_and_never_the_phones() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", vec!["spotify:track:long".into()]);
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, false);
    let rig = Rig::with(fake, true);
    rig.wait(|s| s.device.is_some());
    rig.play("1 a", 0);
    rig.wait_playing("1");
    rig.player.send(Command::Volume(0.25));
    let s = rig.wait(|s| s.volume == 0.25);
    assert!(!s.volume_fixed);
    assert_eq!(rig.volume.get(), 0.25);
    assert_eq!(rig.speaker.state.lock().unwrap().volume, 0.25, "Spotify's songs on this Mac are as loud");
    assert!(rig.fake.volumes().is_empty());
}

#[test]
fn a_list_left_in_the_middle_goes_on_with_its_files() {
    let fake = FakeSpotify::new();
    fake.add_context(MIX, vec!["spotify:track:a".into(), "spotify:track:b".into()]);
    // Markify was closed while it was paused here
    fake.set_duration("spotify:track:a", 1_500);
    fake.play_on(SOLOIST_ID, MIX, 0, 500, false);
    let rig = Rig::with(fake, true);
    rig.store(MIX, list("a 1 b"));
    rig.wait(|s| s.loaded());
    rig.player.send(Command::Toggle);
    rig.wait_playing("a");
    rig.wait_playing("1");
    rig.wait_playing("b");
    rig.wait_sounded(&["a", "1", "b"]);
}

#[test]
fn a_file_played_last_is_picked_up_in_its_list() {
    let rig = Rig::new();
    rig.store(MIX, list("a 1 2"));
    rig.player.send(Command::Resume { otherwise: Some(Box::new(Command::PlayIn { context_uri: MIX.into(), track: Box::new(file("1")), liked_at: None })) });
    let s = rig.wait_playing("1");
    assert_eq!((s.context_uri.as_deref(), names(&s)), (Some(MIX), vec!["2".to_string()]));
}

#[test]
fn spotify_alone_afterwards_gets_its_own_shuffle_back() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", vec!["spotify:track:long1".into(), "spotify:track:long2".into()]);
    let rig = Rig::with(fake, true);
    rig.play("a 1", 0);
    rig.wait_playing("a");
    rig.player.send(Command::Shuffle(true));
    rig.wait(|s| s.shuffle);
    rig.player.send(Command::PlayContext { context_uri: Some("spotify:album:a".into()), tracks: vec![song("spotify:track:long1")], index: 0 });
    let s = rig.wait(|s| s.is_current("spotify:track:long1") && s.playing && !s.loading);
    assert_eq!(s.context_uri.as_deref(), Some("spotify:album:a"));
    rig.wait(|s| s.shuffle);
}

#[test]
fn a_session_for_another_device_moves_and_a_file_does_not() {
    let rig = Rig::new();
    rig.play("1 a", 0);
    rig.wait_playing("1");
    rig.player.send(Command::Transfer(PHONE_ID.into()));
    let s = rig.wait(|s| s.error.is_some());
    assert_eq!(s.error.as_deref(), Some(ELSEWHERE));
    rig.player.send(Command::Next);
    rig.wait_playing("a");
    rig.player.send(Command::Transfer(PHONE_ID.into()));
    rig.wait(|s| s.device.as_ref().is_some_and(|d| !d.ours));
    assert_eq!(rig.fake.active().as_deref(), Some(PHONE_ID));
}

#[test]
fn stopping_and_quitting_leave_silence() {
    let rig = Rig::new();
    rig.play("1 a", 0);
    rig.wait_playing("1");
    rig.player.send(Command::Stop);
    let s = rig.wait(|s| !s.playing);
    assert!(!s.loaded() && s.upcoming.is_empty());
    rig.play("2 a", 0);
    rig.wait_playing("2");
    assert!(rig.player.shutdown(Duration::from_secs(5)));
}

#[test]
fn a_list_sent_to_spotify_leaves_files_out() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", vec!["spotify:track:long".into()]);
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let rig = Rig::with(fake, true);
    rig.wait(|s| s.playing);
    // Search results: a list Spotify has no URI for
    rig.player.send(Command::PlayContext { context_uri: None, tracks: list("1 a 9 b"), index: 3 });
    rig.wait(|s| s.is_current("spotify:track:b"));
    let body = rig.fake.requests().into_iter().rev().find_map(|r| match r {
        Request::Command { body, .. } => Some(body),
        _ => None,
    });
    let tracks = body.unwrap()["command"]["context"]["pages"][0]["tracks"].clone();
    assert_eq!(tracks, serde_json::json!([{ "uri": "spotify:track:a" }, { "uri": "spotify:track:b" }]));
}
