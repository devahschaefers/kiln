//! Folio's look, installed at startup and again when the system's appearance changes. Calm:
//! a warm grey desk the pages sit on (near black in the dark), quiet chrome, one ink-blue
//! accent. Nothing here goes into Kiln's shared crates.

use gpui_kit::{hsla, BoxShadow, Hsla};
use std::sync::atomic::{AtomicBool, Ordering};
use kiln_ui::theme::{Appearance, Elevation, Fonts, Palette, ShadowSpec, TextSize, Theme, TypeScale};

/// Bundled (assets/fonts, SIL OFL), so every platform draws the same calm UI type
pub const FONT: &str = "Inter";
pub const MONO: &str = if cfg!(target_os = "macos") { "Menlo" } else { "DejaVu Sans Mono" };

/// hsl in the usual units (degrees, percent, percent)
pub fn hsl(h: f32, s: f32, l: f32) -> Hsla {
    hsla(h / 360., s / 100., l / 100., 1.)
}

pub fn alpha(c: Hsla, a: f32) -> Hsla {
    Hsla { a, ..c }
}

/// Dark chrome (follows the system, see app.rs); the pages stay paper unless night mode dims them
static DARK: AtomicBool = AtomicBool::new(false);

pub fn set_dark(on: bool) {
    DARK.store(on, Ordering::Relaxed);
}

pub fn is_dark() -> bool {
    DARK.load(Ordering::Relaxed)
}

/// Reduce motion (Settings, or `FOLIO_REDUCE_MOTION=1`): fades, zooms, glides and slides happen
/// at once
static STILL: AtomicBool = AtomicBool::new(false);

pub fn set_reduce_motion(on: bool) {
    STILL.store(on, Ordering::Relaxed);
}

pub fn reduce_motion() -> bool {
    STILL.load(Ordering::Relaxed)
}

/// `d`, or nothing when motion is reduced
pub fn motion(d: std::time::Duration) -> std::time::Duration {
    if reduce_motion() {
        std::time::Duration::ZERO
    } else {
        d
    }
}

fn pick(light: Hsla, dark: Hsla) -> Hsla {
    if is_dark() {
        dark
    } else {
        light
    }
}

/// The desk under the pages
pub fn desk() -> Hsla {
    pick(hsl(36., 7., 90.), hsl(30., 4., 11.))
}

pub fn toolbar_bg() -> Hsla {
    pick(hsl(36., 10., 96.5), hsl(30., 4., 15.5))
}

pub fn hairline() -> Hsla {
    pick(hsl(36., 6., 84.), hsl(30., 4., 23.))
}

pub fn ink() -> Hsla {
    pick(hsl(30., 6., 13.), hsl(36., 12., 90.))
}

pub fn ink_muted() -> Hsla {
    pick(hsl(32., 4., 40.), hsl(34., 6., 68.))
}

pub fn ink_subtle() -> Hsla {
    pick(hsl(32., 4., 56.), hsl(32., 4., 50.))
}

/// Install Folio's look (startup, and when the appearance changes). Links in text views (an
/// answer's citations) take the accent, so "p. 5" reads as something to click.
pub fn install(cx: &mut gpui_kit::App) {
    kiln_ui::install(kiln_theme(), cx);
    let (link, hover) = (accent(), pick(hsl(218., 60., 34.), hsl(214., 80., 76.)));
    gpui_kit::component::Theme::update(cx, move |k| {
        k.colors.link = link;
        k.colors.link_hover = hover;
        k.colors.link_active = hover;
    });
}

pub fn accent() -> Hsla {
    pick(hsl(218., 52., 42.), hsl(214., 72., 68.))
}

/// A row that is the current one (the page in the thumbnails, the section in the outline)
pub fn selected_bg() -> Hsla {
    alpha(accent(), if is_dark() { 0.20 } else { 0.12 })
}

pub fn hover_bg() -> Hsla {
    alpha(ink(), if is_dark() { 0.08 } else { 0.05 })
}

/// A text field's fill
pub fn field_bg() -> Hsla {
    pick(hsl(0., 0., 100.), hsl(30., 4., 20.))
}

/// The page: always paper
pub fn paper() -> Hsla {
    hsla(0., 0., 1., 1.)
}

/// Small notices over the pages (the zoom, the page while dragging the scrollbar)
pub fn pill_bg() -> Hsla {
    pick(alpha(hsl(30., 6., 13.), 0.84), alpha(hsl(30., 4., 26.), 0.94))
}

pub fn pill_fg() -> Hsla {
    hsl(36., 20., 97.)
}

/// The perf HUD's panel: opaque, so page text never shows through its numbers
pub fn hud_bg() -> Hsla {
    hsl(220., 10., 11.)
}

/// A page's shadow: a crisp contact edge and a soft, wide lift
pub fn page_shadows() -> [BoxShadow; 3] {
    use gpui_kit::{point, px};
    let (a, b, c) = if is_dark() { (0.55, 0.35, 0.25) } else { (0.16, 0.10, 0.06) };
    let ink = |a: f32| hsla(30. / 360., 0.25, 0.08, a);
    [
        BoxShadow { color: ink(a), offset: point(px(0.), px(0.5)), blur_radius: px(1.), spread_radius: px(0.), inset: false },
        BoxShadow { color: ink(b), offset: point(px(0.), px(2.)), blur_radius: px(6.), spread_radius: px(0.), inset: false },
        BoxShadow { color: ink(c), offset: point(px(0.), px(10.)), blur_radius: px(28.), spread_radius: px(-2.), inset: false },
    ]
}

/// A floating bar's shadow (find)
/// The ring round a control the keyboard is on (Tab)
pub fn focus_ring() -> [BoxShadow; 1] {
    use gpui_kit::{point, px};
    [BoxShadow { color: alpha(accent(), 0.85), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(2.), inset: true }]
}

/// A control held down
pub fn pressed_bg() -> Hsla {
    alpha(ink(), if is_dark() { 0.16 } else { 0.10 })
}

pub fn popover_shadows() -> [BoxShadow; 2] {
    use gpui_kit::{point, px};
    let (a, b) = if is_dark() { (0.45, 0.35) } else { (0.10, 0.12) };
    let ink = |a: f32| hsla(30. / 360., 0.25, 0.08, a);
    [
        BoxShadow { color: ink(a), offset: point(px(0.), px(1.)), blur_radius: px(2.), spread_radius: px(0.), inset: false },
        BoxShadow { color: ink(b), offset: point(px(0.), px(6.)), blur_radius: px(18.), spread_radius: px(-2.), inset: false },
    ]
}

/// A thumbnail's shadow: the page's, smaller
pub fn thumb_shadows() -> [BoxShadow; 2] {
    use gpui_kit::{point, px};
    let (a, b) = if is_dark() { (0.6, 0.35) } else { (0.18, 0.10) };
    let ink = |a: f32| hsla(30. / 360., 0.25, 0.08, a);
    [
        BoxShadow { color: ink(a), offset: point(px(0.), px(0.5)), blur_radius: px(1.), spread_radius: px(0.), inset: false },
        BoxShadow { color: ink(b), offset: point(px(0.), px(2.)), blur_radius: px(6.), spread_radius: px(0.), inset: false },
    ]
}

/// The side panel beside the pages
pub fn sidebar_bg() -> Hsla {
    pick(hsl(36., 9., 94.5), hsl(30., 4., 13.5))
}

/// A page's paper before its picture comes: white, or night mode's warm dark (the workers
/// render pages in night mode's look: folio_engine::look)
pub fn page_paper(night: bool) -> Hsla {
    if night {
        let [r, g, b] = folio_engine::look::PAPER;
        gpui_kit::Rgba { r: f32::from(r) / 255., g: f32::from(g) / 255., b: f32::from(b) / 255., a: 1. }.into()
    } else {
        paper()
    }
}

pub fn kiln_theme() -> Theme {
    let dark = is_dark();
    let palette = Palette {
        surface: desk(),
        raised: toolbar_bg(),
        overlay: pick(hsl(36., 10., 99.), hsl(30., 4., 19.)),
        fg: ink(),
        fg_muted: ink_muted(),
        fg_subtle: ink_subtle(),
        fg_disabled: pick(hsl(32., 4., 70.), hsl(32., 4., 36.)),
        border: hairline(),
        border_strong: pick(hsl(36., 6., 76.), hsl(30., 4., 32.)),
        fill_hover: hover_bg(),
        fill_pressed: alpha(ink(), if dark { 0.14 } else { 0.11 }),
        fill_selected: selected_bg(),
        control_off: pick(hsl(36., 6., 80.), hsl(30., 4., 30.)),
        accent: accent(),
        accent_hover: pick(hsl(218., 52., 36.), hsl(214., 72., 74.)),
        accent_soft: alpha(accent(), 0.12),
        on_accent: pick(hsl(0., 0., 100.), hsl(220., 30., 10.)),
        danger: pick(hsl(4., 62., 46.), hsl(4., 70., 64.)),
        on_danger: hsl(0., 0., 100.),
        warn: pick(hsl(36., 85., 42.), hsl(38., 85., 60.)),
        success: pick(hsl(145., 45., 36.), hsl(145., 45., 58.)),
        focus_ring: alpha(accent(), 0.55),
        selection: alpha(accent(), 0.22),
        caret: accent(),
        scrim: hsla(30. / 360., 0.1, 0.05, if dark { 0.5 } else { 0.25 }),
    };
    let mut t = Theme::new(if dark { Appearance::Dark } else { Appearance::Light }, palette);
    t.fonts = Fonts { ui: FONT.into(), mono: MONO.into() };
    t.text = TypeScale {
        caption: TextSize::new(11., 14.),
        small: TextSize::new(12., 16.),
        body: TextSize::new(13., 18.),
        ui: TextSize::new(13., 16.),
        title: TextSize::new(17., 22.),
        page: TextSize::new(24., 30.),
    };
    let shadow = hsla(30. / 360., 0.2, 0.05, if dark { 0.5 } else { 0.16 });
    t.elevation = Elevation {
        popover: ShadowSpec { color: shadow, x: 0., y: 6., blur: 20., spread: 0. },
        toast: ShadowSpec { color: shadow, x: 0., y: 3., blur: 10., spread: 0. },
        modal: ShadowSpec { color: shadow, x: 0., y: 14., blur: 40., spread: 0. },
    };
    // Room for "Ask about This…  Ctrl+Enter" with the menu's own padding on the right
    t.set_look(kiln_ui::popover::ContextMenuLook { width: kiln_ui::theme::Slot::Set(236.), ..kiln_ui::popover::ContextMenuLook::INHERIT });
    t
}

/// The app's bundled icons, in front of GPUI Kit's set
const OWN: &[(&str, &[u8])] = &[
    ("icons/folio/fit-width.svg", include_bytes!("../assets/icons/fit-width.svg")),
    ("icons/folio/fit-page.svg", include_bytes!("../assets/icons/fit-page.svg")),
    ("icons/folio/document.svg", include_bytes!("../assets/icons/document.svg")),
    ("icons/folio/open.svg", include_bytes!("../assets/icons/open.svg")),
    ("icons/folio/sidebar.svg", include_bytes!("../assets/icons/sidebar.svg")),
    ("icons/folio/thumbnails.svg", include_bytes!("../assets/icons/thumbnails.svg")),
    ("icons/folio/outline.svg", include_bytes!("../assets/icons/outline.svg")),
    ("icons/folio/bookmark.svg", include_bytes!("../assets/icons/bookmark.svg")),
    ("icons/folio/whole-word.svg", include_bytes!("../assets/icons/whole-word.svg")),
    ("icons/folio/external.svg", include_bytes!("../assets/icons/external.svg")),
    ("icons/folio/x.svg", include_bytes!("../assets/icons/x.svg")),
    ("icons/folio/sparkles.svg", include_bytes!("../assets/icons/sparkles.svg")),
    ("icons/folio/square-pen.svg", include_bytes!("../assets/icons/square-pen.svg")),
    ("icons/folio/shield-check.svg", include_bytes!("../assets/icons/shield-check.svg")),
    ("icons/folio/key-round.svg", include_bytes!("../assets/icons/key-round.svg")),
    ("icons/folio/spread.svg", include_bytes!("../assets/icons/spread.svg")),
    ("icons/folio/page.svg", include_bytes!("../assets/icons/page.svg")),
    ("icons/folio/rotate-cw.svg", include_bytes!("../assets/icons/rotate-cw.svg")),
    ("icons/folio/rotate-ccw.svg", include_bytes!("../assets/icons/rotate-ccw.svg")),
    ("icons/folio/present.svg", include_bytes!("../assets/icons/present.svg")),
    ("icons/folio/view.svg", include_bytes!("../assets/icons/view.svg")),
    ("icons/folio/mark.svg", include_bytes!("../assets/icons/mark.svg")),
    ("icons/folio/drop.svg", include_bytes!("../assets/icons/drop.svg")),
    ("icons/folio/check.svg", include_bytes!("../assets/icons/check.svg")),
    ("icons/folio/chevron-left.svg", include_bytes!("../assets/icons/chevron-left.svg")),
    ("icons/folio/chevron-right.svg", include_bytes!("../assets/icons/chevron-right.svg")),
    ("icons/folio/fullscreen.svg", include_bytes!("../assets/icons/fullscreen.svg")),
    ("icons/folio/exit-fullscreen.svg", include_bytes!("../assets/icons/exit-fullscreen.svg")),
    ("icons/folio/image.svg", include_bytes!("../assets/icons/image.svg")),
    ("icons/folio/download.svg", include_bytes!("../assets/icons/download.svg")),
    ("icons/folio/printer.svg", include_bytes!("../assets/icons/printer.svg")),
    ("fonts/Inter-Regular.ttf", include_bytes!("../assets/fonts/Inter-Regular.ttf")),
    ("fonts/Inter-Medium.ttf", include_bytes!("../assets/fonts/Inter-Medium.ttf")),
    ("fonts/Inter-SemiBold.ttf", include_bytes!("../assets/fonts/Inter-SemiBold.ttf")),
];

/// Hand the bundled fonts to GPUI's text system (before the theme names them)
pub fn register_fonts(cx: &mut gpui_kit::App) {
    let fonts: Vec<std::borrow::Cow<'static, [u8]>> =
        OWN.iter().filter(|(p, _)| p.starts_with("fonts/") && p.ends_with(".ttf")).map(|(_, b)| std::borrow::Cow::Borrowed(*b)).collect();
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        log::warn!("couldn't load the bundled fonts: {e}");
    }
}
pub const ASSETS: kiln_ui::assets::Layered = kiln_ui::assets::Layered::new(OWN);

#[cfg(test)]
mod tests {
    use super::ASSETS;
    use gpui_kit::AssetSource;

    /// Every icon the code names is one Folio or GPUI Kit has (VERIFY-M2 L-3: the recents'
    /// forget button named `icons/x.svg`, which neither had, and drew an empty circle)
    #[test]
    fn every_icon_named_in_the_code_exists() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut named = Vec::new();
        for f in std::fs::read_dir(&dir).unwrap() {
            let src = std::fs::read_to_string(f.unwrap().path()).unwrap();
            let mut rest = src.as_str();
            while let Some(i) = rest.find("\"icons/") {
                let tail = &rest[i + 1..];
                let end = tail.find('"').unwrap();
                if tail[..end].ends_with(".svg") {
                    named.push(tail[..end].to_string());
                }
                rest = &tail[end..];
            }
        }
        assert!(named.len() > 10, "{named:?}");
        let missing: Vec<&String> = named.iter().filter(|p| !matches!(ASSETS.load(p), Ok(Some(_)))).collect();
        assert!(missing.is_empty(), "missing icons: {missing:?}");
    }
}
