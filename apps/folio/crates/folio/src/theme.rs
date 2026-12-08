//! Folio's look, installed once at startup. Calm and light: a warm grey desk the pages sit on,
//! quiet chrome, one ink-blue accent. Nothing here goes into Kiln's shared crates.

use gpui_kit::{hsla, BoxShadow, Hsla};
use kiln_ui::theme::{Appearance, Elevation, Fonts, Palette, ShadowSpec, TextSize, Theme, TypeScale};

pub const FONT: &str = "Helvetica Neue";
pub const MONO: &str = if cfg!(target_os = "macos") { "Menlo" } else { "DejaVu Sans Mono" };

/// hsl in the usual units (degrees, percent, percent)
pub fn hsl(h: f32, s: f32, l: f32) -> Hsla {
    hsla(h / 360., s / 100., l / 100., 1.)
}

pub fn alpha(c: Hsla, a: f32) -> Hsla {
    Hsla { a, ..c }
}

/// The desk under the pages
pub fn desk() -> Hsla {
    hsl(36., 7., 90.)
}

pub fn toolbar_bg() -> Hsla {
    hsl(36., 10., 96.5)
}

pub fn hairline() -> Hsla {
    hsl(36., 6., 84.)
}

pub fn ink() -> Hsla {
    hsl(30., 6., 13.)
}

pub fn ink_muted() -> Hsla {
    hsl(32., 4., 40.)
}

pub fn ink_subtle() -> Hsla {
    hsl(32., 4., 56.)
}

pub fn accent() -> Hsla {
    hsl(218., 52., 42.)
}

pub fn paper() -> Hsla {
    hsla(0., 0., 1., 1.)
}

/// A page's shadow: a tight contact shadow and a soft, wide one
pub fn page_shadows() -> [BoxShadow; 2] {
    use gpui_kit::{point, px};
    [
        BoxShadow { color: hsla(30. / 360., 0.2, 0.1, 0.10), offset: point(px(0.), px(0.5)), blur_radius: px(1.5), spread_radius: px(0.), inset: false },
        BoxShadow { color: hsla(30. / 360., 0.2, 0.1, 0.08), offset: point(px(0.), px(3.)), blur_radius: px(14.), spread_radius: px(0.), inset: false },
    ]
}

pub fn kiln_theme() -> Theme {
    let palette = Palette {
        surface: desk(),
        raised: toolbar_bg(),
        overlay: hsl(36., 10., 99.),
        fg: ink(),
        fg_muted: ink_muted(),
        fg_subtle: ink_subtle(),
        fg_disabled: hsl(32., 4., 70.),
        border: hairline(),
        border_strong: hsl(36., 6., 76.),
        fill_hover: alpha(hsl(30., 10., 20.), 0.06),
        fill_pressed: alpha(hsl(30., 10., 20.), 0.11),
        fill_selected: alpha(hsl(218., 52., 42.), 0.12),
        control_off: hsl(36., 6., 80.),
        accent: accent(),
        accent_hover: hsl(218., 52., 36.),
        accent_soft: alpha(accent(), 0.12),
        on_accent: hsl(0., 0., 100.),
        danger: hsl(4., 62., 46.),
        on_danger: hsl(0., 0., 100.),
        warn: hsl(36., 85., 42.),
        success: hsl(145., 45., 36.),
        focus_ring: alpha(accent(), 0.55),
        selection: alpha(accent(), 0.22),
        caret: accent(),
        scrim: hsla(30. / 360., 0.1, 0.1, 0.25),
    };
    let mut t = Theme::new(Appearance::Light, palette);
    t.fonts = Fonts { ui: FONT.into(), mono: MONO.into() };
    t.text = TypeScale {
        caption: TextSize::new(11., 14.),
        small: TextSize::new(12., 16.),
        body: TextSize::new(13., 18.),
        ui: TextSize::new(13., 16.),
        title: TextSize::new(17., 22.),
        page: TextSize::new(24., 30.),
    };
    let shadow = hsla(30. / 360., 0.2, 0.1, 0.16);
    t.elevation = Elevation {
        popover: ShadowSpec { color: shadow, x: 0., y: 6., blur: 20., spread: 0. },
        toast: ShadowSpec { color: shadow, x: 0., y: 3., blur: 10., spread: 0. },
        modal: ShadowSpec { color: shadow, x: 0., y: 14., blur: 40., spread: 0. },
    };
    t
}

/// The app's bundled icons, in front of GPUI Kit's set
const OWN: &[(&str, &[u8])] = &[
    ("icons/folio/fit-width.svg", include_bytes!("../assets/icons/fit-width.svg")),
    ("icons/folio/fit-page.svg", include_bytes!("../assets/icons/fit-page.svg")),
    ("icons/folio/document.svg", include_bytes!("../assets/icons/document.svg")),
    ("icons/folio/open.svg", include_bytes!("../assets/icons/open.svg")),
];
pub const ASSETS: kiln_ui::assets::Layered = kiln_ui::assets::Layered::new(OWN);
