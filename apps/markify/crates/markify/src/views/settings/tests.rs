//! The Settings page in the whole app, its name kept in a throwaway folder:
//! `cargo test -p markify --features screenshots views::settings`

use super::*;
use crate::account::{Account, Dirs};
use crate::playlist_tests::Run;
use crate::session::{self, Start};
use markify_core::connect::fake::SPEAKER_NAME;
use std::time::{Duration, Instant};

const LONGEST: usize = 63;

struct OnSettings {
    run: Run,
    kept: KeptSpeakerName,
    /// Where the name is kept
    support: tempfile::TempDir,
}

impl OnSettings {
    /// Started as `with` changes the fixture's start, then ⌘, pressed
    fn with(with: impl FnOnce(Start) -> Start) -> OnSettings {
        let support = tempfile::tempdir().unwrap();
        let kept = KeptSpeakerName::within(support.path(), SpeakerName::new(SPEAKER_NAME).unwrap());
        let mut run = Run::with(with);
        run.act(|app, window, cx| app.settings = Some(Settings::new(kept.clone(), window, cx)));
        run.cx.simulate_keystrokes("cmd-,");
        let mut on = OnSettings { run, kept, support };
        assert_eq!(on.route(), Route::Settings);
        on
    }

    fn new() -> OnSettings {
        OnSettings::with(|start| start)
    }

    /// Over a pretend Spotify, playing as `mode` says
    /// (`crate::elsewhere::fixture_player`)
    fn connected(mode: &str) -> OnSettings {
        let mut on = OnSettings::with(|mut start| {
            start.player = session::fixture_connect_player(mode, start.source.clone(), None).unwrap();
            start
        });
        on.wait("this Mac's speaker is there", |app| app.now.devices.iter().any(|d| d.ours));
        on
    }

    fn route(&mut self) -> Route {
        self.run.act(|app, _, _| app.route.clone())
    }

    fn typed(&mut self) -> String {
        self.run.act(|app, _, cx| app.settings.as_ref().unwrap().name_field.text(cx))
    }

    fn typing(&mut self) -> bool {
        self.run.act(|app, window, cx| app.typing(window, cx))
    }

    fn kept(&self) -> String {
        self.kept.name().to_string()
    }

    /// What the page says of a name that isn't shown yet, and its button
    fn status(&mut self) -> Option<(String, Option<&'static str>)> {
        self.run.act(|app, _, _| app.speaker_name_status().map(|(status, now)| (status, now.map(|now| now.label))))
    }

    /// ⌘, again, the name typed over the one there
    fn type_name(&mut self, name: &str) {
        self.run.cx.simulate_keystrokes("cmd-,");
        assert!(self.typing());
        if name.is_empty() {
            self.run.cx.simulate_keystrokes("backspace");
        } else {
            self.run.cx.simulate_input(name);
        }
    }

    /// What the app sends the player while `act` runs, kept from it
    fn sent(&mut self, act: impl FnOnce(&mut OnSettings)) -> Vec<Command> {
        self.run.act(|app, _, _| *app.held_back.borrow_mut() = Some(Vec::new()));
        act(self);
        self.run.act(|app, _, _| app.held_back.borrow_mut().take().unwrap())
    }

    /// The player runs on a thread of its own
    fn wait(&mut self, what: &str, there: impl Fn(&MarkifyApp) -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            self.run.cx.executor().advance_clock(Duration::from_millis(60));
            self.run.settle();
            if self.run.act(|app, _, _| there(app)) {
                return;
            }
            assert!(Instant::now() < until, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// This Mac's name in the devices menu
    fn shown(app: &MarkifyApp) -> Option<&str> {
        app.now.devices.iter().find(|d| d.ours).map(|d| d.name.as_str())
    }
}

fn renames(sent: &[Command]) -> Vec<(String, bool)> {
    sent.iter()
        .filter_map(|c| match c {
            Command::RenameSpeaker { name, even_if_playing } => Some((name.to_string(), *even_if_playing)),
            _ => None,
        })
        .collect()
}

#[::core::prelude::v1::test]
fn it_is_a_page_like_the_others() {
    let mut on = OnSettings::new();
    assert!(!on.typing(), "opening it takes no keys from the app");
    on.run.cx.simulate_keystrokes("cmd-[");
    assert_eq!(on.route(), Route::Home);
    on.run.cx.simulate_keystrokes("cmd-]");
    assert_eq!(on.route(), Route::Settings);
    on.run.cx.simulate_keystrokes("escape");
    assert_eq!(on.route(), Route::Home);
    // From ⌘K too, whose ↩, still held, neither saves nor types
    on.run.cx.simulate_keystrokes("cmd-k");
    on.run.cx.simulate_input("settings");
    on.run.press("enter", false);
    assert_eq!(on.route(), Route::Settings);
    let sent = on.sent(|on| on.run.hold("enter"));
    assert!(renames(&sent).is_empty());
    assert_eq!((on.typed(), on.kept()), (SPEAKER_NAME.into(), SPEAKER_NAME.into()));
}

#[::core::prelude::v1::test]
fn typing_keeps_the_keys_and_what_is_unsaved_stays() {
    let mut on = OnSettings::new();
    on.type_name("");
    let sent = on.sent(|on| on.run.cx.simulate_input("q l Den"));
    assert_eq!(on.typed(), "q l Den");
    assert!(sent.is_empty(), "space plays nothing");
    assert!(on.run.act(|app, _, _| !app.queue_open && !app.lyrics_open));
    // Esc leaves the field, then the page; nothing typed is lost or saved
    on.run.cx.simulate_keystrokes("escape");
    assert!(!on.typing());
    assert_eq!((on.route(), on.typed()), (Route::Settings, "q l Den".into()));
    on.run.cx.simulate_keystrokes("escape");
    assert_eq!(on.route(), Route::Home);
    on.run.cx.simulate_keystrokes("cmd-,");
    assert_eq!((on.typed(), on.kept()), ("q l Den".into(), SPEAKER_NAME.into()));
    // Left with the field still typed in: the keys are the app's again
    on.type_name("Attic");
    on.run.cx.simulate_keystrokes("cmd-1");
    on.run.settle();
    assert!(!on.typing());
    on.run.cx.simulate_keystrokes("cmd-, cmd-,");
    assert_eq!(on.typed(), "Attic");
    let sent = on.sent(|on| on.run.cx.simulate_keystrokes("enter"));
    assert_eq!(renames(&sent), [("Attic".to_string(), false)]);
    assert_eq!((on.kept(), on.typing()), ("Attic".into(), false));
    // Cancel goes back to the name that's kept
    on.type_name("Cellar");
    on.run.act(|app, window, cx| app.cancel_speaker_name(window, cx));
    assert_eq!((on.typed(), on.kept()), ("Attic".into(), "Attic".into()));
}

#[::core::prelude::v1::test]
fn the_name_shown_is_the_name_kept() {
    let mut on = OnSettings::new();
    let long = "é".repeat(LONGEST);
    let cut = "é".repeat(LONGEST / 2);
    for (typed, kept) in [("  --Sam’s   den ", "Sam’s den"), (&long, cut.as_str()), ("", SPEAKER_NAME), ("Den", "Den"), ("--", SPEAKER_NAME)] {
        on.type_name(typed);
        let said = on.run.act(|app, _, cx| app.settings.as_ref().unwrap().unsaved_name(cx).map(|n| n.to_string()));
        assert_eq!(said.as_deref(), Some(kept), "{typed}: said before it's saved");
        let sent = on.sent(|on| on.run.cx.simulate_keystrokes("enter"));
        assert_eq!(renames(&sent), [(kept.to_string(), false)], "{typed}");
        assert_eq!((on.typed(), on.kept()), (kept.into(), kept.into()), "{typed}");
    }
    assert!(!on.support.path().join("speaker-name").exists(), "the default isn't kept, so it follows the computer's name");
    // Nothing new: nothing to save, and nothing to restart for
    on.type_name(SPEAKER_NAME);
    let sent = on.sent(|on| on.run.cx.simulate_keystrokes("enter"));
    assert!(renames(&sent).is_empty());
}

#[::core::prelude::v1::test]
fn a_name_that_cannot_be_saved_stays_typed_and_says_so() {
    let mut on = OnSettings::new();
    // A file where the folder should be
    let blocked = on.support.path().join("blocked");
    std::fs::write(&blocked, b"x").unwrap();
    let kept = KeptSpeakerName::within(&blocked, SpeakerName::new(SPEAKER_NAME).unwrap());
    on.run.act(|app, window, cx| app.settings = Some(Settings::new(kept, window, cx)));
    on.type_name("Den");
    let sent = on.sent(|on| on.run.cx.simulate_keystrokes("enter"));
    assert!(renames(&sent).is_empty(), "Spotify never shows a name that isn't kept");
    assert_eq!(on.typed(), "Den");
    let problem = |on: &mut OnSettings| on.run.act(|app, _, _| app.settings.as_ref().unwrap().problem.clone());
    assert!(problem(&mut on).unwrap().starts_with("Couldn’t save the name: "));
    // Tried again once it can be
    std::fs::remove_file(&blocked).unwrap();
    std::fs::create_dir(&blocked).unwrap();
    let sent = on.sent(|on| on.run.act(|app, window, cx| app.save_speaker_name(window, cx)));
    assert_eq!(renames(&sent), [("Den".to_string(), false)]);
    assert_eq!(problem(&mut on), None);
}

#[::core::prelude::v1::test]
fn it_opens_whatever_else_is_open() {
    // Lyrics and Now Playing need a song
    let mut on = OnSettings::connected("here");
    on.wait("it plays", |app| app.now.track.is_some());
    let opens = |on: &mut OnSettings, over: &str, is_open: &dyn Fn(&MarkifyApp, &App) -> bool| {
        on.run.settle();
        assert!(on.run.act(|app, _, cx| is_open(app, cx)), "{over} is open");
        on.run.cx.simulate_keystrokes("cmd-,");
        on.run.settle();
        on.run.act(|app, _, cx| assert!(app.route == Route::Settings && !is_open(app, cx) && !app.page_covered(cx), "over {over}"));
        on.run.cx.simulate_keystrokes("cmd-1");
    };
    on.run.cx.simulate_keystrokes("cmd-1 cmd-k");
    opens(&mut on, "⌘K", &|app, _| app.palette.is_some());
    on.run.cx.simulate_keystrokes("cmd-2");
    on.run.cx.simulate_input("mus");
    opens(&mut on, "Search", &|app, _| app.route == Route::Search);
    on.run.act(|app, _, cx| app.toggle_lyrics(cx));
    opens(&mut on, "lyrics", &|app, _| app.lyrics_open);
    on.run.act(|app, window, cx| app.open_now_playing(window, cx));
    opens(&mut on, "Now Playing", &|app, cx| app.now_playing_open(cx));
    // Lyrics opened over a half-typed name take the keys, and leave the name
    on.run.cx.simulate_keystrokes("cmd-,");
    on.type_name("Den");
    on.run.act(|app, _, cx| app.toggle_lyrics(cx));
    on.run.settle();
    assert!(!on.typing());
    on.run.act(|app, _, cx| app.close_lyrics(cx));
    assert_eq!(on.typed(), "Den");
    // So does a playlist being made; ⌘, in its field goes to Settings, as
    // ⌘1 and the rest go to theirs
    on.run.cx.simulate_keystrokes("cmd-n");
    on.run.cx.simulate_input("Half made");
    assert_eq!(on.typed(), "Den");
    opens(&mut on, "a new playlist", &|app, _| app.playlist_dialog.is_some());
}

/// Signing out is asked over the page, whose field gives up the keys
#[::core::prelude::v1::test]
fn return_answers_the_sign_out_question_not_the_field() {
    let mut on = OnSettings::with(|mut start| {
        let nowhere = tempfile::tempdir().unwrap();
        start.account = Some(Account { dirs: Dirs::within(nowhere.path()), close: Box::new(|| {}) });
        start
    });
    on.type_name("Den");
    on.run.act(|app, window, cx| app.ask_sign_out(window, cx));
    on.run.settle();
    assert!(!on.typing());
    let sent = on.sent(|on| on.run.cx.simulate_keystrokes("cmd-, escape"));
    assert!(renames(&sent).is_empty());
    assert!(on.run.act(|app, _, _| app.sign_out.is_none()));
    assert_eq!((on.typed(), on.kept()), ("Den".into(), SPEAKER_NAME.into()));
}

#[::core::prelude::v1::test]
fn with_nothing_playing_spotify_shows_the_name_at_once() {
    let mut on = OnSettings::connected("none");
    assert_eq!(on.status(), None);
    on.type_name("Den");
    on.run.cx.simulate_keystrokes("enter");
    on.wait("the speaker restarts", |app| matches!(app.now.rename, Some(Rename::UnderWay(_))));
    assert_eq!(on.status(), Some(("Renaming…".into(), None)));
    on.wait("the devices menu has it", |app| app.now.rename.is_none() && OnSettings::shown(app) == Some("Den"));
    assert_eq!(on.status(), None);
}

#[::core::prelude::v1::test]
fn a_song_playing_here_makes_the_name_wait_or_stops_when_told_to() {
    let mut on = OnSettings::connected("here");
    on.wait("it plays", |app| app.now.playing && app.now.device.as_ref().is_some_and(|d| d.ours));
    on.type_name("Den");
    on.run.cx.simulate_keystrokes("enter");
    on.wait("the name waits", |app| matches!(app.now.rename, Some(Rename::Waiting { .. })));
    let waits = "A song is playing, so “Den” takes effect when Markify restarts.";
    // Still there when the page is opened again
    on.run.cx.simulate_keystrokes("cmd-1 cmd-,");
    assert_eq!(on.status(), Some((waits.into(), Some("Stop the song and rename"))));
    assert_eq!(on.typed(), "Den");
    assert!(on.run.act(|app, _, _| app.now.playing && OnSettings::shown(app) == Some(SPEAKER_NAME)));
    on.run.act(|app, _, cx| app.press_rename_now(cx));
    on.wait("the devices menu has it", |app| app.now.rename.is_none() && OnSettings::shown(app) == Some("Den"));
    assert_eq!(on.status(), None);
}

/// Taken back before it was used: nothing waits any more
#[::core::prelude::v1::test]
fn back_to_the_name_it_has_nothing_waits() {
    let mut on = OnSettings::connected("here");
    on.wait("it plays", |app| app.now.playing);
    on.type_name("Den");
    on.run.cx.simulate_keystrokes("enter");
    on.wait("the name waits", |app| app.now.rename.is_some());
    on.type_name("");
    on.run.cx.simulate_keystrokes("enter");
    on.wait("nothing waits", |app| app.now.rename.is_none());
    assert!(on.run.act(|app, _, _| app.now.playing));
    assert_eq!(on.kept(), SPEAKER_NAME);
}

/// "Rename now" is about nothing playing. A song that started since the
/// button was drawn isn't stopped, and the page says it plays.
#[::core::prelude::v1::test]
fn only_a_button_that_says_so_stops_a_song() {
    let mut on = OnSettings::connected("here");
    on.wait("it plays", |app| app.now.playing && app.now.device.as_ref().is_some_and(|d| d.ours));
    on.type_name("Den");
    on.run.cx.simulate_keystrokes("enter");
    let waits = |restart: RestartNow| move |app: &MarkifyApp| matches!(app.now.rename, Some(Rename::Waiting { restart_now, .. }) if restart_now == restart);
    on.wait("the name waits for the song", waits(RestartNow::CutsOffASong));
    on.run.act(|app, _, _| app.send(Command::Pause));
    on.wait("the name waits for nothing", waits(RestartNow::CutsNothingOff));
    assert_eq!(on.status(), Some(("“Den” takes effect when Markify restarts.".into(), Some("Rename now"))));
    // Played again, and pressed before the app has heard of it
    on.run.act(|app, _, _| app.player.send(Command::Play));
    let until = Instant::now() + Duration::from_secs(10);
    while !on.run.act(|app, _, _| app.player.state().playing) {
        assert!(Instant::now() < until, "it doesn't play");
        std::thread::sleep(Duration::from_millis(5));
    }
    on.run.act(|app, _, cx| {
        assert_eq!(app.speaker_name_status().unwrap().1.unwrap().label, "Rename now");
        app.press_rename_now(cx);
    });
    on.wait("the page says a song plays", waits(RestartNow::CutsOffASong));
    assert!(on.run.act(|app, _, _| app.now.playing && OnSettings::shown(app) == Some(SPEAKER_NAME)));
}

/// Refused while the renamed speaker restarts, a song isn't "Added to queue",
/// also when the same thing was just said about another press
#[::core::prelude::v1::test]
fn a_refused_song_is_never_said_to_be_queued() {
    let mut on = OnSettings::connected("none");
    let songs = on.run.open(0).tracks;
    on.run.cx.simulate_keystrokes("cmd-,");
    on.type_name("Den");
    on.run.cx.simulate_keystrokes("enter");
    on.wait("the speaker restarts", |app| matches!(app.now.rename, Some(Rename::UnderWay(_))));
    on.run.act(|app, _, cx| app.play_tracks(None, songs[..1].to_vec(), 0, cx));
    on.wait("the song waits", |app| app.now.loading && app.now.loaded());
    on.run.act(|app, _, _| app.send(Command::Next));
    on.wait("skipping is refused", |app| app.toast.is_some());
    let refusal = on.run.toast();
    assert_eq!(refusal, "This Mac’s speaker is restarting, so nothing changed");
    on.run.act(|app, _, cx| {
        app.toast = None;
        app.place_tracks(songs[1..2].to_vec(), crate::interact::Placement::Last, None, cx);
    });
    on.wait("the note is settled", |app| app.queued_note.is_none());
    assert_eq!(on.run.toast(), refusal);
}

/// Nor is it when the app only hears of it once the held song has gone out,
/// and the refusal's error with it
#[::core::prelude::v1::test]
fn a_refusal_heard_of_late_is_still_one() {
    let mut on = OnSettings::connected("none");
    let songs = on.run.open(0).tracks;
    on.run.cx.simulate_keystrokes("cmd-,");
    on.type_name("Den");
    on.run.cx.simulate_keystrokes("enter");
    on.wait("the speaker restarts", |app| matches!(app.now.rename, Some(Rename::UnderWay(_))));
    on.run.act(|app, _, cx| app.play_tracks(None, songs[..1].to_vec(), 0, cx));
    on.wait("the song waits", |app| app.now.loading && app.now.loaded());
    on.run.act(|app, _, cx| {
        app.place_tracks(songs[1..2].to_vec(), crate::interact::Placement::Last, None, cx);
        let until = Instant::now() + Duration::from_secs(10);
        while !matches!(app.player.state(), now if now.queue_refused && now.error.is_none()) {
            assert!(Instant::now() < until, "the held song doesn't go out");
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    on.wait("the note is settled", |app| app.queued_note.is_none());
    assert_eq!(on.run.toast(), "Not added to queue");
}

/// Out of touch with Spotify, the app can't tell a song that plays here from
/// one on its way: what it says holds for both, and the button says that it
/// stops one
#[::core::prelude::v1::test]
fn a_song_that_may_be_playing_is_spoken_of() {
    let mut on = OnSettings::connected("none");
    let shown = on.run.act(|app, _, _| {
        app.now.rename = Some(Rename::Waiting { name: SpeakerName::new("Den").unwrap(), restart_now: RestartNow::CutsOffASong });
        (app.now.playing, app.now.device) = (false, None);
        app.speaker_name_status().map(|(status, now)| (status, now.map(|now| now.label)))
    });
    assert_eq!(shown, Some(("A song may be playing, so “Den” takes effect when Markify restarts.".into(), Some("Stop any song and rename"))));
}

#[::core::prelude::v1::test]
fn without_a_speaker_the_name_is_kept_for_later() {
    let mut on = OnSettings::with(|_| session::signed_out());
    on.type_name("Den");
    on.run.cx.simulate_keystrokes("enter");
    assert_eq!((on.kept(), on.status()), ("Den".into(), None));
}

/// Saving a name reads the setup steps again, and they may be done by then
#[::core::prelude::v1::test]
fn setup_done_in_terminal_doesnt_make_playback_ready() {
    let mut on = OnSettings::with(|mut start| {
        start.playback = session::example_setup();
        start
    });
    let renamed = Playback::NeedsSetup { reason: "Pair “Den”".into(), steps: vec![] };
    on.run.act(|app, _, cx| app.take_setup(renamed.clone(), cx));
    assert!(on.run.act(|app, _, _| app.playback == renamed));
    on.run.act(|app, _, cx| app.take_setup(Playback::Ready, cx));
    assert!(on.run.act(|app, _, _| app.playback == renamed), "nothing here can play");
}

/// Space while a song waits for the renamed speaker takes that song back,
/// even with nothing known to be loaded: it never starts another
#[::core::prelude::v1::test]
fn space_takes_back_a_song_that_waits_for_the_rename() {
    let mut on = OnSettings::new();
    let waits = |on: &mut OnSettings, rename: Option<Rename>| {
        on.run.act(|app, _, _| {
            app.now.unknown = true;
            app.now.loading = true;
            app.now.rename = rename;
        });
        on.sent(|on| on.run.act(|app, _, cx| app.play_pause(cx)))
    };
    let den = SpeakerName::new("Den").unwrap();
    assert!(matches!(waits(&mut on, Some(Rename::UnderWay(den)))[..], [Command::Toggle]));
}
