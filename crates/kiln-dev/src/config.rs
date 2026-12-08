//! The app's dev settings and the environment they're read from.
//!
//! Every variable is named after the app's prefix (`MARKIFY` gives
//! `MARKIFY_OPEN`, `MARKIFY_SHOT`, …):
//!
//! - `<P>_OPEN=<steps>`: steps to run once the app is ready ([`crate::steps`]).
//! - `<P>_SHOT=<file.png>`: save the window's frame once the steps ran and the
//!   app has settled, then quit (`screenshots` feature; [`crate::shot`]).
//! - `<P>_SHOT_NOW=1`: shoot without waiting for the app to be ready or settle.
//! - `<P>_SHOT_DELAY_MS=<ms>`: the pause before the shot ([`DevConfig::shot_delay_ms`]).
//! - `<P>_SIZE=<w>x<h>`: the window's size in points ([`DevConfig::size`]).
//! - `<P>_BLINK=1`: keep the caret blinking in a dev run ([`DevConfig::still_caret`]).
//! - `<P>_ZOOM=<factor>`: start at that interface zoom, snapped to a ⌘ +/− step,
//!   0.5–3 ([`DevConfig::zoom`], [`crate::apply_zoom`]); the step `zoom:<factor>`
//!   sets it mid-run.
//!
//! Log lines go to targets the app names ([`DevConfig::log_targets`]), so an
//! app's `RUST_LOG=<app>=debug` keeps them.

use gpui_kit::WindowKind;

/// An app's dev settings: its variables' prefix and its defaults
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DevConfig {
    /// `MARKIFY`, for `MARKIFY_OPEN` and the rest
    pub prefix: &'static str,
    /// The window's size when `<P>_SIZE` isn't set, in points
    pub size: (f32, f32),
    /// The pause before a shot when `<P>_SHOT_DELAY_MS` isn't set
    pub shot_delay_ms: u64,
    /// The log target of the runner's warnings and the shot's lines
    pub log_target: &'static str,
    /// The log target of the `frame stats:` and `scrollbench:` lines
    pub stats_log_target: &'static str,
}

impl DevConfig {
    /// Defaults, no app's own: a 1280×800 window, 500 ms before a shot, both
    /// log targets `kiln_dev`. Apps set what they need ([`Self::size`],
    /// [`Self::shot_delay_ms`], [`Self::log_targets`]).
    pub const fn new(prefix: &'static str) -> Self {
        DevConfig { prefix, size: (1280., 800.), shot_delay_ms: 500, log_target: "kiln_dev", stats_log_target: "kiln_dev" }
    }

    pub const fn size(mut self, w: f32, h: f32) -> Self {
        self.size = (w, h);
        self
    }

    pub const fn shot_delay_ms(mut self, ms: u64) -> Self {
        self.shot_delay_ms = ms;
        self
    }

    /// Where the lines go: `steps` for the runner's warnings and the shot,
    /// `stats` for frame stats and the scroll benchmark (Markify:
    /// `markify::dev`, `markify::frame_stats`)
    pub const fn log_targets(mut self, steps: &'static str, stats: &'static str) -> Self {
        self.log_target = steps;
        self.stats_log_target = stats;
        self
    }

    /// `<P>_<name>`
    pub fn var(&self, name: &str) -> String {
        format!("{}_{name}", self.prefix)
    }

    /// `<P>_OPEN`, when it holds anything but whitespace
    pub fn open_request(&self) -> Option<String> {
        std::env::var(self.var("OPEN")).ok().filter(|s| !s.trim().is_empty())
    }

    /// `<P>_SHOT` is set, and this build can take screenshots
    pub fn shot_requested(&self) -> bool {
        cfg!(feature = "screenshots") && std::env::var_os(self.var("SHOT")).is_some()
    }

    /// A screenshot or `<P>_OPEN` run
    pub fn dev_run(&self) -> bool {
        self.shot_requested() || self.open_request().is_some()
    }

    /// A dev run draws carets steady (unless `<P>_BLINK=1`), so the frame a
    /// capture grabs never lands in the blink's hidden half
    pub fn still_caret(&self) -> bool {
        self.dev_run() && std::env::var(self.var("BLINK")).map_or(true, |v| v != "1")
    }

    /// `<P>_SIZE`, else [`Self::size`]
    pub fn window_size(&self) -> (f32, f32) {
        std::env::var(self.var("SIZE")).ok().and_then(|s| parse_size(&s)).unwrap_or(self.size)
    }

    /// `<P>_ZOOM`, when it holds a number
    pub fn zoom(&self) -> Option<f32> {
        std::env::var(self.var("ZOOM")).ok().and_then(|z| parse_zoom(&z))
    }

    /// A screenshot run's window floats, so a tiling window manager leaves its size alone
    pub fn window_kind(&self) -> WindowKind {
        if self.shot_requested() {
            WindowKind::PopUp
        } else {
            WindowKind::Normal
        }
    }
}

/// `<w>x<h>` (spaces allowed around either number)
pub fn parse_size(s: &str) -> Option<(f32, f32)> {
    let (w, h) = s.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

/// A zoom factor (spaces allowed around it)
pub fn parse_zoom(s: &str) -> Option<f32> {
    s.trim().parse().ok()
}

/// What the runner keeps between frames; one per app view that runs steps
#[derive(Debug)]
pub struct DevState {
    pub config: &'static DevConfig,
    /// The steps still to run (`<P>_OPEN`); cleared once they all ran
    pub pending: Option<String>,
    /// The steps are running
    pub running: bool,
    /// A shot is on its way
    pub shot_scheduled: bool,
}

impl DevState {
    /// Reads `<P>_OPEN`
    pub fn new(config: &'static DevConfig) -> Self {
        DevState { config, pending: config.open_request(), running: false, shot_scheduled: false }
    }

    /// Steps are waiting to run or running
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zooms() {
        assert_eq!(parse_zoom(" 1.5 "), Some(1.5));
        assert_eq!(parse_zoom("3"), Some(3.));
        assert_eq!(parse_zoom("big"), None);
        assert_eq!(parse_zoom(""), None);
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1440x200"), Some((1440., 200.)));
        assert_eq!(parse_size(" 800 x 600 "), Some((800., 600.)));
        assert_eq!(parse_size("800"), None);
        assert_eq!(parse_size("ax600"), None);
    }

    #[test]
    fn names_and_defaults() {
        const C: DevConfig = DevConfig::new("KILNTEST").size(800., 600.).shot_delay_ms(1500).log_targets("app::dev", "app::stats");
        assert_eq!(C.var("OPEN"), "KILNTEST_OPEN");
        assert_eq!((C.size, C.shot_delay_ms), ((800., 600.), 1500));
        assert_eq!((C.log_target, C.stats_log_target), ("app::dev", "app::stats"));
        // No such variables in the test's environment
        assert_eq!(C.window_size(), (800., 600.));
        assert_eq!(C.open_request(), None);
        assert!(!C.shot_requested() && !C.still_caret());
        let d = DevConfig::new("X");
        assert_eq!((d.size, d.shot_delay_ms), ((1280., 800.), 500));
        assert_eq!((d.log_target, d.stats_log_target), ("kiln_dev", "kiln_dev"));
    }
}
