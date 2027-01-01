//! This Mac's speaker starts again for another name while a list with files
//! in it plays: files play on, and Spotify's songs wait for the speaker.

use super::*;
use crate::player::RestartNow;
use crate::soloist::SpeakerName;

const NEW_ID: &str = "0123456789abcdef0123456789abcdef01234567";

impl Rig {
    /// The owner renames the speaker, and its Soloist is being stopped
    fn rename(&self, even_if_playing: bool) {
        self.player.send(Command::RenameSpeaker { name: SpeakerName::new("Attic").unwrap(), even_if_playing });
        self.wait(|s| matches!(s.rename, Some(Rename::UnderWay(_))));
    }

    fn speaker_is_back(&self, id: &str) {
        self.speaker.comes_up_as(id);
        self.wait(|s| s.rename.is_none());
        assert_eq!(self.player.state().speaker_name.unwrap().as_str(), "Attic");
    }

    /// Songs sent to Spotify Connect devices to play, and to which
    fn plays(&self) -> Vec<String> {
        self.fake.commands().into_iter().filter(|(c, _)| c == "play").map(|(_, to)| to).collect()
    }
}

#[test]
fn a_file_plays_on_and_the_song_after_it_waits_for_the_speaker() {
    let rig = Rig::new();
    rig.play("1 a 2", 0);
    rig.wait_playing("1");
    // Nothing of Spotify's plays, so the name needn't wait
    rig.rename(false);
    assert!(rig.wait_playing("1").position_ms() < 2_000);
    rig.speaker.ends_for_rename();
    let s = rig.wait(|s| s.is_current("spotify:track:a"));
    assert!(s.playing && s.loading, "it shows as starting");
    // Longer than a song usually has to start
    std::thread::sleep(Duration::from_millis(1_000));
    let s = rig.player.state();
    assert!(s.loading && s.error.is_none() && s.is_current("spotify:track:a"), "{:?}", s.error);
    assert!(rig.plays().is_empty(), "nothing went to the speaker that's gone");
    rig.speaker_is_back(NEW_ID);
    rig.wait_playing("a");
    assert_eq!(rig.plays(), [NEW_ID]);
    rig.wait_playing("2");
    rig.wait_sounded(&["1", "a", "2"]);
}

#[test]
fn a_spotify_song_in_a_mixed_list_holds_the_name_up_until_the_owner_says_so() {
    let rig = Rig::new();
    rig.fake.set_duration("spotify:track:a", 60_000);
    let mut tracks = list("a 1");
    tracks[0].duration_ms = 60_000;
    rig.player.send(Command::PlayContext { context_uri: Some(MIX.into()), tracks, index: 0 });
    rig.wait_playing("a");
    rig.player.send(Command::RenameSpeaker { name: SpeakerName::new("Attic").unwrap(), even_if_playing: false });
    rig.wait(|s| matches!(s.rename, Some(Rename::Waiting { restart_now: RestartNow::CutsOffASong, .. })));
    rig.player.send(Command::Seek(20_000));
    rig.wait(|s| s.position_ms() >= 20_000 && s.playing);
    // "Stop the song and rename": the list stays, paused where it was
    rig.rename(true);
    rig.speaker.ends_for_rename();
    let s = rig.wait(|s| !s.playing);
    assert!(s.is_current("spotify:track:a") && s.position_ms() >= 20_000 && s.error.is_none());
    assert_eq!((names(&s), s.context_uri.as_deref()), (vec!["1".to_string()], Some(MIX)));
    // Played again before the speaker is back, it waits, and goes on from there
    rig.player.send(Command::Toggle);
    rig.wait(|s| s.playing && s.loading);
    rig.speaker_is_back(SOLOIST_ID);
    let s = rig.wait_playing("a");
    assert!(s.position_ms() >= 20_000, "at {}", s.position_ms());
    rig.player.send(Command::Next);
    rig.wait_playing("1");
}

#[test]
fn a_file_picked_meanwhile_starts_once_the_old_speaker_is_silent() {
    let rig = Rig::new();
    rig.play("a 1 b", 0);
    rig.wait_playing("a");
    rig.rename(true);
    rig.player.send(Command::Next);
    rig.wait(|s| s.is_current(&file_uri("1")) && s.loading);
    std::thread::sleep(Duration::from_millis(300));
    assert!(!rig.sounded().contains(&"1".to_string()), "the song before may still sound");
    assert_eq!(rig.speaker.restarts(), 0, "it's being stopped already");
    rig.speaker.ends_for_rename();
    rig.wait_playing("1");
    rig.speaker_is_back(SOLOIST_ID);
    rig.wait_playing("b");
}

#[test]
fn a_waiting_song_can_be_taken_back() {
    let rig = Rig::new();
    rig.play("1 a 2", 0);
    rig.wait_playing("1");
    rig.rename(false);
    rig.speaker.ends_for_rename();
    rig.player.send(Command::Next);
    rig.wait(|s| s.is_current("spotify:track:a") && s.loading);
    rig.player.send(Command::Toggle);
    rig.wait(|s| !s.playing && !s.loading);
    rig.speaker_is_back(SOLOIST_ID);
    std::thread::sleep(Duration::from_millis(300));
    assert!(rig.plays().is_empty() && !rig.player.state().playing);
    // Skipped to a file instead, it's never heard
    rig.player.send(Command::Next);
    rig.wait_playing("2");
    assert!(rig.plays().is_empty());
}

#[test]
fn a_phone_that_starts_meanwhile_keeps_playing() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:p", vec!["spotify:track:p".into()]);
    fake.set_duration("spotify:track:p", 600_000);
    let rig = Rig::with(fake, true);
    rig.play("1 a", 0);
    rig.wait_playing("1");
    rig.rename(false);
    rig.speaker.ends_for_rename();
    rig.wait(|s| s.is_current("spotify:track:a") && s.loading);
    rig.fake.play_on(PHONE_ID, "spotify:album:p", 0, 0, true);
    rig.wait(|s| s.is_current("spotify:track:p") && s.device.as_ref().is_some_and(|d| !d.ours));
    rig.speaker_is_back(SOLOIST_ID);
    std::thread::sleep(Duration::from_millis(300));
    assert!(rig.fake.commands().is_empty(), "{:?}", rig.fake.commands());
    assert_eq!((rig.fake.active().as_deref(), rig.fake.is_playing()), (Some(PHONE_ID), true));
}

/// The phone is paused, not playing: still, the song is this Mac's
#[test]
fn a_waiting_song_never_goes_to_the_phone() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:p", vec!["spotify:track:p".into()]);
    fake.play_on(PHONE_ID, "spotify:album:p", 0, 0, false);
    let rig = Rig::with(fake, true);
    rig.play("1 a", 0);
    rig.wait_playing("1");
    rig.rename(false);
    rig.speaker.ends_for_rename();
    rig.wait(|s| s.is_current("spotify:track:a") && s.loading);
    std::thread::sleep(Duration::from_millis(200));
    assert!(rig.plays().is_empty());
    rig.speaker_is_back(NEW_ID);
    rig.wait_playing("a");
    assert_eq!(rig.plays(), [NEW_ID]);
}

#[test]
fn a_speaker_that_stays_away_leaves_the_files() {
    let rig = Rig::new();
    rig.play("1 a 2", 0);
    rig.wait_playing("1");
    rig.rename(false);
    rig.speaker.ends_for_rename();
    rig.wait(|s| s.is_current("spotify:track:a") && s.loading);
    let s = rig.wait_playing("2");
    assert!(s.error.is_some_and(|e| e.contains("hasn’t come back")));
    rig.wait_sounded(&["1", "2"]);
}

#[test]
fn a_file_queued_behind_a_held_song_is_refused_and_says_so() {
    let rig = Rig::new();
    rig.rename(false);
    rig.speaker.ends_for_rename();
    rig.player.send(Command::PlayContext { context_uri: None, tracks: vec![spotify("a")], index: 0 });
    rig.wait(|s| s.loading);
    rig.player.send(Command::AddToQueue(vec![file("1")]));
    let s = rig.wait(|s| s.queue_settled == 1);
    assert!(s.queue_refused && s.error.as_deref() == Some(RESTARTING));
    rig.speaker_is_back(SOLOIST_ID);
    rig.wait_playing("a");
    rig.player.send(Command::AddToQueue(vec![file("1")]));
    assert!(!rig.wait(|s| s.queue_settled == 2).queue_refused);
    rig.wait_playing("1");
}

/// Not for a name: the speaker, or its session, is simply gone
#[test]
fn a_list_whose_speaker_goes_waits_where_it_was() {
    let rig = Rig::new();
    rig.fake.set_duration("spotify:track:a", 60_000);
    let mut tracks = list("a 1");
    tracks[0].duration_ms = 60_000;
    rig.player.send(Command::PlayContext { context_uri: None, tracks, index: 0 });
    rig.wait_playing("a");
    rig.player.send(Command::Seek(30_000));
    rig.wait(|s| s.playing && s.position_ms() >= 30_200);
    rig.fake.stop_everything();
    let s = rig.wait(|s| !s.playing);
    assert!(s.is_current("spotify:track:a") && s.position_ms() >= 30_000 && names(&s) == ["1"]);
    rig.player.send(Command::Toggle);
    assert!(rig.wait_playing("a").position_ms() >= 30_000);
}
