//! `<APP>_SHOT=<file.png>`: save the window's frame and quit (`screenshots`
//! feature). Needs no screen-recording permission and no display that is
//! awake: frames are drawn on a timer ([`pump_frames`]), and the shot draws
//! the window itself just before reading it back ([`save_frame`]: GPUI's
//! `render_to_image` reads the last drawn scene, which may be stale or empty
//! if nothing drew since the state changed).

use crate::config::DevConfig;
use crate::runner::DevApp;
use gpui_kit::*;
use std::time::Duration;

/// How long a shot waits, at most, for [`DevApp::dev_assets_loading`] to reach 0
const ASSETS_POLL: Duration = Duration::from_millis(50);
const ASSETS_POLLS: usize = 200;

/// In a screenshot run, draw frames on a timer instead of the display's
/// clock, so screenshots work with the display asleep (or on a machine
/// without one). The window still opens; it just doesn't wait for vsync.
/// Call once, when the root view is made.
pub fn pump_frames<T: 'static>(config: &DevConfig, window: &mut Window, cx: &mut Context<T>) {
    if !config.shot_requested() {
        return;
    }
    cx.spawn_in(window, async move |_, cx| loop {
        cx.background_executor().timer(Duration::from_millis(50)).await;
        if cx.update(|window, cx| window.draw(cx).clear(cx)).is_err() {
            break;
        }
    })
    .detach();
}

/// Once the steps ran and the app has settled, save the frame to
/// `<P>_SHOT` and quit (call from `render`). With `<P>_SHOT_NOW=1` it
/// doesn't wait for the app to be ready or settle, only for steps it has
/// started. Before the shot: up to 10 s for [`DevApp::dev_assets_loading`]
/// to reach 0, then `<P>_SHOT_DELAY_MS` ([`DevConfig::shot_delay_ms`]).
pub fn schedule_shot<T: DevApp>(app: &mut T, window: &mut Window, cx: &mut Context<T>) {
    let config = app.dev().config;
    let Ok(path) = std::env::var(config.var("SHOT")) else { return };
    let now = std::env::var(config.var("SHOT_NOW")).is_ok_and(|v| v == "1");
    let waiting = if now {
        // Steps run only once the app is ready; until then, shoot what's there
        app.dev_ready() && app.dev().pending()
    } else {
        !app.dev_ready() || app.dev().pending() || app.dev_shot_waiting()
    };
    if app.dev().shot_scheduled || waiting {
        return;
    }
    app.dev_mut().shot_scheduled = true;
    let delay = std::env::var(config.var("SHOT_DELAY_MS")).ok().and_then(|v| v.parse().ok()).unwrap_or(config.shot_delay_ms);
    cx.spawn_in(window, async move |this, cx| {
        // Images decode off the main thread; wait for what's on screen
        for _ in 0..ASSETS_POLLS {
            cx.background_executor().timer(ASSETS_POLL).await;
            let busy = this.update(cx, |this, _| this.dev_assets_loading()).unwrap_or(0);
            if busy == 0 {
                break;
            }
        }
        cx.background_executor().timer(Duration::from_millis(delay)).await;
        cx.update(|window, cx| {
            save_frame(config.log_target, &path, window, cx);
            cx.quit();
        })
        .ok();
    })
    .detach();
}

/// Draw the window now and save what it drew to `path` (PNG), logging
/// `screenshot saved to <path>` or why not (to `target`). Drawing here rather than waiting
/// for the display: a sleeping display sends no frames, and this needs none.
pub fn save_frame(target: &str, path: &str, window: &mut Window, cx: &mut App) {
    window.draw(cx).clear(cx);
    match window.render_to_image() {
        Ok(img) => match img.save(path) {
            Ok(()) => log::info!(target: target, "screenshot saved to {path}"),
            Err(err) => log::error!(target: target, "screenshot save failed: {err}"),
        },
        Err(err) => log::error!(target: target, "screenshot failed: {err:#}"),
    }
}
