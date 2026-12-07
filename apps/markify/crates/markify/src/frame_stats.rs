//! Frame timing, for finding out whether scrolling (or anything else) drops
//! frames. Off unless asked for; see docs/performance.md. The timing itself
//! is Kiln's (`kiln_dev::frame_stats`); the switch is Markify's.
//!
//! - `MARKIFY_FRAME_STATS=1` logs, every two seconds that had frames, how
//!   many frames the window drew, the CPU time each took from the app's
//!   `render()` to the end of its paint (p50 / p95 / max), how much of
//!   that was `render()` itself (building the elements; the rest is
//!   layout, prepaint and paint), and the gaps between frames while frames
//!   came back to back.
//! - The `scrollbench[:<pt per frame>]` step of `MARKIFY_OPEN` scrolls the
//!   page from top to bottom and back, drawing each frame itself and timing
//!   the whole of `Window::draw` (`kiln_dev::frame_stats::scroll_bench`).

use gpui_kit::*;

thread_local! {
    static ENABLED: bool = kiln_core::env::flag("MARKIFY_FRAME_STATS");
}

pub fn enabled() -> bool {
    ENABLED.with(|e| *e)
}

/// The app's render() began (a frame is being drawn)
pub fn render_started() {
    if enabled() {
        kiln_dev::frame_stats::render_started();
    }
}

/// An element to put last in the window's tree: its paint marks the
/// frame's end (and asking for it, render()'s). `None` unless
/// `MARKIFY_FRAME_STATS` is set.
pub fn probe() -> Option<AnyElement> {
    enabled().then(|| kiln_dev::frame_stats::probe(&crate::dev::DEV))
}
