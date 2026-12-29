//! Checks on a laid-out document: how much text it shows, and how much of
//! that text is hard to read against what is painted behind it.
//!
//! Text is judged from computed styles, not pixels: its color against the
//! background colors of its ancestors, composited over the ground the body is
//! shown on. Text over a background image or gradient is skipped (what is
//! behind it isn't known without the image).

use crate::APP_TEXT_COLORS;
use blitz_dom::{BaseDocument, CopyStyleGetters, Node, NodeId};
use std::collections::HashSet;
use style::applicable_declarations::CascadePriority;
use style::color::{AbsoluteColor, ColorSpace};
use style::properties::{CSSWideKeyword, ComputedValues, LonghandId, PropertyDeclaration, PropertyDeclarationId};
use style::rule_tree::CascadeOrigin;
use style::shared_lock::SharedRwLockReadGuard;
use style::values::computed::Overflow;
use style::values::specified::box_::DisplayInside;
use style::values::specified::Color;

/// Contrast below which text counts as hard to read (WCAG large-text minimum)
pub const MIN_CONTRAST: f32 = 3.0;

/// Contrast below which body text reads dim (WCAG AA for body text)
pub const COMFORTABLE_CONTRAST: f32 = 4.5;

#[derive(Clone, Debug, Default)]
pub struct Audit {
    /// Non-whitespace characters of text that is rendered and not hidden
    pub visible_chars: usize,
    /// Of those, characters under [`MIN_CONTRAST`] against their background
    pub low_contrast_chars: usize,
    /// Visible characters over a background image or gradient (not judged)
    pub over_image_chars: usize,
    /// Lowest contrast seen, with the text and background colors (sRGB 0–255)
    pub worst: Option<Contrast>,
    /// Text runs under [`MIN_CONTRAST`], in document order
    pub low_runs: Vec<TextRun>,
    /// Shown elements that paint a background color or image of their own (one
    /// in the ground's color, as the app gives `pre`, doesn't show)
    pub backgrounds: usize,
    /// Shown elements that arrange what is in or around them, as a design
    /// does: tables, flex and grid containers, floats, absolutely placed boxes
    pub arranged_boxes: usize,
    /// Text runs on the bare ground that read at all, from [`MIN_CONTRAST`] up
    pub ground_runs: Vec<TextRun>,
    /// Area (CSS px²) of the largest shown box painted in an opaque light color
    pub largest_light_box: f32,
}

/// A text node and how it reads
#[derive(Clone, Copy, Debug)]
pub struct TextRun {
    /// The element whose color the text takes
    pub element: NodeId,
    pub contrast: Contrast,
    /// Its computed text color before compositing (sRGB 0–255)
    pub color: [u8; 3],
    /// That color is the app's (its stylesheet's, or one it gave the element), not the mail's
    pub app_color: bool,
    /// Nothing but the ground is behind it (no background of the mail's own)
    pub on_ground: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Contrast {
    pub ratio: f32,
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    pub chars: usize,
}

type Rgba = [f32; 4];

fn rgba(c: &AbsoluteColor) -> Rgba {
    let c = c.to_color_space(ColorSpace::Srgb);
    let [r, g, b, a] = *c.raw_components();
    [r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0), a.clamp(0.0, 1.0)]
}

/// `top` over an opaque `under`
fn over(top: Rgba, under: [f32; 3]) -> [f32; 3] {
    let a = top[3];
    [top[0] * a + under[0] * (1.0 - a), top[1] * a + under[1] * (1.0 - a), top[2] * a + under[2] * (1.0 - a)]
}

fn luminance(c: [f32; 3]) -> f32 {
    let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

/// WCAG contrast ratio between two opaque sRGB colors (1–21)
pub fn contrast_ratio(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (la, lb) = (luminance(a) + 0.05, luminance(b) + 0.05);
    if la > lb {
        la / lb
    } else {
        lb / la
    }
}

fn to_u8(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| (v * 255.0).round() as u8)
}

/// Whether an element's text color is the app's: its stylesheet's, or one it
/// gave an element itself (`recolored`). Judged by where the color was
/// declared, as mail can write any color in any way, the app's own included.
fn has_app_color(doc: &BaseDocument, el: &Node, recolored: &HashSet<NodeId>) -> bool {
    let guard = doc.guard().read();
    let mut node = Some(el);
    while let Some(n) = node {
        let parent = n.parent.and_then(|p| doc.get_node(p));
        let Some(style) = n.primary_styles() else { return false };
        match color_source(&style, &guard) {
            ColorSource::Inherited => {}
            // Unset variables leave the color inherited
            ColorSource::Variables if parent.and_then(|p| p.primary_styles()).is_some_and(|p| p.clone_color() == style.clone_color()) => {}
            // The browser's own stylesheet has colors too, but none of these
            ColorSource::Stylesheets => {
                let [r, g, b, _] = rgba(&style.clone_color());
                return APP_TEXT_COLORS.contains(&to_u8([r, g, b]));
            }
            ColorSource::Mail { important } => return !important && recolored.contains(&n.id),
            ColorSource::Variables => return false,
        }
        node = parent;
    }
    false
}

/// Where an element's text color comes from
enum ColorSource {
    /// Its parent
    Inherited,
    /// The stylesheets under the mail's: the browser's and the app's
    Stylesheets,
    /// The mail's styles or attributes, or [`recolored`](has_app_color) over them
    Mail { important: bool },
    /// The mail's, by way of CSS variables
    Variables,
}

/// Follows the cascade, strongest rule first, to the one that sets the color
fn color_source(style: &ComputedValues, guard: &SharedRwLockReadGuard) -> ColorSource {
    let mut reverted = None;
    for rule in style.rules.iter().flat_map(|rules| rules.self_and_ancestors()) {
        let (priority, important) = (rule.cascade_priority(), rule.importance().important());
        let Some(block) = rule.style_source().map(|source| source.read(guard)) else { continue };
        let Some((declaration, importance)) = block.get(PropertyDeclarationId::Longhand(LonghandId::Color)) else { continue };
        if importance.important() != important {
            continue;
        }
        if reverted.is_some_and(|(by, kind)| !CascadePriority::allows_when_reverted(&by, &priority, kind)) {
            continue;
        }
        let keyword = declaration.get_css_wide_keyword();
        if let Some(kind) = keyword.and_then(|k| k.revert_kind()) {
            reverted = Some((priority, kind));
            continue;
        }
        let inherits = matches!(keyword, Some(CSSWideKeyword::Inherit | CSSWideKeyword::Unset))
            || matches!(declaration, PropertyDeclaration::Color(color) if matches!(color.0, Color::CurrentColor));
        return if inherits {
            ColorSource::Inherited
        } else if rule.cascade_level().origin() == CascadeOrigin::UA {
            ColorSource::Stylesheets
        } else if declaration.is_unparsed() {
            ColorSource::Variables
        } else {
            ColorSource::Mail { important }
        };
    }
    ColorSource::Inherited
}

/// What sits behind an element's content
enum Behind {
    /// Background color layers, innermost first
    Colors(Vec<Rgba>),
    /// An image or gradient is painted somewhere behind
    Image,
}

/// `recolored`: the elements the app gave a text color
pub(crate) fn audit(doc: &BaseDocument, ground: [u8; 3], recolored: &HashSet<NodeId>) -> Audit {
    let ground = ground.map(|v| v as f32 / 255.0);
    let mut out = Audit::default();
    let mut stack = vec![doc.root_node().id];
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get_node(id) else { continue };
        if let Some(el) = node.element_data() {
            let name = &*el.name.local;
            if matches!(name, "head" | "style" | "script" | "title" | "template") {
                continue;
            }
        }
        stack.extend(node.children.iter().rev().copied());
        if node.element_data().is_some() && is_arranged(node) && has_area(doc, node) && box_shown(doc, node) {
            out.arranged_boxes += 1;
        }
        if node.element_data().is_some() && paints_background(node) && has_area(doc, node) && box_shown(doc, node) {
            if let Some(style) = node.primary_styles() {
                let bg = rgba(&style.get_background().background_color.resolve_to_absolute(&style.clone_color()));
                if paints_image(node) || !is_ground(bg, ground) {
                    out.backgrounds += 1;
                }
                if bg[3] >= 1.0 && luminance([bg[0], bg[1], bg[2]]) > 0.7 {
                    let size = node.final_layout().size;
                    out.largest_light_box = out.largest_light_box.max(size.width * size.height);
                }
            }
        }
        let Some(text) = node.text_data() else { continue };
        let chars = text.content.chars().filter(|c| !c.is_whitespace()).count();
        if chars == 0 {
            continue;
        }
        let Some(parent) = node.parent.and_then(|p| doc.get_node(p)) else { continue };
        if !shown(doc, parent) {
            continue;
        }
        out.visible_chars += chars;
        let Some(style) = parent.primary_styles() else { continue };
        let fg = rgba(&style.clone_color());
        let app_color = has_app_color(doc, parent, recolored);
        let behind = match behind(doc, parent) {
            Behind::Image => {
                out.over_image_chars += chars;
                continue;
            }
            Behind::Colors(layers) => layers,
        };
        let on_ground = behind.iter().all(|layer| is_ground(*layer, ground));
        let bg = behind.iter().rev().fold(ground, |under, layer| over(*layer, under));
        let color = to_u8([fg[0], fg[1], fg[2]]);
        let fg = over(fg, bg);
        let ratio = contrast_ratio(fg, bg);
        let c = Contrast { ratio, fg: to_u8(fg), bg: to_u8(bg), chars };
        let run = TextRun { element: parent.id, contrast: c, color, app_color, on_ground };
        if ratio >= MIN_CONTRAST && on_ground {
            out.ground_runs.push(run);
        }
        if ratio < MIN_CONTRAST {
            out.low_contrast_chars += chars;
            out.low_runs.push(run);
        }
        if out.worst.is_none_or(|w| ratio < w.ratio) {
            out.worst = Some(c);
        }
    }
    out
}

/// Whether an element's text is rendered and could be seen: styled, displayed,
/// visible, not transparent, not tiny, and not inside a zero-size clip
fn shown(doc: &BaseDocument, el: &Node) -> bool {
    let Some(style) = el.primary_styles() else { return false };
    if style.slow_clone_font_size().computed_size().px() < 4.0 {
        return false;
    }
    drop(style);
    box_shown(doc, el)
}

/// Whether an element's box is rendered and visible (any size of text)
pub(crate) fn box_shown(doc: &BaseDocument, el: &Node) -> bool {
    let Some(style) = el.primary_styles() else { return false };
    if style.clone_visibility() != style::computed_values::visibility::T::Visible {
        return false;
    }
    let mut node = Some(el);
    while let Some(n) = node {
        if let Some(s) = n.primary_styles() {
            if s.clone_display().is_none() || s.clone_opacity() < 0.1 {
                return false;
            }
            let clips = s.clone_overflow_x() != Overflow::Visible || s.clone_overflow_y() != Overflow::Visible;
            let size = n.final_layout().size;
            let is_box = n.element_data().is_some_and(|e| !matches!(&*e.name.local, "span" | "a" | "font" | "b" | "i" | "strong" | "em" | "u"));
            if is_box && clips && (size.width < 2.0 || size.height < 2.0) {
                return false;
            }
        } else if n.element_data().is_some() {
            return false;
        }
        node = n.parent.and_then(|p| doc.get_node(p));
    }
    true
}

/// Whether a box covers some area. Inline boxes have no layout box of
/// their own here, so they count when they hold text.
fn has_area(doc: &BaseDocument, node: &Node) -> bool {
    let inline = node.primary_styles().is_some_and(|s| s.clone_display().is_inline_flow());
    if inline {
        return has_text(doc, node);
    }
    let size = node.final_layout().size;
    size.width >= 2.0 && size.height >= 2.0
}

pub(crate) fn has_text(doc: &BaseDocument, node: &Node) -> bool {
    node.children.iter().filter_map(|c| doc.get_node(*c)).any(|c| {
        c.text_data().is_some_and(|t| t.content.chars().any(|ch| !ch.is_whitespace())) || has_text(doc, c)
    })
}

fn is_arranged(node: &Node) -> bool {
    let Some(s) = node.primary_styles() else { return false };
    matches!(s.clone_display().inside(), DisplayInside::Table | DisplayInside::Flex | DisplayInside::Grid)
        || s.clone_float().is_floating()
        || s.clone_position().is_absolutely_positioned()
}

fn paints_background(node: &Node) -> bool {
    let Some(s) = node.primary_styles() else { return false };
    paints_image(node) || rgba(&s.get_background().background_color.resolve_to_absolute(&s.clone_color()))[3] > 0.0
}

/// Whether an element has a background image or gradient
fn paints_image(node: &Node) -> bool {
    let Some(s) = node.primary_styles() else { return false };
    s.get_background().background_image.0.iter().any(|i| !matches!(i, style::values::computed::Image::None))
}

/// Whether a background layer is opaque and in the ground's own color
fn is_ground(layer: Rgba, ground: [f32; 3]) -> bool {
    layer[3] >= 1.0 && to_u8([layer[0], layer[1], layer[2]]) == to_u8(ground)
}

fn behind(doc: &BaseDocument, el: &Node) -> Behind {
    let mut layers = Vec::new();
    let mut node = Some(el);
    while let Some(n) = node {
        if let Some(s) = n.primary_styles() {
            let bg = s.get_background();
            if bg.background_image.0.iter().any(|i| !matches!(i, style::values::computed::Image::None)) {
                return Behind::Image;
            }
            let color = rgba(&bg.background_color.resolve_to_absolute(&s.clone_color()));
            if color[3] > 0.0 {
                layers.push(color);
                if color[3] >= 1.0 {
                    break;
                }
            }
        }
        node = n.parent.and_then(|p| doc.get_node(p));
    }
    Behind::Colors(layers)
}

/// An outline of the element tree with each box's layout, for debugging
/// renders: tag, id/class, display, position and size. No text content.
pub(crate) fn outline(doc: &BaseDocument, max_depth: usize) -> String {
    let mut out = String::new();
    let mut stack = vec![(doc.root_node().id, 0usize)];
    while let Some((id, depth)) = stack.pop() {
        let Some(node) = doc.get_node(id) else { continue };
        if let Some(el) = node.element_data() {
            let name = &*el.name.local;
            if matches!(name, "head" | "style" | "script" | "title" | "meta") {
                continue;
            }
            let l = node.final_layout();
            let display = node.primary_styles().map(|s| format!("{:?}", s.clone_display())).unwrap_or_else(|| "unstyled".into());
            let class = el.attr(blitz_dom::local_name!("class")).map(|c| format!(".{}", c.split_whitespace().next().unwrap_or(""))).unwrap_or_default();
            out.push_str(&format!(
                "{:indent$}{name}{class} {display} @({:.0},{:.0}) {:.0}x{:.0} overflow_bottom={:.0}\n",
                "",
                l.location.x,
                l.location.y,
                l.size.width,
                l.size.height,
                l.scrollable_overflow_rect.bottom(),
                indent = depth * 2
            ));
        }
        if depth < max_depth {
            stack.extend(node.children.iter().rev().map(|c| (*c, depth + 1)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::{Appearance, MailDocument, RenderOptions, APP_GROUND};

    /// Whether the color of the text "x" in a mail is judged the app's
    fn is_app_color(html: &str, appearance: Appearance) -> bool {
        let opts = RenderOptions { width: 600.0, scale: 1.0, fetch: None, parts: None, appearance };
        let mail = MailDocument::new(html, &opts).unwrap();
        let audit = mail.audit(APP_GROUND);
        let runs: Vec<_> = audit.low_runs.iter().chain(&audit.ground_runs).filter(|run| run.contrast.chars == 1).collect();
        assert_eq!(runs.len(), 1, "{html}");
        runs[0].app_color
    }

    #[test]
    fn the_apps_colors_are_told_by_where_they_were_declared() {
        for html in [
            "<p>x</p>",
            "<blockquote><div>x</div></blockquote>",
            "<a href='https://example.com'><b>x</b></a>",
            // A link in the mail's color is still in the app's
            "<div style='color: #222'><a href='https://example.com'>x</a></div>",
            "<p style='color: inherit'>x</p>",
            "<p style='color: unset'>x</p>",
            "<p style='color: currentcolor'>x</p>",
            "<p style='color: var(--unset)'>x</p>",
            "<style>a { color: #222 } a { color: revert }</style><a href='https://example.com'>x</a>",
            "<style>p { color: #222 !important } p { color: revert !important }</style><p>x</p>",
            // Set on what is around it, or for a box, only
            "<p><span style='color: #222'>words</span> x</p>",
            "<p style='border-color: #222'>x</p>",
        ] {
            assert!(is_app_color(html, Appearance::Dark), "{html}");
        }
    }

    #[test]
    fn the_mails_colors_are_its_own_even_when_they_are_the_apps() {
        for html in [
            "<p style='color: #cccccc'>x</p>",
            "<p style='color: color(srgb 0.8 0.8 0.8)'>x</p>",
            "<p style='color: rgb(204 204 204)'>x</p>",
            "<p style='color: oklch(0.8 0 0)'>x</p>",
            "<p><font color='#cccccc'>x</font></p>",
            "<body text='#cccccc'><p>x</p></body>",
            "<style>p { color: #cccccc }</style><p>x</p>",
            "<style>p { color: #cccccc !important }</style><p>x</p>",
            "<style>p { --grey: #999999; color: var(--grey) }</style><p>x</p>",
            // In quotes and links
            "<blockquote style='color: #888888'><div>x</div></blockquote>",
            "<style>a { color: #6f9df0 }</style><a href='https://example.com'>x</a>",
            // Handed down
            "<div style='color: #cccccc'><p><b>x</b></p></div>",
            "<div style='color: #cccccc'><a style='color: inherit' href='https://example.com'>x</a></div>",
            "<div style='color: #cccccc'><p style='color: var(--unset)'>x</p></div>",
        ] {
            assert!(!is_app_color(html, Appearance::Dark), "{html}");
        }
    }

    #[test]
    fn a_color_the_app_gave_an_element_is_the_apps() {
        assert!(is_app_color("<p>Words</p><p style='color: #666666'>x</p>", Appearance::Adaptive));
        assert!(is_app_color("<div style='color: #666666'>Words<p>x</p></div>", Appearance::Adaptive));
        // It didn't take: the mail's is stronger
        let insists = "<style>p { color: #808080 !important }</style><div>Words</div><p>x</p>";
        assert!(!is_app_color(insists, Appearance::Adaptive));
    }
}
