//! Kiln's dev harness for GPUI apps: drive a window with steps and take
//! screenshots, the same way in every app, each app adding its own steps.
//!
//! - [`config`]: [`DevConfig`] (the app's variable prefix and defaults) and the
//!   variables it reads: `<P>_OPEN`, `<P>_SHOT`, `<P>_SHOT_NOW`,
//!   `<P>_SHOT_DELAY_MS`, `<P>_SIZE`, `<P>_BLINK`, `<P>_ZOOM`. [`DevState`] is
//!   what the runner keeps in the app's view.
//! - [`steps`]: the step language and its parser. The runner's own steps
//!   (`wait`, `quit`, `scrollbench`, `mouse`, `click`, `pointer`, `keys`,
//!   `zoom`) work in every app; the rest go to the app.
//! - [`runner`]: [`DevApp`], the trait an app's root view implements (its
//!   steps, when it's ready, what's still loading), and [`run_pending`].
//! - [`shot`] (`screenshots` feature): [`shot::schedule_shot`], the frame
//!   pump and [`shot::save_frame`], which draws before it reads the frame back.
//! - [`frame_stats`]: per-frame CPU timing and the scroll benchmark.
//!
//! Wiring, in the app (Markify's `dev.rs` is the worked example):
//!
//! ```ignore
//! pub static DEV: DevConfig = DevConfig::new("MYAPP").size(1280., 800.)
//!     .log_targets("myapp::dev", "myapp::frame_stats");
//! // the root view holds `dev: DevState::new(&DEV)` and implements DevApp;
//! // before opening the window: kiln_dev::apply_zoom(&DEV);
//! // window options: DEV.window_size(), DEV.window_kind();
//! // at view creation: #[cfg(feature = "screenshots")] kiln_dev::shot::pump_frames(&DEV, window, cx);
//! // in render(): if self.dev.pending() { kiln_dev::run_pending(self, window, cx) }
//! //              #[cfg(feature = "screenshots")] kiln_dev::shot::schedule_shot(self, window, cx);
//! ```
//!
//! The headless renders (tools/linux-render) only set `<P>_OPEN` and grab the
//! window from the X server once its frame holds still; `<P>_SHOT` is for
//! platforms where GPUI can read a frame back (macOS).

pub mod config;
pub mod frame_stats;
pub mod runner;
#[cfg(feature = "screenshots")]
pub mod shot;
pub mod steps;

pub use config::{DevConfig, DevState};

/// Start at `<P>_ZOOM`, if it's set (call before the window opens, so its
/// first frame is drawn at that zoom)
pub fn apply_zoom(config: &DevConfig) {
    if let Some(z) = config.zoom() {
        kiln_ui::zoom::set_zoom(z);
    }
}
pub use runner::{run_pending, DevApp, ScrollTarget};
pub use steps::{Action, Step};
