//! Theme tokens: semantic colour roles, type scale, radii, spacing, density,
//! motion and elevation. All sizes are unzoomed points; components turn them
//! into pixels with [`crate::zoom::px`] when they render.

use gpui_kit::{hsla, point, BoxShadow, Hsla, SharedString};

/// Light or dark: what the theme was designed for
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Appearance {
    Light,
    #[default]
    Dark,
}

/// The colour roles library components read. An app maps its own ramps onto
/// these; a role that isn't enough for a component is a look field, not a new
/// palette entry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Page ground
    pub surface: Hsla,
    /// A panel on the page
    pub raised: Hsla,
    /// Popovers, menus, tooltips
    pub overlay: Hsla,
    pub fg: Hsla,
    pub fg_muted: Hsla,
    pub fg_subtle: Hsla,
    pub fg_disabled: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub fill_hover: Hsla,
    pub fill_pressed: Hsla,
    pub fill_selected: Hsla,
    /// A switch or control in its off state
    pub control_off: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_soft: Hsla,
    /// Text and glyphs on an accent fill
    pub on_accent: Hsla,
    pub danger: Hsla,
    pub on_danger: Hsla,
    pub warn: Hsla,
    pub success: Hsla,
    pub focus_ring: Hsla,
    pub selection: Hsla,
    pub caret: Hsla,
    /// The dimming behind a modal
    pub scrim: Hsla,
}

/// Font families. Components inherit the font from their parent; only trees
/// rooted on their own (tooltips, popovers in a new layer) set `ui`.
#[derive(Clone, Debug, PartialEq)]
pub struct Fonts {
    pub ui: SharedString,
    pub mono: SharedString,
}

/// One step of the type scale, in unzoomed points
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextSize {
    pub size: f32,
    pub line: f32,
}

impl TextSize {
    pub const fn new(size: f32, line: f32) -> Self {
        Self { size, line }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeScale {
    pub caption: TextSize,
    pub small: TextSize,
    pub body: TextSize,
    /// Controls: buttons, inputs, menu rows
    pub ui: TextSize,
    pub title: TextSize,
    pub page: TextSize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radii {
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    /// Pills and toasts
    pub pill: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing {
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
}

/// How tight controls sit. Discrete, so every height stays a whole point;
/// text is never scaled by density.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Density {
    Compact,
    #[default]
    Regular,
    Comfortable,
}

/// A size per [`Density`]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DensityTable {
    pub compact: f32,
    pub regular: f32,
    pub comfortable: f32,
}

impl DensityTable {
    pub const fn new(compact: f32, regular: f32, comfortable: f32) -> Self {
        Self { compact, regular, comfortable }
    }

    /// The same size at every density
    pub const fn all(value: f32) -> Self {
        Self::new(value, value, value)
    }

    pub fn get(&self, density: Density) -> f32 {
        match density {
            Density::Compact => self.compact,
            Density::Regular => self.regular,
            Density::Comfortable => self.comfortable,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    /// Hover fades, small transitions
    pub fast_ms: u32,
    /// Panels opening, page changes
    pub normal_ms: u32,
    /// Whether text carets blink
    pub caret_blink: bool,
}

/// A drop shadow in unzoomed points; [`ShadowSpec::box_shadow`] zooms it
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowSpec {
    pub color: Hsla,
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
}

impl ShadowSpec {
    /// The shadow at the current interface zoom
    pub fn box_shadow(&self) -> BoxShadow {
        self.box_shadow_at(crate::zoom::zoom())
    }

    /// The shadow at a given zoom (pure, for tests and previews)
    pub fn box_shadow_at(&self, zoom: f32) -> BoxShadow {
        let px = |v: f32| gpui_kit::px(v * zoom);
        BoxShadow {
            color: self.color,
            offset: point(px(self.x), px(self.y)),
            blur_radius: px(self.blur),
            spread_radius: px(self.spread),
            inset: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Elevation {
    /// Popovers and menus
    pub popover: ShadowSpec,
    /// Toasts and floating pills
    pub toast: ShadowSpec,
    /// Modal panels (a command palette, a search sheet)
    pub modal: ShadowSpec,
}

// The neutral placeholder. Deliberately not any app's look: a cool slate
// ground with a teal accent, so an app that forgets to install its theme is
// obvious at a glance.

fn grey(l: f32) -> Hsla {
    hsla(215. / 360., 0.12, l, 1.)
}

impl Palette {
    pub fn neutral_dark() -> Self {
        let accent = hsla(174. / 360., 0.55, 0.45, 1.);
        Self {
            surface: grey(0.12),
            raised: grey(0.15),
            overlay: grey(0.17),
            fg: grey(0.94),
            fg_muted: grey(0.72),
            fg_subtle: grey(0.55),
            fg_disabled: grey(0.40),
            border: grey(0.22),
            border_strong: grey(0.30),
            fill_hover: grey(0.19),
            fill_pressed: grey(0.23),
            fill_selected: grey(0.25),
            control_off: grey(0.28),
            accent,
            accent_hover: hsla(174. / 360., 0.55, 0.52, 1.),
            accent_soft: hsla(174. / 360., 0.55, 0.45, 0.18),
            on_accent: grey(0.08),
            danger: hsla(4. / 360., 0.65, 0.58, 1.),
            on_danger: grey(0.98),
            warn: hsla(38. / 360., 0.80, 0.58, 1.),
            success: hsla(145. / 360., 0.45, 0.50, 1.),
            focus_ring: hsla(174. / 360., 0.55, 0.55, 0.8),
            selection: hsla(174. / 360., 0.55, 0.45, 0.35),
            caret: accent,
            scrim: hsla(0., 0., 0., 0.5),
        }
    }

    pub fn neutral_light() -> Self {
        let accent = hsla(174. / 360., 0.60, 0.33, 1.);
        Self {
            surface: grey(0.98),
            raised: grey(0.955),
            overlay: grey(1.0),
            fg: grey(0.12),
            fg_muted: grey(0.35),
            fg_subtle: grey(0.50),
            fg_disabled: grey(0.65),
            border: grey(0.88),
            border_strong: grey(0.78),
            fill_hover: grey(0.93),
            fill_pressed: grey(0.89),
            fill_selected: grey(0.87),
            control_off: grey(0.80),
            accent,
            accent_hover: hsla(174. / 360., 0.60, 0.27, 1.),
            accent_soft: hsla(174. / 360., 0.60, 0.33, 0.12),
            on_accent: grey(0.99),
            danger: hsla(4. / 360., 0.65, 0.48, 1.),
            on_danger: grey(0.99),
            warn: hsla(38. / 360., 0.85, 0.42, 1.),
            success: hsla(145. / 360., 0.50, 0.36, 1.),
            focus_ring: hsla(174. / 360., 0.60, 0.40, 0.8),
            selection: hsla(174. / 360., 0.60, 0.40, 0.25),
            caret: accent,
            scrim: hsla(0., 0., 0., 0.3),
        }
    }
}

impl Default for Fonts {
    fn default() -> Self {
        // GPUI's own names for the platform's UI and monospace faces
        Self { ui: ".SystemUIFont".into(), mono: "monospace".into() }
    }
}

impl Default for TypeScale {
    fn default() -> Self {
        Self {
            caption: TextSize::new(11., 14.),
            small: TextSize::new(12., 16.),
            body: TextSize::new(14., 20.),
            ui: TextSize::new(14., 18.),
            title: TextSize::new(18., 24.),
            page: TextSize::new(26., 32.),
        }
    }
}

impl Default for Radii {
    fn default() -> Self {
        Self { sm: 4., md: 6., lg: 12., pill: 999. }
    }
}

impl Default for Spacing {
    fn default() -> Self {
        Self { xs: 4., sm: 8., md: 12., lg: 16., xl: 24. }
    }
}

impl Default for Motion {
    fn default() -> Self {
        Self { fast_ms: 120, normal_ms: 200, caret_blink: true }
    }
}

impl Elevation {
    pub fn neutral(appearance: Appearance) -> Self {
        let alpha = match appearance {
            Appearance::Dark => 0.45,
            Appearance::Light => 0.18,
        };
        let color = hsla(0., 0., 0., alpha);
        Self {
            popover: ShadowSpec { color, x: 0., y: 8., blur: 24., spread: 0. },
            toast: ShadowSpec { color, x: 0., y: 4., blur: 12., spread: 0. },
            modal: ShadowSpec { color, x: 0., y: 16., blur: 48., spread: 0. },
        }
    }
}
