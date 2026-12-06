//! The theme an app installs once at startup, and how components read it.
//!
//! - [`Theme`]: tokens (semantic colour roles, type scale, radii, spacing,
//!   density, motion, elevation) plus per-component [`Look`]s.
//! - [`install`] stores it in the app; [`ThemeExt::kiln_theme`] reads it back
//!   through `cx` when a component renders; [`update_theme`] edits it.
//!
//! The defaults ([`Theme::dark`], [`Theme::light`]) are a neutral placeholder,
//! deliberately no app's look. Design notes: `docs/theme-api.md`.

mod install;
mod look;
mod tokens;

/// Re-exported so apps can build tokens without naming gpui_kit
pub use gpui_kit::{hsla, CursorStyle, FontWeight, Hsla};

pub use install::*;
pub use look::*;
pub use tokens::*;

/// Everything components read: tokens and looks
#[derive(Clone)]
pub struct Theme {
    pub appearance: Appearance,
    pub palette: Palette,
    pub fonts: Fonts,
    pub text: TypeScale,
    pub radii: Radii,
    pub space: Spacing,
    pub density: Density,
    pub motion: Motion,
    pub elevation: Elevation,
    looks: LookMap,
}

impl Theme {
    /// A theme from tokens, with no looks set (every component falls back to
    /// [`Look::from_tokens`])
    pub fn new(appearance: Appearance, palette: Palette) -> Self {
        Self {
            appearance,
            palette,
            fonts: Fonts::default(),
            text: TypeScale::default(),
            radii: Radii::default(),
            space: Spacing::default(),
            density: Density::default(),
            motion: Motion::default(),
            elevation: Elevation::neutral(appearance),
            looks: LookMap::default(),
        }
    }

    /// The neutral dark placeholder
    pub fn dark() -> Self {
        Self::new(Appearance::Dark, Palette::neutral_dark())
    }

    /// The neutral light placeholder
    pub fn light() -> Self {
        Self::new(Appearance::Light, Palette::neutral_light())
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

impl std::fmt::Debug for Theme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Theme")
            .field("appearance", &self.appearance)
            .field("palette", &self.palette)
            .field("fonts", &self.fonts)
            .field("text", &self.text)
            .field("radii", &self.radii)
            .field("space", &self.space)
            .field("density", &self.density)
            .field("motion", &self.motion)
            .field("elevation", &self.elevation)
            .field("looks", &self.looks.len())
            .finish()
    }
}
