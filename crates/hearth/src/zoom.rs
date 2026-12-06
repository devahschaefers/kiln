//! Interface zoom (⌘ + / − / 0; Super on Linux, Ctrl on Windows). GPUI has
//! no page-level zoom, so every size in
//! the views goes through this `px`, which shadows GPUI's own `px` by being
//! imported explicitly. Window chrome (traffic lights, minimum size) stays put.
//!
//! The one rule: views lay out in zoomed points. Anything worked out from
//! the window's size divides it by [`zoom`] first, and everything is drawn
//! through [`px`]. A zoomed window is a smaller window.
//!
//! The zoom chosen (with ⌘ +/−) is kept as chosen, but what is applied is
//! only as much of it as the window can carry: the window, in zoomed points,
//! never gets smaller than the smallest window the app allows
//! ([`MIN_WINDOW`]). Every layout is designed down to that size and no
//! further, so at 300% a 1440×900 window draws at 150% (still 960×600
//! points), and the full 300% comes once the window is 2700×1800. Below it
//! nothing could hold together: a sidebar, a page and the bar in 480×300.

use std::sync::atomic::{AtomicU32, Ordering};

/// The smallest window the app allows, in points (also its minimum size)
pub const MIN_WINDOW: (f32, f32) = (900., 600.);

/// Chromium's zoom steps, 50%–300%
pub const STEPS: [f32; 13] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

static ZOOM: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0f32
/// The most zoom the window can carry (see [`fit`]); infinite until the
/// window says how big it is
static FIT: AtomicU32 = AtomicU32::new(0x7f80_0000); // f32::INFINITY

/// The zoom applied: the one chosen, as far as the window can carry it
pub fn zoom() -> f32 {
    applied(chosen(), f32::from_bits(FIT.load(Ordering::Relaxed)))
}

/// The zoom chosen with ⌘ + / −, whether or not the window can carry it
pub fn chosen() -> f32 {
    f32::from_bits(ZOOM.load(Ordering::Relaxed))
}

/// The most zoom a window `w`×`h` points can carry: as much as keeps it at
/// least [`MIN_WINDOW`] in zoomed points, and never less than 100% (a
/// window the minimum size, or one the platform made smaller, isn't
/// zoomed out to make up for it)
pub fn fit(w: f32, h: f32) -> f32 {
    (w / MIN_WINDOW.0).min(h / MIN_WINDOW.1).max(1.0)
}

/// What `chosen` comes to in a window that can carry `fit`. Zooming out is
/// always applied in full.
pub fn applied(chosen: f32, fit: f32) -> f32 {
    chosen.min(fit)
}

/// The window's size, in (unzoomed) points: call on every frame, before
/// anything is laid out
pub fn set_window(w: f32, h: f32) {
    FIT.store(fit(w, h).to_bits(), Ordering::Relaxed);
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

/// One step in or out from the current zoom. Out goes a step below what
/// is applied, not below what was chosen, so it always shows.
pub fn step(direction: i32) -> f32 {
    set_zoom(next_step(chosen(), zoom(), direction))
}

fn next_step(chosen: f32, applied: f32, direction: i32) -> f32 {
    if direction < 0 && applied < chosen - 0.001 {
        return STEPS.iter().copied().rev().find(|s| *s < applied - 0.001).unwrap_or(STEPS[0]);
    }
    let ix = STEPS.iter().position(|s| (s - chosen).abs() < 0.001).unwrap_or(5) as i32;
    let next = (ix + direction).clamp(0, STEPS.len() as i32 - 1) as usize;
    STEPS[next]
}

/// Room kept for the window's own chrome (the traffic lights, the band
/// that drags the window): it grows with zoom, so what sits in it fits, but
/// never shrinks below the chrome, which doesn't zoom
#[inline]
pub fn chrome(value: f32) -> gpui_kit::Pixels {
    gpui_kit::px(value * zoom().max(1.0))
}

/// Logical pixels at the current zoom
#[inline]
pub fn px(value: f32) -> gpui_kit::Pixels {
    gpui_kit::px(value * zoom())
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
    fn the_window_carries_only_so_much_zoom() {
        use super::*;
        // A 1440×900 window stays at least 900×600 zoomed points
        assert_eq!(fit(1440., 900.), 1.5);
        assert_eq!(applied(3.0, fit(1440., 900.)), 1.5);
        assert_eq!(applied(1.25, fit(1440., 900.)), 1.25);
        // A large one takes all of it, and zooming out always applies
        assert_eq!(applied(3.0, fit(2700., 1800.)), 3.0);
        assert_eq!(applied(0.5, fit(900., 600.)), 0.5);
        // The smallest window is never zoomed out to make up
        assert_eq!(fit(900., 600.), 1.0);
        assert_eq!(fit(700., 500.), 1.0);
        // Portrait: the width decides
        assert_eq!(fit(900., 1400.), 1.0);
        assert_eq!(fit(1350., 2400.), 1.5);
        // Every applied zoom leaves the window at least the minimum
        for (w, h) in [(900., 600.), (1440., 900.), (1280., 2000.), (2560., 1440.), (3000., 700.)] {
            for z in STEPS {
                let a = applied(z, fit(w, h));
                assert!(a <= 1.0 || (w / a >= MIN_WINDOW.0 - 0.01 && h / a >= MIN_WINDOW.1 - 0.01), "{w}×{h} at {z}");
            }
        }
        // Out from a zoom the window can't carry: one step below what shows
        assert_eq!(next_step(3.0, 1.5, -1), 1.25);
        assert_eq!(next_step(3.0, 1.6, -1), 1.5);
        assert_eq!(next_step(1.25, 1.25, -1), 1.1);
        assert_eq!(next_step(1.25, 1.25, 1), 1.5);
    }
}
