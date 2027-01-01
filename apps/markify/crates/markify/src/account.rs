//! Signing out, and signing in again without a restart.
//!
//! Signing out ends everything that works for the account, then deletes what
//! it left on this Mac ([`Leaving::run`], on a thread of its own):
//!
//! 0. changes to the library already made get [`EDITS_WAIT`] to reach
//!    Spotify; none is taken after that, and what's left never runs
//! 1. a marker file goes down first, so a Markify that dies halfway finishes
//!    the deleting at its next launch ([`finish_interrupted`])
//! 2. the player: Markify's own speaker pauses, Soloist stops, the Connect
//!    controller comes off the account
//! 3. the session ends for good: a login on its way is dropped, none starts
//!    again, and the caches that write files close
//! 4. the library sync stops
//! 5. the files go ([`clear`])
//!
//! Only then does the window get a new [`MarkifyApp`] ([`Shell`]): nothing
//! of the account stays in the old one's fields, and its tasks, which hold
//! it weakly, end with it. A database connection some late thread still
//! holds writes to a deleted file.
//!
//! The signed-out window signs in through the browser (sign_in.rs), watches
//! for a sign-in made elsewhere ([`SignIn`]), and starts over with it the
//! same way.

use crate::app::{MarkifyApp, SyncRun, SyncStop};
use crate::session::{self, Mode, Start};
use gpui_kit::*;
use hearth::theme::*;
use hearth::widgets::*;
use hearth::zoom::px;
use kiln_app_updates::AppUpdates;
use kiln_ui::{ModalPanel, Scrim};
use markify_core::player::{Command, Player, PlayerState, SimBackend};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// How long edits made just before signing out (or quitting) may take to
/// reach Spotify
pub const EDITS_WAIT: Duration = Duration::from_secs(5);
/// How long the player may take: Soloist gets 4 s to stop before it's killed
const PLAYER_WAIT: Duration = Duration::from_secs(10);
/// How long the sync may take: its session is gone, so its request fails
const SYNC_WAIT: Duration = Duration::from_secs(10);
/// How often they're looked at meanwhile
const EDITS_LOOK: Duration = Duration::from_millis(50);
/// How often the signed-out window looks for a new sign-in
const SIGN_IN_EVERY: Duration = Duration::from_secs(1);

/// Markify's two folders
#[derive(Clone, Debug, PartialEq)]
pub struct Dirs {
    pub support: PathBuf,
    pub cache: PathBuf,
}

impl Dirs {
    /// The owner's
    pub fn real() -> Dirs {
        Dirs { support: markify_core::session::support_dir(), cache: markify_core::session::cache_dir() }
    }

    /// Both inside one folder: `MARKIFY_FIXTURE_ACCOUNT` and tests
    pub fn within(dir: &Path) -> Dirs {
        Dirs { support: dir.join("support"), cache: dir.join("cache") }
    }

    pub fn credentials(&self) -> PathBuf {
        self.support.join("credentials.json")
    }

    /// Which folder the owner's music files are in, if they chose one (this
    /// Mac's, whoever is signed in)
    pub fn local_files_folder(&self) -> PathBuf {
        self.support.join("local-files-folder")
    }

    fn marker(&self) -> PathBuf {
        self.support.join("signing-out")
    }
}

/// The account this run is signed in to
pub struct Account {
    pub dirs: Dirs,
    /// Ends the session and what writes files for it (blocks briefly)
    pub close: Box<dyn FnOnce() + Send>,
}

/// Files of the account's in the support folder, by how their names start
/// (SQLite's `-wal` and `-shm`, and temporary files a crash left behind)
const SUPPORT_FILES: [&str; 4] = ["library.sqlite3", "recent-searches.json", "open-folders.json", "liked-songs-alias"];
/// Soloist's sign-in, and the notes about it. Its program stays.
const SOLOIST: [&str; 3] = ["data", "paired", "connect-device"];
const CACHES: [&str; 3] = ["audio", "soloist", "lyrics"];

/// Delete what an account left in `dirs`. Everything is tried; the first
/// failure is returned. What stays belongs to this install, not to the
/// account: the speaker's volume and name, the Local Files folder, the Connect controller's id, Soloist's
/// program (and its API key, in the Keychain), pathfinder's query hashes.
pub fn clear(dirs: &Dirs) -> io::Result<()> {
    // The sign-in first: without it nothing more is fetched, whatever fails
    let signed_in = remove(&dirs.credentials());
    signed_in.and(clear_but_the_sign_in(dirs))
}

/// Delete a file or folder; one that isn't there is fine
fn remove(path: &Path) -> io::Result<()> {
    let gone = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) => Err(e),
    };
    match gone {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            log::warn!("signing out: can't delete {}: {e}", path.display());
            Err(e)
        }
        _ => Ok(()),
    }
}

fn clear_but_the_sign_in(dirs: &Dirs) -> io::Result<()> {
    let mut failed = None;
    let mut remove = |path: PathBuf| {
        if let Err(e) = remove(&path) {
            failed.get_or_insert(e);
        }
    };
    for path in named(&dirs.support, &SUPPORT_FILES) {
        remove(path);
    }
    for name in SOLOIST {
        remove(dirs.support.join("soloist").join(name));
    }
    for path in named(&dirs.cache, &["playlist-covers.json"]) {
        remove(path);
    }
    for name in CACHES {
        remove(dirs.cache.join(name));
    }
    // Only the files: the art cache of the next account keeps its folders
    for entry in std::fs::read_dir(dirs.cache.join("art")).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_file()) {
            remove(entry.path());
        }
    }
    failed.map_or(Ok(()), Err)
}

/// What's in `dir` under a name starting with one of `names`
fn named(dir: &Path, names: &[&str]) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries.filter(|e| names.iter().any(|n| e.file_name().to_string_lossy().starts_with(n))).map(|e| e.path()).collect()
}

/// Where one sign-in keeps what it has until it's whole. Each has a folder
/// of its own, which goes with it: one that was cancelled may take a moment
/// to end, and must not reach into the next.
pub struct StagedSignIn(PathBuf);

/// How the folders' names start
const STAGED: &str = "signing-in";

impl StagedSignIn {
    pub fn new(dirs: &Dirs) -> StagedSignIn {
        static ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
        let attempt = ATTEMPTS.fetch_add(1, Ordering::Relaxed);
        StagedSignIn(dirs.support.join(format!("{STAGED}-{}-{attempt}", std::process::id())))
    }

    pub fn folder(&self) -> &Path {
        &self.0
    }
}

impl Drop for StagedSignIn {
    fn drop(&mut self) {
        let _ = remove(&self.0);
    }
}

/// At launch: a sign-out that didn't finish is finished before anything
/// reads the account. A sign-in made since then (Markify wasn't running to
/// notice it) stays.
pub fn finish_interrupted(dirs: &Dirs) {
    // Sign-ins that Markify quit or died in
    for staged in named(&dirs.support, &[STAGED]) {
        let _ = remove(&staged);
    }
    let time = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified());
    let Ok(marked) = time(dirs.marker()) else { return };
    log::info!("finishing a sign-out that was interrupted");
    if time(dirs.credentials()).is_ok_and(|t| t > marked) {
        finish_with_sign_in(dirs);
    } else if clear(dirs).is_ok() {
        let _ = std::fs::remove_file(dirs.marker());
    }
}

/// The same, where the sign-in there is a new one
fn finish_with_sign_in(dirs: &Dirs) {
    if dirs.marker().exists() && clear_but_the_sign_in(dirs).is_ok() {
        let _ = std::fs::remove_file(dirs.marker());
    }
}

/// Before a new sign-in is kept: what a sign-out couldn't delete goes
pub fn finish_sign_out(dirs: &Dirs) {
    if dirs.marker().exists() && clear(dirs).is_ok() {
        let _ = std::fs::remove_file(dirs.marker());
    }
}

/// A player nothing listens to, with nothing loaded
fn idle_player() -> Player {
    Player::start(|sink| Box::new(SimBackend::new(sink)), || {})
}

/// Everything a sign-out ends, taken out of the app
pub struct Leaving {
    player: Player,
    sync: Option<SyncRun>,
    account: Account,
    /// A new sign-in to go on with, and not none
    signed_in: Option<StagedSignIn>,
}

impl Leaving {
    /// End it all and delete the account's files (blocks: off the main
    /// thread). The error is what couldn't be deleted. With a new sign-in
    /// to the same account, its files stay.
    pub fn run(self) -> io::Result<()> {
        let Leaving { player, mut sync, account, signed_in } = self;
        let Account { dirs, close } = account;
        let stays = signed_in.as_ref().is_some_and(|staged| markify_core::sign_in::same_account(&dirs.support, staged.folder()));
        if stays {
            log::info!("signed in to the same account again");
        } else if let Err(e) = std::fs::create_dir_all(&dirs.support).and_then(|_| std::fs::write(dirs.marker(), b"")) {
            log::warn!("signing out: no marker, a crash now would leave files behind: {e}");
        }
        if let Some(run) = &sync {
            run.cancel();
        }
        // Markify's own speaker only: another device plays on
        player.send(Command::Stop);
        let stopped = player.shutdown(PLAYER_WAIT);
        if !stopped {
            log::warn!("signing out: the player didn't stop within {PLAYER_WAIT:?}");
        }
        close();
        crate::recents::drop_saves();
        let synced = sync.as_mut().is_none_or(|run| run.join(SYNC_WAIT) == SyncStop::Stopped);
        if !synced {
            log::warn!("signing out: the library sync didn't stop within {SYNC_WAIT:?}");
        }
        if !stays {
            clear(&dirs)?;
            // Something still running could leave a file yet: the next launch
            // looks again
            if stopped && synced {
                let _ = std::fs::remove_file(dirs.marker());
            }
        }
        if let Some(staged) = signed_in {
            crate::sign_in::keep(staged, &dirs)?;
            log::info!("signed in");
        } else {
            log::info!("signed out");
        }
        Ok(())
    }
}

/// Waits for a sign-in: a credentials file that's new, and that librespot
/// has finished writing. Its contents are librespot's alone.
pub struct SignIn {
    dirs: Dirs,
    /// The file as it was when the wait began (a sign-out that couldn't
    /// delete it), then as last seen
    before: Option<Seen>,
    last: Option<Seen>,
}

type Seen = (u64, Option<std::time::SystemTime>);

impl SignIn {
    pub fn new(dirs: Dirs) -> SignIn {
        let before = seen(&dirs.credentials());
        SignIn { dirs, before, last: None }
    }

    /// Signed in since? True once, when the file has held still for a look
    pub fn check(&mut self) -> bool {
        let now = seen(&self.dirs.credentials()).filter(|(len, _)| *len > 0);
        let settled = now.is_some() && now != self.before && now == self.last;
        self.last = now;
        if settled {
            // A sign-out that left something behind finishes before the new
            // account's files come, and the next launch must not take those
            finish_with_sign_in(&self.dirs);
        }
        settled
    }
}

fn seen(file: &Path) -> Option<Seen> {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

/// Where a sign-out stands
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignOutStep {
    /// "Sign out of Spotify?"
    Asking,
    /// Under way: the window waits
    Leaving,
    /// Signed in again: the run with the sign-in before is ending
    Renewing,
}

/// What the window shows next: a run signed out, or in again
pub struct Next {
    pub start: Start,
    pub note: Option<String>,
}

/// The window's root: the app, replaced whole when the owner signs out or
/// in, so nothing carries over
pub struct Shell {
    pub app: Entity<MarkifyApp>,
    /// Markify's own, whoever is signed in
    updates: Entity<AppUpdates>,
    _watch: Subscription,
}

impl Shell {
    pub fn new(start: Start, updates: Entity<AppUpdates>, window: &mut Window, cx: &mut Context<Self>) -> Shell {
        let app = cx.new(|cx| MarkifyApp::new(start, updates.clone(), window, cx));
        let _watch = Self::watch(&app, window, cx);
        Shell { app, updates, _watch }
    }

    fn watch(app: &Entity<MarkifyApp>, window: &mut Window, cx: &mut Context<Self>) -> Subscription {
        cx.observe_in(app, window, |shell, app, window, cx| {
            let Some(Next { start, note }) = app.update(cx, |app, _| app.next.take()) else { return };
            // Lyrics and Now Playing keep theirs apart from the app
            crate::views::lyrics::forget_view(cx);
            crate::views::now_playing::forget_view(cx);
            let updates = shell.updates.clone();
            let fresh = cx.new(|cx| {
                let mut fresh = MarkifyApp::new(start, updates, window, cx);
                // The dev steps belong to the first app
                fresh.dev.pending = None;
                if let Some(note) = note {
                    fresh.show_toast(note, false, cx);
                }
                fresh
            });
            shell._watch = Self::watch(&fresh, window, cx);
            shell.app = fresh;
            cx.notify();
        })
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.app.clone()
    }
}

impl MarkifyApp {
    pub fn can_sign_out(&self) -> bool {
        self.account.is_some() && self.sign_out.is_none()
    }

    /// "Sign Out…" (the app menu) and "Sign out" (⌘K): ask first
    pub fn ask_sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_sign_out() {
            return;
        }
        // A half-made playlist or rename goes with its dialog
        self.close_overlays(window, cx);
        if self.now_playing_open(cx) {
            self.close_now_playing(window, cx);
        }
        // The dialog takes the keys, a text field's too
        window.focus(&self.focus, cx);
        self.sign_out = Some(SignOutStep::Asking);
        cx.notify();
    }

    pub fn cancel_sign_out(&mut self, cx: &mut Context<Self>) {
        if self.sign_out == Some(SignOutStep::Asking) {
            self.sign_out = None;
            cx.notify();
        }
    }

    /// The owner said yes
    pub fn confirm_sign_out(&mut self, cx: &mut Context<Self>) {
        if self.sign_out != Some(SignOutStep::Asking) || self.account.is_none() {
            return;
        }
        // Songs moved with ⌥↑↓ a moment ago are a change made
        self.send_move(cx);
        self.sign_out = Some(SignOutStep::Leaving);
        self.keep_speaker_volume();
        self.lyrics_open = false;
        cx.notify();
        self.drop_sign_in();
        if !self.edits_under_way() {
            return self.leave(None, cx);
        }
        self.player.send(Command::Stop);
        self.push_task(cx.spawn(async move |this, cx| {
            for _ in 0..EDITS_WAIT.as_millis() / EDITS_LOOK.as_millis() {
                cx.background_executor().timer(EDITS_LOOK).await;
                if !this.update(cx, |this, _| this.edits_under_way()).unwrap_or(false) {
                    break;
                }
            }
            this.update(cx, |this, cx| this.leave(None, cx)).ok();
        }));
    }

    /// Changes to the library that Spotify hasn't answered yet
    fn edits_under_way(&self) -> bool {
        self.writes.busy() || !self.library.liking.is_empty()
    }

    /// The account is being left: nothing more is changed or kept for it
    pub fn is_leaving(&self) -> bool {
        matches!(self.sign_out, Some(SignOutStep::Leaving | SignOutStep::Renewing))
    }

    /// Go on with the sign-in in `staged` instead of the one there is
    pub(crate) fn leave_for(&mut self, staged: StagedSignIn, cx: &mut Context<Self>) {
        self.sign_out = Some(SignOutStep::Renewing);
        self.keep_speaker_volume();
        self.lyrics_open = false;
        self.leave(Some(staged), cx);
    }

    /// End everything and delete the account's files, on a thread; then go
    /// on signed out, or with the new sign-in in `signed_in`
    fn leave(&mut self, signed_in: Option<StagedSignIn>, cx: &mut Context<Self>) {
        let Some(account) = self.account.take() else { return };
        let lost = match (self.writes.busy(), self.library.liking.is_empty()) {
            (true, _) => Some("Some playlist changes didn't reach Spotify"),
            (_, false) => Some("Some changes to Liked Songs didn't reach Spotify"),
            _ => None,
        };
        if let Some(lost) = lost {
            log::warn!("signing out after {EDITS_WAIT:?}: {lost}; dropped");
        }
        self.writes.close();
        // Whatever still sends commands reaches a player that does nothing
        let player = std::mem::replace(&mut self.player, idle_player());
        self.now = PlayerState::default();
        self.clear_now_playing();
        let (renewed, start_again) = (signed_in.is_some(), self.sign_in_means.start.clone());
        let leaving = Leaving { player, sync: self.sync.take(), account, signed_in };
        self.sync_status = None;
        let (tx, rx) = futures::channel::oneshot::channel();
        let thread = std::thread::Builder::new().name("markify-sign-out".into()).spawn(move || {
            let _ = tx.send(leaving.run());
        });
        match thread {
            Ok(t) => self.leaving = Some(t),
            Err(e) => log::error!("signing out: {e}"),
        }
        self.push_task(cx.spawn(async move |this, cx| {
            let kept = match rx.await {
                Ok(Ok(())) => None,
                _ if renewed => Some("Couldn't sign in again".to_string()),
                Ok(Err(e)) => Some(format!("Couldn't delete everything ({e})")),
                Err(_) => Some("Couldn't delete everything".to_string()),
            };
            let notes: Vec<String> = lost.map(String::from).into_iter().chain(kept).collect();
            let note = (!notes.is_empty()).then(|| notes.join(". "));
            this.update(cx, |this, cx| {
                // (Without credentials that starts signed out, too)
                let start = if renewed { start_again() } else { session::signed_out() };
                this.next = Some(Next { start, note });
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Quitting while a sign-out runs: let it finish (its files are deleted
    /// at the next launch otherwise)
    pub fn finish_leaving(&mut self, wait: Duration, cx: &mut Context<Self>) {
        if self.is_leaving() {
            // (Still waiting for edits: no longer)
            self.leave(None, cx);
        }
        let Some(thread) = self.leaving.take() else { return };
        let start = std::time::Instant::now();
        while !thread.is_finished() && start.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Signed out: look for a new sign-in, and start over with it
    pub fn watch_sign_in(&mut self, cx: &mut Context<Self>) {
        let (Mode::SignedOut(_), Some(dirs)) = (&self.mode, session::account_dirs()) else { return };
        let mut sign_in = SignIn::new(dirs);
        self.push_task(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(SIGN_IN_EVERY).await;
            if !sign_in.check() {
                if this.upgrade().is_none() {
                    return;
                }
                continue;
            }
            this.update(cx, |this, cx| {
                this.next = Some(Next { start: (this.sign_in_means.start)(), note: None });
                cx.notify();
            })
            .ok();
            return;
        }));
    }

    /// The dialog's keys: ↩ signs out (not one still held from the palette),
    /// esc doesn't. The app's own keys are off meanwhile (see `render`).
    pub fn sign_out_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            "enter" if !self.held_keys.repeats(ev) => self.confirm_sign_out(cx),
            "escape" => self.cancel_sign_out(cx),
            _ => {}
        }
    }

    pub fn render_sign_out(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let step = self.sign_out?;
        let title = div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK));
        let body = if step == SignOutStep::Asking {
            div().child(title.child("Sign out of Spotify?")).child(
                div()
                    .mt(px(20.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(outline_button("sign-out-cancel", "Cancel", Box::new(cx.listener(|this, _, _, cx| this.cancel_sign_out(cx)))))
                    .child(primary_button("sign-out-confirm", "Sign out", true, Box::new(cx.listener(|this, _, _, cx| this.confirm_sign_out(cx))))),
            )
        } else {
            div().flex().items_center().gap(px(10.)).child(spinner()).child(title.child(if step == SignOutStep::Renewing { "Signing in…" } else { "Signing out…" }))
        };
        Some(
            Scrim::new("sign-out-backdrop")
                .flex()
                .justify_center()
                .pt(px(180.))
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.cancel_sign_out(cx)))
                .child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(ModalPanel::new().w(px(340.)).child(body.p(px(20.)))))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mirror::app_side::start_sync_from;
    use crate::mirror::MirrorSource;
    use crate::session::Shared;
    // gpui_kit's glob brings its own `test` attribute
    use core::prelude::v1::test;
    use markify_core::Source;
    use markify_library::fake::{synthetic, FakeClient, FakeSpotify, SyntheticSpec};
    use std::sync::Arc;
    use std::time::Instant;

    /// Every file an account leaves
    const THEIRS: [&str; 17] = [
        "support/credentials.json",
        "support/library.sqlite3",
        "support/library.sqlite3-wal",
        "support/library.sqlite3-shm",
        "support/recent-searches.json",
        "support/open-folders.json",
        "support/liked-songs-alias",
        "support/liked-songs-alias.tmp-12",
        "support/soloist/data/login",
        "support/soloist/data/deep/er",
        "support/soloist/paired",
        "support/soloist/connect-device",
        "cache/playlist-covers.json",
        "cache/audio/ab/cd",
        "cache/soloist/x",
        "cache/lyrics/1.json",
        "cache/art/0a1b",
    ];
    /// And every one that isn't the account's
    const STAYS: [&str; 7] = ["support/volume", "support/local-files-folder", "support/speaker-name", "support/connect-controller-id", "support/connect-controller-id-cli", "support/soloist/bin/soloist", "cache/pathfinder.json"];

    fn fill(root: &Path) {
        for f in THEIRS.iter().chain(&STAYS) {
            let path = root.join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
    }

    fn files(root: &Path) -> Vec<String> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    walk(&e.path(), root, out);
                } else {
                    out.push(e.path().strip_prefix(root).unwrap().to_string_lossy().into_owned());
                }
            }
        }
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out.sort();
        out
    }

    fn stays() -> Vec<String> {
        let mut s: Vec<String> = STAYS.iter().map(|s| s.to_string()).collect();
        s.sort();
        s
    }

    #[test]
    fn clearing_deletes_everything_of_the_accounts_and_nothing_else() {
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs::within(root.path());
        fill(root.path());
        clear(&dirs).unwrap();
        assert_eq!(files(root.path()), stays());
        // Nothing there is fine too
        clear(&dirs).unwrap();
        clear(&Dirs::within(&root.path().join("nowhere"))).unwrap();
    }

    #[test]
    fn a_sign_out_cut_short_is_finished_at_the_next_launch() {
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs::within(root.path());
        fill(root.path());
        // No sign-out was under way: nothing is touched
        finish_interrupted(&dirs);
        assert_eq!(files(root.path()).len(), THEIRS.len() + STAYS.len());
        std::fs::write(dirs.marker(), b"").unwrap();
        finish_interrupted(&dirs);
        assert_eq!(files(root.path()), stays(), "the marker goes too");
        // Signed in again since, with Markify closed: that sign-in stays
        fill(root.path());
        std::fs::write(dirs.marker(), b"").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(dirs.credentials(), b"new").unwrap();
        finish_interrupted(&dirs);
        let mut want = stays();
        want.insert(want.iter().position(|f| f.as_str() > "support/credentials.json").unwrap(), "support/credentials.json".into());
        assert_eq!(files(root.path()), want);
    }

    #[test]
    fn a_sign_in_is_noticed_once_its_file_is_whole() {
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs::within(root.path());
        std::fs::create_dir_all(&dirs.support).unwrap();
        let mut wait = SignIn::new(dirs.clone());
        assert!(!wait.check());
        // librespot creates the file, then writes it
        std::fs::write(dirs.credentials(), b"").unwrap();
        assert!(!wait.check() && !wait.check(), "empty: still being written");
        std::fs::write(dirs.credentials(), b"{\"a\"").unwrap();
        assert!(!wait.check(), "just seen");
        std::fs::write(dirs.credentials(), b"{\"a\":1}").unwrap();
        assert!(!wait.check(), "changed since");
        std::fs::write(dirs.marker(), b"").unwrap();
        assert!(wait.check());
        assert!(!dirs.marker().exists(), "the next launch must not delete the new sign-in");
        // A file a sign-out couldn't delete isn't a new sign-in
        let mut wait = SignIn::new(dirs.clone());
        assert!(!wait.check() && !wait.check());
        std::fs::write(dirs.credentials(), b"{\"another\":1}").unwrap();
        assert!(!wait.check());
        assert!(wait.check());
    }

    /// The whole of it, on a throwaway folder: a real mirror with a sync
    /// that's waiting for its session, songs still being played into the
    /// mirror, and threads that would write late.
    #[test]
    fn nothing_of_the_account_comes_back_after_signing_out() {
        let root = tempfile::tempdir().unwrap();
        let dirs = Dirs::within(root.path());
        fill(root.path());
        for f in ["library.sqlite3", "library.sqlite3-wal", "library.sqlite3-shm"] {
            std::fs::remove_file(dirs.support.join(f)).unwrap();
        }
        let db = dirs.support.join("library.sqlite3");
        let spec = SyntheticSpec { tracks: 40, playlists: 2, saved_albums: 2, followed_artists: 2, plays: 5, ..Default::default() };
        let api: &'static FakeSpotify = Box::leak(Box::new(FakeSpotify::new(synthetic(&spec))));
        let fake = move || Ok(Box::new(FakeClient(api)) as Box<dyn markify_library::TypedLibrarySource>);
        let first = start_sync_from(db.clone(), fake);
        first.thread.join().unwrap();
        let live: Arc<dyn Source> = Arc::new(markify_core::fixture::Fixture::generate(1));
        let mirror = MirrorSource::open(&db, live.clone()).unwrap();
        assert!(mirror.is_ready());
        let song = mirror.library().all_liked_uris().unwrap().into_iter().next().unwrap();

        // The session: its first login is on its way, and ends by writing
        // the credentials unless it's closed (as Session::connect's)
        let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (c, credentials) = (closed.clone(), dirs.credentials());
        let session = Arc::new(Shared::new(move || {
            let until = Instant::now() + Duration::from_secs(5);
            while Instant::now() < until {
                if c.load(std::sync::atomic::Ordering::SeqCst) {
                    anyhow::bail!("the session was shut down");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            std::fs::write(&credentials, b"old").unwrap();
            Ok(())
        }));
        let s = session.clone();
        let waiting = start_sync_from(db.clone(), move || {
            s.get()?;
            fake()
        });
        std::thread::sleep(Duration::from_millis(50));

        let s = session.clone();
        let close = move || {
            closed.store(true, std::sync::atomic::Ordering::SeqCst);
            s.close();
        };
        let leaving = Leaving {
            player: idle_player(),
            sync: Some(SyncRun::new((waiting.cancel.clone(), waiting.thread), 0)),
            account: Account { dirs: dirs.clone(), close: Box::new(close) },
            signed_in: None,
        };
        let t = Instant::now();
        leaving.run().unwrap();
        assert!(t.elapsed() < Duration::from_secs(3), "nothing was waited out: {:?}", t.elapsed());
        assert_eq!(files(root.path()), stays());

        // Late: a play noted by the old mirror, a sync that starts, a caller
        // that wants the session
        mirror.record_play(&song, None);
        let late = start_sync_from(db.clone(), {
            let s = session.clone();
            move || {
                s.get()?;
                fake()
            }
        });
        late.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(session.get().is_err());
        late.thread.join().unwrap();
        // (That one raced its cancel: at worst it made an empty mirror)
        let left: Vec<String> = files(root.path()).into_iter().filter(|f| !f.starts_with("support/library.sqlite3")).collect();
        assert_eq!(left, stays());

        // The next account starts from an empty mirror, whatever the old
        // connection still writes, and keeps it when that one closes
        let next = MirrorSource::open(&db, live).unwrap();
        assert!(!next.is_ready());
        mirror.record_play(&song, None);
        assert!(next.library().all_liked_uris().unwrap().is_empty());
        let again = start_sync_from(db.clone(), fake);
        again.thread.join().unwrap();
        drop(mirror);
        assert!(!next.library().all_liked_uris().unwrap().is_empty());
        assert!(!MirrorSource::open(&db, Arc::new(markify_core::fixture::Fixture::generate(1))).unwrap().library().all_liked_uris().unwrap().is_empty());
    }
}
