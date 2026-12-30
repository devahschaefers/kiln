//! A GPUI app's own updates, as each of Kiln's apps has them: finding a newer
//! build now and then, saying "Update ready", and restarting into it. The work
//! is [`kiln_update`]'s; how it looks and where it goes is the app's.
//!
//! 1. [`launch`] first thing in `main`, before the log, the lock and the data.
//! 2. An [`AppUpdates`] entity with the updater that gives (or none). The app
//!    [reports that its data is open](AppUpdates::report_data_open) and
//!    [`watch_window`](AppUpdates::watch_window)s with it: with both, the app is
//!    up, and starts looking for newer builds.
//! 3. The app observes it, and shows "Update ready" while
//!    [`is_ready`](AppUpdates::is_ready) and what
//!    [`take_notice`](AppUpdates::take_notice) gives.
//! 4. On a click the app does all it does before quitting, then
//!    [`restart_into_update`](AppUpdates::restart_into_update), then quits.
//!
//! While [`is_on_trial`](AppUpdates::is_on_trial) the build may yet be replaced
//! by the one before it, along with its data. An app should do nothing then that
//! can't be taken back, and end if it can't open its data, leaving that as it is.

mod launch;
mod notice;

pub use kiln_update::Updater;
pub use launch::{launch, Launch};
pub use notice::UpdateNotice;

use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::StreamExt;
use gpui_kit::{App, AppContext, Context, Entity, Task, Window};
use kiln_core::build_info::BuildInfo;
use kiln_update::{CheckError, UpdateState};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Once};
use std::time::Duration;

/// How long after it is up an app first looks for a newer build: opening has the
/// machine to itself until then
const FIRST_CHECK: Duration = Duration::from_secs(20);
const CHECK_EVERY: Duration = Duration::from_secs(4 * 60 * 60);
/// A window nobody sees (the screen is locked, another app is full screen) isn't
/// asked for frames after its first, but the app in it runs
const UNSEEN_WINDOW: Duration = Duration::from_secs(1);

/// Debug builds only: show `ready`, `failed` or `cannot-sign`, for pictures of
/// how an app looks then
const PRETEND_UPDATE: &str = "KILN_PRETEND_UPDATE";

/// Reports to the updater, once, that the app is up
struct UpReporter {
    updater: Updater,
    reported: Once,
}

impl UpReporter {
    /// Returns when it is reported, also if another thread is just doing that
    fn report(&self) {
        self.reported.call_once(|| self.updater.report_up());
    }
}

/// What an app knows and shows of its updates
pub struct AppUpdates {
    /// `None` in a build that isn't updated
    updater: Option<Updater>,
    up_reporter: Option<Arc<UpReporter>>,
    data_open: Rc<Cell<bool>>,
    /// The window shows something, or had the time to and nobody sees it
    window_drawn_or_unseen: bool,
    /// The window gets frames, so somebody can see what it shows
    window_visible: bool,
    /// Data open and window drawn (or unseen), and the updater is being told
    came_up: bool,
    on_trial: bool,
    ready: bool,
    notice: Option<UpdateNotice>,
    /// The build it was already said of that it can't be signed
    unsignable_build: Option<u64>,
    changed: UnboundedSender<()>,
    _follow: Task<()>,
}

impl AppUpdates {
    pub fn new(updater: Option<Updater>, cx: &mut App) -> Entity<AppUpdates> {
        cx.new(|cx| {
            let (changed, mut changes) = unbounded();
            if let Some(updater) = &updater {
                let changed = changed.clone();
                updater.on_change(move |_| {
                    let _ = changed.unbounded_send(());
                });
            }
            let follow = cx.spawn(async move |this, cx| {
                while changes.next().await.is_some() {
                    if this.update(cx, |this: &mut AppUpdates, cx| this.refresh(cx)).is_err() {
                        break;
                    }
                }
            });
            let up_reporter = updater.clone().map(|updater| Arc::new(UpReporter { updater, reported: Once::new() }));
            let data_open = Rc::new(Cell::new(false));
            if let Some(up_reporter) = up_reporter.clone() {
                // An app that quits as it should works. Without a report it would look like
                // one that crashed, however soon after it opened the user quits it. (Not
                // through this entity, which goes with the window.)
                let data_open = data_open.clone();
                App::on_app_quit(cx, move |_| {
                    if data_open.get() {
                        up_reporter.report();
                    }
                    async {}
                })
                .detach();
            }
            let mut updates = AppUpdates {
                on_trial: updater.as_ref().is_some_and(Updater::is_on_trial),
                updater,
                up_reporter,
                data_open,
                window_drawn_or_unseen: false,
                window_visible: false,
                came_up: false,
                ready: false,
                notice: None,
                unsignable_build: None,
                changed,
                _follow: follow,
            };
            updates.refresh(cx);
            updates.pretend();
            updates
        })
    }

    /// Tell it that the app can read and write its data
    pub fn report_data_open(&mut self, cx: &mut Context<Self>) {
        self.data_open.set(true);
        self.come_up_if_all_is_there(cx);
    }

    /// Tell it that the app goes on without the data it had, which it couldn't
    /// open. It is up all the same, and a copy of that data is kept. Not on
    /// trial, when it is to end instead.
    pub fn report_data_unreadable(&mut self, cx: &mut Context<Self>) {
        if self.on_trial {
            return;
        }
        if let Some(updater) = &self.updater {
            updater.report_data_unreadable();
        }
        self.report_data_open(cx);
    }

    /// Take note when the first frame of `window`, which was just opened, is there
    pub fn watch_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        // The first frame is on screen once the one after it begins
        window.on_next_frame(move |window, _| {
            window.refresh();
            window.on_next_frame(move |_, cx| {
                let _ = this.update(cx, |this, cx| this.note_window_visible(cx));
            });
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNSEEN_WINDOW).await;
            let _ = this.update(cx, |this, cx| this.note_window_drawn_or_unseen(cx));
        })
        .detach();
    }

    /// Whether to show "Update ready"
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// Whether this build was just installed and may yet have to give way to the
    /// one before it. It is over soon after the app is up, and observers hear of it.
    pub fn is_on_trial(&self) -> bool {
        self.on_trial
    }

    /// Whether the app is up, and this build is here to stay
    pub fn is_up(&self) -> bool {
        self.came_up && !self.on_trial
    }

    /// What to tell the user now: once, so show it. Nothing before the app is up
    /// in a window that can be seen (the screen may have been locked).
    pub fn take_notice(&mut self) -> Option<UpdateNotice> {
        let notice = self.notice.take_if(|_| (self.came_up && self.window_visible) || self.updater.is_none())?;
        if let (UpdateNotice::Failed, Some(updater)) = (notice, &self.updater) {
            updater.report_failure_shown();
        }
        Some(notice)
    }

    /// Have the newer build opened as soon as this app has quit, which is what it
    /// should do next, with nothing left that could keep it from that. If this
    /// fails, it goes on as it was and shows the notice.
    pub fn restart_into_update(&self) -> Result<(), UpdateNotice> {
        let restarted = self.updater.as_ref().map(Updater::restart_into_update);
        match restarted {
            Some(Ok(())) => return Ok(()),
            Some(Err(err)) => log::warn!("updates: couldn't restart: {err}"),
            None => log::warn!("updates: this build has no updater"),
        }
        Err(UpdateNotice::CannotRestart)
    }

    /// Look for a newer build now rather than in a while (for checks)
    pub fn check_now(&self, cx: &App) -> Task<()> {
        let updater = self.updater.clone();
        cx.background_executor().spawn(async move {
            if let Some(updater) = updater {
                check(&updater);
            }
        })
    }

    fn note_window_visible(&mut self, cx: &mut Context<Self>) {
        self.window_visible = true;
        // A notice may have waited for this
        cx.notify();
        self.note_window_drawn_or_unseen(cx);
    }

    fn note_window_drawn_or_unseen(&mut self, cx: &mut Context<Self>) {
        self.window_drawn_or_unseen = true;
        self.come_up_if_all_is_there(cx);
    }

    fn come_up_if_all_is_there(&mut self, cx: &mut Context<Self>) {
        if self.came_up || !self.data_open.get() || !self.window_drawn_or_unseen {
            return;
        }
        self.came_up = true;
        cx.notify();
        let Some(up_reporter) = self.up_reporter.clone() else { return };
        let changed = self.changed.clone();
        let look_for_updates = move || {
            up_reporter.report();
            // Whether or not that ended the trial
            let _ = changed.unbounded_send(());
            std::thread::sleep(FIRST_CHECK);
            while check(&up_reporter.updater) {
                std::thread::sleep(CHECK_EVERY);
            }
        };
        if let Err(err) = std::thread::Builder::new().name("updates".into()).spawn(look_for_updates) {
            log::warn!("updates: no thread to look for them on: {err}");
        }
    }

    /// Take over what the updater says now
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(updater) = &self.updater else { return };
        let before = (self.on_trial, self.ready, self.notice);
        let state = updater.state();
        self.on_trial = updater.is_on_trial();
        // Until it is up, a build just installed is itself still noted as the one that is ready
        self.ready = matches!(state, UpdateState::Ready(_)) && !self.on_trial;
        match state {
            UpdateState::LastUpdateFailed(failure) if self.notice != Some(UpdateNotice::Failed) => {
                log::warn!("updates: build {} was not installed: {}", failure.build, failure.reason);
                self.notice = Some(UpdateNotice::Failed);
            }
            UpdateState::CannotSign(failure) if self.unsignable_build != Some(failure.build) => {
                log::warn!("updates: build {} can't be signed: {}", failure.build, failure.reason);
                self.unsignable_build = Some(failure.build);
                self.notice = Some(UpdateNotice::CannotSign);
            }
            _ => {}
        }
        if before != (self.on_trial, self.ready, self.notice) {
            cx.notify();
        }
    }

    fn pretend(&mut self) {
        if !cfg!(debug_assertions) || self.updater.is_some() {
            return;
        }
        match std::env::var(PRETEND_UPDATE).as_deref() {
            Ok("ready") => self.ready = true,
            Ok("failed") => self.notice = Some(UpdateNotice::Failed),
            Ok("cannot-sign") => self.notice = Some(UpdateNotice::CannotSign),
            _ => {}
        }
    }
}

/// Look for a newer build. A failure is only logged. Whether to look again later.
fn check(updater: &Updater) -> bool {
    match updater.check() {
        Ok(_) => true,
        Err(err) => {
            log::info!("updates: {err}");
            !matches!(err, CheckError::CannotUpdate(_))
        }
    }
}

/// "Notes 0.1.0, build 1234", as settings show it; `None` for a development build
pub fn version_line(app_name: &str, build: &BuildInfo) -> Option<String> {
    build.build.map(|number| format!("{app_name} {}, build {number}", build.version))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Empty, IntoElement, Render};
    use gpui::TestAppContext;
    use kiln_update::{InstalledApp, Registry, TimeLimits};
    use std::time::Instant;

    /// A build just installed, which the helper opened. (It is not one that is
    /// really installed, so it looks for no newer ones.)
    fn build_on_trial(dir: &tempfile::TempDir) -> Updater {
        std::env::set_var("KILN_UPDATE_OPENED_BY_HELPER", "1");
        let updater = kiln_update::launch(InstalledApp {
            id: "notes".into(),
            build: 2,
            data_version: 1,
            folder: dir.path().join("notes"),
            data_paths: vec![],
            registry: Registry::new("/nowhere", ""),
            time_limits: TimeLimits::default(),
        });
        let updater = updater.unwrap();
        assert!(updater.is_on_trial());
        updater
    }

    struct Notes(Entity<AppUpdates>);

    impl Render for Notes {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Empty
        }
    }

    /// One test, as the environment is the whole process's
    #[test]
    fn when_a_build_just_installed_is_up() {
        let dir = tempfile::tempdir().unwrap();

        // Quit by the user before the window was drawn again: it works
        let mut cx = TestAppContext::single();
        let updater = build_on_trial(&dir);
        let updates = cx.update(|cx| AppUpdates::new(Some(updater.clone()), cx));
        updates.update(&mut cx, |updates, cx| updates.report_data_open(cx));
        assert!(updater.is_on_trial());
        drop(updates); // As when the last window is closed
        cx.quit();
        assert!(!updater.is_on_trial());

        // The same with data it hasn't opened: nobody knows
        let cx = TestAppContext::single();
        let updater = build_on_trial(&dir);
        let _updates = cx.update(|cx| AppUpdates::new(Some(updater.clone()), cx));
        cx.quit();
        assert!(updater.is_on_trial());

        // In a window nobody sees, which gets no more frames
        let mut cx = TestAppContext::single();
        let updater = build_on_trial(&dir);
        let (notes, cx) = cx.add_window_view(|window, cx| {
            let updates = AppUpdates::new(Some(updater.clone()), cx);
            updates.update(cx, |updates, cx| {
                updates.watch_window(window, cx);
                updates.report_data_open(cx);
            });
            Notes(updates)
        });
        cx.executor().advance_clock(UNSEEN_WINDOW);
        // Said on a thread of its own, which the entity hears of
        let asked = Instant::now();
        while !notes.read_with(cx, |notes, cx| notes.0.read(cx).is_up()) {
            assert!(asked.elapsed() < Duration::from_secs(10), "it didn't say that it is up");
            std::thread::sleep(Duration::from_millis(5));
            cx.run_until_parked();
        }
        assert!(!updater.is_on_trial());

        // What went wrong is told once somebody can see the window
        let updates = notes.read_with(cx, |notes, _| notes.0.clone());
        updates.update(cx, |updates, cx| {
            updates.notice = Some(UpdateNotice::Failed);
            assert_eq!(updates.take_notice(), None);
            updates.note_window_visible(cx);
            assert_eq!(updates.take_notice(), Some(UpdateNotice::Failed));
            assert_eq!(updates.take_notice(), None);
        });
    }
}
