//! The Connect player against the pretend Spotify: what the owner's
//! clicks send, and that nothing is sent without one.

use super::super::fake::{FakeSpeaker, FakeSpotify, Request, KITCHEN_ID, PHONE_ID, SOLOIST_ID};
use super::super::tests::{album, resolver, song};
use super::super::{link, Options};
use super::*;

const WAIT: Duration = Duration::from_secs(5);

struct Rig {
    fake: FakeSpotify,
    player: Player,
    speaker: FakeSpeaker,
    connect: Connect,
}

impl Rig {
    fn new(fake: FakeSpotify) -> Rig {
        Rig::with(fake, |_| {})
    }

    /// With `setup` run on Spotify Connect before the player starts
    fn with(fake: FakeSpotify, setup: impl FnOnce(&Connect)) -> Rig {
        let speaker = FakeSpeaker::on(&fake, SOLOIST_ID, SOLOIST_ID);
        let connect = Connect::start(Arc::new(fake.clone()), Options { device_id: link::observer_id(), resolve: Some(resolver()) });
        setup(&connect);
        connect.wait_for(WAIT, |s| s.online).expect("online");
        let player = start(connect.clone(), Some(speaker.make()), || {});
        Rig { fake, player, speaker, connect }
    }

    fn wait(&self, what: impl Fn(&PlayerState) -> bool) -> PlayerState {
        let until = Instant::now() + WAIT;
        loop {
            let s = self.player.state();
            if what(&s) {
                return s;
            }
            assert!(Instant::now() < until, "timed out; state: track {:?} upcoming {:?} device {:?} error {:?}", s.track.map(|t| t.uri), s.upcoming.iter().map(|t| &t.uri).collect::<Vec<_>>(), s.device, s.error);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Wait until the fake has `n` commands, and return them
    fn commands(&self, n: usize) -> Vec<(String, String)> {
        let until = Instant::now() + WAIT;
        loop {
            let c = self.fake.commands();
            if c.len() >= n {
                return c;
            }
            assert!(Instant::now() < until, "expected {n} commands, got {c:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Wait until Spotify's "next" (songs only, by short name) is `want`.
    /// Tests wait on the fake, not on the optimistic guess the player
    /// shows at once: the guess says nothing about what was sent.
    fn wait_next(&self, want: &[&str]) {
        let until = Instant::now() + WAIT;
        loop {
            let next: Vec<String> =
                self.fake.next_uris().iter().filter(|u| u.starts_with("spotify:track:")).map(|u| u.rsplit(':').next().unwrap().to_string()).collect();
            if next == want {
                return;
            }
            assert!(Instant::now() < until, "Spotify's next is {next:?}, not {want:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Wait until the fake has `n` commands and the player has shown
    /// Spotify's answer to the last of them (a push came back)
    fn settle(&self, what: impl Fn(&FakeSpotify) -> bool) {
        let until = Instant::now() + WAIT;
        while !what(&self.fake) {
            assert!(Instant::now() < until, "the fake never got there: {:?}", self.fake.commands());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn last_body(&self) -> serde_json::Value {
        self.fake
            .requests()
            .into_iter()
            .rev()
            .find_map(|r| match r {
                Request::Command { body, .. } => Some(body),
                _ => None,
            })
            .expect("a command")
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.player.shutdown(WAIT);
    }
}

fn uris(s: &PlayerState) -> Vec<String> {
    s.upcoming.iter().map(|t| t.uri.rsplit(':').next().unwrap().to_string()).collect()
}

fn songs(uris: &[String]) -> Vec<Track> {
    uris.iter().map(|u| song(u)).collect()
}

fn fake_with_album() -> FakeSpotify {
    let fake = FakeSpotify::new();
    fake.add_context("spotify:album:a", album(6));
    fake.set_autoplay(vec!["spotify:track:x1".into()]);
    fake.freeze_clock(1_000_000);
    fake
}

#[test]
fn an_album_started_mid_way_plays_its_context_on_markify() {
    let rig = Rig::new(fake_with_album());
    let tracks = songs(&album(6));
    rig.player.send(Command::PlayContext { context_uri: Some("spotify:album:a".into()), tracks, index: 3 });
    let s = rig.wait(|s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("a4")) && s.device.is_some() && !s.loading);
    assert_eq!(rig.commands(1), [("play".to_string(), SOLOIST_ID.to_string())], "nothing active: Markify's own device");
    let body = rig.last_body();
    let c = &body["command"];
    assert_eq!(c["context"]["uri"], "spotify:album:a", "the real album, not a track list");
    assert_eq!(c["options"]["skip_to"]["track_index"], 3);
    assert_eq!(c["options"]["skip_to"]["track_uri"], "spotify:track:a4");
    assert_eq!(s.context_uri.as_deref(), Some("spotify:album:a"));
    assert_eq!(uris(&s), ["a5", "a6", "x1"]);
    assert_eq!((s.manual, s.editable, s.autoplay), (0, 2, 1), "autoplay is counted apart");
    assert!(s.device.as_ref().unwrap().ours);
    assert_eq!(rig.fake.active().as_deref(), Some(SOLOIST_ID));
}

#[test]
fn liked_songs_play_as_the_accounts_collection() {
    let fake = FakeSpotify::new();
    let liked: Vec<String> = ["l1", "l2", "l3"].iter().map(|s| format!("spotify:track:{s}")).collect();
    fake.add_context("spotify:user:owner:collection", liked.clone());
    let rig = Rig::new(fake);
    rig.player.send(Command::PlayContext { context_uri: Some("spotify:collection:tracks".into()), tracks: songs(&liked), index: 1 });
    let s = rig.wait(|s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("l2")) && s.device.is_some() && !s.loading);
    // Spotify refuses `spotify:collection:tracks` (403); its apps send this
    assert_eq!(rig.last_body()["command"]["context"]["uri"], "spotify:user:owner:collection");
    assert_eq!(s.context_uri.as_deref(), Some("spotify:collection:tracks"), "shown as Markify's Liked Songs");
}

#[test]
fn a_markify_only_list_plays_as_tracks_and_keeps_its_name() {
    let rig = Rig::new(fake_with_album());
    let list: Vec<String> = ["s1", "s2", "s3"].iter().map(|s| format!("spotify:track:{s}")).collect();
    rig.player.send(Command::PlayContext { context_uri: Some("markify:search:abc".into()), tracks: songs(&list), index: 1 });
    let s = rig.wait(|s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("s2")) && s.device.is_some());
    let body = rig.last_body();
    assert!(body["command"]["context"]["uri"].is_null());
    assert_eq!(body["command"]["context"]["pages"][0]["tracks"].as_array().unwrap().len(), 3);
    assert_eq!(s.context_uri.as_deref(), Some("markify:search:abc"));
}

#[test]
fn the_phone_takes_over_and_markify_follows_without_a_fight() {
    let rig = Rig::new(fake_with_album());
    rig.player.send(Command::PlayContext { context_uri: Some("spotify:album:a".into()), tracks: songs(&album(6)), index: 0 });
    rig.wait(|s| s.device.as_ref().is_some_and(|d| d.ours));
    // The owner picks something on the phone
    rig.fake.play_on(PHONE_ID, "spotify:album:a", 4, 10_000, true);
    let s = rig.wait(|s| s.device.as_ref().is_some_and(|d| d.id == PHONE_ID));
    assert_eq!(s.track.as_ref().unwrap().uri, "spotify:track:a5");
    assert!(s.playing);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.fake.commands().len(), 1, "only the owner's play; nothing to take it back");
    // The transport now drives the phone
    rig.player.send(Command::Pause);
    rig.commands(2);
    assert_eq!(rig.fake.commands()[1], ("pause".to_string(), PHONE_ID.to_string()));
    rig.wait(|s| !s.playing && s.device.as_ref().is_some_and(|d| d.id == PHONE_ID));
    assert!(!rig.fake.is_playing());
    // And Play resumes it there, not here
    rig.player.send(Command::Play);
    rig.commands(3);
    assert_eq!(rig.fake.commands()[2], ("resume".to_string(), PHONE_ID.to_string()));
    assert_eq!(rig.fake.active().as_deref(), Some(PHONE_ID));
}

#[test]
fn the_picker_transfers_back_and_nothing_transfers_by_itself() {
    let fake = fake_with_album();
    fake.play_on(PHONE_ID, "spotify:album:a", 1, 30_000, true);
    let rig = Rig::new(fake);
    let s = rig.wait(|s| s.device.as_ref().is_some_and(|d| d.id == PHONE_ID));
    let names: Vec<_> = s.devices.iter().map(|d| (d.name.as_str(), d.active, d.ours)).collect();
    assert_eq!(names, [("Kitchen", false, false), (crate::soloist::DEVICE_NAME, false, true), ("Pixel 9", true, false)], "the observer isn't offered");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!rig.fake.requests().iter().any(|r| matches!(r, Request::Transfer { .. })));
    rig.player.send(Command::Transfer(SOLOIST_ID.into()));
    let s = rig.wait(|s| s.device.as_ref().is_some_and(|d| d.ours));
    let Some(Request::Transfer { from, to, body }) = rig.fake.requests().into_iter().find(|r| matches!(r, Request::Transfer { .. })) else { panic!() };
    // From the controller itself, as the web player sends from its own id
    assert_eq!((from, to.as_str()), (link::observer_id(), SOLOIST_ID));
    assert_eq!(body["transfer_options"]["restore_paused"], "restore");
    assert_eq!(s.track.as_ref().unwrap().uri, "spotify:track:a2", "the same song, carried over");
    // To the kitchen speaker
    rig.player.send(Command::Transfer(KITCHEN_ID.into()));
    rig.wait(|s| s.device.as_ref().is_some_and(|d| d.id == KITCHEN_ID));
    assert!(rig.fake.commands().is_empty(), "a transfer isn't a player command");
}

#[test]
fn queue_edits_go_through_set_queue_and_undo() {
    let rig = Rig::new(fake_with_album());
    rig.player.send(Command::PlayContext { context_uri: Some("spotify:album:a".into()), tracks: songs(&album(6)), index: 0 });
    rig.wait(|s| uris(s) == ["a2", "a3", "a4", "a5", "a6", "x1"]);
    // Add one song: add_to_queue
    rig.player.send(Command::AddToQueue(vec![song("spotify:track:q1")]));
    let s = rig.wait(|s| s.manual == 1 && rig.fake.next_uris().first().is_some_and(|u| u.ends_with("q1")));
    assert_eq!(rig.fake.commands().last().unwrap().0, "add_to_queue");
    assert_eq!(uris(&s)[0], "q1");
    // Reorder: a3 to the front becomes queued, sent as the whole "next"
    let n = rig.fake.commands().len();
    rig.player.send(Command::MoveQueued { from: 2, to: 0 });
    rig.commands(n + 1);
    let body = rig.last_body();
    assert_eq!(body["command"]["endpoint"], "set_queue");
    let s = rig.wait(|s| uris(s) == ["a3", "q1", "a2", "a4", "a5", "a6", "x1"] && s.manual == 2);
    assert_eq!(body["command"]["queue_revision"], "2", "the revision after add_to_queue");
    assert!(s.can_undo);
    // Remove two rows
    rig.player.send(Command::RemoveQueuedMany(vec![1, 3]));
    rig.wait(|s| uris(s) == ["a3", "a2", "a5", "a6", "x1"]);
    rig.wait_next(&["a3", "a2", "a5", "a6", "x1"]);
    // Autoplay can't be removed
    let n = rig.fake.commands().len();
    rig.player.send(Command::RemoveQueuedMany(vec![4]));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(rig.fake.commands().len(), n, "nothing to send");
    // Undo puts the removed rows back
    rig.player.send(Command::Undo);
    rig.wait(|s| uris(s) == ["a3", "q1", "a2", "a4", "a5", "a6", "x1"]);
    rig.wait_next(&["a3", "q1", "a2", "a4", "a5", "a6", "x1"]);
    // Play next: a set_queue with two at the front
    rig.player.send(Command::PlayNext(vec![song("spotify:track:n1"), song("spotify:track:n2")]));
    let s = rig.wait(|s| uris(s).starts_with(&["n1".into(), "n2".into(), "a3".into()]) && rig.fake.next_uris()[0].ends_with("n1"));
    assert_eq!(s.manual, 4);
    // Play a queued row: skip to it
    rig.player.send(Command::PlayQueued(2));
    let s = rig.wait(|s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("a3")));
    assert_eq!(rig.fake.commands().last().unwrap().0, "skip_next");
    assert_eq!(uris(&s)[0], "q1");
}

#[test]
fn shuffle_and_repeat_are_spotifys_and_shown_as_reported() {
    let fake = fake_with_album();
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let rig = Rig::new(fake);
    rig.wait(|s| s.device.is_some());
    let options = |f: &FakeSpotify| {
        let c = f.cluster();
        let o = c.player_state.options.clone().unwrap_or_default();
        (o.shuffling_context, o.repeating_context, o.repeating_track)
    };
    rig.player.send(Command::Repeat(Repeat::One));
    // The phone doesn't take set_options: two commands
    let eps: Vec<String> = rig.commands(2).into_iter().map(|c| c.0).collect();
    assert_eq!(eps, ["set_repeating_context", "set_repeating_track"]);
    rig.settle(|f| options(f) == (false, true, true));
    rig.wait(|s| s.repeat == Repeat::One);
    rig.player.send(Command::Shuffle(true));
    rig.settle(|f| options(f) == (true, true, true));
    rig.wait(|s| s.shuffle);
    // On Markify's own device, set_options
    rig.player.send(Command::Transfer(SOLOIST_ID.into()));
    rig.wait(|s| s.device.as_ref().is_some_and(|d| d.ours));
    let n = rig.fake.commands().len();
    rig.player.send(Command::Repeat(Repeat::Off));
    assert_eq!(rig.commands(n + 1)[n].0, "set_options");
    rig.settle(|f| options(f) == (true, false, false));
    let s = rig.wait(|s| s.repeat == Repeat::Off && s.shuffle);
    assert!(s.shuffle, "shuffle carried over");
    // Starting an album never touches repeat
    let n = rig.fake.commands().len();
    rig.player.send(Command::Repeat(Repeat::All));
    rig.commands(n + 1);
    rig.settle(|f| options(f) == (true, true, false));
    let n = rig.fake.commands().len();
    rig.player.send(Command::PlayContext { context_uri: Some("spotify:album:a".into()), tracks: songs(&album(6)), index: 2 });
    rig.commands(n + 1);
    rig.settle(|f| f.current().as_deref() == Some("spotify:track:a3"));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(rig.fake.commands().len(), n + 1, "just the play");
    assert_eq!(options(&rig.fake), (true, true, false), "repeat as it was");
    rig.wait(|s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("a3")) && s.repeat == Repeat::All);
}

#[test]
fn nothing_is_sent_without_the_owner() {
    let fake = fake_with_album();
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, false);
    let rig = Rig::new(fake);
    rig.wait(|s| s.device.is_some());
    // Pushes, a reconnect, the phone stopping: no command
    rig.fake.queue_from_outside("spotify:track:q9");
    rig.fake.drop_channels();
    rig.fake.stop_everything();
    rig.wait(|s| s.device.is_none() && !s.offline);
    std::thread::sleep(Duration::from_millis(500));
    assert!(rig.fake.commands().is_empty());
    assert!(!rig.fake.requests().iter().any(|r| matches!(r, Request::Transfer { .. })));
    // Pause and seek with nothing active do nothing
    rig.player.send(Command::Pause);
    rig.player.send(Command::Seek(1000));
    rig.player.send(Command::Next);
    std::thread::sleep(Duration::from_millis(200));
    assert!(rig.fake.commands().is_empty());
}

#[test]
fn play_with_nothing_active_resumes_the_last_song_here() {
    let fake = fake_with_album();
    fake.play_on(PHONE_ID, "spotify:album:a", 2, 42_000, false);
    fake.stop_everything();
    let rig = Rig::new(fake);
    rig.speaker.state.lock().unwrap().holds = Some(None);
    let s = rig.wait(|s| s.devices.len() == 3);
    assert!(s.track.is_none(), "nothing active: nothing shows as playing");
    let s = rig.wait(|s| s.last.is_some());
    assert_eq!(s.last.unwrap().uri, "spotify:track:a3", "the bar's Resume names the account's last song");
    rig.player.send(Command::Play);
    rig.commands(1);
    let body = rig.last_body();
    assert_eq!(rig.fake.commands()[0], ("play".to_string(), SOLOIST_ID.to_string()));
    assert_eq!(body["command"]["context"]["uri"], "spotify:album:a");
    assert_eq!(body["command"]["options"]["skip_to"]["track_uri"], "spotify:track:a3");
    assert_eq!(body["command"]["options"]["seek_to"], 42_000);
    let s = rig.wait(|s| s.track.is_some());
    assert!(s.last.is_none(), "something's active: nothing to pick up");
}

#[test]
fn songs_queued_while_idle_wait_for_play() {
    let rig = Rig::new(fake_with_album());
    rig.speaker.state.lock().unwrap().holds = Some(None);
    rig.wait(|s| s.devices.len() == 3);
    rig.player.send(Command::AddToQueue(vec![song("spotify:track:h1"), song("spotify:track:h2")]));
    rig.player.send(Command::PlayNext(vec![song("spotify:track:h0")]));
    let s = rig.wait(|s| s.upcoming.len() == 3);
    assert_eq!(uris(&s), ["h0", "h1", "h2"]);
    assert!(rig.fake.commands().is_empty());
    rig.player.send(Command::Play);
    let s = rig.wait(|s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("h0")) && s.device.is_some());
    assert_eq!(uris(&s), ["h1", "h2", "x1"]);
    assert_eq!(rig.fake.commands(), [("play".to_string(), SOLOIST_ID.to_string())]);
}

#[test]
fn no_speaker_and_nothing_active_says_why() {
    let fake = fake_with_album();
    let connect = Connect::start(Arc::new(fake.clone()), Options { device_id: link::observer_id(), resolve: Some(resolver()) });
    connect.wait_for(WAIT, |s| s.online).unwrap();
    let player = start(connect, None, || {});
    player.send(Command::PlayContext { context_uri: Some("spotify:album:a".into()), tracks: songs(&album(3)), index: 0 });
    let until = Instant::now() + WAIT;
    while player.state().error.is_none() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(fake.commands().is_empty());
    player.shutdown(WAIT);
}

#[test]
fn volume_is_the_speakers() {
    let rig = Rig::new(fake_with_album());
    rig.player.send(Command::Volume(0.25));
    rig.wait(|s| (s.volume - 0.25).abs() < 1e-6);
    assert_eq!(rig.speaker.state().volume, 0.25);
    assert!(rig.fake.commands().is_empty());
}

/// Spotify keeps Markify's own device active, paused, through a Soloist
/// restart (the app quit and opened again), but the new Soloist holds
/// nothing: a resume played nothing. Play loads the session again where it
/// stopped, in its album; the page's play (a toggle) does the same.
#[test]
fn play_on_a_restarted_soloist_loads_the_song_again() {
    type Press = (&'static str, fn() -> Command);
    let presses: [Press; 3] = [("play", || Command::Play), ("toggle", || Command::Toggle), ("resume", || Command::Resume { otherwise: None })];
    for (name, command) in presses {
        let fake = fake_with_album();
        fake.play_on(SOLOIST_ID, "spotify:album:a", 2, 42_000, false);
        let rig = Rig::new(fake);
        rig.speaker.state.lock().unwrap().holds = Some(None);
        rig.wait(|s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("a3")) && !s.playing);
        rig.player.send(command());
        rig.commands(1);
        assert_eq!(rig.fake.commands(), [("play".to_string(), SOLOIST_ID.to_string())], "{name}: not a resume");
        let body = rig.last_body();
        let c = &body["command"];
        assert_eq!(c["context"]["uri"], "spotify:album:a", "{name}");
        assert_eq!(c["options"]["skip_to"]["track_uri"], "spotify:track:a3");
        assert!(c["options"]["skip_to"].get("track_uid").is_none(), "the old session's uid may name nothing");
        assert_eq!(c["options"]["seek_to"], 42_000);
        rig.settle(|f| f.is_playing());
    }
}

/// A Soloist that holds the song (or hasn't said within [`READY`])
/// resumes as before, and another device is only ever resumed
#[test]
fn a_soloist_that_holds_the_song_or_another_device_just_resumes() {
    for (device, holds) in [
        (SOLOIST_ID, Some(Some("spotify:track:a3".to_string()))),
        (SOLOIST_ID, None),
        (PHONE_ID, Some(None)),
    ] {
        let fake = fake_with_album();
        fake.play_on(device, "spotify:album:a", 2, 42_000, false);
        let rig = Rig::new(fake);
        rig.speaker.state.lock().unwrap().holds = holds.clone();
        rig.wait(|s| s.track.is_some() && !s.playing);
        rig.player.send(Command::Toggle);
        rig.commands(1);
        assert_eq!(rig.fake.commands(), [("resume".to_string(), device.to_string())], "{device} {holds:?}");
    }
}

/// A song queued by hand isn't in the album: it's loaded on its own
#[test]
fn a_queued_song_is_loaded_again_on_its_own() {
    let fake = fake_with_album();
    fake.play_on(SOLOIST_ID, "spotify:album:a", 0, 0, true);
    fake.queue_from_outside("spotify:track:q9");
    let rig = Rig::new(fake);
    rig.wait(|s| s.upcoming.first().is_some_and(|t| t.uri.ends_with("q9")));
    rig.player.send(Command::Next);
    rig.settle(|f| f.current().as_deref() == Some("spotify:track:q9"));
    rig.player.send(Command::Pause);
    rig.settle(|f| !f.is_playing());
    rig.wait(|s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("q9")) && !s.playing);
    rig.speaker.state.lock().unwrap().holds = Some(None);
    let before = rig.fake.commands().len();
    rig.player.send(Command::Play);
    rig.commands(before + 1);
    let body = rig.last_body();
    assert_eq!(rig.fake.commands().last().unwrap().0, "play");
    assert!(body["command"]["context"].get("uri").is_none(), "{body}");
    assert_eq!(body["command"]["context"]["pages"][0]["tracks"][0]["uri"], "spotify:track:q9");
}

/// The owner's Resume after reopening (2026-12-10, build 985): nothing
/// active and no last session in the cluster, so the bar named the song
/// played last. It goes in the context it was last played from, found by
/// its URI (as a row click sends a context; not as a list without one,
/// which Soloist took and started nothing from).
#[test]
fn resume_plays_the_last_song_in_its_context_by_uri() {
    let fake = fake_with_album();
    let rig = Rig::new(fake);
    rig.speaker.state.lock().unwrap().holds = Some(None);
    let s = rig.wait(|s| s.devices.len() == 3);
    assert!(s.track.is_none() && s.last.is_none(), "nothing active, nothing kept");
    rig.player.send(Command::PlayIn { context_uri: "spotify:album:a".into(), track: Box::new(song("spotify:track:a3")), liked_at: None });
    assert_eq!(rig.commands(1), [("play".to_string(), SOLOIST_ID.to_string())]);
    rig.speaker.state.lock().unwrap().holds = Some(Some("spotify:track:a3".into()));
    let body = rig.last_body();
    let c = &body["command"];
    assert_eq!(c["context"]["uri"], "spotify:album:a");
    assert!(c["context"].get("pages").is_none(), "{body}");
    assert_eq!(c["options"]["skip_to"]["track_uri"], "spotify:track:a3");
    assert!(c["options"]["skip_to"].get("track_index").is_none(), "where it is in the album isn't known: {body}");
    assert!(c["options"]["skip_to"].get("track_uid").is_none());
    assert!(c["options"].get("seek_to").is_none());
    let s = rig.wait(|s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("a3")) && s.device.is_some());
    assert_eq!(s.context_uri.as_deref(), Some("spotify:album:a"));
    rig.settle(|f| f.current().as_deref() == Some("spotify:track:a3") && f.is_playing());
}

/// Liked Songs goes as the account's collection; a context Spotify can't
/// be given (an artist's popular list) plays the song alone
#[test]
fn resume_in_liked_songs_or_a_list_spotify_cant_play() {
    let fake = fake_with_album();
    fake.add_context("spotify:user:owner:collection", vec!["spotify:track:l1".into(), "spotify:track:l2".into()]);
    let rig = Rig::new(fake);
    rig.speaker.state.lock().unwrap().holds = Some(None);
    rig.wait(|s| s.devices.len() == 3);
    rig.player.send(Command::PlayIn { context_uri: "spotify:collection:tracks".into(), track: Box::new(song("spotify:track:l2")), liked_at: None });
    rig.commands(1);
    rig.speaker.state.lock().unwrap().holds = Some(Some("spotify:track:l2".into()));
    let body = rig.last_body();
    assert_eq!(body["command"]["context"]["uri"], "spotify:user:owner:collection");
    assert_eq!(body["command"]["options"]["skip_to"]["track_uri"], "spotify:track:l2");
    rig.settle(|f| f.current().as_deref() == Some("spotify:track:l2"));

    let list = "spotify:list:popular-release-segments-main-roles:artist_x";
    rig.player.send(Command::PlayIn { context_uri: list.into(), track: Box::new(song("spotify:track:p1")), liked_at: None });
    rig.commands(2);
    let body = rig.last_body();
    let c = &body["command"];
    assert!(c["context"].get("uri").is_none(), "{body}");
    let page: Vec<_> = c["context"]["pages"][0]["tracks"].as_array().unwrap().iter().map(|t| t["uri"].clone()).collect();
    assert_eq!(page, ["spotify:track:p1"], "the song alone");
    assert_eq!(c["options"]["skip_to"]["track_index"], 0);
    rig.settle(|f| f.current().as_deref() == Some("spotify:track:p1"));
}

/// A stand-in for Spotify's own name for the account's Liked Songs (a
/// playlist URI; the real one is per account)
const LIKED_ALIAS: &str = "spotify:playlist:LikedSongsAliasForTest";

fn fake_with_liked() -> FakeSpotify {
    let fake = fake_with_album();
    let liked: Vec<String> = ["l1", "l2", "l3"].iter().map(|s| format!("spotify:track:{s}")).collect();
    fake.add_context("spotify:user:owner:collection", liked);
    fake.rename_context("spotify:user:owner:collection", LIKED_ALIAS);
    fake
}

/// Spotify shows Liked Songs, played as the account's collection, under a
/// playlist URI of its own. Markify learns that name from its own play,
/// shows the session as Liked Songs (the page's play knows it as its own)
/// and keeps the name for the next launch.
#[test]
fn spotifys_name_for_liked_songs_is_learned_and_kept() {
    let dir = std::env::temp_dir().join(format!("markify-liked-alias-{}-{}", std::process::id(), super::super::command::command_id()));
    let file = dir.join("liked-songs-alias");
    let rig = Rig::with(fake_with_liked(), |c| c.keep_liked_alias(file.clone()));
    assert_eq!(rig.connect.liked_alias(), None);
    let liked: Vec<String> = ["l1", "l2", "l3"].iter().map(|s| format!("spotify:track:{s}")).collect();
    rig.player.send(Command::PlayContext { context_uri: Some(LIKED_SONGS.into()), tracks: songs(&liked), index: 1 });
    rig.settle(|f| f.current().as_deref() == Some("spotify:track:l2"));
    rig.wait(|_| rig.connect.liked_alias().as_deref() == Some(LIKED_ALIAS));
    let s = rig.wait(|s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("l2")) && !s.loading);
    assert_eq!(s.context_uri.as_deref(), Some(LIKED_SONGS), "shown as Markify's Liked Songs, not another playlist");
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim(), LIKED_ALIAS);
    // The next launch knows it
    let next = Connect::start(Arc::new(FakeSpotify::new()), Options { device_id: link::observer_id(), resolve: None });
    assert!(!next.is_liked(LIKED_ALIAS));
    next.keep_liked_alias(file.clone());
    assert!(next.is_liked(LIKED_ALIAS) && next.is_liked(LIKED_SONGS) && next.is_liked("spotify:user:owner:collection"));
    assert!(!next.is_liked("spotify:playlist:other"));
    // A play of another playlist teaches nothing
    assert!(!next.learn_liked_alias("spotify:album:a"), "not a playlist");
    // Shut down (signed out, and the file deleted), it writes it no more
    next.shutdown();
    std::fs::remove_file(&file).unwrap();
    next.learn_liked_alias("spotify:playlist:AnotherName");
    assert!(!file.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The owner's Resume: the song played last in Liked Songs, which recently
/// played names by Spotify's own playlist URI. It goes as a Liked Songs row
/// does: the account's collection, the song's place and its URI. Nobody
/// has seen Soloist play the alias from a command.
#[test]
fn resume_in_liked_songs_under_its_alias_goes_as_the_collection() {
    let rig = Rig::with(fake_with_liked(), |c| {
        c.learn_liked_alias(LIKED_ALIAS);
    });
    rig.speaker.state.lock().unwrap().holds = Some(None);
    rig.wait(|s| s.devices.len() == 3);
    rig.player.send(Command::PlayIn { context_uri: LIKED_ALIAS.into(), track: Box::new(song("spotify:track:l2")), liked_at: Some(1) });
    rig.commands(1);
    let body = rig.last_body();
    let c = &body["command"];
    assert_eq!(c["context"]["uri"], "spotify:user:owner:collection", "{body}");
    assert_eq!(c["options"]["skip_to"]["track_index"], 1);
    assert_eq!(c["options"]["skip_to"]["track_uri"], "spotify:track:l2");
    rig.settle(|f| f.current().as_deref() == Some("spotify:track:l2"));
    let s = rig.wait(|s| s.track.as_ref().is_some_and(|t| t.uri.ends_with("l2")) && !s.loading);
    assert_eq!(s.context_uri.as_deref(), Some(LIKED_SONGS));
    // Its place not known: by its URI
    rig.player.send(Command::PlayIn { context_uri: LIKED_ALIAS.into(), track: Box::new(song("spotify:track:l3")), liked_at: None });
    rig.commands(2);
    let body = rig.last_body();
    assert_eq!(body["command"]["context"]["uri"], "spotify:user:owner:collection");
    assert!(body["command"]["options"]["skip_to"].get("track_index").is_none(), "{body}");
    assert_eq!(body["command"]["options"]["skip_to"]["track_uri"], "spotify:track:l3");
    // A place in Liked Songs means nothing in an album
    rig.player.send(Command::PlayIn { context_uri: "spotify:album:a".into(), track: Box::new(song("spotify:track:a3")), liked_at: Some(5) });
    rig.commands(3);
    let body = rig.last_body();
    assert_eq!(body["command"]["context"]["uri"], "spotify:album:a");
    assert!(body["command"]["options"]["skip_to"].get("track_index").is_none(), "{body}");
}

/// A Resume's play in the song's album that this Mac's speaker doesn't
/// start (it holds nothing, or another song) goes again once, the song on
/// its own: the owner's press never ends in silence. Once: the second play
/// isn't tried again.
#[test]
fn a_resume_that_starts_nothing_here_goes_again_as_the_song_alone() {
    for holds_after in [None, Some("spotify:track:a1")] {
        let rig = Rig::new(fake_with_album());
        rig.speaker.state.lock().unwrap().holds = Some(None);
        rig.wait(|s| s.devices.len() == 3);
        rig.player.send(Command::PlayIn { context_uri: "spotify:album:a".into(), track: Box::new(song("spotify:track:a3")), liked_at: None });
        rig.commands(1);
        assert_eq!(rig.last_body()["command"]["context"]["uri"], "spotify:album:a");
        rig.speaker.state.lock().unwrap().holds = Some(holds_after.map(str::to_string));
        let commands = rig.commands(2);
        assert_eq!(commands[1], ("play".to_string(), SOLOIST_ID.to_string()), "{holds_after:?}");
        let body = rig.last_body();
        let c = &body["command"];
        assert!(c["context"].get("uri").is_none(), "{body}");
        let page: Vec<_> = c["context"]["pages"][0]["tracks"].as_array().unwrap().iter().map(|t| t["uri"].clone()).collect();
        assert_eq!(page, ["spotify:track:a3"], "the song alone");
        assert_eq!(c["options"]["skip_to"]["track_uri"], "spotify:track:a3");
        // Still nothing held: no third try
        std::thread::sleep(STARTS * 2);
        assert_eq!(rig.fake.commands().len(), 2, "{holds_after:?}: tried again once");
    }
}

/// Nothing goes again when the speaker holds the song asked for, when the
/// play went to another device, when another device took over since, when
/// it wasn't a Resume, or when the owner pressed something since
#[test]
fn a_play_goes_again_only_for_a_resume_that_started_nothing_here() {
    let wait = STARTS + Duration::from_millis(700);
    let resume = || Command::PlayIn { context_uri: "spotify:album:a".into(), track: Box::new(song("spotify:track:a3")), liked_at: None };
    // Started: the speaker holds the song
    let rig = Rig::new(fake_with_album());
    rig.speaker.state.lock().unwrap().holds = Some(None);
    rig.wait(|s| s.devices.len() == 3);
    rig.player.send(resume());
    rig.commands(1);
    rig.speaker.state.lock().unwrap().holds = Some(Some("spotify:track:a3".into()));
    std::thread::sleep(wait);
    assert_eq!(rig.fake.commands().len(), 1, "it started");
    drop(rig);
    // Another device plays: the Resume goes there and isn't watched
    let fake = fake_with_album();
    fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    let rig = Rig::new(fake);
    rig.speaker.state.lock().unwrap().holds = Some(None);
    rig.wait(|s| s.device.as_ref().is_some_and(|d| d.id == PHONE_ID));
    rig.player.send(resume());
    assert_eq!(rig.commands(1)[0], ("play".to_string(), PHONE_ID.to_string()));
    std::thread::sleep(wait);
    assert_eq!(rig.fake.commands().len(), 1, "another device's play isn't tried again");
    drop(rig);
    // The phone took over meanwhile (from the phone itself: only the
    // cluster says so): going again here would take it back
    let rig = Rig::new(fake_with_album());
    rig.speaker.state.lock().unwrap().holds = Some(None);
    rig.wait(|s| s.devices.len() == 3);
    rig.player.send(resume());
    assert_eq!(rig.commands(1)[0], ("play".to_string(), SOLOIST_ID.to_string()));
    rig.fake.play_on(PHONE_ID, "spotify:album:a", 0, 0, true);
    rig.wait(|s| s.device.as_ref().is_some_and(|d| d.id == PHONE_ID));
    std::thread::sleep(wait);
    assert_eq!(rig.fake.commands(), [("play".to_string(), SOLOIST_ID.to_string())], "the phone keeps playing");
    drop(rig);
    // A row click, not a Resume: only logged
    let rig = Rig::new(fake_with_album());
    rig.speaker.state.lock().unwrap().holds = Some(None);
    rig.wait(|s| s.devices.len() == 3);
    rig.player.send(Command::PlayContext { context_uri: Some("spotify:album:a".into()), tracks: songs(&album(6)), index: 2 });
    rig.commands(1);
    std::thread::sleep(wait);
    assert_eq!(rig.fake.commands().len(), 1, "a row's play isn't tried again");
    drop(rig);
    // The owner paused meanwhile
    let rig = Rig::new(fake_with_album());
    rig.speaker.state.lock().unwrap().holds = Some(None);
    rig.wait(|s| s.devices.len() == 3);
    rig.player.send(resume());
    rig.settle(|f| f.is_playing());
    rig.wait(|s| s.device.is_some() && s.playing);
    rig.player.send(Command::Pause);
    assert_eq!(rig.commands(2)[1].0, "pause");
    std::thread::sleep(wait);
    assert_eq!(rig.fake.commands().len(), 2, "the pause counts, not the Resume");
}

/// Right after Markify opens, Soloist may not have said what it holds
/// yet. A Resume for it waits (the bar shows it loading) and goes once it
/// says; a row click, or a Resume for another device, doesn't wait.
#[test]
fn a_resume_waits_for_this_macs_speaker_to_say_what_it_holds() {
    let rig = Rig::new(fake_with_album());
    assert_eq!(rig.speaker.state().holds, None, "not said yet");
    rig.wait(|s| s.devices.len() == 3);
    rig.player.send(Command::PlayIn { context_uri: "spotify:album:a".into(), track: Box::new(song("spotify:track:a3")), liked_at: None });
    rig.wait(|s| s.loading);
    std::thread::sleep(READY / 3);
    assert!(rig.fake.commands().is_empty(), "nothing goes to a speaker that hasn't said");
    assert!(rig.player.state().loading, "the bar shows it on its way");
    let said = Instant::now();
    rig.speaker.state.lock().unwrap().holds = Some(None);
    assert_eq!(rig.commands(1), [("play".to_string(), SOLOIST_ID.to_string())]);
    assert!(said.elapsed() < READY / 2, "it went when the speaker said, not after the wait");
    assert_eq!(rig.last_body()["command"]["context"]["uri"], "spotify:album:a");
    drop(rig);
    // A row click goes at once
    let rig = Rig::new(fake_with_album());
    rig.wait(|s| s.devices.len() == 3);
    let pressed = Instant::now();
    rig.player.send(Command::PlayContext { context_uri: Some("spotify:album:a".into()), tracks: songs(&album(6)), index: 2 });
    rig.commands(1);
    assert!(pressed.elapsed() < READY / 2, "a row click doesn't wait");
    drop(rig);
    // So does a Resume for the phone
    let fake = fake_with_album();
    fake.play_on(PHONE_ID, "spotify:album:a", 2, 0, false);
    let rig = Rig::new(fake);
    rig.wait(|s| s.device.as_ref().is_some_and(|d| d.id == PHONE_ID));
    let pressed = Instant::now();
    rig.player.send(Command::Toggle);
    assert_eq!(rig.commands(1), [("resume".to_string(), PHONE_ID.to_string())]);
    assert!(pressed.elapsed() < READY / 2, "another device's resume doesn't wait");
}

/// A speaker that never says what it holds doesn't hold the Resume up for
/// long: it goes after [`READY`]. A pause meanwhile takes it back.
#[test]
fn a_resume_goes_anyway_when_the_speaker_never_says() {
    let rig = Rig::new(fake_with_album());
    rig.wait(|s| s.devices.len() == 3);
    let pressed = Instant::now();
    rig.player.send(Command::PlayIn { context_uri: "spotify:album:a".into(), track: Box::new(song("spotify:track:a3")), liked_at: None });
    assert_eq!(rig.commands(1), [("play".to_string(), SOLOIST_ID.to_string())]);
    assert!(pressed.elapsed() >= READY, "it waited for the speaker first");
    drop(rig);
    let rig = Rig::new(fake_with_album());
    rig.wait(|s| s.devices.len() == 3);
    rig.player.send(Command::PlayIn { context_uri: "spotify:album:a".into(), track: Box::new(song("spotify:track:a3")), liked_at: None });
    rig.wait(|s| s.loading);
    rig.player.send(Command::Pause);
    rig.wait(|s| !s.loading);
    std::thread::sleep(READY + Duration::from_millis(300));
    assert!(rig.fake.commands().is_empty(), "the pause took it back");
}
