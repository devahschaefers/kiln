//! Interface zoom (⌘ + / − / 0; Super on Linux, Ctrl on Windows). GPUI has
//! no page-level zoom, so every size in
//! the views goes through this `px`, which shadows GPUI's own `px` by being
//! imported explicitly. Window chrome (traffic lights, minimum size) stays put.
//!
//! Views lay out in zoomed points: anything worked out from the window's
//! size divides it by [`zoom`] first, and everything is drawn through
//! [`px`].
//!
//! The zoom chosen applies in full, 50–300%, so text, rows and tiles keep
//! growing. Some fixed pieces of the frame (the sidebar, the bar, the queue
//! panel) would otherwise eat the window at a high zoom, so each of those is
//! drawn at a zoom of its own, [`capped`] by how much of the window it may
//! take, inside [`scoped`]. Such a piece keeps its proportions; it just
//! stops growing.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};

/// The smallest window the app allows, in window points (its minimum size)
pub const MIN_WINDOW: (f32, f32) = (900., 600.);

/// Chromium's zoom steps, 50%–300%
pub const STEPS: [f32; 13] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

static ZOOM: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0f32
/// The window's size in window points, as last rendered (the minimum
/// window until the first frame says otherwise)
static WINDOW_W: AtomicU32 = AtomicU32::new(0x4461_0000); // 900.0f32
static WINDOW_H: AtomicU32 = AtomicU32::new(0x4416_0000); // 600.0f32
/// Device pixels per window point
static SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0f32

thread_local! {
    /// The zoom of the piece being built, while one is (see [`scoped`])
    static SCOPED: Cell<Option<f32>> = const { Cell::new(None) };
}

/// The zoom sizes are drawn at: the one chosen, or inside [`scoped`] the
/// piece's own
pub fn zoom() -> f32 {
    SCOPED.with(|s| s.get()).unwrap_or_else(chosen)
}

/// The zoom chosen with ⌘ + / −
pub fn chosen() -> f32 {
    f32::from_bits(ZOOM.load(Ordering::Relaxed))
}

/// Snap to the nearest step and apply; returns what was applied
pub fn set_zoom(value: f32) -> f32 {
    let snapped = STEPS
        .iter()
        .copied()
        .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()))
        .unwrap_or(1.0);
    ZOOM.store(snapped.to_bits(), Ordering::Relaxed);
    snapped
}

/// One step in or out from the current zoom
pub fn step(direction: i32) -> f32 {
    let current = chosen();
    let ix = STEPS.iter().position(|s| (s - current).abs() < 0.001).unwrap_or(5) as i32;
    let next = (ix + direction).clamp(0, STEPS.len() as i32 - 1) as usize;
    set_zoom(STEPS[next])
}

/// The window's size, in window points, and its device pixels per point:
/// call on every frame, before anything is laid out
pub fn set_window(w: f32, h: f32, scale: f32) {
    WINDOW_W.store(w.to_bits(), Ordering::Relaxed);
    WINDOW_H.store(h.to_bits(), Ordering::Relaxed);
    SCALE.store(scale.to_bits(), Ordering::Relaxed);
}

/// Device pixels per window point (GPUI rounds every length to these)
pub fn scale() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}

/// The window's size in window points
pub fn window() -> (f32, f32) {
    (f32::from_bits(WINDOW_W.load(Ordering::Relaxed)), f32::from_bits(WINDOW_H.load(Ordering::Relaxed)))
}

/// The zoom for a piece `size` window points across at 100% that may take
/// at most `most` window points: the chosen zoom, as far as that allows.
/// Never below 100% on account of the cap (a piece already larger than its
/// share at 100% stays as it is), and zooming out always applies.
pub fn capped(size: f32, most: f32) -> f32 {
    cap(chosen(), size, most)
}

/// [`capped`] for a given zoom
pub fn cap(zoom: f32, size: f32, most: f32) -> f32 {
    if zoom <= 1.0 {
        zoom
    } else {
        zoom.min((most / size).max(1.0))
    }
}

/// Build a piece of the interface at zoom `z`: every [`px`] inside comes
/// out at that zoom. Sizes are worked out as elements are built, so this
/// covers a render function, not listeners that run later.
pub fn scoped<R>(z: f32, build: impl FnOnce() -> R) -> R {
    let before = SCOPED.with(|s| s.replace(Some(z)));
    let out = build();
    SCOPED.with(|s| s.set(before));
    out
}

/// Logical pixels at the current zoom
#[inline]
pub fn px(value: f32) -> gpui_kit::Pixels {
    gpui_kit::px(value * zoom())
}

/// Room kept for the window's own chrome (the traffic lights, the band
/// that drags the window): it grows with zoom, so what sits in it fits, but
/// never shrinks below the chrome, which doesn't zoom
#[inline]
pub fn chrome(value: f32) -> gpui_kit::Pixels {
    gpui_kit::px(value * zoom().max(1.0))
}

#[cfg(test)]
mod tests {
    #[test]
    fn steps_and_snapping() {
        assert_eq!(super::set_zoom(1.0), 1.0);
        assert_eq!(super::step(1), 1.1);
        assert_eq!(super::step(-1), 1.0);
        assert_eq!(super::set_zoom(9.0), 3.0);
        assert_eq!(super::step(1), 3.0);
        assert_eq!(super::set_zoom(1.02), 1.0);
    }

    #[test]
    fn a_capped_piece_stops_growing_at_its_share() {
        use super::cap;
        // A 232 pt sidebar allowed 20% of a 1440 window: 288 pt, so 124%
        assert!((cap(3.0, 232., 288.) - 288. / 232.).abs() < 1e-5);
        // Under the cap the zoom applies as chosen
        assert_eq!(cap(1.1, 232., 288.), 1.1);
        // At 100% and zoomed out, nothing changes
        assert_eq!(cap(1.0, 232., 100.), 1.0);
        assert_eq!(cap(0.5, 232., 100.), 0.5);
        // A piece already past its share at 100% doesn't shrink for it
        assert_eq!(cap(3.0, 232., 180.), 1.0);
    }

    #[test]
    fn a_scoped_piece_draws_at_its_own_zoom() {
        use super::*;
        let inner = scoped(1.25, || (zoom(), scoped(2.0, zoom), zoom()));
        assert_eq!(inner, (1.25, 2.0, 1.25));
        // (the chosen zoom is shared with the other tests: check the scope)
        assert!(SCOPED.with(|s| s.get()).is_none(), "restored after");
    }
}
