//! Kiln's UI primitives for GPUI (through `gpui-kit`), shared by Flint and Markify.
//!
//! The crate holds behaviour, not looks: no app's colours, fonts or sizes live here.
//! Each app builds its own [`Theme`] and [`install`]s it once at startup; components
//! read it through `cx` ([`ThemeExt`]) when they render.
//!
//! - [`zoom`]: the process-wide interface zoom and the `px` every view sizes with.
//! - [`theme`]: tokens, per-component looks, install and read.
//! - [`button`]: the button family.
//! - [`assets`]: an app's bundled files in front of GPUI Kit's icons.

pub mod button;
pub mod theme;
pub mod zoom;

pub use button::{Button, ButtonLook, ButtonLooks, ButtonVariant};
pub use theme::{install, install_with, update_theme, Theme, ThemeExt};
pub use zoom::px;

#[cfg(test)]
mod tests;

pub mod assets;
