//! Tables in answers (VERIFY-CLEAN3 L-5). The view draws them (gpui-base); Folio adds two things:
//!
//! - **A fade where a table is cut.** A table wider than the panel scrolls sideways, and its cut
//!   edge fades into the panel, as a wide formula's does, so the cut reads as "more this way".
//!   The view has no hook on a table's scroller, so each row's last cell ends with a marker
//!   (`EDGE`, an invisible inline element a pixel wide), and the header starts with one:
//!   painting, they note where the table's text starts and how far its rows reach. The row of actions the view draws under each table (`fade_under`) paints
//!   just after the table, in the same frame, and lays the fade over the table's right edge when
//!   some row's text ends past it.
//! - **One line per row for a table of short values.** The view lets a scrolling column wrap
//!   down to half its width, so a long header over short values (or the reverse) made one row
//!   twice as tall as the rest. An answer whose tables hold only short values keeps every cell
//!   on one line (`short_cells`); a table of sentences still wraps.

use gpui_kit::component::text::{markdown_ast::Node, InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin, TableData};
use gpui_kit::{canvas, fill, linear_color_stop, linear_gradient, point, px, App, Bounds, IntoElement, Styled, Window};
use std::cell::Cell;

/// The marker at the end of each row's last cell (inline HTML the view hands to `Edge`)
pub const EDGE: &str = "<folio-edge/>";

/// A value at most this long (characters) keeps to one line
const SHORT: usize = 32;

/// A header at most this long keeps to one line over short values
const HEADER: usize = 48;

/// The fade's width
const FADE: f32 = 28.;

thread_local! {
    /// The table being painted: the top of its first row's text and the furthest any row's text
    /// reaches (window px)
    static SEEN: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
}

/// `md` (with its math already in the view's forms) with `EDGE` at the end of every table row
/// and the start of each header
pub fn mark(md: &str) -> String {
    let lines: Vec<&str> = md.split_inclusive('\n').collect();
    let mut out = String::with_capacity(md.len() + 64);
    let mut fence: Option<&str> = None;
    let mut in_table = false;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        if let Some(f) = fence {
            out.push_str(line);
            if t.trim_end() == f || (f != "$$" && t.starts_with(f)) {
                fence = None;
            }
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(&t[..3]);
        } else if t.trim_end() == "$$" {
            fence = Some("$$");
        }
        if fence.is_some() {
            in_table = false;
            out.push_str(line);
            continue;
        }
        let body = line.trim_end_matches(['\n', '\r']);
        if in_table && (body.trim().is_empty() || !body.contains('|')) {
            in_table = false;
        }
        let mut head = false;
        if !in_table && body.contains('|') && lines.get(i + 1).is_some_and(|n| delimiter(n)) {
            in_table = true;
            head = true;
        }
        if !in_table || delimiter(line) {
            out.push_str(line);
            continue;
        }
        let mut start = 0;
        if head {
            // The header also starts with one, so the table's top is known when the last header
            // cell wraps
            let lead = body.len() - body.trim_start().len();
            start = lead + usize::from(body[lead..].starts_with('|'));
            out.push_str(&body[..start]);
            out.push_str(EDGE);
        }
        // Before the closing pipe, or at the end when the row has none
        let trimmed = body[start..].trim_end();
        match trimmed.strip_suffix('|').filter(|r| !r.ends_with('\\')) {
            Some(r) => {
                out.push_str(r);
                out.push_str(EDGE);
                out.push('|');
            }
            None => {
                out.push_str(trimmed);
                out.push_str(EDGE);
            }
        }
        out.push_str(&line[start + trimmed.len()..]);
    }
    out
}

/// A GFM table's delimiter row: `|---|:--:|`
fn delimiter(line: &str) -> bool {
    let t = line.trim().trim_start_matches('|').trim_end_matches('|');
    !t.is_empty() && t.contains('-') && t.split('|').all(|c| {
        let c = c.trim().trim_start_matches(':').trim_end_matches(':');
        !c.is_empty() && c.chars().all(|ch| ch == '-')
    })
}

/// Whether every table in `md` holds only short values (then each cell keeps to one line, and a
/// header longer than its values widens its column rather than wrapping)
pub fn short_cells(md: &str) -> bool {
    let lines: Vec<&str> = md.lines().collect();
    let mut any = false;
    let mut row = None::<usize>;
    for (i, line) in lines.iter().enumerate() {
        if row.is_some() && (line.trim().is_empty() || !line.contains('|')) {
            row = None;
        }
        if row.is_none() && line.contains('|') && lines.get(i + 1).is_some_and(|n| delimiter(n)) {
            row = Some(0);
            any = true;
        }
        let Some(r) = row else { continue };
        if delimiter(line) {
            continue;
        }
        let limit = if r == 0 { HEADER } else { SHORT };
        if line.trim().trim_matches('|').split('|').any(|c| c.trim().chars().count() > limit) {
            return false;
        }
        row = Some(r + 1);
    }
    any
}

/// The marker: an invisible inline element that notes, as it paints, where its row's text ends
pub struct Edge;

impl MarkdownPlugin for Edge {
    fn name(&self) -> &str {
        "folio-edge"
    }

    fn parse(&self, n: &Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Html(h) = n else { return None };
        (h.value.trim() == EDGE).then(|| MarkdownNode::new("folio-edge", ()))
    }

    fn render_inline(&self, _n: &MarkdownNode, ctx: &InlineRenderContext, _window: &mut Window, _cx: &mut App) -> Option<InlineElement> {
        // As tall as the line, so its top is the line's
        let h = ctx.line_height();
        let base = (h + ctx.font_size()) / 2. - ctx.font_size() * 0.2;
        let mark = canvas(
            |_, _, _| {},
            |b, _, _, _| {
                let (top, right) = (f32::from(b.top()), f32::from(b.left()));
                SEEN.with(|s| s.set(Some(s.get().map_or((top, right), |(t, r)| (t.min(top), r.max(right))))));
            },
        )
        // The view drops an empty element (and paints nothing for it): one invisible pixel
        .w(px(1.))
        .h(h);
        Some(InlineElement::new(mark).with_baseline(base))
    }
}

/// Before an answer's view: forgets what an earlier frame noted, when a table's rows painted but
/// the row under it didn't (scrolled out of sight)
pub fn reset() -> impl IntoElement {
    canvas(|_, _, _| {}, |_, _, _, _| SEEN.with(|s| s.set(None))).absolute().size_0()
}

/// Under each table (the view's table actions row): the fade over the table's right edge, when
/// some row runs past it
pub fn fade_under(_table: &TableData, window: &mut Window, _cx: &mut App) -> impl IntoElement {
    let gap = f32::from(window.rem_size()) * 0.25;
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let Some((top, end)) = SEEN.with(|s| s.take()) else { return };
            // The frame's inner right edge, and the cell's padding before it
            let right = f32::from(b.right()) - 1.;
            if end <= right - 12. {
                return;
            }
            // The first row's text starts its padding (7) and the frame's border (1) below the
            // table's top; a little more is only the blank gap above it
            let top = top - 10.;
            let bottom = f32::from(b.top()) - gap - 1.;
            if bottom <= top {
                return;
            }
            let bg = crate::theme::sidebar_bg();
            let bounds = Bounds::from_corners(point(px(right - FADE), px(top)), point(px(right), px(bottom)));
            window.paint_quad(fill(bounds, linear_gradient(90., linear_color_stop(crate::theme::alpha(bg, 0.), 0.), linear_color_stop(bg, 1.))));
        },
    )
    .w_full()
    .h(px(0.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_of_a_table_ends_with_the_marker() {
        let md = "Values:\n\n| A | B |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\nAfter | not a table\n";
        let want = format!("Values:\n\n|{EDGE} A | B {EDGE}|\n|---|---|\n| 1 | 2 {EDGE}|\n| 3 | 4 {EDGE}|\n\nAfter | not a table\n");
        assert_eq!(mark(md), want);
        // No outer pipes; an escaped pipe at the end stays in the cell
        assert_eq!(mark("A | B\n--|--\n1 | 2\n"), format!("{EDGE}A | B{EDGE}\n--|--\n1 | 2{EDGE}\n"));
        assert_eq!(mark("| A | B |\n|:-:|--:|\n| 1 | 2 \\|\n"), format!("|{EDGE} A | B {EDGE}|\n|:-:|--:|\n| 1 | 2 \\|{EDGE}\n"));
        // Code and displays are left alone
        let code = "```\n| A | B |\n|---|---|\n```\n";
        assert_eq!(mark(code), code);
        // Nothing else changes
        assert_eq!(mark("a | b\nno delimiter\n"), "a | b\nno delimiter\n");
    }

    #[test]
    fn short_values_keep_to_one_line_and_sentences_wrap() {
        assert!(short_cells("| Parameter | Planck 2018 | Most constraining data combination |\n|---|---|---|\n| $H_0$ | 67.4 | TT,TE,EE+lowE+lensing |\n"));
        assert!(!short_cells("| Term | Meaning |\n|---|---|\n| x | The distance travelled by the probe since it left the station |\n"));
        assert!(!short_cells("No table here."));
    }
}
