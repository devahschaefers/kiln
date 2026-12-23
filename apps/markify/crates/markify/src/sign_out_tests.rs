//! Signing out of the whole app while playlists are being changed: over the
//! fixture's library, with the account's files in a throwaway folder.
//! `cargo test -p markify --features screenshots sign_out_tests`

use crate::account::{Account, Dirs, Next, SignOutStep};
use crate::playlist_edits::NewCover;
use crate::playlist_tests::{songs, Run};
use crate::session::{self, Mode};
use markify_core::source::PlaylistEdit;
use markify_core::Source;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct SignedIn {
    run: Run,
    dirs: Dirs,
    /// The session was ended
    closed: Arc<AtomicBool>,
    _root: tempfile::TempDir,
}

impl SignedIn {
    fn new() -> SignedIn {
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs::within(root.path());
        std::fs::create_dir_all(&dirs.support).unwrap();
        for file in ["credentials.json", "library.sqlite3", "open-folders.json", "volume"] {
            std::fs::write(dirs.support.join(file), b"x").unwrap();
        }
        let closed = Arc::new(AtomicBool::new(false));
        let (c, d) = (closed.clone(), dirs.clone());
        let run = Run::with(move |mut start| {
            start.account = Some(Account { dirs: d, close: Box::new(move || c.store(true, Ordering::SeqCst)) });
            start
        });
        SignedIn { run, dirs, closed, _root: root }
    }

    fn sign_out(&mut self) {
        self.run.act(|app, window, cx| app.ask_sign_out(window, cx));
        self.run.cx.simulate_keystrokes("enter");
    }

    /// Until another app has the window
    fn wait(&mut self) {
        let until = Instant::now() + Duration::from_secs(10);
        let was = self.run.app.entity_id();
        loop {
            self.run.cx.executor().advance_clock(Duration::from_millis(60));
            self.run.settle();
            let shell = self.run.shell.clone();
            let now = self.run.cx.update(|_, cx| shell.read(cx).app.clone());
            if now.entity_id() != was {
                self.run.app = now;
                return;
            }
            assert!(Instant::now() < until, "still signing out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn left(&self) -> Vec<String> {
        let mut left: Vec<String> = std::fs::read_dir(&self.dirs.support).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        left
    }
}

fn rename(to: &str) -> PlaylistEdit {
    PlaylistEdit { name: Some(to.into()), description: None }
}

#[::core::prelude::v1::test]
fn changes_made_just_before_signing_out_reach_spotify_first() {
    let mut s = SignedIn::new();
    let page = s.run.open(0);
    s.run.act(|app, _, cx| {
        app.edit_playlist(&page.uri, rename("Renamed"), cx);
        // Not sent yet: more presses may come
        app.sel.single(4);
        app.step_rows(-1, cx);
    });
    let shown = songs(&s.run.page());
    s.sign_out();
    assert!(!s.closed.load(Ordering::SeqCst), "the session is still needed");
    s.wait();
    assert_eq!(s.run.source.playlist(&page.uri).unwrap().name, "Renamed");
    assert_eq!(s.run.stored(&page.uri), shown);
    assert!(s.closed.load(Ordering::SeqCst));
    assert_eq!(s.left(), ["volume"]);
    assert_eq!(s.run.toast(), "");
}

#[::core::prelude::v1::test]
fn changes_that_did_not_get_through_never_run() {
    let mut s = SignedIn::new();
    let lists = s.run.listed();
    let owned: Vec<String> = s.run.act(|app, _, _| app.library.playlists.iter().filter(|p| p.owned).map(|p| p.uri.clone()).collect());
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cover.png");
    image::RgbImage::from_pixel(90, 60, image::Rgb([200, 40, 40])).save(&file).unwrap();
    let cover = NewCover::read(&file).unwrap();
    let before = s.run.source.playlist(&owned[1]).unwrap();
    s.run.act(|app, window, cx| {
        // The first is on its way, the others wait behind it
        app.edit_playlist(&owned[0], rename("On its way"), cx);
        app.edit_playlist(&owned[1], rename("Queued"), cx);
        app.set_playlist_cover(&owned[1], cover, cx);
        app.delete_playlist(&owned[2], cx);
        app.create_playlist("Late".into(), String::new(), Vec::new(), cx);
        app.ask_sign_out(window, cx);
        app.confirm_sign_out(cx);
        // Quitting (or the wait running out) ends it there
        app.finish_leaving(Duration::from_secs(5), cx);
        assert!(!app.writes.busy());
        // And nothing new is taken
        app.edit_playlist(&owned[1], rename("Too late"), cx);
        app.create_playlist("Too late".into(), String::new(), Vec::new(), cx);
        assert!(!app.writes.busy());
    });
    s.wait();
    assert_eq!(s.run.toast(), "Some playlist changes didn't reach Spotify");
    assert_eq!(s.run.source.playlist(&owned[1]).unwrap(), before);
    let now: Vec<String> = s.run.source.playlists().unwrap().into_iter().map(|p| p.uri).collect();
    assert_eq!(now, lists.into_iter().map(|(uri, _)| uri).collect::<Vec<_>>(), "none made, none deleted");
    assert_eq!(s.left(), ["volume"]);
}

#[::core::prelude::v1::test]
fn an_open_dialog_closes_and_esc_stays_signed_in() {
    let mut s = SignedIn::new();
    s.run.cx.simulate_keystrokes("cmd-n");
    s.run.cx.simulate_input("Half made");
    s.run.act(|app, window, cx| app.ask_sign_out(window, cx));
    // ↩ still held from ⌘K doesn't answer
    s.run.hold("enter");
    s.run.tap(gpui::Modifiers::shift());
    s.run.press("enter", false);
    s.run.leave_for(Duration::from_secs(5));
    s.run.press("enter", false);
    assert!(s.run.act(|app, _, _| app.playlist_dialog.is_none() && app.sign_out == Some(SignOutStep::Asking)));
    // The app's own keys are off behind it
    s.run.cx.simulate_keystrokes("cmd-n q escape");
    assert!(s.run.act(|app, _, _| app.sign_out.is_none() && app.playlist_dialog.is_none() && !app.queue_open && app.can_sign_out()));
    assert_eq!(s.left().len(), 4);
    s.run.cx.simulate_keystrokes("q");
    assert!(s.run.act(|app, _, _| app.queue_open), "and on again after it");
}

#[::core::prelude::v1::test]
fn the_window_goes_signed_out_and_in_again() {
    let mut s = SignedIn::new();
    s.run.open(0);
    s.run.act(|app, _, _| app.folders.toggle(&["Moods".to_string()]));
    s.sign_out();
    s.wait();
    let moods = ["Moods".to_string()];
    s.run.act(|app, window, cx| {
        assert!(app.signed_out().is_some() && !app.can_sign_out());
        assert!(app.library.playlists.is_empty() && app.history.is_empty() && app.visited.is_empty());
        assert!(!app.folders.is_open(&moods));
        // No playlist is made without an account
        app.new_playlist_dialog(Vec::new(), window, cx);
        assert!(app.playlist_dialog.is_none());
    });
    // A new sign-in (as `watch_sign_in` hands it over)
    let source = s.run.source.clone();
    s.run.act(|app, _, cx| {
        app.next = Some(Next { start: session::fixture_over(source), note: None });
        cx.notify();
    });
    s.wait();
    assert!(s.run.act(|app, _, _| matches!(app.mode, Mode::Fixture)));
    assert!(!s.run.listed().is_empty());
    let page = s.run.open(0);
    s.run.act(|app, _, cx| app.edit_playlist(&page.uri, rename("New account"), cx));
    s.run.settle();
    assert_eq!(s.run.source.playlist(&page.uri).unwrap().name, "New account", "changes are taken again");
}
