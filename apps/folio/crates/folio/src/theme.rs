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

/// Secondary text. It and `ink_subtle` are as light as WCAG AA (4.5:1) allows on the desk, the
/// toolbar and a field (`contrast` test), the subtle one the lightest
pub fn ink_muted() -> Hsla {
    pick(hsl(32., 4., 32.), hsl(34., 6., 72.))
}

pub fn ink_subtle() -> Hsla {
    pick(hsl(32., 4., 40.), hsl(32., 4., 61.))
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
    text_views(cx);
}

/// Text views (answers) in Folio's own colours. GPUI Kit's defaults derive a view's links from
/// its container's text colour whenever that colour looks "inverted" from the kit's own theme,
/// which stays light: in the dark looks citations came out in the text colour (VERIFY-CLEAN
/// L-3). So the views get Folio's ink, accent links, code fill and tables outright, and don't
/// inherit.
fn text_views(cx: &mut gpui_kit::App) {
    use gpui_kit::base::text::TextViewDefaults;
    TextViewDefaults::global(cx).with_style(text_view_style(false)).with_inherit_text_color(false).install(cx);
}

/// The answers' style; `one_line` keeps each table cell to one line (an answer's long cells are
/// broken into lines by Folio instead: tables.rs)
pub fn text_view_style(one_line: bool) -> gpui_kit::base::text::TextViewStyle {
    use gpui_kit::base::text::TextViewStyle;
    use gpui_kit::{px, HighlightStyle, StyleRefinement, Styled};
    let code = alpha(ink(), if is_dark() { 0.10 } else { 0.06 });
    let mut block = StyleRefinement::default();
    block = block.rounded(px(6.));
    // Tables sit on the panel, not on the kit's own (light) surface: in the dark looks their
    // cells were white under light ink (VERIFY-CLEAN2 M-2). A hairline frame and the code fill
    // on the header row carry them; a table wider than the panel scrolls sideways. Square: the
    // kit covers a scrolling table's rounded corners in its own (light) surface colour, which
    // showed as white specks in the dark looks.
    let mut table = StyleRefinement { background: Some(gpui_kit::transparent_black().into()), ..Default::default() };
    table.overflow.x = Some(gpui_kit::Overflow::Scroll);
    let mut style = TextViewStyle::default()
        .with_foreground(ink())
        .with_muted_foreground(ink_muted())
        .with_link(accent())
        .with_selection(alpha(accent(), 0.22))
        .with_code_background(code)
        .with_border(hairline())
        .with_code_block(block)
        .with_table(table)
        .with_inline_code(HighlightStyle { background_color: Some(code), ..Default::default() })
        .with_dark(is_dark());
    if one_line {
        let mut cell = StyleRefinement::default();
        cell.text.white_space = Some(gpui_kit::WhiteSpace::Nowrap);
        style = style.with_table_cell(cell);
    }
    style
}

pub fn accent() -> Hsla {
    pick(hsl(218., 52., 42.), hsl(214., 72., 68.))
}

/// A fill under white text (a menu's lit row, a badge): the accent in light; in the dark looks
/// a deeper blue, as macOS's selected rows, so white text on it reads (5.6:1; the dark accent
/// itself gave 2.5:1, VERIFY-CLEAN3 L-6)
pub fn accent_fill() -> Hsla {
    pick(accent(), hsl(214., 80., 44.))
}

/// A row that is the current one (the page in the thumbnails, the section in the outline)
pub fn selected_bg() -> Hsla {
    alpha(accent(), if is_dark() { 0.20 } else { 0.12 })
}

pub fn hover_bg() -> Hsla {
    alpha(ink(), if is_dark() { 0.08 } else { 0.05 })
}

/// The reader's own question in the Ask panel: a bubble a step darker than the panel (lighter
/// in the dark), with no accent, so a passage's blue rule and the answers' links stand out
pub fn question_bg() -> Hsla {
    pick(hsl(36., 10., 90.), hsl(30., 4., 19.5))
}

/// A text field's fill
pub fn field_bg() -> Hsla {
    pick(hsl(0., 0., 100.), hsl(30., 4., 20.))
}

/// Something didn't work: a field's edge and the words under it
pub fn error_ink() -> Hsla {
    pick(hsl(4., 62., 46.), hsl(4., 70., 64.))
}

/// The front tab: a step up from the bar it sits in
pub fn tab_bg() -> Hsla {
    pick(hsl(36., 7., 88.5), hsl(30., 4., 24.))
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

/// The ring round a control the keyboard is on (Tab)
pub fn focus_ring() -> [BoxShadow; 1] {
    use gpui_kit::{point, px};
    [BoxShadow { color: alpha(accent(), 0.85), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(2.), inset: true }]
}

/// A control held down
pub fn pressed_bg() -> Hsla {
    alpha(ink(), if is_dark() { 0.16 } else { 0.10 })
}

/// A floating bar's shadow (find)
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
    // Mac controls (VERIFY-CLEAN L-1c, d): a secondary push button always shows its bezel, a
    // light fill with a hairline edge; a switch's knob is white, off and on
    {
        use kiln_ui::theme::{Paint, Slot};
        use kiln_ui::{ButtonLook, ButtonLooks};
        let bezel = Paint { bg: Slot::Set(pick(hsl(0., 0., 100.), hsl(30., 4., 26.))), fg: Slot::Set(ink()), border: Slot::Set(pick(hsl(36., 6., 78.), hsl(30., 4., 34.))), icon: Slot::Set(ink()) };
        let hover = Paint { bg: Slot::Set(pick(hsl(36., 8., 96.), hsl(30., 4., 30.))), ..Paint::TOKEN };
        let shadow = kiln_ui::theme::ShadowSpec { color: hsla(30. / 360., 0.2, 0.05, if dark { 0.4 } else { 0.10 }), x: 0., y: 0.5, blur: 1., spread: 0. };
        t.set_look(ButtonLooks {
            primary: ButtonLook::TOKEN,
            secondary: ButtonLook { border_w: Slot::Set(1.), rest: bezel, hover, shadow: Slot::Set(shadow), ..ButtonLook::TOKEN },
            ghost: ButtonLook::TOKEN,
            outline: ButtonLook::TOKEN,
            danger: ButtonLook::TOKEN,
        });
        t.set_look(kiln_ui::toggle::ToggleLook {
            track_w: Slot::Token,
            track_h: Slot::Token,
            knob: Slot::Token,
            inset: Slot::Token,
            on: Slot::Token,
            off: Slot::Set(pick(hsl(36., 6., 80.), hsl(30., 4., 34.))),
            knob_color: Slot::Set(hsl(0., 0., 100.)),
        });
    }
    // Room for "Select All  Ctrl+A" with the menu's own padding on the right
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
    ("icons/folio/history.svg", include_bytes!("../assets/icons/history.svg")),
    ("icons/folio/search.svg", include_bytes!("../assets/icons/search.svg")),
    ("icons/folio/shield-check.svg", include_bytes!("../assets/icons/shield-check.svg")),
    ("icons/folio/key-round.svg", include_bytes!("../assets/icons/key-round.svg")),
    ("icons/folio/update.svg", include_bytes!("../assets/icons/update.svg")),
    ("icons/folio/lock.svg", include_bytes!("../assets/icons/lock.svg")),
    ("icons/folio/spread.svg", include_bytes!("../assets/icons/spread.svg")),
    ("icons/folio/page.svg", include_bytes!("../assets/icons/page.svg")),
    ("icons/folio/scroll.svg", include_bytes!("../assets/icons/scroll.svg")),
    ("icons/folio/one-up.svg", include_bytes!("../assets/icons/one-up.svg")),
    ("icons/folio/cover.svg", include_bytes!("../assets/icons/cover.svg")),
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
    ("icons/folio/send.svg", include_bytes!("../assets/icons/send.svg")),
    ("icons/folio/stop.svg", include_bytes!("../assets/icons/stop.svg")),
    ("icons/folio/chevron-down.svg", include_bytes!("../assets/icons/chevron-down.svg")),
    ("icons/folio/mouse-pointer-2.svg", include_bytes!("../assets/icons/mouse-pointer-2.svg")),
    ("icons/folio/type.svg", include_bytes!("../assets/icons/type.svg")),
    ("icons/folio/signature.svg", include_bytes!("../assets/icons/signature.svg")),
    ("icons/folio/highlighter.svg", include_bytes!("../assets/icons/highlighter.svg")),
    ("icons/folio/underline.svg", include_bytes!("../assets/icons/underline.svg")),
    ("icons/folio/strikethrough.svg", include_bytes!("../assets/icons/strikethrough.svg")),
    ("icons/folio/pencil.svg", include_bytes!("../assets/icons/pencil.svg")),
    ("icons/folio/square.svg", include_bytes!("../assets/icons/square.svg")),
    ("icons/folio/circle.svg", include_bytes!("../assets/icons/circle.svg")),
    ("icons/folio/line.svg", include_bytes!("../assets/icons/line.svg")),
    ("icons/folio/arrow-up-right.svg", include_bytes!("../assets/icons/arrow-up-right.svg")),
    ("icons/folio/sticky-note.svg", include_bytes!("../assets/icons/sticky-note.svg")),
    ("icons/folio/paint-bucket.svg", include_bytes!("../assets/icons/paint-bucket.svg")),
    ("icons/folio/undo-2.svg", include_bytes!("../assets/icons/undo-2.svg")),
    ("icons/folio/redo-2.svg", include_bytes!("../assets/icons/redo-2.svg")),
    ("icons/folio/trash.svg", include_bytes!("../assets/icons/trash.svg")),
    ("icons/folio/plus.svg", include_bytes!("../assets/icons/plus.svg")),
    ("icons/folio/image-up.svg", include_bytes!("../assets/icons/image-up.svg")),
    ("icons/folio/pen-line.svg", include_bytes!("../assets/icons/pen-line.svg")),
    // OpenAI's ChatGPT mark, for the approved "Continue with ChatGPT" button (/siwc/ui-ux-guidelines)
    ("icons/folio/chatgpt.svg", include_bytes!("../assets/icons/chatgpt.svg")),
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

/// Folio's assets, and the formulas drawn for answers (`math/…`, made as they come)
pub struct Assets;

impl gpui_kit::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if path.starts_with("math/") {
            return Ok(crate::texmath::asset(path));
        }
        ASSETS.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<gpui_kit::SharedString>> {
        ASSETS.list(path)
    }
}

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

#[cfg(test)]
mod contrast {
    //! WCAG 2 contrast of the chrome's text and controls, in all three looks (light, dark, and
    //! night, whose chrome is the dark one): text at least 4.5:1 (AA), controls and the focus
    //! ring at least 3:1
    use super::*;
    use std::sync::Mutex;

    /// The looks are a global: one test at a time switches them
    static LOOK: Mutex<()> = Mutex::new(());

    fn lin(c: f32) -> f32 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    /// `fg` laid over `bg` (opaque)
    fn over(fg: Hsla, bg: Hsla) -> (f32, f32, f32) {
        let (f, b) = (fg.to_rgb(), bg.to_rgb());
        let a = fg.a;
        (f.r * a + b.r * (1. - a), f.g * a + b.g * (1. - a), f.b * a + b.b * (1. - a))
    }

    fn lum((r, g, b): (f32, f32, f32)) -> f32 {
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    }

    pub fn ratio(fg: Hsla, bg: Hsla) -> f32 {
        let bg_rgb = over(bg, hsla(0., 0., 1., 1.));
        let bg = gpui_kit::Rgba { r: bg_rgb.0, g: bg_rgb.1, b: bg_rgb.2, a: 1. }.into();
        let (a, b) = (lum(over(fg, bg)), lum(bg_rgb));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_and_controls_can_be_read_in_every_look() {
        let _one = LOOK.lock().unwrap();
        let mut low = Vec::new();
        for dark in [false, true] {
            set_dark(dark);
            let look = if dark { "dark/night" } else { "light" };
            let grounds = [("desk", desk()), ("toolbar", toolbar_bg()), ("field", field_bg()), ("question", question_bg())];
            for (name, fg, need) in [("ink", ink(), 4.5), ("ink_muted", ink_muted(), 4.5), ("ink_subtle", ink_subtle(), 4.5), ("accent", accent(), 3.)] {
                for (g, bg) in grounds {
                    let r = ratio(fg, bg);
                    if r < need {
                        low.push(format!("{look}: {name} on {g} {r:.2} < {need}"));
                    }
                }
            }
            // Pills over the pages (paper) and the desk
            for (g, bg) in [("paper", paper()), ("desk", desk())] {
                let pill = over(pill_bg(), bg);
                let pill = gpui_kit::Rgba { r: pill.0, g: pill.1, b: pill.2, a: 1. }.into();
                let r = ratio(pill_fg(), pill);
                if r < 4.5 {
                    low.push(format!("{look}: pill text over {g} {r:.2}"));
                }
            }
            // The focus ring against the toolbar, and a selected row's text
            let ring = focus_ring()[0].color;
            let r = ratio(ring, toolbar_bg());
            if r < 3. {
                low.push(format!("{look}: focus ring {r:.2}"));
            }
            let sel = over(selected_bg(), toolbar_bg());
            let sel = gpui_kit::Rgba { r: sel.0, g: sel.1, b: sel.2, a: 1. }.into();
            if ratio(ink(), sel) < 4.5 {
                low.push(format!("{look}: ink on a selected row"));
            }
        }
        set_dark(false);
        assert!(low.is_empty(), "{low:#?}");
    }
}
