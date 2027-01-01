//! The whole window with music files of its own: listed, searched, and
//! played in turn with a pretend Spotify's songs, into no sound.
//! `cargo test -p markify --features screenshots local_files_tests`

use crate::app::*;
use crate::interact::MenuEntry;
use crate::playlist_tests::Run;
use crate::session::{self, example_setup, Playback};
use gpui_kit::*;
use markify_core::connect::fake::{FakeSpeaker, FakeSpotify, PHONE_ID, SOLOIST_ID};
use markify_core::connect::{link, Connect, Options};
use markify_core::local_files::{is_local, LocalSongs, LOCAL_FILES};
use markify_core::player::{Command, Rename, RestartNow};
use markify_core::queue::Repeat;
use markify_core::*;
use markify_local_files::synthetic::{write_mp3, Ears, SongTags};
use markify_lyrics::source::{LyricsSource, TrackQuery};
use markify_lyrics::Lyrics;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long everything plays, in seconds
const SHORT: f64 = 1.2;

fn write(folder: &Path, file: &str, title: &str) {
    write_mp3(&folder.join(file), Some(SongTags { artist: "Nora Vale", album: "Tapes", title }), SHORT, 44_100, Ears::Stereo);
}

struct Window {
    run: Run,
    spotify: FakeSpotify,
    speaker: FakeSpeaker,
    folder: tempfile::TempDir,
}

/// The place of the playlist with files in it, in the library's list
const MIXED: usize = 1;

impl Window {
    fn new() -> Window {
        Window::with(Playback::Ready, |_| {})
    }

    /// `playback`: whether Markify's own speaker is set up
    fn with(playback: Playback, prepare: impl FnOnce(&FakeSpotify) + 'static) -> Window {
        let folder = tempfile::tempdir().unwrap();
        for (file, title) in [("1.mp3", "First Light"), ("2.mp3", "Salt"), ("3.mp3", "Lanterns")] {
            write(folder.path(), file, title);
        }
        let songs = LocalSongs::new(folder.path().into(), None);
        let spotify = FakeSpotify::new();
        let speaker = FakeSpeaker::on(&spotify, SOLOIST_ID, SOLOIST_ID);
        let (fake, own) = (spotify.clone(), speaker.clone());
        let run = Run::with(move |start| {
            let source = start.source;
            let known: Vec<Track> = source.playlists().unwrap().iter().flat_map(|p| source.playlist(&p.uri).unwrap().tracks).collect();
            for t in &known {
                fake.set_duration(&t.uri, (SHORT * 1000.) as i64);
            }
            fake.play_through();
            prepare(&fake);
            let speaker = (playback == Playback::Ready).then(|| own.make());
            let resolve: markify_core::connect::Resolve = Arc::new(move |uris: &[String]| uris.iter().filter_map(|u| known.iter().find(|t| t.uri == *u).cloned()).collect());
            let connect = Connect::start(Arc::new(fake.clone()), Options { device_id: link::observer_id(), resolve: Some(resolve) });
            connect.wait_for(Duration::from_secs(10), |s| s.online).expect("online");
            session::Start { playback, ..session::fixture_with_files(source, &songs, connect, speaker) }
        });
        let mut window = Window { run, spotify, speaker, folder };
        window.run.wait_for("the folder is read", |app| app.library.loaded && app.local_songs.as_ref().unwrap().contents().read && app.library.playlists[0].track_count == 3);
        window
    }

    /// Until `uri` has started
    fn hear(&mut self, uri: &str) {
        self.run.wait_for(uri, |app| app.now.is_current(uri) && app.now.playing && !app.now.loading && app.now.position_ms() > 30);
        // Never both
        assert_eq!(self.spotify.is_playing(), !is_local(uri), "{uri}");
    }

    fn open_local_files(&mut self) -> Playlist {
        self.run.act(|app, _, cx| app.navigate(Route::Playlist(LOCAL_FILES.into()), cx));
        self.run.settle();
        self.run.page()
    }

    /// Another name for this Mac, typed in Settings and saved with ↩
    fn save_name(&mut self, name: &str) {
        self.keys("cmd-,");
        self.run.act(|app, window, cx| app.type_speaker_name(name, window, cx));
        self.keys("cmd-,");
        self.keys("enter");
    }

    fn keys(&mut self, keys: &str) {
        self.run.cx.simulate_keystrokes(keys);
    }

    fn menu(&mut self) -> Vec<String> {
        let label = |e: &MenuEntry| match e {
            MenuEntry::Item(label, ..) | MenuEntry::Submenu(label, _) => Some(label.clone()),
            _ => None,
        };
        self.run.act(|app, _, _| app.context_menu.take().expect("a menu").entries.iter().filter_map(label).collect())
    }

    /// Nothing Spotify was asked names a file
    fn told_spotify_nothing(&self) {
        let said = format!("{:?} {:?}", self.spotify.requests(), self.spotify.commands());
        for word in ["spotify:local", "Nora", "First Light", "First+Light", "Salt", "Lanterns", "markify:"] {
            assert!(!said.contains(word), "Spotify was told of {word}");
        }
    }
}

#[::core::prelude::v1::test]
fn a_playlist_plays_through_with_the_files_in_it() {
    let mut w = Window::new();
    let page = w.run.open(MIXED);
    let order: Vec<Track> = page.tracks.iter().filter(|t| t.playable).take(7).cloned().collect();
    let files: Vec<bool> = order.iter().map(|t| is_local(&t.uri)).collect();
    assert_eq!(files, [false, true, true, false, false, true, false], "two files in a row, and one that's missing and one that's unclear left out");
    w.run.act(|app, _, _| app.sel.single(0));
    w.keys("enter");
    for t in &order {
        w.hear(&t.uri);
        assert_eq!(w.run.act(|app, _, _| app.now.context_uri.clone()), Some(page.uri.clone()));
    }
    w.told_spotify_nothing();
}

#[::core::prelude::v1::test]
fn the_controls_work_on_files_and_across_them() {
    let mut w = Window::new();
    let page = w.run.open(MIXED);
    let at = |i: usize| page.tracks[i].uri.clone();
    w.run.act(|app, _, cx| app.play_row(1, cx));
    w.hear(&at(1));
    w.keys("space");
    w.run.wait_for("paused", |app| !app.now.playing);
    let paused_at = w.run.act(|app, _, _| app.now.position_ms());
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(w.run.act(|app, _, _| app.now.position_ms()), paused_at);
    w.run.act(|app, _, _| app.send(Command::Seek(600)));
    w.run.wait_for("moved", |app| app.now.position_ms() == 600 && !app.now.playing);
    w.keys("space");
    w.run.wait_for("on from there", |app| app.now.playing && app.now.position_ms() > 620);
    // Repeat keeps the file, and the next press leaves it
    w.run.act(|app, _, _| app.send(Command::Repeat(Repeat::One)));
    w.run.wait_for("again from the start", |app| app.now.position_ms() < 400);
    assert!(w.run.act(|app, _, _| app.now.is_current(&page.tracks[1].uri)));
    w.run.act(|app, _, _| app.send(Command::Repeat(Repeat::Off)));
    w.keys("cmd-right");
    w.hear(&at(2));
    w.keys("cmd-right");
    w.hear(&at(3));
    w.keys("cmd-left");
    w.hear(&at(2));
    // A file queued by hand comes before the playlist goes on
    w.run.act(|app, _, _| app.sel.single(7));
    w.keys("alt-enter");
    w.run.wait_for("queued", |app| app.now.manual == 1);
    w.hear(&at(7));
    w.hear(&at(3));
    w.told_spotify_nothing();
}

#[::core::prelude::v1::test]
fn files_play_without_a_speaker_for_spotify() {
    let mut w = Window::with(example_setup(), |_| {});
    let page = w.open_local_files();
    assert_eq!(page.tracks.len(), 3);
    w.run.act(|app, _, _| app.sel.single(0));
    w.keys("enter");
    w.hear(&page.tracks[0].uri);
    // The media keys reach it
    assert!(w.run.act(|app, _, _| app.media_keys_reach()));
    w.hear(&page.tracks[1].uri);
    // Queued from a page, too
    w.run.act(|app, _, _| app.sel.single(0));
    w.keys("alt-enter");
    w.hear(&page.tracks[0].uri);
    w.hear(&page.tracks[2].uri);
    w.run.wait_for("the end", |app| !app.now.playing);
    // Spotify's songs still ask for the setup
    w.run.act(|app, _, _| app.toast = None);
    w.run.open(MIXED);
    w.run.act(|app, _, cx| app.play_row(0, cx));
    assert!(w.run.toast().contains("setup"), "{}", w.run.toast());
    w.told_spotify_nothing();
}

#[::core::prelude::v1::test]
fn what_plays_on_the_phone_is_left_alone() {
    let album = markify_core::fixture::Fixture::generate(1).saved_albums().unwrap()[0].uri.clone();
    let songs: Vec<String> = markify_core::fixture::Fixture::generate(1).album(&album).unwrap().tracks.into_iter().map(|t| t.uri).collect();
    let playing = songs[0].clone();
    let mut w = Window::with(Playback::Ready, move |spotify| {
        spotify.set_duration(&songs[0], 600_000);
        spotify.add_context(&album, songs);
        spotify.play_on(PHONE_ID, &album, 0, 1_000, true);
    });
    w.run.wait_for("the phone shows", |app| app.playing_elsewhere().is_some());
    w.open_local_files();
    w.run.act(|app, _, cx| app.play_row(0, cx));
    w.run.wait_for("a word about it", |app| app.toast.is_some());
    assert_eq!(w.run.toast(), "Local files only play on this Mac");
    assert_eq!((w.spotify.active().as_deref(), w.spotify.current()), (Some(PHONE_ID), Some(playing)));
    assert!(w.spotify.is_playing() && w.spotify.commands().is_empty());
}

#[::core::prelude::v1::test]
fn rows_menus_and_search_know_a_file() {
    let mut w = Window::new();
    let listed = w.run.listed();
    assert_eq!(listed[0], (LOCAL_FILES.to_string(), "Local Files".to_string()));
    let page = w.run.open(MIXED);
    let why = |w: &mut Window, i: usize| {
        let t = page.tracks[i].clone();
        w.run.act(move |app, _, _| (t.playable, app.why_unavailable(&t).short))
    };
    assert!(page.tracks[1].playable && page.tracks[9].uri == page.tracks[1].uri, "a song that's there twice");
    assert_eq!(why(&mut w, 4), (false, "No file"));
    let menu_of = |w: &mut Window, i: usize| {
        w.run.act(|app, _, cx| app.row_menu(i, point(px(1.), px(1.)), cx));
        w.menu()
    };
    assert_eq!(menu_of(&mut w, 1), ["Play", "Play next", "Add to queue", "Show in Finder"]);
    assert!(menu_of(&mut w, 0).contains(&"Copy song link".to_string()));
    assert_eq!(menu_of(&mut w, 4), ["Play", "Play next", "Add to queue"], "no file to show");
    w.run.act(|app, _, cx| app.sidebar_menu(Route::Playlist(LOCAL_FILES.into()), point(px(1.), px(1.)), cx));
    assert_eq!(w.menu(), ["Play", "Play next", "Add to queue", "Open Local Files", "Choose folder…", "Rescan", "Show in Finder"]);
    w.run.act(|app, _, cx| app.play_row(1, cx));
    w.hear(&page.tracks[1].uri);
    w.run.act(|app, _, cx| app.now_menu(point(px(1.), px(1.)), cx));
    assert!(!w.menu().iter().any(|l| l.contains("link") || l.starts_with("Go to")));

    let found = |w: &mut Window, query: &str| {
        let query = query.to_string();
        w.run.act(|app, _, cx| {
            app.navigate(Route::LibrarySearch, cx);
            app.run_library_search(query, cx);
        });
        w.run.settle();
        w.run.act(|app, _, _| app.lib_search.results.clone().unwrap())
    };
    assert!(found(&mut w, "lanterns").tracks.iter().any(|t| t.name == "Lanterns" && t.playable));
    assert!(found(&mut w, "nora").tracks.len() >= 3);
    assert_eq!(found(&mut w, "local files").playlists[0].uri, LOCAL_FILES);
    // Spotify's own search is asked with what's typed, and no file is in it
    w.run.act(|app, _, cx| app.run_search("lanterns".into(), cx));
    w.run.settle();
    assert!(w.run.act(|app, _, _| app.search.results.as_ref().unwrap().tracks.iter().all(|t| !is_local(&t.uri))));
}

#[::core::prelude::v1::test]
fn the_folder_read_again_changes_what_shows() {
    let mut w = Window::new();
    w.run.open(MIXED);
    // The song that was missing turns up, and another goes
    write_mp3(&w.folder.path().join("found.mp3"), Some(SongTags { artist: "Nora Vale", album: "Kitchen Tapes", title: "The One That Got Away" }), 201., 44_100, Ears::Stereo);
    std::fs::remove_file(w.folder.path().join("2.mp3")).unwrap();
    // Two takes of a song the playlist names no album of
    for (file, album, seconds) in [("live.mp3", "Live", 198.), ("demo.mp3", "Demos", 197.)] {
        write_mp3(&w.folder.path().join(file), Some(SongTags { artist: "Harbour Lights", album, title: "Winter Song" }), seconds, 44_100, Ears::Stereo);
    }
    w.run.act(|app, _, cx| app.rescan_local_files(cx));
    w.run.wait_for("the page follows", |app| matches!(&app.page, Page::Playlist(p) if p.tracks[4].playable && !p.tracks[2].playable));
    let either = w.run.page().tracks[6].clone();
    assert!(!either.playable);
    assert_eq!(w.run.act(|app, _, _| app.why_unavailable(&either).short), "Several files match");
    let page = w.open_local_files();
    assert_eq!(page.tracks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["First Light", "Lanterns", "Winter Song", "The One That Got Away", "Winter Song"]);
    // Another folder, and then none
    let other = tempfile::tempdir().unwrap();
    write(other.path(), "a.mp3", "Elsewhere");
    w.run.act(|app, _, _| app.local_songs.as_ref().unwrap().choose_folder(other.path().into()));
    w.run.wait_for("the other folder", |app| matches!(&app.page, Page::Playlist(p) if p.tracks.len() == 1 && p.tracks[0].name == "Elsewhere"));
    drop(other);
    w.run.act(|app, _, cx| app.rescan_local_files(cx));
    w.run.wait_for("no folder", |app| matches!(&app.page, Page::Playlist(p) if p.tracks.is_empty()) && app.library.playlists[0].track_count == 0);
    assert!(w.run.act(|app, _, cx| app.local_files_state(cx).is_some()));
}

#[::core::prelude::v1::test]
fn renaming_this_mac_while_a_file_plays_stops_nothing() {
    let mut w = Window::new();
    let page = w.run.open(MIXED);
    w.run.act(|app, _, cx| app.play_row(2, cx));
    w.hear(&page.tracks[2].uri);
    w.save_name("Attic");
    w.run.wait_for("renaming", |app| matches!(app.now.rename, Some(Rename::UnderWay(_))));
    w.speaker.ends_for_rename();
    assert!(w.run.act(|app, _, _| app.route == Route::Settings && app.now.is_current(&page.tracks[2].uri) && app.now.playing));
    // Spotify's song after it waits
    w.run.wait_for("the next one waits", |app| app.now.is_current(&page.tracks[3].uri) && app.now.loading);
    assert!(w.spotify.commands().is_empty());
    w.speaker.comes_up_as(SOLOIST_ID);
    w.hear(&page.tracks[3].uri);
    assert!(w.run.act(|app, _, _| app.now.rename.is_none() && app.now.speaker_name.as_ref().unwrap().as_str() == "Attic" && app.toast.is_none()));
    w.told_spotify_nothing();
}

#[::core::prelude::v1::test]
fn renaming_this_mac_over_a_mixed_playlist_keeps_its_place() {
    let mut w = Window::new();
    let page = w.run.open(MIXED);
    let (first, file) = (page.tracks[0].uri.clone(), page.tracks[1].uri.clone());
    w.spotify.set_duration(&first, 60_000);
    w.run.act(|app, _, cx| app.play_row(0, cx));
    w.hear(&first);
    w.save_name("Attic");
    w.run.wait_for("the name waits", |app| matches!(app.now.rename, Some(Rename::Waiting { restart_now: RestartNow::CutsOffASong, .. })));
    w.run.act(|app, _, cx| app.press_rename_now(cx));
    w.run.wait_for("renaming", |app| matches!(app.now.rename, Some(Rename::UnderWay(_))));
    w.speaker.ends_for_rename();
    w.run.wait_for("the song stopped", |app| !app.now.playing);
    w.run.act(|app, _, _| assert!(app.now.is_current(&first) && app.now.upcoming[0].uri == file && app.now.context_uri.as_deref() == Some(&page.uri)));
    // Space asks for it again, and takes that back
    w.keys("space");
    w.run.wait_for("it waits", |app| app.now.playing && app.now.loading);
    w.keys("space");
    w.run.wait_for("taken back", |app| !app.now.playing && !app.now.loading);
    // The file needs no speaker
    w.keys("cmd-right");
    w.hear(&file);
    w.speaker.comes_up_as(SOLOIST_ID);
    w.hear(&page.tracks[2].uri);
    w.hear(&page.tracks[3].uri);
    w.told_spotify_nothing();
}

/// Keeps what it's asked for
#[derive(Default)]
struct Asked(Mutex<Vec<String>>);

impl LyricsSource for Asked {
    fn name(&self) -> &str {
        "asked"
    }
    fn fetch(&self, query: &TrackQuery) -> anyhow::Result<Option<Lyrics>> {
        self.0.lock().unwrap().push(format!("{} {}", query.uri, query.title));
        Ok(None)
    }
}

#[::core::prelude::v1::test]
fn nobody_is_asked_for_a_files_lyrics() {
    let mut w = Window::new();
    let asked = Arc::new(Asked::default());
    w.run.cx.update(|_, cx| crate::views::lyrics::set_source(cx, asked.clone()));
    let page = w.run.open(MIXED);
    w.run.act(|app, _, cx| app.play_row(0, cx));
    w.hear(&page.tracks[0].uri);
    w.run.act(|app, _, cx| app.toggle_lyrics(cx));
    for i in [0, 1, 2, 3] {
        w.hear(&page.tracks[i].uri);
        for _ in 0..20 {
            w.run.cx.executor().advance_clock(Duration::from_millis(100));
            w.run.settle();
        }
    }
    let asked = asked.0.lock().unwrap();
    assert!(asked.iter().any(|a| a.starts_with(&page.tracks[0].uri)), "Spotify's songs are looked up: {asked:?}");
    assert!(asked.iter().all(|a| !a.contains("spotify:local")), "{asked:?}");
}
