//! Interface zoom: moved to Kiln's shared `kiln-ui` crate (`kiln_ui::zoom`),
//! with the window's own sizes kept here.

pub use kiln_ui::zoom::*;

/// The smallest window the app allows, in window points (its minimum size)
pub const MIN_WINDOW: (f32, f32) = (900., 600.);

/// The window's size in window points, as last rendered (the minimum
/// window until the first frame says otherwise)
pub fn window() -> (f32, f32) {
    kiln_ui::zoom::window().unwrap_or(MIN_WINDOW)
}
