//! Tables in answers (VERIFY-CLEAN3 L-5). The view draws them (gpui-base); Folio adds two things:
//!
//! - **A fade where a table is cut.** A table wider than the panel scrolls sideways, and its cut
//!   edge fades into the panel, as a wide formula's does, so the cut reads as "more this way".
//!   The view has no hook on a table's scroller, so each row's last cell ends with a marker
//!   (`EDGE`, an invisible inline element a pixel wide), and the header starts with one:
//!   painting, they note where the table's text starts and how far its rows reach. The row of actions the view draws under each table (`fade_under`) paints
//!   just after the table, in the same frame, and lays the fade over the table's right edge when
//!   some row's text ends past it.
//! - **Each table wraps as its cells need, on its own.** The view lets a scrolling column wrap
//!   down to half its width, so a long header over short values made one row twice as tall as the
//!   rest, and a cut table's hidden column made its visible rows tall. Its only switch for that
//!   is the whole answer's (a cell style), so every answer keeps its cells to one line, and Folio
//!   breaks a cell of sentences into lines itself (`WRAP` at a space, every [`LINE`] characters
//!   or so): a table of short values never wraps whatever the tables beside it hold
//!   (VERIFY-CLEAN5 N-5).

use gpui_kit::component::text::{markdown_ast::Node, InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin, TableData};
use gpui_kit::{canvas, fill, linear_color_stop, linear_gradient, point, px, App, Bounds, IntoElement, Styled, Window};
use folio_core::ai::md::{self, mdast::Node as Md};
use std::cell::Cell;
use std::ops::Range;

/// The marker at the end of each row's last cell (inline HTML the view hands to `Edge`). Copying
/// never takes it: a selection is copied through `md::plain`, which drops it (VERIFY-CLEAN4 M-2)
pub const EDGE: &str = md::EDGE;

/// The line break Folio puts in a long cell (copying reads it as a space)
pub const WRAP: &str = md::WRAP;

/// A cell longer than this (characters) is broken into lines
const LONG: usize = 48;

/// About how long each of a broken cell's lines is
const LINE: usize = 40;

/// The fade's width
const FADE: f32 = 28.;

thread_local! {
    /// The table being painted: the top of its first row's text and the furthest any row's text
    /// reaches (window px)
    static SEEN: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
}

/// The tables in `md`, as the view finds them: it parses with the same parser and options, so a
/// line with a pipe over a `---` (a heading) is no table, and a table in a quote or a list is one
/// (VERIFY-CLEAN4 L-1, L-2). Each as its rows, each row as its cells' source ranges (the
/// content, without pipes or padding; an empty cell is an empty range just inside its pipe).
fn tables(md: &str) -> Vec<Vec<Vec<Range<usize>>>> {
    let Some(root) = md::parse(md) else { return Vec::new() };
    let mut out = Vec::new();
    md::walk(&root, &mut |n| {
        let Md::Table(t) = n else { return };
        let rows = t.children.iter().map(|row| row.children().map_or(&[][..], |c| &c[..]).iter().filter_map(|cell| cell_range(md, cell)).collect()).collect();
        out.push(rows);
    });
    out
}

fn cell_range(md: &str, cell: &Md) -> Option<Range<usize>> {
    let kids = cell.children()?;
    match (kids.first().and_then(Md::position), kids.last().and_then(Md::position)) {
        (Some(a), Some(b)) => Some(a.start.offset..b.end.offset),
        _ => {
            let p = cell.position()?;
            let at = p.start.offset + usize::from(md[p.start.offset..].starts_with('|'));
            Some(at..at)
        }
    }
}

/// `md` (with its math already in the view's forms) with `EDGE` at the end of every table row
/// and the start of each header, every table's delimiter row matched to its header, and each
/// long cell broken into lines (`WRAP` in place of a space)
pub fn mark(md: &str) -> String {
    let md = &repair(md);
    // (where, bytes replaced, what goes there)
    let mut edits: Vec<(usize, usize, &str)> = Vec::new();
    for rows in tables(md) {
        for (r, cells) in rows.iter().enumerate() {
            // The header also starts with one, so the table's top is known when the last header
            // cell wraps
            if let (0, Some(first)) = (r, cells.first()) {
                edits.push((first.start, 0, EDGE));
            }
            for c in cells {
                edits.extend(breaks(&md[c.clone()]).into_iter().map(|b| (c.start + b, 1, WRAP)));
            }
            if let Some(last) = cells.last() {
                edits.push((last.end, 0, EDGE));
            }
        }
    }
    edits.sort_unstable();
    edits.dedup();
    let mut out = String::with_capacity(md.len() + edits.len() * WRAP.len());
    let mut from = 0;
    for (at, n, what) in edits {
        out.push_str(&md[from..at]);
        out.push_str(what);
        from = at + n;
    }
    out.push_str(&md[from..]);
    out
}

/// Where a cell's text breaks into lines (byte offsets of spaces): none when it's short; else at
/// the spaces that keep each line near [`LINE`] characters. Never inside a formula, code or a
/// link, whose spaces aren't the cell's to break
fn breaks(cell: &str) -> Vec<usize> {
    if cell.trim().chars().count() <= LONG {
        return Vec::new();
    }
    // The spaces it may break at
    let mut spaces = Vec::new();
    let (mut math, mut code, mut link) = (false, false, 0usize);
    let mut prev = ' ';
    for (i, ch) in cell.char_indices() {
        match ch {
            '$' if prev != '\\' && !code => math = !math,
            '`' if !math => code = !code,
            '[' if !math && !code => link += 1,
            ')' if !math && !code && link > 0 => link -= 1,
            ' ' if !math && !code && link == 0 => spaces.push(i),
            _ => {}
        }
        prev = ch;
    }
    // Greedy: break before a word that would run the line past LINE
    let mut out = Vec::new();
    let mut line_start = 0;
    let width = |a: usize, b: usize| cell[a..b].chars().count();
    for (k, &sp) in spaces.iter().enumerate() {
        let next = spaces.get(k + 1).copied().unwrap_or(cell.len());
        if width(line_start, sp) > 0 && width(line_start, next) > LINE && width(sp + 1, cell.len()) > 0 {
            out.push(sp);
            line_start = sp + 1;
        }
    }
    out
}

/// `md` with each table's delimiter row given as many cells as its header (VERIFY-CLEAN5 N-8).
/// GFM requires the two to match, and a table where they don't is shown as its pipes, which only
/// looks broken. A header shorter than its delimiter row gets empty cells (the rows' extra cells
/// would be dropped otherwise); a longer one, more `---`.
pub fn repair(md: &str) -> String {
    let lines: Vec<&str> = md.split_inclusive('\n').collect();
    let mut out = String::with_capacity(md.len());
    let mut fence = false;
    for (i, line) in lines.iter().enumerate() {
        let (prefix, body) = split_prefix(line);
        if body.trim_start().starts_with("```") || body.trim_start().starts_with("~~~") {
            fence = !fence;
        }
        let header = i.checked_sub(1).map(|h| split_prefix(lines[h]));
        match header {
            Some((hp, head)) if !fence && hp == prefix && delimiter_row(body) && head.contains('|') && !delimiter_row(head) => {
                let (h, d) = (cells(head), cells(body));
                if h < d && h > 0 {
                    // Pad the header, already written out: put the line back with empty cells
                    let done = out.len() - lines[i - 1].len();
                    out.truncate(done);
                    out.push_str(hp);
                    let row = head.trim_end_matches(['\n', '\r']).trim_end();
                    out.push_str(row);
                    out.push_str(&" |".repeat(d - h + usize::from(!row.ends_with('|'))));
                    out.push_str(&head[head.trim_end_matches(['\n', '\r']).len()..]);
                    out.push_str(line);
                } else if h > d && d > 0 {
                    out.push_str(prefix);
                    let row = body.trim_end_matches(['\n', '\r']).trim_end();
                    out.push_str(row.strip_suffix('|').unwrap_or(row));
                    out.push_str(&"|---".repeat(h - d));
                    out.push('|');
                    out.push_str(&body[body.trim_end_matches(['\n', '\r']).len()..]);
                } else {
                    out.push_str(line);
                }
            }
            _ => out.push_str(line),
        }
    }
    out
}

/// A line's quote markers and indent, and the rest
fn split_prefix(line: &str) -> (&str, &str) {
    let n = line.len() - line.trim_start_matches([' ', '\t', '>']).len();
    line.split_at(n)
}

/// A GFM delimiter row: cells of dashes, with colons for alignment
fn delimiter_row(s: &str) -> bool {
    let t = s.trim();
    t.contains('-') && t.contains(['|', '-']) && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t')) && (t.contains('|') || t.starts_with('-') && t.contains(':'))
}

/// How many cells a pipe row has (pipes escaped or in code don't divide)
fn cells(row: &str) -> usize {
    let t = row.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    let (mut n, mut code, mut prev) = (1, false, ' ');
    for c in t.chars() {
        match c {
            '`' => code = !code,
            '|' if !code && prev != '\\' => n += 1,
            _ => {}
        }
        prev = c;
    }
    n
}

/// The marker: an invisible inline element that notes, as it paints, where its row's text ends
pub struct Edge;

impl MarkdownPlugin for Edge {
    fn name(&self) -> &str {
        "folio-edge"
    }

    fn parse(&self, n: &Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Html(h) = n else { return None };
        // Its text, for a screen reader and a plain copy, is nothing to speak of
        (h.value.trim() == EDGE).then(|| MarkdownNode::new("folio-edge", ()).text(" "))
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
            // The frame's outer right edge (its border inside it), and the cell's padding before it
            let right = f32::from(b.right());
            if end <= right - 13. {
                return;
            }
            // The first row's text starts its padding (7) and the frame's border (1) below the
            // table's top; a little more is only the blank gap above it
            let top = top - 10.;
            let bottom = f32::from(b.top()) - gap;
            if bottom <= top {
                return;
            }
            // Over the frame's right border too, which ends solid only where nothing is cut: the
            // cut table reads as open on that side, its rows and rules running out into the panel
            // (VERIFY-CLEAN4 L-3). The last few points are the panel's colour throughout.
            let bg = crate::theme::sidebar_bg();
            let bounds = Bounds::from_corners(point(px(right - FADE), px(top)), point(px(right), px(bottom)));
            window.paint_quad(fill(bounds, linear_gradient(90., linear_color_stop(crate::theme::alpha(bg, 0.), 0.), linear_color_stop(bg, 0.82))));
        },
    )
    .w_full()
    .h(px(0.))
}

#[cfg(test)]
mod tests {

    /// VERIFY-CLEAN5 N-8: a delimiter row with more or fewer cells than its header is matched to it
    #[test]
    fn a_delimiter_row_is_matched_to_its_header() {
        use super::repair;
        assert_eq!(repair("| A | B |\n|---|---|---|\n| 1 | 2 | 3 |\n"), "| A | B | |\n|---|---|---|\n| 1 | 2 | 3 |\n");
        assert_eq!(repair("| A | B | C |\n|---|---|\n| 1 | 2 | 3 |\n"), "| A | B | C |\n|---|---|---|\n| 1 | 2 | 3 |\n");
        assert_eq!(repair("A | B\n--|--|--\n1 | 2 | 3"), "A | B | |\n--|--|--\n1 | 2 | 3");
        assert_eq!(repair("> | A |\n> |---|---|\n> | 1 | 2 |\n"), "> | A | |\n> |---|---|\n> | 1 | 2 |\n");
        // Each is a table to the parser now
        for md in ["| A | B |\n|---|---|---|\n| 1 | 2 | 3 |\n", "| A | B | C |\n|---|---|\n| 1 | 2 | 3 |\n"] {
            assert_eq!(super::tables(&repair(md)).len(), 1, "{md}");
        }
        // Matched ones, a heading over a rule, and code are left alone
        for md in ["| A | B |\n|---|---|\n", "Use `a | b`\n---\n", "```\n| A |\n|---|---|\n```\n", "a | b\n\n---\n"] {
            assert_eq!(repair(md), md);
        }
    }

    use super::*;

    #[test]
    fn every_row_of_a_table_ends_with_the_marker() {
        let md = "Values:\n\n| A | B |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\nAfter | not a table\n";
        let want = format!("Values:\n\n| {EDGE}A | B{EDGE} |\n|---|---|\n| 1 | 2{EDGE} |\n| 3 | 4{EDGE} |\n\nAfter | not a table\n");
        assert_eq!(mark(md), want);
        // No outer pipes; an escaped pipe at the end stays in the cell; an empty last cell
        assert_eq!(mark("A | B\n--|--\n1 | 2\n"), format!("{EDGE}A | B{EDGE}\n--|--\n1 | 2{EDGE}\n"));
        assert_eq!(mark("| A | B |\n|:-:|--:|\n| 1 | 2 \\|\n"), format!("| {EDGE}A | B{EDGE} |\n|:-:|--:|\n| 1 | 2 \\|{EDGE}\n"));
        assert_eq!(mark("| A | B |\n|---|---|\n| 1 |  |\n"), format!("| {EDGE}A | B{EDGE} |\n|---|---|\n| 1 |{EDGE}  |\n"));
        // Code and displays are left alone
        let code = "```\n| A | B |\n|---|---|\n```\n";
        assert_eq!(mark(code), code);
        // Nothing else changes
        assert_eq!(mark("a | b\nno delimiter\n"), "a | b\nno delimiter\n");
    }

    /// VERIFY-CLEAN4 L-1: a heading with a pipe over `---` is no table (GFM: the delimiter row
    /// has the header's cell count), so nothing in it or after it is marked
    #[test]
    fn a_heading_with_a_pipe_is_no_table() {
        let md = "Use the pattern `a | b` to match either side\n---\n\nA paragraph.\n";
        assert_eq!(mark(md), md);
        assert_eq!(mark("a | b\n---\n"), "a | b\n---\n");
        // One column is a table when its delimiter has one cell
        assert_eq!(mark("| A |\n|---|\n| 1 |\n"), format!("| {EDGE}A{EDGE} |\n|---|\n| 1{EDGE} |\n"));
    }

    /// VERIFY-CLEAN4 L-2: a table in a quote, or in a list, is marked like any other
    #[test]
    fn tables_in_quotes_and_lists_are_tables() {
        let quoted = "> | Q | R |\n> |---|---|\n> | quoted | 2 |\n";
        assert_eq!(mark(quoted), format!("> | {EDGE}Q | R{EDGE} |\n> |---|---|\n> | quoted | 2{EDGE} |\n"));
        let listed = "- Bullet\n\n  | A | B |\n  |---|---|\n  | 1 | 2 |\n";
        assert_eq!(mark(listed), format!("- Bullet\n\n  | {EDGE}A | B{EDGE} |\n  |---|---|\n  | 1 | 2{EDGE} |\n"));
    }

    /// VERIFY-CLEAN5 N-5: a cell of sentences is broken into lines by Folio, short ones never;
    /// formulas, code and links are never broken inside
    #[test]
    fn long_cells_break_into_lines_and_short_ones_never() {
        let md = "| Parameter | Most constraining data combination |\n|---|---|\n| $H_0$ | TT,TE,EE+lowE+lensing |\n";
        assert_eq!(mark(md), format!("| {EDGE}Parameter | Most constraining data combination{EDGE} |\n|---|---|\n| $H_0$ | TT,TE,EE+lowE+lensing{EDGE} |\n"));
        let md = "| Step | What happens |\n|---|---|\n| 1 | The maps are cleaned of systematics with the SRoll algorithm, which fits every detector at once. |\n";
        let out = mark(md);
        let cell = out.lines().nth(2).unwrap().split(" | ").nth(1).unwrap();
        let lines: Vec<&str> = cell.trim_end_matches(&format!("{EDGE} |")).split(WRAP).collect();
        assert_eq!(lines, ["The maps are cleaned of systematics with", "the SRoll algorithm, which fits every", "detector at once."]);
        assert!(lines.iter().all(|l| l.chars().count() <= LINE + 2));
        // Still one table, with its cells, and it copies as the words with spaces
        assert_eq!(tables(&out).len(), 1);
        assert_eq!(md::plain(&out), "Step\tWhat happens\n1\tThe maps are cleaned of systematics with the SRoll algorithm, which fits every detector at once.");
        // No break inside a formula, code or a link
        let cell = "$a + b + c + d + e + f + g + h + i + j + k + l + m$ and `x y z w v u t s r q p o n m l k`";
        for b in super::breaks(cell) {
            assert!(cell[..b].matches('$').count().is_multiple_of(2) && cell[..b].matches('`').count().is_multiple_of(2), "broke at {b}");
        }
    }

    /// What a marked answer copies as: never the marker (VERIFY-CLEAN4 M-2)
    #[test]
    fn a_marked_table_copies_clean() {
        let md = mark("| Term | Value |\n|---|---|\n| $H_0$ | 67.4 |\n");
        assert_eq!(md::plain(&md), "Term\tValue\n$H_0$\t67.4");
    }
}
