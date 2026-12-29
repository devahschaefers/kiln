//! Inline boxes with visible edges, laid out as inline-blocks.
//!
//! Blitz lays inline text out with Parley, which has no inline box edges:
//! an inline element's horizontal padding, borders and rounded corners are
//! neither laid out nor painted, only a background tight around its glyphs.
//! Mail draws its buttons that way (`<a style="padding:12px 30px;
//! background:#...; border-radius:4px">`), so they read as highlighted text.
//!
//! Such an element becomes an inline-block whose vertical margins cancel its
//! vertical padding and borders: its box is painted as browsers paint the
//! inline (edges included, overhanging the line above and below) while the
//! line box keeps the height of its text, as it does in browsers.

use blitz_dom::{BaseDocument, CopyStyleGetters, NodeId};
use style::values::computed::Display;

/// `line-height: normal` as a multiple of the font size, for the common mail
/// fonts (Arial ~1.15). Set on the box rather than left to the font: the
/// Mac's own Helvetica and Times say 1.0, which browsers there raise to this.
/// A multiple, not pixels: text of another size inside takes its own.
pub(crate) const NORMAL_LINE_HEIGHT: f32 = 1.15;

/// Promote every inline element with visible horizontal padding or borders
/// to an inline-block; returns whether any was (the document needs resolving)
pub(crate) fn promote_inline_boxes(doc: &mut BaseDocument) -> bool {
    let mut promote: Vec<(NodeId, f32, f32)> = Vec::new();
    let mut stack = vec![doc.root_node().id];
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get_node(id) else { continue };
        stack.extend(node.children.iter().copied());
        let Some(el) = node.element_data() else { continue };
        if matches!(&*el.name.local, "img" | "svg" | "input" | "button" | "select" | "textarea" | "video" | "iframe" | "br") {
            continue;
        }
        let Some(style) = node.primary_styles() else { continue };
        if style.clone_display() != Display::Inline {
            continue;
        }
        let px = |lp: &style::values::computed::LengthPercentage| lp.to_length().map(|l| l.px()).unwrap_or(0.0);
        let padding = style.get_padding();
        let border = style.get_border();
        let side = |w: style::values::computed::Au, s: style::values::computed::BorderStyle| if s.none_or_hidden() { 0.0 } else { w.to_f32_px() };
        let horizontal = px(&padding.padding_left.0)
            + px(&padding.padding_right.0)
            + side(border.border_left_width.0, border.border_left_style)
            + side(border.border_right_width.0, border.border_right_style);
        let painted = {
            let bg = style.get_background();
            let current = style.clone_color();
            let color = bg.background_color.resolve_to_absolute(&current);
            color.alpha > 0.0
                || side(border.border_left_width.0, border.border_left_style) > 0.0
                || side(border.border_top_width.0, border.border_top_style) > 0.0
        };
        // Only short, one-line boxes (buttons, pills, labels): an inline-block
        // can't break across lines the way a long highlighted run of text does
        let chars = text_chars(doc, id);
        if horizontal < 1.0 || !painted || chars == 0 || chars > MAX_BUTTON_CHARS || has_break(doc, id) {
            continue;
        }
        // Browsers paint an inline box at its font's content height plus its
        // padding, whatever its line-height; the line-height only sizes the line.
        // So the inline-block gets the normal line height inside, and margins
        // that make its margin box exactly one line of the original height.
        let font_size = style.slow_clone_font_size().computed_size().px();
        let normal = font_size * NORMAL_LINE_HEIGHT;
        let line = match style.clone_line_height() {
            style::values::computed::LineHeight::Normal => normal,
            style::values::computed::LineHeight::Number(n) => n.0 * font_size,
            style::values::computed::LineHeight::Length(l) => l.0.px(),
        };
        let half_leading = (line - normal) / 2.0;
        let top = px(&padding.padding_top.0) + side(border.border_top_width.0, border.border_top_style) - half_leading;
        let bottom = px(&padding.padding_bottom.0) + side(border.border_bottom_width.0, border.border_bottom_style) - half_leading;
        promote.push((id, top, bottom));
    }
    for (id, top, bottom) in &promote {
        doc.set_style_property(*id, "display", "inline-block");
        doc.set_style_property(*id, "line-height", &NORMAL_LINE_HEIGHT.to_string());
        doc.set_style_property(*id, "margin-top", &format!("{}px", -top));
        doc.set_style_property(*id, "margin-bottom", &format!("{}px", -bottom));
    }
    !promote.is_empty()
}

/// Longest text promoted: a button label, not a sentence
const MAX_BUTTON_CHARS: usize = 40;

/// Non-whitespace characters of text inside an element
fn text_chars(doc: &BaseDocument, id: NodeId) -> usize {
    doc.get_node(id).map_or(0, |node| {
        node.children
            .iter()
            .map(|c| match doc.get_node(*c) {
                Some(child) if child.text_data().is_some() => {
                    child.text_data().map_or(0, |t| t.content.chars().filter(|ch| !ch.is_whitespace()).count())
                }
                Some(_) => text_chars(doc, *c),
                None => 0,
            })
            .sum()
    })
}

/// Whether an element holds a line break
fn has_break(doc: &BaseDocument, id: NodeId) -> bool {
    doc.get_node(id).is_some_and(|node| {
        node.children.iter().any(|c| {
            doc.get_node(*c).is_some_and(|c| c.element_data().is_some_and(|e| &*e.name.local == "br")) || has_break(doc, *c)
        })
    })
}
