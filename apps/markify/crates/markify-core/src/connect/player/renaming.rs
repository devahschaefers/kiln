//! Another name for this Mac's speaker: it takes one only as it starts, so
//! when is it started again?

use super::super::fake::{FakeSpeaker, FakeSpotify, PHONE_ID, SOLOIST_ID, SPEAKER_NAME};
use super::super::tests::{album, resolver};
use super::super::{link, Options};
use super::*;

const WAIT: Duration = Duration::from_secs(5);

struct Rig {
    fake: FakeSpotify,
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
        let connect = Connect::start(Arc::new(fake.clone()), Options { device_id: link::observer_id(), resolve: Some(resolver()) });
        let player = start(connect, Some(speaker.make()), || {});
        let rig = Rig { fake, player, speaker };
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

/// What a restart could cut off, case by case
#[test]
fn may_play_here_when_it_cant_be_ruled_out() {
    let device = |ours| DeviceChoice { id: "x".into(), name: "x".into(), kind: crate::connect::cluster::DeviceKind::Computer, active: true, ours };
    let shown = |playing, loading, device| {
        let mut s = PlayerState::default();
        (s.playing, s.loading, s.device) = (playing, loading, device);
        s
    };
    let speaker = |active| SpeakerState { active, ..Default::default() };
    assert!(may_play_here(&shown(true, false, Some(device(true))), &speaker(Some(true))));
    assert!(may_play_here(&shown(false, true, None), &speaker(None)), "a play on its way here");
    assert!(!may_play_here(&shown(false, false, Some(device(true))), &speaker(Some(true))), "paused");
    assert!(!may_play_here(&shown(true, false, Some(device(false))), &speaker(Some(false))), "on the phone");
    // Out of Spotify Connect's reach: what the speaker itself says
    let mut unknown = PlayerState::default();
    unknown.unknown = true;
    assert!(may_play_here(&unknown, &speaker(Some(true))));
    assert!(!may_play_here(&unknown, &speaker(Some(false))));
    assert!(!may_play_here(&unknown, &speaker(None)), "it isn't up yet");
}
