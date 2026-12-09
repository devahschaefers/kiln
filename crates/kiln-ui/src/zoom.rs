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
//! growing. An app may draw some fixed pieces of its frame (a sidebar, a bar,
//! a side panel), which would otherwise eat the window at a high zoom, at a
//! zoom of their own, [`capped`] by how much of the window each may take,
//! inside [`scoped`]. Such a piece keeps its proportions; it just stops
//! growing. A view's main content never stops (or the whole view would stop
//! answering ⌘ +): it slows down instead ([`soft_cap`], [`toward`]).
//! An app that never calls [`scoped`] draws everything at [`chosen`].

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Chromium's zoom steps, 50%–300%
pub const STEPS: [f32; 13] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

static ZOOM: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0f32
/// The window's size in window points, as last rendered (see [`window`])
static WINDOW_SET: AtomicBool = AtomicBool::new(false);
static WINDOW_W: AtomicU32 = AtomicU32::new(0);
static WINDOW_H: AtomicU32 = AtomicU32::new(0);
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

/// One step in or out from the chosen zoom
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
    WINDOW_SET.store(true, Ordering::Relaxed);
}

/// Device pixels per window point (GPUI rounds every length to these);
/// 1 until the first [`set_window`]
pub fn scale() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}

/// The window's size in window points, as last given to [`set_window`];
/// `None` before the first (an app falls back to its own minimum window)
pub fn window() -> Option<(f32, f32)> {
    WINDOW_SET
        .load(Ordering::Relaxed)
        .then(|| (f32::from_bits(WINDOW_W.load(Ordering::Relaxed)), f32::from_bits(WINDOW_H.load(Ordering::Relaxed))))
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

/// How a view's main content grows past its share of the window: as the
/// square root of the rest of the zoom
pub const PAST_SHARE: f32 = 0.5;

/// [`cap`] for a view's main content, which must never stop growing (the
/// whole view would stop answering ⌘ +): the chosen zoom up to the share,
/// and past it the square root of the rest. Strictly increasing.
pub fn soft_cap(zoom: f32, size: f32, most: f32) -> f32 {
    let share = (most / size).max(1.0);
    if zoom <= share {
        zoom
    } else {
        share * (zoom / share).powf(PAST_SHARE)
    }
}

/// The zoom for a piece that can't be drawn larger than zoom `most` at all
/// (past that it no longer fits the window): the chosen zoom while that's
/// well under `most`, then growing more slowly, so it reaches `most` only
/// at the last step (300%). Every step in still makes it bigger, as long as
/// `most` is above 100%, however little; at or under 100% (or not a number)
/// it stays at 100%, and the view must find another way to grow, such as a
/// narrower layout. Zooming out always applies.
pub fn toward(zoom: f32, most: f32) -> f32 {
    let top = STEPS[STEPS.len() - 1];
    if zoom <= 1.0 || most >= top {
        return zoom;
    }
    if most.is_nan() || most <= 1.0 {
        return 1.0;
    }
    // Where it starts to slow down, and how slowly: with `from` above 100%
    // it's the square root of the rest, as in `cap`. Worked out in f64, so a
    // `most` just over 100% still moves at every step
    let (zoom, most, top) = (zoom as f64, most as f64, top as f64);
    let from = (most * most / top).max(1.0);
    let out = if zoom <= from { zoom } else { from * (zoom / from).powf((most / from).ln() / (top / from).ln()) };
    out as f32
}

/// The zoom for a piece `size` points tall (or wide) at 100% that must fit
/// in `room` window points: [`toward`] the chosen zoom, with `room / size`
/// as its most
pub fn fit(room: f32, size: f32) -> f32 {
    toward(chosen(), room / size)
}

/// Build a piece of the interface at zoom `z`: every [`px`] inside comes
/// out at that zoom. Sizes are worked out as elements are built, so this
/// covers a render function, not listeners that run later. Kiln's own
/// components remember the scope they were built in ([`BuiltAt`]), so they
/// size at it too when GPUI renders them later.
pub fn scoped<R>(z: f32, build: impl FnOnce() -> R) -> R {
    let before = SCOPED.with(|s| s.replace(Some(z)));
    let out = build();
    SCOPED.with(|s| s.set(before));
    out
}

/// The scope a component was built in ([`scoped`]), for the sizes it works
/// out later: GPUI calls a `RenderOnce`'s `render` during layout, after the
/// caller's scope has ended. `None` outside any scope, where `render` sees
/// the chosen zoom as it always did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BuiltAt(Option<f32>);

impl BuiltAt {
    /// The scope being built in now
    pub fn here() -> Self {
        BuiltAt(SCOPED.with(|s| s.get()))
    }

    /// Run `f` (a component's render) in the scope it was built in
    pub fn render<R>(self, f: impl FnOnce() -> R) -> R {
        match self.0 {
            Some(z) => scoped(z, f),
            None => f(),
        }
    }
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

/// Tests that set the zoom, or depend on it, hold this (it's one global)
#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    #[test]
    fn a_piece_that_barely_fits_still_moves_and_a_bad_limit_holds_still() {
        use super::{toward, STEPS};
        for most in [1.001, 1.01, 1.1, 1.5, 2.0, 2.9] {
            let mut last = 1.0;
            for &z in STEPS.iter().filter(|&&z| z > 1.0) {
                let now = toward(z, most);
                assert!(now > last && now <= most + 1e-4, "most {most} at {z}: {now} after {last}");
                last = now;
            }
        }
        assert_eq!(toward(2.0, f32::NAN), 1.0);
        assert_eq!(toward(0.8, f32::NAN), 0.8);
        assert_eq!(toward(2.0, 0.9), 1.0);
    }

    #[test]
    fn steps_and_snapping() {
        let _zoom = super::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
        // A 232 pt piece allowed 20% of a 1440 pt window: 288 pt, so 124%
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
    fn main_content_slows_down_past_its_share_but_never_stops() {
        use super::{soft_cap, STEPS};
        // 48 pt words given 84 pt: 175%, and past that the square root of the rest
        let share = 84. / 48.;
        assert!((soft_cap(share, 48., 84.) - share).abs() < 1e-5);
        assert!((soft_cap(3.0, 48., 84.) - share * (3.0f32 / share).sqrt()).abs() < 1e-5);
        assert_eq!(soft_cap(1.1, 48., 84.), 1.1);
        assert_eq!(soft_cap(0.5, 48., 30.), 0.5);
        // Already past its share at 100%: it grows from there
        assert_eq!(soft_cap(1.0, 48., 30.), 1.0);
        assert!(soft_cap(3.0, 48., 30.) > 1.5);
        // Every step in makes it bigger, and never more than the zoom
        for most in [30., 48., 84., 200., 2000.] {
            for pair in STEPS.windows(2) {
                let (a, b) = (soft_cap(pair[0], 48., most), soft_cap(pair[1], 48., most));
                assert!(b > a + 1e-3 && b <= pair[1], "{most}: {} → {}: {a} → {b}", pair[0], pair[1]);
            }
        }
    }

    #[test]
    fn a_piece_that_must_fit_reaches_its_most_at_the_last_step() {
        use super::{toward, STEPS};
        for most in [1.2, 1.5, 1.875, 2.2, 2.9] {
            assert!((toward(3.0, most) - most).abs() < 1e-4, "{most}");
            for pair in STEPS.windows(2) {
                let (a, b) = (toward(pair[0], most), toward(pair[1], most));
                assert!(b > a + 1e-3 && b <= pair[1] && b <= most.max(pair[1].min(1.0)) + 1e-4, "{most}: {} → {}: {a} → {b}", pair[0], pair[1]);
            }
        }
        // Room for all of it: no change
        assert_eq!(toward(2.5, 3.2), 2.5);
        // Well under the most, the zoom as chosen
        assert_eq!(toward(1.1, 2.2), 1.1);
    }

    #[test]
    fn a_scoped_piece_draws_at_its_own_zoom() {
        use super::*;
        let inner = scoped(1.25, || (zoom(), scoped(2.0, zoom), zoom()));
        assert_eq!(inner, (1.25, 2.0, 1.25));
        // (the chosen zoom is shared with the other tests: check the scope)
        assert!(SCOPED.with(|s| s.get()).is_none(), "restored after");
    }

    #[test]
    fn a_fitted_piece_follows_the_chosen_zoom_toward_its_room() {
        let _zoom = super::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        super::set_zoom(3.0);
        assert!((super::fit(300., 200.) - 1.5).abs() < 1e-4);
        super::set_zoom(1.1);
        assert_eq!(super::fit(300., 200.), super::toward(1.1, 1.5));
        super::set_zoom(1.0);
    }
}
