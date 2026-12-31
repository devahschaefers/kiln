//! What can be settled without Spotify: given a handoff in the form
//! librespot documents, the probe reads the song out of it, finds the file,
//! decodes it silently and publishes a state Markify itself can read.
//!
//! None of this shows that Spotify *sends* such a handoff. That's the live run.

mod common;

use common::*;
use librespot_metadata::audio::UniqueFields;
use librespot_core::{config::SessionConfig, Session};
use librespot_playback::player::PlayerEvent;
use librespot_protocol::connect as pb;
use librespot_protocol::playlist4_external::{Item, SelectedListContent};
use local_files_probe::announcement::{device_id, device_info, Variant, LOCAL_FILES};
use local_files_probe::cluster_facts;
use local_files_probe::findings::{conclusions, report, FileStatus, Findings, ReceivedSong, RowSeen};
use local_files_probe::handoff::{NamedBy, PlayedFrom};
use local_files_probe::music_folder::{FileMatch, MusicFile, MusicFolder};
use local_files_probe::receiver::{PlayerAction, Receiver};
use local_files_probe::silent_player::SilentPlayer;
use markify_core::connect::cluster::Cluster;
use protobuf::{Message, MessageField};
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;

const TAPE: &str = "spotify:local:The+Fixtures:Home+Tape:Caf%C3%A9+Song:8";

fn receiver(folder: &std::path::Path) -> Receiver {
    let id = device_id("test", Variant::TakesLocalFiles);
    Receiver::new(device_info(Variant::TakesLocalFiles, &id, "client"), "session".into(), Some(MusicFolder::read(folder).unwrap()))
}

fn home_tape(dir: &std::path::Path) -> std::path::PathBuf {
    write_mp3(&dir.join("tapes/01.mp3"), Some(Tags { artist: "The Fixtures", album: "Home Tape", title: "Café Song" }), 8.2)
}

/// The whole road, with librespot's own command types, index and decoder
#[tokio::test(flavor = "multi_thread")]
async fn a_playlists_local_song_is_handed_over_found_and_decoded() {
    let dir = tempfile::tempdir().unwrap();
    let path = home_tape(dir.path());
    write_mp3(&dir.path().join("other.mp3"), Some(Tags { artist: "The Fixtures", album: "Home Tape", title: "Another" }), 8.2);
    let mut receiver = receiver(dir.path());

    let outcome = receiver.receive(transfer_request(&transfer_state(PLAYLIST, song(TAPE, "uid-2"), 2_000, false)), NOW_MS);
    assert!(outcome.accepted, "{}", outcome.account);
    let handoff = outcome.handoff.unwrap();
    assert_eq!(handoff.played_from, PlayedFrom::Playlist(PLAYLIST.into()));
    assert_eq!((handoff.song_uri.as_str(), handoff.song_uid.as_str(), handoff.named_by), (TAPE, "uid-2", NamedBy::CurrentTrack));
    let Some(PlayerAction::Load { file, position_ms, paused }) = outcome.action else { panic!("no file to load") };
    assert_eq!((file.path.as_path(), position_ms, paused), (path.as_path(), 2_500, false), "half a second passed on the way");

    let (played, decoded) = decode_to_the_end(&file, position_ms).await;
    assert_eq!(played, path.canonicalize().unwrap(), "librespot opened the file the match chose");
    assert!((5.0..6.5).contains(&decoded), "8.2 s less the first 2.5, not {decoded}");
}

/// The file librespot opened, and how many seconds came out of it
async fn decode_to_the_end(file: &MusicFile, position_ms: u32) -> (PathBuf, f64) {
    // An unconnected session: nothing is signed in and nothing is sent
    let player = SilentPlayer::start(Session::new(SessionConfig::default(), None), file, position_ms, false).unwrap();
    let mut events = player.events();
    let mut played = None;
    let ended = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(event) = events.recv().await {
            match event {
                PlayerEvent::TrackChanged { audio_item } => {
                    if let UniqueFields::Local { path, .. } = audio_item.unique_fields {
                        played = Some(path.canonicalize().unwrap());
                    }
                }
                PlayerEvent::EndOfTrack { .. } => return true,
                PlayerEvent::Unavailable { .. } => return false,
                _ => {}
            }
        }
        false
    })
    .await
    .expect("it never ended");
    assert!(ended, "librespot couldn't open the file");
    (played.expect("no track"), player.decoded_seconds())
}

/// librespot's own index follows links to folders: out of the chosen folder,
/// round in circles, and to other files with the same tags
#[tokio::test(flavor = "multi_thread")]
async fn links_in_the_folder_are_never_followed() {
    use std::os::unix::fs::symlink;
    let chosen = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let tags = || Tags { artist: "The Fixtures", album: "Home Tape", title: "Short" };
    let inside = write_mp3(&chosen.path().join("tapes/short.mp3"), Some(tags()), 2.2);
    // The same song to the letter, elsewhere
    let twin = write_mp3(&outside.path().join("twin.mp3"), Some(tags()), 2.2);
    write_mp3(&outside.path().join("secret.mp3"), Some(Tags { artist: "", album: "", title: "Outside" }), 2.2);
    symlink(chosen.path(), chosen.path().join("tapes/round")).unwrap();
    symlink(outside.path(), chosen.path().join("away")).unwrap();
    symlink(&twin, chosen.path().join("twin.mp3")).unwrap();

    let music = MusicFolder::read(chosen.path()).unwrap();
    assert_eq!(music.files.iter().map(|f| f.path.as_path()).collect::<Vec<_>>(), [inside.as_path()]);
    assert_eq!(music.left_out.len(), 3);
    assert!(music.left_out.iter().all(|(_, why)| why.contains("choose the folder it leads to")));
    let found = music.find("spotify:local:The+Fixtures:Home+Tape:Short:2");
    let (played, decoded) = decode_to_the_end(found.file().unwrap(), 0).await;
    assert_eq!(played, inside.canonicalize().unwrap());
    assert!(decoded > 1.);
    assert!(inside.is_file() && twin.is_file(), "only the player's link to it is gone");
}

/// The published state, read back by Markify's own cluster parser
#[test]
fn the_published_state_keeps_spotifys_uri_and_playlist() {
    let dir = tempfile::tempdir().unwrap();
    home_tape(dir.path());
    let mut receiver = receiver(dir.path());
    assert!(receiver.receive(transfer_request(&transfer_state(PLAYLIST, song(TAPE, "uid-2"), 1_000, false)), NOW_MS).accepted);

    let request = receiver.put_state(pb::PutStateReason::PLAYER_STATE_CHANGED, NOW_MS);
    let request = pb::PutStateRequest::parse_from_bytes(&request.write_to_bytes().unwrap()).unwrap();
    assert!(request.is_active);
    assert_eq!((request.last_command_message_id, request.last_command_sent_by_device_id.as_str()), (7, PHONE));
    let info = request.device.device_info.clone().unwrap();
    let cluster = Cluster::from_pb(&pb::Cluster {
        active_device_id: info.device_id.clone(),
        player_state: request.device.player_state.clone(),
        device: [(info.device_id.clone(), info)].into_iter().collect(),
        ..Default::default()
    });
    assert_eq!(cluster.pickable().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Probe: local files"]);
    let playback = cluster.active_playback().unwrap();
    assert_eq!(playback.track.uri, TAPE);
    assert_eq!(playback.track.uid, "uid-2");
    assert!(playback.track.is_playable_item());
    assert_eq!(playback.context_uri.as_deref(), Some(PLAYLIST));
    assert!(playback.is_running());
    assert_eq!(playback.position_at(NOW_MS + 1_000), 2_500);

    // Paused, moved and resumed from Spotify
    assert_eq!(receiver.receive(simple_request("pause"), NOW_MS + 1_000).action, Some(PlayerAction::Pause));
    let paused = receiver.put_state(pb::PutStateReason::PLAYER_STATE_CHANGED, NOW_MS + 9_000);
    let state = paused.device.player_state.as_ref().unwrap();
    assert!(state.is_paused && state.is_playing);
    assert_eq!(state.position_as_of_timestamp, 2_500);
    let seek = request_seek(4_000);
    assert_eq!(receiver.receive(seek, NOW_MS + 9_000).action, Some(PlayerAction::Seek(4_000)));
    assert_eq!(receiver.receive(simple_request("resume"), NOW_MS + 9_500).action, Some(PlayerAction::Resume));
    receiver.stop();
    assert!(!receiver.put_state(pb::PutStateReason::PLAYER_STATE_CHANGED, NOW_MS).is_active);
    assert!(!receiver.receive(simple_request("resume"), NOW_MS).accepted, "nothing left to resume");
}

fn request_seek(to: u32) -> librespot_core::dealer::protocol::Request {
    request(json!({ "endpoint": "seek_to", "value": to, "position": to, "logging_params": {} }))
}

#[test]
fn the_local_files_collection_is_told_apart_from_a_playlist() {
    let dir = tempfile::tempdir().unwrap();
    home_tape(dir.path());
    let mut receiver = receiver(dir.path());
    let collection = "spotify:local-files:made-up";
    let outcome = receiver.receive(transfer_request(&transfer_state(collection, song(TAPE, "u"), 0, true)), NOW_MS);
    let handoff = outcome.handoff.unwrap();
    assert_eq!(handoff.played_from, PlayedFrom::LocalFilesCollection(collection.into()));
    assert!(outcome.accepted && handoff.paused);
}

/// While a hand-queued song plays, `current_track` is a different song
#[test]
fn a_queued_local_song_comes_from_the_queue() {
    let mut state = transfer_state(PLAYLIST, song("spotify:track:4uLU6hMCjMI75M1A2tKUQC", "c"), 0, false);
    let queue = state.queue.mut_or_insert_default();
    queue.tracks.push(song(TAPE, "q"));
    queue.is_playing_queue = Some(true);
    let dir = tempfile::tempdir().unwrap();
    home_tape(dir.path());
    let handoff = receiver(dir.path()).receive(transfer_request(&state), NOW_MS).handoff.unwrap();
    assert_eq!((handoff.song_uri.as_str(), handoff.named_by), (TAPE, NamedBy::Queue));

    // Queued, but not what's playing
    state.queue.as_mut().unwrap().is_playing_queue = Some(false);
    let outcome = receiver(dir.path()).receive(transfer_request(&state), NOW_MS);
    assert!(!outcome.accepted, "the song playing is a catalogue song");
    assert_eq!(outcome.handoff.unwrap().named_by, NamedBy::CurrentTrack);
}

#[test]
fn a_play_command_can_name_a_local_song_too() {
    let dir = tempfile::tempdir().unwrap();
    home_tape(dir.path());
    let catalogue = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";
    let pages = json!([{ "tracks": [{ "uri": catalogue, "uid": "a" }, { "uri": TAPE, "uid": "b" }] }]);
    let named_by = |context, options| receiver(dir.path()).receive(play_request(context, options), NOW_MS);

    let by_uri = named_by(json!({ "uri": PLAYLIST }), json!({ "skip_to": { "track_uri": TAPE, "track_uid": "b" } }));
    assert!(by_uri.accepted);
    for skip_to in [json!({ "track_uid": "b" }), json!({ "track_index": 1 })] {
        let listed = named_by(json!({ "uri": PLAYLIST, "pages": pages }), json!({ "skip_to": skip_to }));
        assert_eq!(listed.handoff.unwrap().song_uri, TAPE);
    }
    let first = named_by(json!({ "uri": PLAYLIST, "pages": pages }), json!({}));
    assert_eq!(first.handoff.unwrap().song_uri, catalogue);
    let nothing_named = named_by(json!({ "uri": PLAYLIST }), json!({}));
    assert!(!nothing_named.accepted && nothing_named.handoff.is_none());
}

#[test]
fn a_song_it_cant_play_is_refused_but_still_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let mut receiver = receiver(dir.path());
    let outcome = receiver.receive(transfer_request(&transfer_state(PLAYLIST, song(TAPE, "u"), 0, false)), NOW_MS);
    assert!(!outcome.accepted && outcome.action.is_none());
    assert_eq!(outcome.handoff.unwrap().song_uri, TAPE, "the handoff is the evidence, file or not");
    assert!(!receiver.is_active(), "playback stays where it was");
    assert!(!receiver.receive(simple_request("skip_next"), NOW_MS).accepted);
    assert!(!receiver.receive(request(json!({ "endpoint": "something_new" })), NOW_MS).accepted);
}

#[test]
fn a_file_is_found_when_spotify_spells_its_uri_differently() {
    let dir = tempfile::tempdir().unwrap();
    let path = home_tape(dir.path());
    let music = MusicFolder::read(dir.path()).unwrap();
    assert_eq!(music.find(TAPE), FileMatch::Exact(&music.files[0]), "librespot's own spelling");
    for spelling in [
        "spotify:local:The%20Fixtures:Home%20Tape:Caf%c3%a9%20Song:8",
        "spotify:local:The+Fixtures:Home+Tape:Cafe%CC%81+Song:8", // the accent on its own
        "spotify:local:The+Fixtures:Home+Tape:Caf%C3%A9+Song:9",  // rounded up
        "spotify:local:the+fixtures::Caf%C3%A9+Song:8",           // no album
    ] {
        let found = music.find(spelling);
        assert!(matches!(found, FileMatch::ByTags { .. }), "{spelling}: {found:?}");
        assert_eq!(found.file().unwrap().path, path);
    }
    for other in [
        "spotify:local:The+Fixtures:Home+Tape:Caf%C3%A9+Song:30",
        "spotify:local:Someone+Else:Home+Tape:Caf%C3%A9+Song:8",
        "spotify:local:The+Fixtures:Home+Tape:Another:8",
    ] {
        assert_eq!(music.find(other), FileMatch::Missing, "{other}");
    }
    assert_eq!(music.find("spotify:track:4uLU6hMCjMI75M1A2tKUQC"), FileMatch::NotALocalUri);
}

#[test]
fn two_files_that_fit_are_never_guessed_between() {
    let dir = tempfile::tempdir().unwrap();
    home_tape(dir.path());
    write_mp3(&dir.path().join("copy.mp3"), Some(Tags { artist: "The Fixtures", album: "Home Tape", title: "Café Song" }), 8.2);
    let music = MusicFolder::read(dir.path()).unwrap();
    assert!(matches!(music.find(TAPE), FileMatch::Ambiguous(files) if files.len() == 2));
}

#[test]
fn files_librespot_cant_play_say_why() {
    let dir = tempfile::tempdir().unwrap();
    write_mp3_at(&dir.path().join("48k.mp3"), Some(Tags { artist: "The Fixtures", album: "Home Tape", title: "Café Song" }), 8.2, 48_000);
    write_mp3(&dir.path().join("untagged.mp3"), None, 3.);
    std::fs::write(dir.path().join("lossless.m4a"), b"").unwrap();
    std::fs::write(dir.path().join("cover.jpg"), b"").unwrap();
    let music = MusicFolder::read(dir.path()).unwrap();
    assert!(music.files[0].unplayable.as_deref().unwrap().contains("48000 Hz"));
    let left_out: Vec<_> = music.left_out.iter().map(|(p, _)| p.file_name().unwrap().to_str().unwrap()).collect();
    assert_eq!(left_out, ["lossless.m4a", "untagged.mp3"]);
    let outcome = receiver(dir.path()).receive(transfer_request(&transfer_state(PLAYLIST, song(TAPE, "u"), 0, false)), NOW_MS);
    assert!(!outcome.accepted && outcome.account.contains("the file is here"), "{}", outcome.account);
}

/// A playlist as Spotify stores it, through Markify's own parser: local
/// songs keep their place and spelling, with or without a file
#[test]
fn matching_a_playlist_changes_nothing_in_it() {
    let dir = tempfile::tempdir().unwrap();
    home_tape(dir.path());
    let music = MusicFolder::read(dir.path()).unwrap();
    let uris = ["spotify:track:4uLU6hMCjMI75M1A2tKUQC", TAPE, "spotify:local:Gone::Lost%20Song:100", TAPE];
    let mut stored = SelectedListContent::new();
    let contents = stored.contents.mut_or_insert_default();
    contents.set_pos(0);
    contents.set_truncated(false);
    for uri in uris {
        stored.contents.mut_or_insert_default().items.push(Item { uri: Some(uri.into()), ..Default::default() });
    }
    let stored = SelectedListContent::parse_from_bytes(&stored.write_to_bytes().unwrap()).unwrap();
    let playlist = markify_core::api::playlists::parse_playlist(PLAYLIST, &stored);
    let found: Vec<bool> = playlist.items.iter().map(|i| music.find(&i.uri).file().is_some()).collect();
    assert_eq!(found, [false, true, false, true]);
    assert_eq!(playlist.items.iter().map(|i| i.uri.as_str()).collect::<Vec<_>>(), uris);
    // Markify shows them, and today marks every one unplayable
    assert!(!markify_core::api::metadata::local_track(TAPE).unwrap().playable);
}

/// The facts a live run logs, from a made-up cluster
#[test]
fn a_cluster_tells_what_each_device_takes_and_whats_restricted() {
    let own_id = device_id("test", Variant::TakesLocalFiles);
    let own = device_info(Variant::TakesLocalFiles, &own_id, "client");
    let mut other = device_info(Variant::StreamsOnly, "other", "client");
    other.name = "Speaker".into();
    other.disallow_transfer_reasons.push("made_up_reason".into());
    let state = librespot_protocol::player::PlayerState {
        context_uri: PLAYLIST.into(),
        track: MessageField::some(librespot_protocol::player::ProvidedTrack { uri: TAPE.into(), ..Default::default() }),
        ..Default::default()
    };
    let mut cluster = pb::Cluster {
        active_device_id: "other".into(),
        player_state: MessageField::some(state),
        device: [(own_id.clone(), own), ("other".to_string(), other)].into_iter().collect(),
        transfer_data: transfer_state(PLAYLIST, song(TAPE, "u"), 0, false).write_to_bytes().unwrap(),
        ..Default::default()
    };
    assert_eq!(cluster_facts::local_song_elsewhere(&cluster, &own_id).as_deref(), Some(TAPE));
    assert!(cluster_facts::supported_types(&cluster, &own_id).unwrap().iter().any(|t| t == LOCAL_FILES));
    let facts = cluster_facts::describe(&cluster, &own_id);
    assert_eq!(
        facts,
        [
            "device \"Probe: local files\" (this probe): plays audio/episode, audio/track, audio/local".to_string(),
            "device \"Speaker\" (active): plays audio/episode, audio/track; can't be transferred to (made_up_reason)".into(),
            format!("song {TAPE} from an ordinary playlist"),
            format!("stored transfer names {TAPE} from an ordinary playlist"),
        ]
    );
    assert!(!facts.concat().contains(&own_id), "ids stay out of the log");
    cluster.active_device_id.clear();
    assert_eq!(cluster_facts::local_song_elsewhere(&cluster, &own_id), None, "a leftover state isn't playing");
}

/// A playlist with both kinds: only the song playing counts, and a
/// catalogue song that's refused leaves the local one playing
#[test]
fn in_a_mixed_playlist_the_song_playing_decides() {
    let dir = tempfile::tempdir().unwrap();
    home_tape(dir.path());
    let catalogue = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";
    let gone = "spotify:local:Gone::Lost%20Song:100";
    let handed = |current: &str, uid: &str| {
        let mut state = transfer_state(PLAYLIST, song(current, uid), 0, false);
        let page = librespot_protocol::context_page::ContextPage {
            tracks: vec![song(catalogue, "1"), song(TAPE, "2"), song(gone, "3"), song(TAPE, "4")],
            ..Default::default()
        };
        state.current_session.as_mut().unwrap().context.as_mut().unwrap().pages.push(page);
        transfer_request(&state)
    };
    let mut receiver = receiver(dir.path());

    let outcome = receiver.receive(handed(catalogue, "1"), NOW_MS);
    assert!(!outcome.accepted && !outcome.handoff.unwrap().is_local_file());
    assert!(!receiver.is_active());

    let outcome = receiver.receive(handed(TAPE, "4"), NOW_MS);
    assert!(outcome.accepted);
    assert_eq!((outcome.handoff.unwrap().song_uid.as_str(), outcome.file), ("4", FileStatus::Exact), "the second copy in the playlist");

    let skip = play_request(json!({ "uri": PLAYLIST }), json!({ "skip_to": { "track_uri": catalogue, "track_uid": "1" } }));
    assert!(!receiver.receive(skip, NOW_MS).accepted);
    let outcome = receiver.receive(handed(gone, "3"), NOW_MS);
    assert_eq!((outcome.accepted, outcome.file), (false, FileStatus::Missing));
    let state = receiver.put_state(pb::PutStateReason::PLAYER_STATE_CHANGED, NOW_MS);
    let track = state.device.player_state.track.clone().unwrap();
    assert_eq!((track.uri.as_str(), track.uid.as_str(), state.is_active), (TAPE, "4", true));
}

#[test]
fn one_of_several_artists_is_enough() {
    let dir = tempfile::tempdir().unwrap();
    write_mp3(&dir.path().join("duet.mp3"), Some(Tags { artist: "The Fixtures; Someone", album: "Duets", title: "Both" }), 3.);
    let music = MusicFolder::read(dir.path()).unwrap();
    for artist in ["The+Fixtures", "Someone%2C+The+Fixtures"] {
        let found = music.find(&format!("spotify:local:{artist}:Duets:Both:3"));
        assert!(matches!(&found, FileMatch::ByTags { differences, .. } if differences.iter().any(|d| d.part == "artist")), "{found:?}");
    }
    let other = "spotify:local:Nobody:Duets:Both:3";
    assert_eq!(music.find(other), FileMatch::Missing);
    assert!(music.same_title(other)[0].contains("The Fixtures; Someone"), "the log says what nearly fit");
}

fn received(uri: &str, file: FileStatus, decoded_seconds: f64) -> ReceivedSong {
    let dir = tempfile::tempdir().unwrap();
    let handoff = receiver(dir.path()).receive(transfer_request(&transfer_state(PLAYLIST, song(uri, "secret-uid"), 0, false)), NOW_MS).handoff.unwrap();
    ReceivedSong { decoded_seconds, ..ReceivedSong::new(handoff, file) }
}

/// Spotify's half (it sent the song) is never taken for this Mac's (it played)
#[test]
fn receiving_a_song_isnt_decoding_it() {
    let told = |song| conclusions(&[Findings { songs: vec![song], ..Findings::new(Variant::TakesLocalFiles) }]).join("\n");
    for (file, words) in [(FileStatus::Missing, "no file was matched"), (FileStatus::Exact, "its file is here"), (FileStatus::Unplayable, "its file is here")] {
        let text = told(received(TAPE, file, 0.2));
        assert!(text.contains("RECEIVED, NOT DECODED: a local song from an ordinary playlist") && text.contains(words), "{text}");
        assert!(!text.contains("RECEIVED AND DECODED"));
    }
    let text = told(received(TAPE, FileStatus::ByTags(vec!["length"]), 12.));
    assert!(text.contains("RECEIVED AND DECODED: a local song from an ordinary playlist, 12 s"), "{text}");
    assert!(text.contains("RECEIVED: no local song from the Local Files list"));
    let catalogue = told(received("spotify:track:4uLU6hMCjMI75M1A2tKUQC", FileStatus::NotLookedFor, 0.));
    assert!(catalogue.contains("RECEIVED: no local song from an ordinary playlist"), "{catalogue}");
}

#[test]
fn the_report_has_no_names_or_ids_in_it() {
    let own_id = device_id("test", Variant::TakesLocalFiles);
    let mut speaker = device_info(Variant::StreamsOnly, "secret-id", "secret-client");
    speaker.name = "Secret Kitchen".into();
    speaker.disallow_transfer_reasons = vec!["not_supported".into(), "Secret Kitchen says no".into()];
    let cluster = pb::Cluster {
        active_device_id: "secret-id".into(),
        device: [(own_id.clone(), device_info(Variant::TakesLocalFiles, &own_id, "secret-client")), ("secret-id".into(), speaker)].into_iter().collect(),
        ..Default::default()
    };
    let mut run = Findings { own_id: own_id.clone(), registered: true, row: RowSeen::Selectable, ..Findings::new(Variant::TakesLocalFiles) };
    run.see(&cluster);
    run.songs = vec![received(TAPE, FileStatus::Exact, 9.), received("spotify:local:Gone::Lost%20Song:100", FileStatus::Missing, 0.), received(TAPE, FileStatus::Exact, 0.)];
    let told = report(&[run], None);
    let text = told.to_string();
    for private in ["Secret", "secret", own_id.as_str(), "Fixtures", "Tape", "Lost", "37i9", "spotify:", PHONE] {
        assert!(!text.contains(private), "{private:?} is in {text}");
    }
    let run = &told["runs"][0];
    assert_eq!(run["received"].as_array().unwrap().iter().map(|r| r["song"].as_str().unwrap()).collect::<Vec<_>>(), ["song-1", "song-2", "song-1"]);
    assert_eq!((&run["received"][0]["decoded"], &run["received"][1]["file"]), (&json!(true), &json!("missing")));
    let other = run["devices"].as_array().unwrap().iter().find(|d| d["device"] == "device-1").unwrap();
    assert_eq!(other["transfer_refusals"], json!(["not_supported", "(not shown)"]));
    assert_eq!(other["takes_local_files"], json!(false));
}

/// The conclusions never claim what the runs didn't see
#[test]
fn an_empty_run_settles_nothing() {
    let run = |variant, row| Findings { row, ..Findings::new(variant) };
    let nothing = conclusions(&[]).join("\n");
    assert!(nothing.contains("ROW: open") && nothing.contains("CAUTION") && !nothing.contains("DECODED"));
    let half = conclusions(&[run(Variant::TakesLocalFiles, RowSeen::Selectable)]).join("\n");
    assert!(half.contains("ROW: open"), "one probe alone isn't a comparison");
    let unlisted = conclusions(&[run(Variant::StreamsOnly, RowSeen::NotListed), run(Variant::TakesLocalFiles, RowSeen::Selectable)]);
    assert!(unlisted[0].contains("can't be compared"));
}
