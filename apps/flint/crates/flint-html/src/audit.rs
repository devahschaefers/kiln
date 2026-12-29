//! Checks on a laid-out document: how much text it shows, and how much of
//! that text is hard to read against what is painted behind it.
//!
//! Text is judged from computed styles, not pixels: its color against the
//! background colors of its ancestors, composited over the ground the body is
//! shown on. Text over a background image or gradient is skipped (what is
//! behind it isn't known without the image).

use blitz_dom::{BaseDocument, CopyStyleGetters, Node, NodeId};
use style::color::{AbsoluteColor, ColorSpace};
use style::values::computed::Overflow;
use style::values::specified::box_::DisplayInside;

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

/// The app writes its colors with `color(srgb …)` ([`crate::app_color`]),
/// which mail doesn't: that tells its `#cccccc` from a sender's
fn is_app_color(c: &AbsoluteColor) -> bool {
    !c.is_legacy_syntax()
}

/// What sits behind an element's content
enum Behind {
    /// Background color layers, innermost first
    Colors(Vec<Rgba>),
    /// An image or gradient is painted somewhere behind
    Image,
}

pub(crate) fn audit(doc: &BaseDocument, ground: [u8; 3]) -> Audit {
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
        let app_color = is_app_color(&style.clone_color());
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
