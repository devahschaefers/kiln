//! Text selection, copy and pointer hover over a laid-out message.
//!
//! The app runs one selection across the whole window (a drag can start in
//! one message and end in another), so a message is asked for a selection
//! between two points of its own, or between a point and its start or end
//! when the selection runs past it. It answers with the rectangles to
//! highlight and the text to copy, both from Blitz's layout: the same
//! Parley lines the text was painted from.
//!
//! Points are CSS pixels from the top-left of the painted body. A point
//! that misses text (a margin, the gap between paragraphs, past the last
//! line) lands on the nearest text, as in a browser.

use crate::{audit, MailDocument};
use blitz_dom::{BaseDocument, Node, NodeId};
use parley::{Affinity, Cursor, Selection};
use std::collections::HashMap;
use std::rc::Rc;

/// A rectangle in CSS pixels from the top-left of the painted body
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    fn bottom(&self) -> f32 {
        self.y + self.height
    }
}

/// One end of a selection
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    /// Before the first character of the message
    Start,
    /// After the last character of the message
    End,
    /// The text position nearest a point
    At(f32, f32),
}

/// What a double or triple click selects
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Word,
    /// The text between line breaks or block edges
    Paragraph,
}

/// A selection as shown and as copied
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selected {
    /// Highlight rectangles, one or more per selected line
    pub rects: Vec<Rect>,
    /// The selected text: lines of different blocks end in a newline
    pub text: String,
}

/// What lies under the pointer
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hover {
    /// The link's target, as written
    pub link: Option<String>,
    /// Over selectable text
    pub text: bool,
}

/// A run of text laid out as one inline formatting context (a paragraph,
/// a table cell's text) and where its text is drawn from
pub(crate) struct Flow {
    pub(crate) id: NodeId,
    /// The origin Parley's lines are measured from (CSS px)
    x: f32,
    y: f32,
    /// The box its lines occupy (CSS px)
    bounds: Rect,
    /// Text length in bytes
    len: usize,
    /// For the text of an inline block (a button): the flow whose line it
    /// sits in, and the byte offset of its place there
    parent: Option<(usize, usize)>,
}

/// The visible flows with text, in document order, built once per document
#[derive(Default)]
pub(crate) struct Flows {
    list: Vec<Flow>,
    index: HashMap<NodeId, usize>,
}

impl Flow {
    /// The rectangles that cover a byte range of its text
    pub(crate) fn cover(&self, text: &blitz_dom::node::TextLayout, start: usize, end: usize, mut each: impl FnMut(Rect)) {
        let scale = text.layout.scale().max(f32::EPSILON);
        // Inline blocks (buttons, images) aren't highlighted whole: the
        // text inside one is a flow of its own and lights up by itself
        for segment in text_segments(text, start, end) {
            let selection = Selection::new(
                Cursor::from_byte_index(&text.layout, segment.start, Affinity::Downstream),
                Cursor::from_byte_index(&text.layout, segment.end, Affinity::Downstream),
            );
            selection.geometry_with(&text.layout, |bb, _| {
                each(Rect {
                    x: self.x + bb.x0 as f32 / scale,
                    y: self.y + bb.y0 as f32 / scale,
                    width: (bb.x1 - bb.x0) as f32 / scale,
                    height: (bb.y1 - bb.y0) as f32 / scale,
                })
            });
        }
    }
}

impl Flows {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Flow> {
        self.list.iter()
    }

    fn top_level(&self) -> impl DoubleEndedIterator<Item = (usize, &Flow)> {
        self.list.iter().enumerate().filter(|(_, f)| f.parent.is_none())
    }
}

/// A text position: a flow (by index) and a byte offset in it
type Caret = (usize, usize);

impl MailDocument {
    pub(crate) fn flows(&self) -> Rc<Flows> {
        if let Some(flows) = &*self.flows.borrow() {
            return flows.clone();
        }
        let flows = Rc::new(build_flows(&self.doc));
        *self.flows.borrow_mut() = Some(flows.clone());
        flows
    }

    /// Every laid-out line of visible text, for telling text from blank space
    pub fn text_lines(&self) -> Vec<Rect> {
        let doc: &BaseDocument = &self.doc;
        let mut out = Vec::new();
        for flow in &self.flows().list {
            let Some(text) = doc.get_node(flow.id).and_then(text_layout) else { continue };
            let scale = text.layout.scale().max(f32::EPSILON);
            for line in text.layout.lines() {
                let m = line.metrics();
                if m.advance <= 0.0 {
                    continue;
                }
                out.push(Rect {
                    x: flow.x + m.offset / scale,
                    y: flow.y + m.block_min_coord / scale,
                    width: m.advance / scale,
                    height: (m.block_max_coord - m.block_min_coord) / scale,
                });
            }
        }
        out
    }

    /// Select from one edge to another (in either order)
    pub fn select(&mut self, from: Edge, to: Edge) -> Selected {
        let flows = self.flows();
        let (Some(anchor), Some(focus)) = (self.caret(&flows, from), self.caret(&flows, to)) else {
            return Selected::default();
        };
        self.selected(&flows, ranges(&flows, anchor, focus))
    }

    /// Select the word or paragraph at a point
    pub fn select_unit(&mut self, x: f32, y: f32, unit: Unit) -> Selected {
        let flows = self.flows();
        let doc: &BaseDocument = &self.doc;
        let Some(i) = flow_at(doc, &flows, x, y) else { return Selected::default() };
        let flow = &flows.list[i];
        let Some(node) = doc.get_node(flow.id) else { return Selected::default() };
        let Some(text) = text_layout(node) else { return Selected::default() };
        let (lx, ly) = (x - flow.x, y - flow.y);
        let range = match unit {
            Unit::Word => {
                let scale = text.layout.scale();
                Selection::word_from_point(&text.layout, lx * scale, ly * scale).text_range()
            }
            Unit::Paragraph => {
                let at = node.text_offset_at_point(lx, ly + text.block_offset).unwrap_or(0);
                let start = text.text[..at].rfind('\n').map_or(0, |i| i + 1);
                let end = text.text[at..].find('\n').map_or(text.text.len(), |i| at + i);
                start..end
            }
        };
        if range.is_empty() {
            return Selected::default();
        }
        self.selected(&flows, ranges(&flows, (i, range.start), (i, range.end)))
    }

    /// The link and text under a point
    pub fn hover(&self, x: f32, y: f32) -> Hover {
        let doc: &BaseDocument = &self.doc;
        Hover { link: self.link_at(x, y), text: flow_at(doc, &self.flows(), x, y).is_some() }
    }

    /// The text position an edge stands for
    fn caret(&self, flows: &Flows, edge: Edge) -> Option<Caret> {
        match edge {
            Edge::Start => flows.top_level().next().map(|(i, _)| (i, 0)),
            Edge::End => flows.top_level().next_back().map(|(i, f)| (i, f.len)),
            Edge::At(x, y) => caret_at(&self.doc, flows, x, y),
        }
    }

    fn selected(&self, flows: &Flows, ranges: Vec<(usize, usize, usize)>) -> Selected {
        let doc: &BaseDocument = &self.doc;
        let mut out = Selected::default();
        let mut pieces: Vec<Piece> = Vec::new();
        for (flow, start, end) in ranges {
            let f = &flows.list[flow];
            let Some(text) = doc.get_node(f.id).and_then(text_layout) else { continue };
            if start >= end || end > text.text.len() {
                continue;
            }
            let mut row: Option<Rect> = None;
            f.cover(text, start, end, |rect| {
                row.get_or_insert(rect);
                out.rects.push(rect);
            });
            pieces.push(Piece { flow, start, end, row });
        }

        // Blocks one after another go on lines of their own, boxes side by
        // side (table cells) are split by a tab, and the text of an inline
        // block goes where it sits in its line
        let mut used = vec![false; pieces.len()];
        let mut last_row: Option<Rect> = None;
        for i in 0..pieces.len() {
            if used[i] {
                continue;
            }
            if let (Some(prev), Some(first)) = (last_row, pieces[i].row) {
                let same_row = first.y < prev.bottom() && prev.y < first.bottom();
                out.text.push(if same_row { '\t' } else { '\n' });
            }
            last_row = pieces[i].row.or(last_row);
            write_piece(doc, flows, &pieces, i, &mut used, &mut out.text);
        }
        out
    }
}

/// The selected byte ranges `(flow, start, end)` between two carets: the
/// flows between them in document order, and the inline blocks inside
/// what's selected. A caret inside an inline block counts as at its place
/// in the surrounding line, unless both are in the same flow.
fn ranges(flows: &Flows, a: Caret, b: Caret) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    if a.0 == b.0 {
        out.push((a.0, a.1.min(b.1), a.1.max(b.1)));
    } else {
        top_level_ranges(flows, a, b, &mut out);
    }
    // The text of inline blocks inside a selected range
    let mut k = 0;
    while k < out.len() {
        let (i, start, end) = out[k];
        for (j, f) in flows.list.iter().enumerate() {
            if f.parent.is_some_and(|(p, at)| p == i && (start..end).contains(&at)) {
                out.push((j, 0, f.len));
            }
        }
        k += 1;
    }
    out
}

fn top_level_ranges(flows: &Flows, a: Caret, b: Caret, out: &mut Vec<(usize, usize, usize)>) {
    let lift = |(mut i, mut off): Caret, end_side: bool| {
        while let Some((parent, at)) = flows.list[i].parent {
            off = if end_side { at + '\u{fffc}'.len_utf8() } else { at };
            i = parent;
        }
        (i, off)
    };
    let (first, last) = if lift(a, false) <= lift(b, false) { (a, b) } else { (b, a) };
    let (first, last) = (lift(first, false), lift(last, true));
    for (i, f) in flows.top_level().filter(|(i, _)| (first.0..=last.0).contains(i)) {
        let start = if i == first.0 { first.1 } else { 0 };
        let end = if i == last.0 { last.1 } else { f.len };
        out.push((i, start, end));
    }
}

/// One flow's selected byte range
struct Piece {
    flow: usize,
    start: usize,
    end: usize,
    /// Its first highlighted line
    row: Option<Rect>,
}

/// A piece's text, with the text of each inline block it holds in its place
fn write_piece(doc: &BaseDocument, flows: &Flows, pieces: &[Piece], i: usize, used: &mut [bool], out: &mut String) {
    used[i] = true;
    let piece = &pieces[i];
    let Some(text) = doc.get_node(flows.list[piece.flow].id).and_then(text_layout) else { return };
    for (offset, c) in text.text[piece.start..piece.end].char_indices() {
        let at = piece.start + offset;
        if !text.is_inline_box_char(at) {
            out.push(c);
            continue;
        }
        let mut first = true;
        for j in 0..pieces.len() {
            if !used[j] && flows.list[pieces[j].flow].parent == Some((piece.flow, at)) {
                if !first {
                    out.push('\n');
                }
                first = false;
                write_piece(doc, flows, pieces, j, used, out);
            }
        }
    }
}

pub(crate) fn text_layout(node: &Node) -> Option<&blitz_dom::node::TextLayout> {
    node.element_data()?.inline_layout_data.as_deref()
}

/// The pieces of `start..end` between inline boxes
fn text_segments(text: &blitz_dom::node::TextLayout, start: usize, end: usize) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut from = start;
    for (i, c) in text.text[start..end].char_indices() {
        let at = start + i;
        if text.is_inline_box_char(at) {
            if from < at {
                out.push(from..at);
            }
            from = at + c.len_utf8();
        }
    }
    if from < end {
        out.push(from..end);
    }
    out
}

/// Whether a flow holds any characters to select (not just spaces and the
/// stand-ins for images and other inline boxes)
fn has_text(text: &blitz_dom::node::TextLayout) -> bool {
    text.text.char_indices().any(|(i, c)| !c.is_whitespace() && !text.is_inline_box_char(i))
}

/// Where a flow's Parley coordinates start: its content box, plus the
/// sub-pixel offset and line offset paint uses
fn text_origin(node: &Node) -> (f32, f32) {
    let abs = node.absolute_position(0.0, 0.0);
    let l = node.final_layout();
    let (sx, sy, block) = text_layout(node).map_or((0.0, 0.0, 0.0), |t| (t.content_box_subpixel_offset.x, t.content_box_subpixel_offset.y, t.block_offset));
    (abs.x + l.border.left + l.padding.left + sx, abs.y + l.border.top + l.padding.top + sy + block)
}

fn build_flows(doc: &BaseDocument) -> Flows {
    let mut flows = Flows::default();
    let mut stack = vec![doc.root_node().id];
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get_node(id) else { continue };
        if let Some(el) = node.element_data() {
            if matches!(&*el.name.local, "head" | "style" | "script" | "title" | "template") {
                continue;
            }
        }
        {
            let layout_children = node.layout_children.borrow();
            let children = layout_children.as_deref().unwrap_or(&node.children);
            stack.extend(children.iter().rev().copied());
        }
        if !node.flags.is_inline_root() {
            continue;
        }
        let Some(text) = text_layout(node) else { continue };
        if !has_text(text) || !visible(doc, node) {
            continue;
        }
        let (x, y) = text_origin(node);
        let scale = text.layout.scale().max(f32::EPSILON);
        let (mut top, mut bottom, mut left, mut right) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for line in text.layout.lines() {
            let m = line.metrics();
            top = top.min(m.block_min_coord);
            bottom = bottom.max(m.block_max_coord);
            left = left.min(m.offset);
            right = right.max(m.offset + m.advance);
        }
        if top > bottom {
            continue;
        }
        let content_width = node.final_layout().content_box_width();
        let bounds = Rect {
            x: x + (left / scale).min(0.0),
            y: y + top / scale,
            width: (right / scale).max(content_width),
            height: (bottom - top) / scale,
        };
        let parent = enclosing_flow(doc, &flows, node);
        flows.index.insert(id, flows.list.len());
        flows.list.push(Flow { id, x, y, bounds, len: text.text.len(), parent });
    }
    flows
}

/// For a flow inside an inline block: the flow of the line that block sits
/// in, and where in that line's text
fn enclosing_flow(doc: &BaseDocument, flows: &Flows, node: &Node) -> Option<(usize, usize)> {
    let mut chain = vec![node.id];
    let mut at = node.layout_parent.get().or(node.parent);
    while let Some(id) = at {
        let n = doc.get_node(id)?;
        if n.flags.is_inline_root() {
            let i = *flows.index.get(&id)?;
            let text = text_layout(n)?;
            let place = text.layout.inline_boxes().find(|b| chain.contains(&NodeId::from_u64(b.id)))?;
            return Some((i, place.index));
        }
        chain.push(id);
        at = n.layout_parent.get().or(n.parent);
    }
    None
}

/// Shown: not hidden, transparent, or clipped to nothing
fn visible(doc: &BaseDocument, node: &Node) -> bool {
    let mut styled = Some(node);
    while let Some(n) = styled {
        if n.primary_styles().is_some() {
            return audit::box_shown(doc, n);
        }
        styled = n.parent.and_then(|p| doc.get_node(p));
    }
    false
}

/// The flow under a point, if the point is on one with visible text (not
/// the empty line an image or a dropped pixel sits on)
fn flow_at(doc: &BaseDocument, flows: &Flows, x: f32, y: f32) -> Option<usize> {
    let hit = doc.hit(x, y)?;
    let root = doc.get_node(hit.node_id)?.inline_root_ancestor()?;
    flows.index.get(&root.id).copied()
}

/// The text position nearest a point: in the text under it, else on the
/// line level with it, else at the end of the text above it
fn caret_at(doc: &BaseDocument, flows: &Flows, x: f32, y: f32) -> Option<Caret> {
    let offset_in = |i: usize, x: f32| {
        let flow = &flows.list[i];
        let node = doc.get_node(flow.id)?;
        let block = text_layout(node).map_or(0.0, |t| t.block_offset);
        node.text_offset_at_point(x - flow.x, y - flow.y + block).map(|at| (i, at))
    };
    if let Some(at) = flow_at(doc, flows, x, y).and_then(|i| offset_in(i, x)) {
        return Some(at);
    }
    let level = flows
        .list
        .iter()
        .enumerate()
        .filter(|(_, f)| y >= f.bounds.y && y < f.bounds.bottom())
        .min_by(|(_, a), (_, b)| distance_x(&a.bounds, x).total_cmp(&distance_x(&b.bounds, x)));
    if let Some((i, flow)) = level {
        if let Some(at) = offset_in(i, x.clamp(flow.bounds.x, flow.bounds.x + flow.bounds.width)) {
            return Some(at);
        }
    }
    let above = flows
        .list
        .iter()
        .enumerate()
        .filter(|(_, f)| f.bounds.bottom() <= y)
        .max_by(|(_, a), (_, b)| a.bounds.bottom().total_cmp(&b.bounds.bottom()));
    match above {
        Some((i, flow)) => Some((i, flow.len)),
        None => flows.top_level().next().map(|(i, _)| (i, 0)),
    }
}

fn distance_x(r: &Rect, x: f32) -> f32 {
    if x < r.x {
        r.x - x
    } else if x > r.x + r.width {
        x - r.x - r.width
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use crate::{Appearance, MailDocument, RenderOptions};

    use super::*;

    fn doc(html: &str) -> MailDocument {
        let opts = RenderOptions { width: 400.0, scale: 2.0, fetch: None, parts: None, appearance: Appearance::Original };
        MailDocument::new(html, &opts).unwrap()
    }

    const TWO_PARAGRAPHS: &str = "<body style='margin:0;font:16px/20px sans-serif'><p style='margin:0'>alpha beta gamma</p><p style='margin:10px 0 0'>delta epsilon</p></body>";

    #[test]
    fn selects_across_paragraphs_with_a_newline() {
        let mut d = doc(TWO_PARAGRAPHS);
        let all = d.select(Edge::Start, Edge::End);
        assert_eq!(all.text, "alpha beta gamma\ndelta epsilon");
        assert_eq!(all.rects.len(), 2);
        assert!(all.rects[0].y < 5.0 && all.rects[1].y >= 28.0, "{:?}", all.rects);

        // From inside the first word to the middle of the second line, either way round
        let part = d.select(Edge::At(30.0, 10.0), Edge::At(5.0, 40.0));
        assert!(part.text.starts_with("ha beta gamma\n") || part.text.starts_with("a beta gamma\n"), "{:?}", part.text);
        assert_eq!(d.select(Edge::At(5.0, 40.0), Edge::At(30.0, 10.0)).text, part.text);
    }

    #[test]
    fn points_off_the_text_land_on_the_nearest_text() {
        let mut d = doc(TWO_PARAGRAPHS);
        // In the gap between the paragraphs: the end of the first
        let gap = d.select(Edge::Start, Edge::At(5.0, 25.0));
        assert_eq!(gap.text, "alpha beta gamma");
        // Past the right edge of the first line: its end
        assert_eq!(d.select(Edge::Start, Edge::At(390.0, 10.0)).text, "alpha beta gamma");
        // Below everything: the end of the message
        assert_eq!(d.select(Edge::At(1.0, 1.0), Edge::At(5.0, 500.0)).text, "alpha beta gamma\ndelta epsilon");
    }

    #[test]
    fn double_and_triple_click_units() {
        let mut d = doc("<body style='margin:0;font:16px/20px sans-serif'><div>one two<br>three four</div></body>");
        let word = d.select_unit(45.0, 10.0, Unit::Word);
        assert_eq!(word.text.trim(), "two");
        assert_eq!(d.select_unit(45.0, 30.0, Unit::Paragraph).text, "three four");
    }

    #[test]
    fn table_cells_side_by_side_copy_with_a_tab() {
        let mut d = doc("<body style='margin:0;font:16px/20px sans-serif'><table><tr><td>left</td><td>right</td></tr></table></body>");
        assert_eq!(d.select(Edge::Start, Edge::End).text, "left\tright");
    }

    #[test]
    fn hover_finds_links_and_text() {
        let d = doc("<body style='margin:0;font:16px/20px sans-serif'><p style='margin:0'><a href='https://x.example/'>link</a> text</p><div style='height:50px'></div></body>");
        let over_link = d.hover(5.0, 10.0);
        assert_eq!(over_link.link.as_deref(), Some("https://x.example/"));
        assert!(over_link.text);
        let blank = d.hover(5.0, 45.0);
        assert_eq!(blank, Hover::default());
        // The line an image alone sits on is no text
        let d = doc("<body style='margin:0'><p style='margin:0'><img width=40 height=40></p></body>");
        assert!(!d.hover(60.0, 20.0).text);
    }

    /// The rectangles sit where Blitz itself paints a selection, through
    /// padding, borders, centring and a block offset
    #[test]
    fn rects_match_blitz_painted_selection() {
        let html = "<body style='margin:0;font:16px/30px sans-serif;background:#fff'><table align=center style='border:3px solid #000' cellpadding=17><tr><td>alpha beta<br>gamma</td></tr></table><div style='padding:9px 0 0 23px'>delta</div></body>";
        let mut d = doc(html);
        let mine = d.select(Edge::Start, Edge::End);
        assert_eq!(mine.text, "alpha beta\ngamma\ndelta");
        // Blitz paints the same selection in its highlight colour
        let flows = d.flows();
        let (first, last) = (flows.list.first().unwrap(), flows.list.last().unwrap());
        let base: &mut BaseDocument = &mut d.doc;
        base.set_text_selection(first.id, 0, last.id, last.len);
        let picture = d.paint().unwrap().picture;
        let (w, h, pixels) = (picture.width as usize, picture.height as usize, picture.whole().unwrap());
        let highlighted = |x: usize, y: usize| pixels[(y * w + x) * 4..][..3] == [180, 213, 255];
        let mut painted_box: Option<(usize, usize, usize, usize)> = None;
        for y in 0..h {
            for x in 0..w {
                if highlighted(x, y) {
                    let b = painted_box.get_or_insert((x, y, x, y));
                    *b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
                }
            }
        }
        let (x0, y0, x1, y1) = painted_box.expect("Blitz painted a selection");
        let scale = 2.0;
        let left = mine.rects.iter().map(|r| r.x).fold(f32::MAX, f32::min) * scale;
        let top = mine.rects.iter().map(|r| r.y).fold(f32::MAX, f32::min) * scale;
        let right = mine.rects.iter().map(|r| r.x + r.width).fold(f32::MIN, f32::max) * scale;
        let bottom = mine.rects.iter().map(|r| r.bottom()).fold(f32::MIN, f32::max) * scale;
        let close = |a: f32, b: usize| (a - b as f32).abs() <= 2.0;
        assert!(close(left, x0) && close(top, y0) && close(right, x1 + 1) && close(bottom, y1 + 1), "mine {left},{top}..{right},{bottom}; painted {x0},{y0}..{x1},{y1}");
    }

    #[test]
    fn inline_block_buttons_highlight_their_text_only() {
        let mut d = doc("<body style='margin:0;font:16px/20px sans-serif'><p style='margin:0'>go <a href='#' style='display:inline-block;padding:20px 60px;background:red'>button</a> now</p></body>");
        let all = d.select(Edge::Start, Edge::End);
        assert_eq!(all.text.split_whitespace().collect::<Vec<_>>(), ["go", "button", "now"]);
        // No rectangle as wide as the button's box (60px padding each side)
        assert!(all.rects.iter().all(|r| r.width < 100.0), "{:?}", all.rects);
    }

    #[test]
    fn hidden_text_is_not_selected() {
        let mut d = doc("<body style='margin:0;font:16px/20px sans-serif'><div style='display:none'>preheader</div><div style='max-height:0;overflow:hidden'>hidden</div><p>shown</p></body>");
        assert_eq!(d.select(Edge::Start, Edge::End).text, "shown");
        assert_eq!(d.text_lines().len(), 1);
    }
}
