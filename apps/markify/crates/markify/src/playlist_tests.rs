//! The whole app over the fixture's library, its playlists managed as the
//! owner does it. Needs GPUI's test platform, which `--features
//! screenshots` brings: `cargo test -p markify --features screenshots
//! playlist_tests`.

use crate::account::Shell;
use crate::app::*;
use crate::folders::ListRow;
use crate::playlist_edits::{being_made, NewCover};
use crate::session::Start;
use gpui_kit::*;
use markify_core::fixture::{Fixture, FAIL_WRITES, LOSE_ANSWERS};
use markify_core::source::PlaylistEdit;
use markify_core::*;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Whether writes fail is every fixture's: one test at a time
static TURN: Mutex<()> = Mutex::new(());

pub(crate) struct Run {
    pub app: Entity<MarkifyApp>,
    pub source: Arc<Fixture>,
    pub shell: Entity<Shell>,
    pub cx: gpui::VisualTestContext,
    _turn: MutexGuard<'static, ()>,
}

impl Run {
    pub fn new() -> Run {
        Run::with(|start| start)
    }

    /// Started as `with` changes the fixture's start
    pub fn with(with: impl FnOnce(Start) -> Start) -> Run {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        FAIL_WRITES.store(false, Ordering::Relaxed);
        LOSE_ANSWERS.store(false, Ordering::Relaxed);
        let mut cx = gpui::TestAppContext::single();
        cx.update(|cx| {
            gpui_kit::init(cx);
            let options = kiln_ui::theme::InstallOptions { project_gpui_kit: kiln_ui::theme::ProjectGpuiKit::Yes };
            kiln_ui::install_with(hearth::theme::kiln_theme(), options, cx);
            crate::keys::bind_keys(cx);
        });
        let source = Arc::new(Fixture::generate(1));
        let start = with(crate::session::fixture_over(source.clone()));
        // In its shell, as `main` opens it
        let (shell, window) = cx.add_window_view(|window, cx| {
            let updates = crate::updates::start(None, start.mirror.as_ref(), window, cx);
            Shell::new(start, updates, window, cx)
        });
        let mut cx = window.clone();
        let app = cx.update(|_, cx| shell.read(cx).app.clone());
        let mut run = Run { app, shell, source, cx, _turn: turn };
        run.settle();
        run
    }

    pub fn settle(&mut self) {
        self.cx.run_until_parked();
    }

    /// Until the app is as `is` says, while other threads (a player, a
    /// sign-in) work on it
    pub fn wait_for(&mut self, what: &str, is: impl Fn(&MarkifyApp) -> bool) {
        let until = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            self.cx.executor().advance_clock(Duration::from_millis(20));
            self.settle();
            // The app in the window now: a sign-in replaces it
            let shell = self.shell.clone();
            self.app = self.cx.update(|_, cx| shell.read(cx).app.clone());
            if self.act(|app, _, _| is(app)) {
                return;
            }
            let playing = self.act(|app, _, _| format!("{:?} playing {} error {:?}", app.now.track.as_ref().map(|t| t.name.clone()), app.now.playing, app.now.error));
            assert!(std::time::Instant::now() < until, "timed out: {what}; {playing}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn act<R>(&mut self, act: impl FnOnce(&mut MarkifyApp, &mut Window, &mut Context<MarkifyApp>) -> R) -> R {
        let app = self.app.clone();
        self.cx.update(|window, cx| app.update(cx, |app, cx| act(app, window, cx)))
    }

    pub fn open(&mut self, i: usize) -> Playlist {
        self.act(|app, _, cx| app.navigate(Route::Playlist(app.library.playlists[i].uri.clone()), cx));
        self.settle();
        self.page()
    }

    pub fn page(&mut self) -> Playlist {
        self.act(|app, _, _| match &app.page {
            Page::Playlist(p) => (**p).clone(),
            _ => panic!("no playlist on screen: {:?}", app.route),
        })
    }

    pub fn listed(&mut self) -> Vec<(String, String)> {
        self.act(|app, _, _| app.library.playlists.iter().map(|p| (p.uri.clone(), p.name.clone())).collect())
    }

    pub fn toast(&mut self) -> String {
        self.act(|app, _, _| app.toast.as_ref().map(|t| t.text.clone()).unwrap_or_default())
    }

    /// A key going down, or repeating as macOS tells it (`held`)
    pub fn press(&mut self, key: &'static str, held: bool) {
        self.cx.simulate_event(KeyDownEvent { keystroke: Keystroke::parse(key).unwrap(), is_held: held, prefer_character_input: false });
    }

    pub fn let_go(&mut self, key: &'static str) {
        self.cx.simulate_event(KeyUpEvent { keystroke: Keystroke::parse(key).unwrap() });
    }

    /// `key`, down already, repeating once more: macOS says that it's held,
    /// GPUI on X11 hands on a plain press
    pub fn repeat(&mut self, key: &'static str) {
        self.press(key, !cfg!(target_os = "linux"));
    }

    /// `key`, down already, held on: as macOS and Wayland tell it, then as
    /// this system does (on X11 now and then with a release just before)
    pub fn hold(&mut self, key: &'static str) {
        for _ in 0..5 {
            self.press(key, true);
        }
        for _ in 0..5 {
            self.repeat(key);
        }
        for _ in 0..5 {
            self.let_go(key);
            self.repeat(key);
        }
    }

    /// Let `key` go for as long as a finger takes
    pub fn release(&mut self, key: &'static str) {
        self.let_go(key);
        self.cx.executor().advance_clock(Duration::from_millis(40));
        self.settle();
    }

    /// A modifier tapped by itself
    pub fn tap(&mut self, modifier: Modifiers) {
        self.cx.simulate_modifiers_change(modifier);
        self.cx.simulate_modifiers_change(Modifiers::default());
    }

    /// Another window comes to the front for `time`, then this one again
    pub fn leave_for(&mut self, time: Duration) {
        self.cx.deactivate_window();
        self.cx.executor().advance_clock(time);
        self.cx.update(|window, _| window.activate_window());
        self.settle();
    }

    pub fn stored(&self, uri: &str) -> Vec<String> {
        songs(&self.source.playlist(uri).unwrap())
    }
}

pub(crate) fn songs(p: &Playlist) -> Vec<String> {
    p.tracks.iter().map(|t| t.uri.clone()).collect()
}

/// `list` with the item at `from` taken to `to`
fn taken(list: &[String], from: usize, to: usize) -> Vec<String> {
    let mut list = list.to_vec();
    let one = list.remove(from);
    list.insert(to, one);
    list
}

#[::core::prelude::v1::test]
fn a_new_playlist_shows_before_spotify_has_it() {
    let mut run = Run::new();
    let before = run.listed();
    run.act(|app, _, cx| app.create_playlist("Night Drive".into(), "Late.".into(), Vec::new(), cx));
    let now = run.page();
    assert!(being_made(&now.uri) && !now.owned && !now.editable, "nothing can be done to it yet");
    assert_eq!(run.listed()[0].1, "Night Drive");
    run.settle();
    let made = run.page();
    assert!(made.uri.starts_with("spotify:playlist:") && made.owned && made.editable);
    assert_eq!((made.name.as_str(), made.description.as_str()), ("Night Drive", "Late."));
    assert_eq!(run.listed()[0].0, made.uri);
    assert_eq!(run.listed()[1..], before);
    assert_eq!(run.source.playlists().unwrap()[0].uri, made.uri);

    // With songs in it, from the page they're on
    let page = run.open(1);
    run.act(|app, _, cx| app.create_playlist("From these".into(), String::new(), page.tracks[..3].to_vec(), cx));
    run.settle();
    assert_eq!(run.page().uri, page.uri, "the owner stays where they were");
    let (uri, _) = run.listed().remove(0);
    assert_eq!(run.stored(&uri), songs(&page)[..3]);
    assert_eq!(run.act(|app, _, _| app.library.playlists[0].track_count), 3);
    assert_eq!(run.toast(), "Added 3 songs to From these");
}

#[::core::prelude::v1::test]
fn refused_changes_are_put_back_and_say_why() {
    let mut run = Run::new();
    let page = run.open(0);
    let listed = run.listed();
    FAIL_WRITES.store(true, Ordering::Relaxed);

    run.act(|app, _, cx| app.create_playlist("Night Drive".into(), String::new(), Vec::new(), cx));
    run.settle();
    assert_eq!(run.listed(), listed);
    assert_eq!(run.page(), page, "back on the page before it");
    assert_eq!(run.toast(), "Couldn't create “Night Drive”: you're offline");

    let edit = PlaylistEdit { name: Some("Renamed".into()), description: Some("New words".into()) };
    run.act(|app, _, cx| app.edit_playlist(&page.uri, edit, cx));
    assert_eq!((run.page().name, run.listed()[0].1.clone()), ("Renamed".into(), "Renamed".into()), "shown at once");
    run.settle();
    assert_eq!((run.page(), run.listed()), (page.clone(), listed.clone()));
    assert!(run.toast().starts_with("Couldn't rename"), "{}", run.toast());

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cover.png");
    image::RgbImage::from_pixel(90, 60, image::Rgb([200, 40, 40])).save(&file).unwrap();
    let cover = NewCover::read(&file).unwrap();
    run.act(|app, _, cx| app.set_playlist_cover(&page.uri, cover, cx));
    assert_ne!(run.page().art, page.art);
    run.settle();
    assert_eq!(run.page().art, page.art);

    run.act(|app, _, cx| app.drop_rows(&app.editable_page().unwrap(), &[3, 5], 0, cx));
    assert_eq!(songs(&run.page())[..3], [songs(&page)[3].clone(), songs(&page)[5].clone(), songs(&page)[0].clone()]);
    run.settle();
    assert_eq!(run.page(), page);
    assert!(run.toast().starts_with("Couldn't move 2 songs in"), "{}", run.toast());

    run.act(|app, _, cx| app.delete_playlist(&page.uri, cx));
    assert_eq!(run.listed(), listed[1..]);
    assert!(run.act(|app, _, _| app.route != Route::Playlist(page.uri.clone())));
    run.settle();
    assert_eq!(run.listed(), listed, "back in its place");
    assert_eq!(run.source.playlist(&page.uri).unwrap().tracks.len(), page.tracks.len());
}

#[::core::prelude::v1::test]
fn details_cover_and_deleting_reach_spotify() {
    let mut run = Run::new();
    let page = run.open(0);
    let edit = PlaylistEdit { name: Some("Renamed".into()), description: Some(String::new()) };
    run.act(|app, _, cx| app.edit_playlist(&page.uri, edit, cx));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cover.png");
    image::RgbImage::from_pixel(90, 60, image::Rgb([200, 40, 40])).save(&file).unwrap();
    let cover = NewCover::read(&file).unwrap();
    run.act(|app, _, cx| app.set_playlist_cover(&page.uri, cover, cx));
    run.settle();
    let stored = run.source.playlist(&page.uri).unwrap();
    let now = run.page();
    assert_eq!((stored.name.as_str(), stored.description.as_str()), ("Renamed", ""));
    assert_eq!((now.name.as_str(), &now.art), ("Renamed", &stored.art));
    assert!(!run.act(|app, _, _| app.art.lookup(&stored.art, 200.).1), "Spotify's copy isn't asked for");
    run.act(|app, _, cx| app.delete_playlist(&page.uri, cx));
    run.settle();
    assert!(run.source.playlists().unwrap().iter().all(|p| p.uri != page.uri));
    assert_eq!(run.toast(), "Deleted “Renamed”");
}

#[::core::prelude::v1::test]
fn option_arrows_move_songs_and_send_one_move() {
    let mut run = Run::new();
    let page = run.open(0);
    let was = songs(&page);
    run.act(|app, _, _| app.sel.single(4));
    run.cx.simulate_keystrokes("alt-up alt-up");
    assert_eq!(songs(&run.page()), taken(&was, 4, 2));
    assert_eq!(run.act(|app, _, _| app.sel.indices()), [2], "the song stays picked");
    assert_eq!(run.stored(&page.uri), was, "not sent while the keys go on");
    run.cx.executor().advance_clock(Duration::from_millis(600));
    run.settle();
    assert_eq!(run.stored(&page.uri), taken(&was, 4, 2));
    assert_eq!(run.act(|app, _, _| app.writes.finished()), 1);
    // Leaving sends it at once, and the page comes back in the new order
    run.cx.simulate_keystrokes("alt-shift-down");
    run.open(1);
    assert_eq!(songs(&run.open(0)), taken(&was, 4, was.len() - 1));
}

#[::core::prelude::v1::test]
fn changes_made_quickly_land_in_order() {
    let mut run = Run::new();
    let page = run.open(0);
    let other = run.listed()[1].0.clone();
    let extra = run.source.playlist(&other).unwrap().tracks[0].clone();
    run.act(|app, _, cx| {
        app.drop_rows(&app.editable_page().unwrap(), &[0], page.tracks.len(), cx);
        app.add_to_playlist(app.library.playlists[0].clone(), vec![extra.clone()], cx);
        app.remove_from_playlist(app.editable_page().unwrap(), vec![1, 2], cx);
        app.sel.single(3);
        app.step_rows(-1, cx);
    });
    let shown = songs(&run.page());
    run.cx.executor().advance_clock(Duration::from_millis(600));
    run.settle();
    assert_eq!(run.stored(&page.uri), shown);
    assert_eq!(songs(&run.page()), shown);
}

#[::core::prelude::v1::test]
fn a_refused_move_under_later_changes_reads_the_page_again() {
    let mut run = Run::new();
    let page = run.open(0);
    FAIL_WRITES.store(true, Ordering::Relaxed);
    run.act(|app, _, cx| {
        app.drop_rows(&app.editable_page().unwrap(), &[0], 5, cx);
        app.remove_from_playlist(app.editable_page().unwrap(), vec![7], cx);
    });
    assert_eq!(run.page().tracks.len(), page.tracks.len() - 1);
    run.settle();
    assert_eq!(songs(&run.page()), run.stored(&page.uri));
    assert_eq!(run.act(|app, _, _| app.library.playlists[0].track_count), page.track_count);
}

#[::core::prelude::v1::test]
fn a_library_read_begun_before_a_change_does_not_undo_it() {
    let mut run = Run::new();
    let listed = run.listed();
    run.act(|app, _, cx| {
        app.load_library(cx);
        app.delete_playlist(&listed[2].0, cx);
        app.create_playlist("Night Drive".into(), String::new(), Vec::new(), cx);
        app.load_library(cx);
    });
    run.settle();
    let now = run.listed();
    assert_eq!(now[0].1, "Night Drive");
    assert!(!now.contains(&listed[2]));
    assert_eq!(now.len(), listed.len());
    assert!(!run.act(|app, _, _| app.writes.busy() || app.writes.reread));
}

#[::core::prelude::v1::test]
fn only_what_the_owner_may_change_changes() {
    let mut run = Run::new();
    let lists = run.act(|app, _, _| app.library.playlists.clone());
    let followed = lists.iter().position(|p| !p.editable).unwrap();
    let shared = lists.iter().position(|p| p.editable && !p.owned).unwrap();
    for i in [followed, shared] {
        let uri = lists[i].uri.clone();
        let edit = PlaylistEdit { name: Some("Mine".into()), description: None };
        run.act(|app, window, cx| {
            assert!(app.manage_entries(&uri).is_empty());
            app.edit_playlist(&uri, edit, cx);
            app.delete_playlist(&uri, cx);
            app.edit_playlist_dialog(&uri, window, cx);
            app.delete_playlist_dialog(&uri, window, cx);
            assert!(app.playlist_dialog.is_none());
        });
    }
    // Songs: into a collaborative one, not a followed one
    let page = run.open(followed);
    run.act(|app, _, cx| {
        assert!(app.editable_page().is_none());
        app.sel.single(2);
        app.step_rows(-1, cx);
        app.drop_on_playlist(&page.uri, page.tracks[..1].to_vec(), cx);
        assert!(!app.writes.busy());
    });
    assert_eq!(run.page(), page);
    let page = run.open(shared);
    run.act(|app, _, cx| app.drop_on_playlist(&page.uri, page.tracks[..1].to_vec(), cx));
    run.settle();
    assert_eq!(run.stored(&page.uri).len(), page.tracks.len() + 1);
    // Liked Songs has no order of its own to change
    run.act(|app, _, cx| app.navigate(Route::Playlist(LIKED_SONGS.into()), cx));
    run.settle();
    assert!(run.act(|app, _, _| app.editable_page().is_none()));
}

#[::core::prelude::v1::test]
fn the_dialog_makes_renames_and_deletes_by_key() {
    let mut run = Run::new();
    run.cx.simulate_keystrokes("cmd-n");
    run.cx.simulate_keystrokes("enter");
    assert!(run.act(|app, _, _| app.playlist_dialog.is_some()), "a playlist needs a name");
    run.cx.simulate_input("Quiet q");
    run.cx.simulate_keystrokes("tab");
    run.cx.simulate_input("l and j");
    run.cx.simulate_keystrokes("enter");
    run.settle();
    let made = run.page();
    assert_eq!((made.name.as_str(), made.description.as_str()), ("Quiet q", "l and j"));
    assert!(run.act(|app, _, _| app.playlist_dialog.is_none() && !app.queue_open && !app.lyrics_open));

    let uri = made.uri.clone();
    run.act(|app, window, cx| app.edit_playlist_dialog(&uri, window, cx));
    run.cx.simulate_input("Loud");
    run.cx.simulate_keystrokes("escape");
    assert_eq!(run.page().name, "Quiet q", "esc leaves it");
    run.act(|app, window, cx| app.edit_playlist_dialog(&uri, window, cx));
    run.cx.simulate_input("Loud");
    run.cx.simulate_keystrokes("enter");
    run.settle();
    assert_eq!((run.page().name.as_str(), run.page().description.as_str()), ("Loud", "l and j"));

    run.act(|app, window, cx| app.delete_playlist_dialog(&uri, window, cx));
    run.cx.simulate_keystrokes("space j escape");
    assert_eq!(run.page().uri, uri, "esc keeps it");
    run.act(|app, window, cx| app.delete_playlist_dialog(&uri, window, cx));
    run.cx.simulate_keystrokes("enter");
    run.settle();
    assert!(run.listed().iter().all(|(u, _)| *u != uri));
}

#[::core::prelude::v1::test]
fn folders_open_and_the_sidebar_steps_past_closed_ones() {
    let mut run = Run::new();
    let folder = |app: &MarkifyApp| app.sidebar_list().iter().filter(|r| matches!(r, ListRow::Folder { .. })).count();
    let all = run.listed();
    assert_eq!(run.act(|app, _, _| folder(app)), 2, "Moods and Archive, shut");
    // 0 and 1 are loose, 2 to 5 in Moods
    run.open(1);
    run.cx.simulate_keystrokes("cmd-alt-down");
    run.settle();
    assert_eq!(run.page().uri, all[6].0, "past the closed folder");
    run.open(3);
    run.cx.simulate_keystrokes("cmd-alt-up");
    run.settle();
    assert_eq!(run.page().uri, all[1].0, "from inside a closed folder, on from it");
    run.act(|app, _, _| app.folders.toggle(&["Moods".to_string()]));
    assert_eq!(run.act(|app, _, _| folder(app)), 3, "Late inside Moods");
    run.cx.simulate_keystrokes("cmd-alt-down");
    run.settle();
    assert_eq!(run.page().uri, all[2].0);
}

#[::core::prelude::v1::test]
fn return_held_from_before_never_answers_a_dialog() {
    let mut run = Run::new();
    let page = run.open(0);
    let listed = run.listed();
    let asks = |run: &mut Run| run.act(|app, _, _| app.playlist_dialog.is_some());
    // From ⌘K
    run.cx.simulate_keystrokes("cmd-k");
    run.cx.simulate_input("delete playlist");
    run.press("enter", false);
    assert!(asks(&mut run), "⌘K opened it");
    run.hold("enter");
    assert!(asks(&mut run));
    assert_eq!(run.listed(), listed);
    // A modifier tapped meanwhile, or another window in front, doesn't end it
    for modifier in [Modifiers::shift(), Modifiers::control(), Modifiers::alt(), Modifiers::command()] {
        run.tap(modifier);
        run.repeat("enter");
        assert!(asks(&mut run), "{modifier:?}");
    }
    run.leave_for(Duration::from_secs(5));
    run.cx.executor().advance_clock(Duration::from_millis(700));
    for _ in 0..3 {
        run.repeat("enter");
        run.cx.executor().advance_clock(Duration::from_secs(2));
    }
    assert!(asks(&mut run));
    assert_eq!(run.listed(), listed);
    run.release("enter");
    run.cx.simulate_keystrokes("escape");
    assert!(!asks(&mut run));
    // From a menu
    let entries = run.act(|app, _, _| app.manage_entries(&page.uri));
    run.act(|app, _, cx| app.show_context_menu(point(px(400.), px(300.)), entries, cx));
    run.cx.simulate_keystrokes("down down");
    run.press("enter", false);
    assert!(asks(&mut run), "the menu opened it");
    run.hold("enter");
    assert!(asks(&mut run));
    assert_eq!(run.listed(), listed);
    // Let go (in another window) and pressed again, it answers
    run.leave_for(Duration::from_secs(5));
    run.cx.executor().advance_clock(Duration::from_secs(2));
    run.press("enter", false);
    run.settle();
    assert!(!asks(&mut run));
    assert_eq!(run.listed(), listed[1..]);
    run.release("enter");

    // The others too
    let page = run.open(0);
    run.act(|app, window, cx| app.edit_playlist_dialog(&page.uri, window, cx));
    run.cx.simulate_input("Other");
    run.press("enter", true);
    run.let_go("enter");
    run.repeat("enter");
    assert!(asks(&mut run));
    assert_eq!(run.page().name, page.name);
    run.release("enter");
    run.press("enter", false);
    assert_eq!(run.page().name, "Other");
    run.release("enter");
    run.cx.simulate_keystrokes("cmd-n");
    run.cx.simulate_input("New one");
    run.press("enter", true);
    assert!(asks(&mut run));
    run.release("enter");
    run.press("enter", false);
    run.settle();
    assert_eq!(run.page().name, "New one");
}

#[::core::prelude::v1::test]
fn quitting_sends_what_is_shown_first() {
    let mut run = Run::new();
    let page = run.open(0);
    let new_name = |name: &str| PlaylistEdit { name: Some(name.into()), description: None };
    run.act(|app, _, cx| {
        app.edit_playlist(&page.uri, new_name("Renamed"), cx);
        app.add_to_playlist(app.library.playlists[1].clone(), page.tracks[..2].to_vec(), cx);
        app.sel.single(4);
        app.step_rows(-1, cx);
    });
    let (shown, other) = (songs(&run.page()), run.listed()[1].0.clone());
    let had = run.stored(&other).len();
    assert_ne!(run.stored(&page.uri), shown, "nothing went yet");
    run.cx.quit();
    assert_eq!(run.source.playlist(&page.uri).unwrap().name, "Renamed");
    assert_eq!(run.stored(&page.uri), shown);
    assert_eq!(run.stored(&other).len(), had + 2);
}

#[::core::prelude::v1::test]
fn closing_the_window_sends_what_is_shown_first() {
    let mut run = Run::new();
    let page = run.open(0);
    run.act(|app, _, cx| {
        app.sel.single(4);
        app.step_rows(-1, cx);
    });
    let shown = songs(&run.page());
    let Run { app, shell, source, mut cx, _turn } = run;
    drop((app, shell));
    cx.update(|window, _| window.remove_window());
    assert_eq!(songs(&source.playlist(&page.uri).unwrap()), shown);
}

#[::core::prelude::v1::test]
fn a_change_without_an_answer_is_not_sent_again_and_shows_as_it_landed() {
    let mut run = Run::new();
    let page = run.open(0);
    let was = songs(&page);
    let quiet = |on| LOSE_ANSWERS.store(on, Ordering::Relaxed);
    quiet(true);
    run.act(|app, _, cx| app.drop_rows(&app.editable_page().unwrap(), &[0], 3, cx));
    run.settle();
    assert_eq!(run.stored(&page.uri), taken(&was, 0, 2), "once");
    assert_eq!(songs(&run.page()), taken(&was, 0, 2), "read again");
    let why = run.toast();
    assert!(why.ends_with("Spotify didn't answer"), "{why}");

    // One that lands right after it doesn't take its place
    quiet(false);
    let other = run.act(|app, _, _| app.library.playlists[1].clone());
    run.act(|app, _, cx| app.add_to_playlist(other, page.tracks[..1].to_vec(), cx));
    run.settle();
    assert_eq!(run.toast(), why);

    quiet(true);
    run.act(|app, _, cx| app.add_to_playlist(app.library.playlists[0].clone(), page.tracks[..1].to_vec(), cx));
    run.settle();
    assert_eq!(run.stored(&page.uri).len(), was.len() + 1);
    assert_eq!(songs(&run.page()), run.stored(&page.uri));
    assert_eq!(run.act(|app, _, _| app.library.playlists[0].track_count) as usize, was.len() + 1);

    // One made shows once; one deleted is gone
    run.act(|app, _, cx| app.create_playlist("Night Drive".into(), String::new(), Vec::new(), cx));
    run.settle();
    let listed = run.listed();
    assert_eq!(listed.iter().filter(|(_, name)| name == "Night Drive").count(), 1);
    run.act(|app, _, cx| app.delete_playlist(&page.uri, cx));
    run.settle();
    assert!(run.listed().iter().all(|(uri, _)| *uri != page.uri));

    // The changes after it go on
    let next = run.listed()[1].0.clone();
    run.act(|app, _, cx| {
        app.edit_playlist(&next, PlaylistEdit { name: Some("First".into()), description: None }, cx);
        app.edit_playlist(&next, PlaylistEdit { name: None, description: Some("Second".into()) }, cx);
    });
    run.settle();
    let stored = run.source.playlist(&next).unwrap();
    assert_eq!((stored.name.as_str(), stored.description.as_str()), ("First", "Second"));
    assert!(!run.act(|app, _, _| app.writes.busy() || app.writes.reread));
}

#[::core::prelude::v1::test]
fn esc_gives_up_a_drag_and_does_nothing_else() {
    let mut run = Run::new();
    run.open(1);
    let page = run.open(0);
    let was = songs(&page);
    let left = MouseButton::Left;
    // The page's third song, over the sidebar's second playlist
    let (row, over) = run.act(|app, _, _| {
        let row = app.scroll.bounds_for_item(app.rows_start + 2).unwrap();
        // On its title
        let row = point(row.left() + px(68.), row.center().y) + app.scroll.offset();
        let list = app.sidebar_scroll.bounds();
        (row, list.origin + point(px(60.), px(crate::views::root::SIDEBAR_PITCH * 2.5)))
    });
    let other = run.listed()[1].0.clone();
    let had = run.stored(&other).len();
    let drag = |run: &mut Run| {
        run.cx.simulate_mouse_move(row, None, Modifiers::default());
        run.cx.simulate_mouse_down(row, left, Modifiers::default());
        for at in [row + point(px(-20.), px(0.)), over - point(px(5.), px(0.)), over] {
            run.cx.simulate_mouse_move(at, left, Modifiers::default());
        }
        assert!(run.cx.update(|_, cx| cx.has_active_drag()), "being dragged");
    };
    drag(&mut run);
    run.press("escape", false);
    assert!(!run.cx.update(|_, cx| cx.has_active_drag()));
    // Held on, it doesn't go back either
    run.hold("escape");
    run.cx.simulate_mouse_up(over, left, Modifiers::default());
    run.settle();
    assert_eq!((run.page().uri, run.stored(&other).len()), (page.uri.clone(), had));
    assert_eq!(songs(&run.page()), was);
    // The same without esc adds it
    run.release("escape");
    drag(&mut run);
    run.cx.simulate_mouse_up(over, left, Modifiers::default());
    run.settle();
    assert_eq!(run.stored(&other).len(), had + 1);
    // And esc goes back again
    run.press("escape", false);
    run.settle();
    assert_eq!(run.page().uri, other);
}
