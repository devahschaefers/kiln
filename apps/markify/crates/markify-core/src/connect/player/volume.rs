//! The slider while another device plays: what goes to Spotify, what the
//! slider shows meanwhile, and devices that don't take it.

use super::super::fake::{FakeSpeaker, FakeSpotify, KITCHEN_ID, PHONE_ID, SOLOIST_ID};
use super::super::tests::{album, resolver};
use super::super::volume::{wire, EVERY};
use super::super::{link, Options};
use super::*;

const WAIT: Duration = Duration::from_secs(8);

struct Rig {
    fake: FakeSpotify,
    player: Player,
    speaker: FakeSpeaker,
}

/// The phone plays, at half volume
fn rig(setup: impl FnOnce(&FakeSpotify)) -> Rig {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    setup(&fake);
    let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
    let connect = Connect::start(Arc::new(fake.clone()), Options { device_id: link::observer_id(), resolve: Some(resolver()) });
    let player = start(connect, Some(speaker.make()), || {});
    let rig = Rig { fake, player, speaker };
    let s = rig.wait(|s| s.device.as_ref().is_some_and(|d| d.id == PHONE_ID));
    assert!((s.volume - 0.5).abs() < 0.01, "the phone's: {}", s.volume);
    rig
}

impl Rig {
    fn wait(&self, what: impl Fn(&PlayerState) -> bool) -> PlayerState {
        let until = Instant::now() + WAIT;
        loop {
            let s = self.player.state();
            if what(&s) {
                return s;
            }
            assert!(Instant::now() < until, "timed out: volume {} fixed {} error {:?}", s.volume, s.volume_fixed, s.error);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait until the last volume asked for is `v`
    fn sent(&self, v: f32) {
        let until = Instant::now() + WAIT;
        while self.fake.volumes().last().map(|r| r.1) != Some(wire(v)) {
            assert!(Instant::now() < until, "{v} never went: {:?}", self.fake.volumes());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.player.shutdown(WAIT);
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn the_slider_moves_the_phones_volume_and_not_the_macs() {
    let rig = rig(|_| {});
    rig.player.send(Command::Volume(0.1));
    rig.sent(0.1);
    let s = rig.wait(|s| near(s.volume, 0.1));
    assert!(!s.volume_fixed);
    let r = rig.fake.requests().into_iter().find(|r| matches!(r, super::super::fake::Request::Volume { .. }));
    let Some(super::super::fake::Request::Volume { from, to, volume, .. }) = r else { unreachable!() };
    assert_eq!((from, to.as_str(), volume), (link::observer_id(), PHONE_ID, 6_554));
    assert_eq!(rig.speaker.state.lock().unwrap().volume, 0.5, "Soloist's volume untouched");
    assert!(rig.fake.commands().is_empty(), "no player command");
}

/// A drag of a second and a half: far fewer requests than steps, spaced
/// out, and the last value is the one it ends on
#[test]
fn a_drag_is_throttled_and_its_last_value_goes() {
    const DRAG: Duration = Duration::from_millis(1_500);
    let rig = rig(|_| {});
    let started = Instant::now();
    let mut steps = 0;
    // By the clock: a busy machine makes the steps fewer, not the drag longer
    while started.elapsed() < DRAG {
        rig.player.send(Command::Volume(started.elapsed().as_secs_f32() / 2.));
        steps += 1;
        std::thread::sleep(Duration::from_millis(10));
    }
    rig.player.send(Command::Volume(0.8));
    rig.sent(0.8);
    let took = started.elapsed();
    let sent = rig.fake.volumes();
    let most = (took.as_millis() / EVERY.as_millis()) as usize + 1;
    assert!(sent.len() >= 4 && sent.len() <= most, "{} requests for {steps} steps in {took:?}", sent.len());
    for w in sent.windows(2) {
        assert!(w[1].2.duration_since(w[0].2) >= EVERY - Duration::from_millis(5), "too close together");
        assert!(w[1].1 > w[0].1, "in order");
    }
    std::thread::sleep(EVERY * 3);
    assert_eq!(rig.fake.volumes().len(), sent.len(), "nothing after the last");
}

/// However many steps a drag has, one request is out and one value waits:
/// exactly two requests, whatever the machine's speed
#[test]
fn a_whole_drag_during_one_request_is_one_more() {
    let rig = rig(|f| f.volume_takes(Duration::from_millis(1_000)));
    rig.player.send(Command::Volume(0.01));
    rig.sent(0.01);
    for i in 0..=150 {
        rig.player.send(Command::Volume(i as f32 / 200.));
    }
    rig.sent(0.75);
    std::thread::sleep(EVERY * 3);
    assert_eq!(rig.fake.volumes().iter().map(|r| r.1).collect::<Vec<_>>(), [wire(0.01), wire(0.75)]);
}

/// A slow answer holds the next request back; only the newest value goes then
#[test]
fn one_request_at_a_time() {
    let rig = rig(|f| f.volume_takes(Duration::from_millis(400)));
    for v in [0.1, 0.2, 0.3, 0.4] {
        rig.player.send(Command::Volume(v));
        std::thread::sleep(Duration::from_millis(60));
    }
    rig.sent(0.4);
    assert_eq!(rig.fake.volumes().iter().map(|r| r.1).collect::<Vec<_>>(), [wire(0.1), wire(0.4)]);
}

/// The cluster keeps saying the old volume, then the drag's earlier ones:
/// the slider stays where it was let go
#[test]
fn the_slider_doesnt_jump_back_while_the_cluster_catches_up() {
    let rig = rig(|f| f.hold_volumes());
    rig.player.send(Command::Volume(0.9));
    rig.wait(|s| near(s.volume, 0.9));
    rig.sent(0.9);
    for stale in [32_768, 40_000, 50_000] {
        rig.fake.turn(PHONE_ID, stale);
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            assert!(near(rig.player.state().volume, 0.9), "jumped to {}", rig.player.state().volume);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    // In the end the cluster is right, whatever it says, with no push
    rig.wait(|s| near(s.volume, 50_000. / 65_535.));
}

/// Turned on the phone itself: the slider follows
#[test]
fn a_volume_changed_on_the_device_shows() {
    let rig = rig(|_| {});
    rig.fake.turn(PHONE_ID, 13_107);
    rig.wait(|s| near(s.volume, 0.2));
    assert!(rig.fake.volumes().is_empty());
}

#[test]
fn a_device_that_says_its_volume_is_fixed_is_never_asked() {
    let rig = rig(|f| f.fix_volume(PHONE_ID));
    let s = rig.wait(|s| s.volume_fixed);
    assert!(near(s.volume, 0.5), "its volume still shows");
    rig.player.send(Command::Volume(0.1));
    std::thread::sleep(Duration::from_millis(300));
    assert!(near(rig.player.state().volume, 0.5));
    assert!(rig.fake.volumes().is_empty());
    // Playback moves to one that takes it
    rig.fake.play_on(KITCHEN_ID, "spotify:album:a", 0, 0, true);
    rig.wait(|s| !s.volume_fixed && near(s.volume, 20_000. / 65_535.));
    rig.player.send(Command::Volume(0.2));
    rig.sent(0.2);
}

/// Spotify refuses (the request may be wrong altogether): the slider goes
/// back and is fixed, nothing more goes to that device, nothing else breaks
#[test]
fn a_refused_volume_isnt_tried_again_on_that_device() {
    let rig = rig(|f| f.refuse_volume(Some(403)));
    rig.player.send(Command::Volume(0.9));
    let s = rig.wait(|s| s.volume_fixed);
    assert!(near(s.volume, 0.5), "back at the phone's: {}", s.volume);
    assert_eq!(s.error, None, "the slider says it");
    assert!(!s.offline);
    rig.fake.refuse_volume(None);
    for v in [0.8, 0.7] {
        rig.player.send(Command::Volume(v));
        std::thread::sleep(EVERY * 2);
    }
    assert_eq!(rig.fake.volumes().len(), 1);
    assert!(near(rig.player.state().volume, 0.5));
    // The rest of the controls work, and Markify's own speaker does
    rig.player.send(Command::Pause);
    rig.wait(|s| !s.playing);
    rig.fake.play_on(SOLOIST_ID, "spotify:album:a", 0, 0, true);
    rig.wait(|s| s.device.as_ref().is_some_and(|d| d.ours) && !s.volume_fixed);
    rig.player.send(Command::Volume(0.3));
    rig.wait(|s| near(s.volume, 0.3));
    assert_eq!(rig.speaker.state.lock().unwrap().volume, 0.3);
    // Back on the phone it's still fixed
    rig.fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    rig.wait(|s| s.volume_fixed && near(s.volume, 0.5));
}

/// The network fails, or the device has gone for a moment: the slider goes
/// back and says so, and the next try goes out
#[test]
fn a_volume_that_didnt_go_through_can_be_tried_again() {
    for status in [0, 404] {
        tried_again_after(status);
    }
}

fn tried_again_after(status: u16) {
    let rig = rig(|f| f.refuse_volume(Some(status)));
    rig.player.send(Command::Volume(0.9));
    let s = rig.wait(|s| s.error.is_some());
    assert!(s.error.as_deref().is_some_and(|e| e.starts_with("Couldn't change the volume")), "{:?}", s.error);
    assert!(!s.volume_fixed && near(s.volume, 0.5));
    rig.fake.refuse_volume(None);
    rig.player.send(Command::Volume(0.8));
    rig.sent(0.8);
    rig.wait(|s| near(s.volume, 0.8) && s.error.is_none());
}
