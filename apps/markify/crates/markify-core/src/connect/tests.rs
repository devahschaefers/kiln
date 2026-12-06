//! The controller against the pretend Spotify: registration, following
//! pushes, reconnecting, looking songs up. Nothing talks to Spotify.

use super::fake::{FakeSpotify, Request, PHONE_ID};
use super::*;
use crate::model::{AlbumRef, Art};

pub fn song(uri: &str) -> Track {
    Track {
        uri: uri.into(),
        name: format!("Song {}", uri.rsplit(':').next().unwrap_or("")),
        artists: vec![],
        album: AlbumRef { uri: "spotify:album:a".into(), name: "A".into(), art: Art::None, artists: Vec::new() },
        duration_ms: 200_000,
        explicit: false,
        track_number: 1,
        disc_number: 1,
        playable: true,
    }
}

pub fn resolver() -> Resolve {
    Arc::new(|uris: &[String]| uris.iter().filter(|u| !u.ends_with("unknown")).map(|u| song(u)).collect())
}

pub fn album(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("spotify:track:a{i}")).collect()
}

pub fn start(fake: &FakeSpotify) -> Connect {
    Connect::start(Arc::new(fake.clone()), Options { device_id: link::observer_id(), resolve: Some(resolver()) })
}

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn registers_as_a_hidden_observer_and_reads_the_cluster() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(5));
    fake.play_on(PHONE_ID, "spotify:album:a", 1, 30_000, true);
    let c = start(&fake);
    let s = c.wait_for(WAIT, |s| s.online && s.cluster.is_some()).expect("registered");
    let reqs = fake.requests();
    let Request::Register { connection_id, device_id, body } = &reqs[0] else { panic!("{reqs:?}") };
    assert_eq!(connection_id, "fake-connection-1");
    assert_eq!(device_id, &link::observer_id());
    assert_eq!(body, &link::observer_request_bytes());
    let cluster = s.cluster.unwrap();
    assert_eq!(cluster.active().unwrap().name, "Pixel 9");
    assert_eq!(cluster.playback.as_ref().unwrap().track.uri, "spotify:track:a2");
    assert!(cluster.devices.iter().any(|d| d.id == link::observer_id() && d.hidden), "the fake lists the observer, hidden");
    // The songs are looked up
    let s = c.wait_for(WAIT, |s| s.tracks.contains_key("spotify:track:a2") && s.tracks.contains_key("spotify:track:a3")).unwrap();
    assert_eq!(s.tracks["spotify:track:a2"].name, "Song a2");
    c.shutdown();
    assert!(matches!(fake.requests().last(), Some(Request::Unregister { .. })));
    assert!(fake.commands().is_empty(), "watching sends no commands");
}

#[test]
fn follows_pushes_without_asking() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(3));
    let c = start(&fake);
    let s = c.wait_for(WAIT, |s| s.online).unwrap();
    assert!(s.cluster.as_ref().unwrap().active().is_none(), "nothing plays yet");
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    c.wait_for(WAIT, |s| s.cluster.as_ref().and_then(|c| c.active_playback()).is_some_and(|p| p.track.uri == "spotify:track:a1"))
        .expect("the push arrived");
    fake.stop_everything();
    c.wait_for(WAIT, |s| s.cluster.as_ref().is_some_and(|c| c.active().is_none())).expect("stopped");
    // Only the registration went out
    assert_eq!(fake.requests().len(), 1);
    c.shutdown();
}

#[test]
fn opens_again_and_registers_again_after_a_drop() {
    let fake = FakeSpotify::new();
    let c = start(&fake);
    c.wait_for(WAIT, |s| s.online).unwrap();
    fake.drop_channels();
    c.wait_for(WAIT, |s| !s.online).expect("noticed the drop");
    c.wait_for(WAIT, |s| s.online).expect("back after the first backoff");
    let ids: Vec<_> = fake
        .requests()
        .iter()
        .filter_map(|r| match r {
            Request::Register { connection_id, .. } => Some(connection_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["fake-connection-1", "fake-connection-2"]);
    c.shutdown();
}

#[test]
fn an_unreadable_push_changes_nothing() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(3));
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let c = start(&fake);
    let before = c.wait_for(WAIT, |s| s.online && s.cluster.is_some()).unwrap();
    fake.push_raw(vec![0xff, 0xff, 0xff, 0x01]);
    std::thread::sleep(Duration::from_millis(300));
    let after = c.snapshot();
    assert_eq!(after.cluster, before.cluster);
    assert!(after.online);
    c.shutdown();
}

#[test]
fn a_refused_command_is_reported_and_cleared_by_the_next_success() {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(3));
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let c = start(&fake);
    c.wait_for(WAIT, |s| s.online).unwrap();
    fake.refuse_commands(Some("HTTP 503"));
    c.send(PHONE_ID, command::Command::Pause);
    let s = c.wait_for(WAIT, |s| s.error.is_some()).unwrap();
    assert!(s.error.unwrap().contains("pause"));
    fake.refuse_commands(None);
    c.send(PHONE_ID, command::Command::Pause);
    c.wait_for(WAIT, |s| s.error.is_none()).expect("cleared");
    assert!(!fake.is_playing());
    c.shutdown();
}
