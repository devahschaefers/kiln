//! Runs `<APP>_OPEN`'s steps against an app view.
//!
//! The app implements [`DevApp`] and calls [`run_pending`] from its root
//! view's `render` while [`DevState::pending`]. Once [`DevApp::dev_ready`],
//! the steps run in order on the window's foreground executor:
//!
//! - `wait:<ms>` sleeps; `scrollbench` runs the benchmark; `quit` quits.
//! - `zoom:<factor>` sets the interface zoom inside an update of the app, then
//!   pauses as an app step does.
//! - Every other step runs inside an update of the app, then the runner
//!   pauses 150 ms and lets anything the step started loading land
//!   ([`DevApp::dev_loading`], up to 2 s) before the next one.
//! - Pointer and key steps are dispatched after that update, through GPUI's
//!   real event dispatch, so they reach the app as a user's would.
//!
//! When the last step ran, [`DevState::pending`] clears and the app is notified.

use crate::config::{DevConfig, DevState};
use crate::steps::{self, Action, Step};
use gpui_kit::*;
use std::time::Duration;

/// Pause after each step that isn't a `wait`
pub const STEP_PAUSE: Duration = Duration::from_millis(150);
/// How often, and how many times, the runner checks [`DevApp::dev_loading`] after a step
const LOADING_POLL: Duration = Duration::from_millis(20);
const LOADING_POLLS: usize = 100;

/// What `scrollbench` scrolls: the page's scroll handle, and how to name the
/// page in the benchmark's log line
pub struct ScrollTarget {
    pub handle: ScrollHandle,
    /// e.g. `Album("spotify:album:…"), 12 rows`
    pub label: String,
}

/// An app view that runs dev steps (and takes dev screenshots)
pub trait DevApp: Sized + 'static {
    fn dev(&self) -> &DevState;
    fn dev_mut(&mut self) -> &mut DevState;

    /// The steps wait for this (Markify: its library has loaded)
    fn dev_ready(&self) -> bool {
        true
    }

    /// Something a step started is still loading (a page): the runner waits
    /// for it before the next step
    fn dev_loading(&self) -> bool {
        false
    }

    /// One of the app's own steps. False when the app doesn't know it (the
    /// runner logs it).
    fn dev_step(&mut self, step: Step<'_>, window: &mut Window, cx: &mut Context<Self>) -> bool;

    /// What `scrollbench` scrolls; `None` if nothing (the step is then skipped)
    fn dev_scroll_target(&self) -> Option<ScrollTarget> {
        None
    }

    /// A shot waits for this to clear (default: [`Self::dev_loading`])
    fn dev_shot_waiting(&self) -> bool {
        self.dev_loading()
    }

    /// How many things on screen are still arriving (images decoding): a
    /// shot waits up to 10 s for none
    fn dev_assets_loading(&self) -> usize {
        0
    }
}

/// Start the pending steps, once the app is ready (call from `render`)
pub fn run_pending<T: DevApp>(app: &mut T, window: &mut Window, cx: &mut Context<T>) {
    if !app.dev_ready() || app.dev().running {
        return;
    }
    let Some(steps) = app.dev().pending.clone() else { return };
    app.dev_mut().running = true;
    let config = app.dev().config;
    let steps = steps::split(&steps);
    cx.spawn_in(window, async move |this, cx| {
        for step in steps {
            let wait = match steps::action(&step) {
                Action::Wait(ms) => Duration::from_millis(ms),
                Action::ScrollBench(pt) => {
                    crate::frame_stats::scroll_bench(config, &this, pt, cx).await;
                    Duration::ZERO
                }
                Action::Quit => {
                    cx.update(|_, cx| cx.quit()).ok();
                    return;
                }
                action => {
                    this.update_in(cx, |this, window, cx| apply(this, config, action, window, cx)).ok();
                    STEP_PAUSE
                }
            };
            cx.background_executor().timer(wait).await;
            // Let a page that's loading land before the next step
            for _ in 0..LOADING_POLLS {
                let loading = this.update(cx, |this, _| this.dev_loading()).unwrap_or(false);
                if !loading {
                    break;
                }
                cx.background_executor().timer(LOADING_POLL).await;
            }
        }
        this.update(cx, |this, cx| {
            let dev = this.dev_mut();
            dev.pending = None;
            dev.running = false;
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// One step inside an update of the app. Warnings name `<P>_OPEN` and go to
/// [`DevConfig::log_target`].
fn apply<T: DevApp>(app: &mut T, config: &DevConfig, action: Action<'_>, window: &mut Window, cx: &mut Context<T>) {
    let (var, target) = (config.var("OPEN"), config.log_target);
    match action {
        // The pointer through the real mouse dispatch (hover and links):
        // `mouse:<x>x<y>` moves it there, `click:<x>x<y>` clicks there
        Action::Mouse { at, click, arg } => {
            let name = if click { "click" } else { "mouse" };
            let Some((x, y)) = at else { return log::warn!(target: target, "{var} {name}: want <x>x<y>, got {arg}") };
            let (position, modifiers) = (point(px(x), px(y)), Modifiers::default());
            let mut events = vec![PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers })];
            if click {
                let button = MouseButton::Left;
                events.push(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }));
                events.push(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }));
            }
            // After this update: the events update the app again
            window.defer(cx, move |window, cx| {
                for e in events {
                    window.dispatch_event(e, cx);
                }
            });
        }
        // The mouse rests there (in points), for hover
        Action::Pointer(x, y) => {
            let position = point(px(x), px(y));
            window.defer(cx, move |window, cx| {
                let ev = MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() };
                window.dispatch_event(PlatformInput::MouseMove(ev), cx);
                window.refresh();
            });
        }
        Action::Keys(keys) => {
            for k in keys {
                // Keystroke::parse wants a 'static str; a dev run parses a handful
                let k: &'static str = Box::leak(k.to_string().into_boxed_str());
                match Keystroke::parse(k) {
                    // After this update: the key's action updates the app again
                    Ok(ks) => window.defer(cx, move |window, cx| {
                        window.dispatch_keystroke(ks, cx);
                    }),
                    Err(e) => log::warn!(target: target, "{var} keys: {k}: {e}"),
                }
            }
        }
        // The interface zoom, as ⌘ +/− would set it
        Action::Zoom(z) => {
            kiln_ui::zoom::set_zoom(z);
            cx.notify();
        }
        Action::App(step) => {
            if !app.dev_step(step, window, cx) {
                log::warn!(target: target, "{var}: unknown step {}", step.text);
            }
        }
        // The runner handles these itself
        Action::Wait(_) | Action::ScrollBench(_) | Action::Quit => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{run_pending, DevApp, DevState, Duration, Step};
    use crate::config::DevConfig;
    use gpui_kit::{div, Context, IntoElement, Render, TestAppContext, Window};
    use std::cell::RefCell;
    use std::rc::Rc;

    static CONFIG: DevConfig = DevConfig::new("KILNDEV_TEST");

    struct Fake {
        dev: DevState,
        ready: bool,
        seen: Rc<RefCell<Vec<String>>>,
    }

    impl DevApp for Fake {
        fn dev(&self) -> &DevState {
            &self.dev
        }
        fn dev_mut(&mut self) -> &mut DevState {
            &mut self.dev
        }
        fn dev_ready(&self) -> bool {
            self.ready
        }
        fn dev_step(&mut self, step: Step<'_>, _: &mut Window, _: &mut Context<Self>) -> bool {
            self.seen.borrow_mut().push(format!("{}={}", step.name, step.arg));
            step.name != "nope"
        }
    }

    impl Render for Fake {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if self.dev.pending() {
                run_pending(self, window, cx);
            }
            div()
        }
    }

    #[test]
    fn steps_run_in_order_once_the_app_is_ready() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut cx = TestAppContext::single();
        let s = seen.clone();
        let (view, vcx) = cx.add_window_view(|_, _| {
            let mut dev = DevState::new(&CONFIG);
            dev.pending = Some("album:3, wait:5,nope,keys:down,mouse:bad, search:a:b".into());
            Fake { dev, ready: false, seen: s }
        });
        vcx.run_until_parked();
        assert!(seen.borrow().is_empty(), "nothing runs before the app is ready");
        view.update(vcx, |f, cx| {
            f.ready = true;
            cx.notify();
        });
        for _ in 0..20 {
            vcx.executor().advance_clock(Duration::from_millis(200));
            vcx.run_until_parked();
        }
        assert_eq!(*seen.borrow(), ["album=3", "nope=", "search=a:b"]);
        view.update(vcx, |f, _| assert!(!f.dev.pending() && !f.dev.running));
    }
}
