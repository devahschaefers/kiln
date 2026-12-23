//! The message laid out: each source line shaped at its own size and stacked,
//! and the way between places in the text and points on screen.
//!
//! A line is shaped again only when something about it changed (what it shows,
//! its look, the width), so typing in a long message shapes one line.

use super::parse::{self, Container, Doc, Kind, Line, Style};
use super::shown::Shown;
use crate::theme::*;
use gpui_kit::*;
use std::ops::Range;
use std::rc::Rc;

/// What the text around the editor sets: everything is drawn in proportion to it
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub font: Font,
    pub size: Pixels,
    pub line_height: Pixels,
    pub color: Hsla,
}

/// Indents and gaps, in `Look::size` ems (14.5 px at the usual zoom)
const QUOTE_INDENT: f32 = 1.0;
const LIST_INDENT: f32 = 1.55;
/// Between a bullet or number and its text
const MARKER_GAP: f32 = 0.5;
pub const CODE_PAD: f32 = 0.7;
/// Above a heading that isn't the first line
const HEADING_GAP: f32 = 0.45;

/// Heading sizes as a mail reader shows what's sent (`# ` goes out as an h2)
fn heading_size(level: u8) -> f32 {
    match level {
        1 => 1.5,
        2 => 1.25,
        3 => 1.1,
        _ => 1.0,
    }
}

/// Everything a line's drawing depends on but the look and the width
#[derive(Debug, Clone, PartialEq)]
struct Key {
    shown: Shown,
    look: LineLook,
    quotes: usize,
    depth: usize,
    /// The bullet or number, or the raw markers when the caret is in them
    prefix: Option<Prefix>,
    /// The first line of the text has no gap above it
    first: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineLook {
    Text,
    Heading(u8),
    Code,
    Fence,
    Rule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Prefix {
    Bullet(&'static str),
    Number(String),
    Raw(String),
}

/// One row of a wrapped line: where in the drawn text it starts and ends
#[derive(Debug, Clone, Copy)]
struct Row {
    start: usize,
    end: usize,
    /// How far along the unwrapped line it starts
    x: Pixels,
}

pub struct Shaped {
    key: Key,
    pub text: Option<WrappedLine>,
    rows: Vec<Row>,
    pub row_height: Pixels,
    /// Left edge of the text
    pub x: Pixels,
    pub gap_above: Pixels,
    pub prefix: Option<ShapedLine>,
    pub prefix_x: Pixels,
    pub height: Pixels,
}

impl Shaped {
    pub fn look(&self) -> LineLook {
        self.key.look
    }

    pub fn quotes(&self) -> usize {
        self.key.quotes
    }

    /// The rule itself is drawn, not its dashes
    pub fn draws_rule(&self) -> bool {
        self.key.look == LineLook::Rule && self.key.shown.text.is_empty()
    }

    fn x_of(&self, drawn: usize) -> Pixels {
        self.text.as_ref().map_or(px(0.), |t| t.unwrapped_layout.x_for_index(drawn))
    }

    /// The row a drawn offset is on. Where a line wraps, a place is both the
    /// end of a row and the start of the next: `upper` picks the end.
    fn row_of(&self, drawn: usize, upper: bool) -> usize {
        let after = self.rows.partition_point(|r| if upper { r.start < drawn } else { r.start <= drawn });
        after.saturating_sub(1)
    }

    /// The runs of a style, as drawn offsets
    pub fn runs_of(&self, style: Style) -> impl Iterator<Item = Range<usize>> + '_ {
        let mut at = 0;
        self.key.shown.runs.iter().filter_map(move |(len, s)| {
            at += len;
            (s & style != 0).then(|| at - len..at)
        })
    }

    /// The rectangles a drawn range covers, one per row, from the line's top left
    pub fn rects(&self, drawn: Range<usize>) -> Vec<Bounds<Pixels>> {
        let mut out = Vec::new();
        for (i, r) in self.rows.iter().enumerate() {
            let (from, to) = (drawn.start.max(r.start), drawn.end.min(r.end));
            if from < to {
                let (a, b) = (self.x_of(from) - r.x, self.x_of(to) - r.x);
                out.push(Bounds::new(
                    point(self.x + a.min(b), self.gap_above + self.row_height * i as f32),
                    size((b - a).abs(), self.row_height),
                ));
            }
        }
        out
    }
}

pub struct Placed {
    pub shaped: Rc<Shaped>,
    pub y: Pixels,
}

/// A place in the text; at a wrap, `upper` is the end of the row above
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Place {
    pub at: usize,
    pub upper: bool,
}

#[derive(Default)]
pub struct Layout {
    pub lines: Vec<Placed>,
    pub height: Pixels,
    pub width: Pixels,
    look: Option<Look>,
    /// Lines shaped by the last `update`, for tests
    pub shaped: usize,
}

impl Layout {
    /// Lay `md` out. `caret` is where markers show; `None` shows none.
    pub fn update(&mut self, md: &str, doc: &Doc, caret: Option<usize>, look: &Look, width: Pixels, window: &Window) {
        let old = if self.is_for(look, width) { std::mem::take(&mut self.lines) } else { Vec::new() };
        self.look = Some(look.clone());
        self.width = width;
        self.shaped = 0;
        let mut y = px(0.);
        let mut lines = Vec::with_capacity(doc.lines.len());
        for (i, line) in doc.lines.iter().enumerate() {
            let key = Key::new(md, doc, line, caret, i == 0);
            // The line that was here, counted from the top or from the end
            let from_end = (i + old.len()).checked_sub(doc.lines.len());
            let same = [Some(i), from_end]
                .into_iter()
                .flatten()
                .filter_map(|j| old.get(j))
                .find(|p: &&Placed| p.shaped.key == key)
                .map(|p| p.shaped.clone());
            let shaped = same.unwrap_or_else(|| {
                self.shaped += 1;
                Rc::new(shape(key, look, width, window))
            });
            let height = shaped.height;
            lines.push(Placed { shaped, y });
            y += height;
        }
        self.lines = lines;
        self.height = y;
    }

    /// Is this layout for that look and width?
    pub fn is_for(&self, look: &Look, width: Pixels) -> bool {
        self.look.as_ref() == Some(look) && self.width == width
    }

    /// The line at a height, the nearest one when it's above or below them all
    fn line_at_y(&self, y: Pixels) -> usize {
        self.lines.partition_point(|l| l.y <= y).saturating_sub(1)
    }

    /// The lines within a stretch of the text's height
    pub fn visible(&self, from: Pixels, to: Pixels) -> Range<usize> {
        self.line_at_y(from)..self.lines.partition_point(|l| l.y < to)
    }

    /// Where the caret is drawn for a place: its left edge, top and height
    pub fn caret(&self, doc: &Doc, place: Place) -> Bounds<Pixels> {
        let ix = doc.line_at(place.at);
        let (Some(placed), Some(line)) = (self.lines.get(ix), doc.lines.get(ix)) else {
            return Bounds::default();
        };
        let s = &placed.shaped;
        let top = placed.y + s.gap_above;
        if place.at < line.content {
            let x = s.prefix.as_ref().map_or(px(0.), |p| p.x_for_index(place.at - line.range.start));
            return Bounds::new(point(s.prefix_x + x, top), size(px(0.), s.row_height));
        }
        let drawn = s.key.shown.to_drawn(place.at - line.content);
        let row = s.row_of(drawn, place.upper);
        let x = s.x + s.x_of(drawn) - s.rows[row].x;
        Bounds::new(point(x, top + s.row_height * row as f32), size(px(0.), s.row_height))
    }

    /// The place in the text nearest a point
    pub fn place_at(&self, md: &str, doc: &Doc, at: Point<Pixels>) -> Place {
        let ix = self.line_at_y(at.y);
        let (Some(placed), Some(line)) = (self.lines.get(ix), doc.lines.get(ix)) else {
            return Place::default();
        };
        let s = &placed.shaped;
        let row = ((at.y - placed.y - s.gap_above) / s.row_height).floor().max(0.) as usize;
        let row = row.min(s.rows.len() - 1);
        let r = s.rows[row];
        let drawn = s.text.as_ref().map_or(0, |t| t.unwrapped_layout.closest_index_for_x((at.x - s.x).max(px(0.)) + r.x));
        let drawn = drawn.clamp(r.start, r.end);
        let source = super::edit::settle(md, line.content + s.key.shown.to_source(drawn));
        Place { at: source.max(line.content), upper: row + 1 < s.rows.len() && drawn == r.end }
    }

    /// The start or end of the row a place is on
    pub fn row_edge(&self, doc: &Doc, place: Place, end: bool) -> Place {
        let ix = doc.line_at(place.at);
        let (Some(placed), Some(line)) = (self.lines.get(ix), doc.lines.get(ix)) else { return place };
        let s = &placed.shaped;
        if place.at < line.content && !end {
            return Place { at: line.range.start, upper: false };
        }
        // (From in the marker, the end is its row's too)
        let row = s.row_of(s.key.shown.to_drawn(place.at.saturating_sub(line.content)), place.upper);
        match (end, row) {
            (true, _) if row + 1 == s.rows.len() => Place { at: line.range.end, upper: false },
            (true, _) => Place { at: line.content + s.key.shown.to_source(s.rows[row].end), upper: true },
            // The start of the text; from there, the start of the line, before its marker
            (false, 0) if place.at == line.content => Place { at: line.range.start, upper: false },
            (false, 0) => Place { at: line.content, upper: false },
            (false, _) => Place { at: line.content + s.key.shown.to_source(s.rows[row].start), upper: false },
        }
    }

    /// The rectangles a stretch of the source covers on lines `visible`,
    /// from the text's top left. Line breaks in it are a sliver wide.
    pub fn rects(&self, doc: &Doc, range: &Range<usize>, visible: Range<usize>) -> Vec<Bounds<Pixels>> {
        let mut out = Vec::new();
        for ix in visible {
            let (Some(placed), Some(line)) = (self.lines.get(ix), doc.lines.get(ix)) else { break };
            if range.start > line.range.end || range.end <= line.range.start {
                continue;
            }
            let s = &placed.shaped;
            let drawn = |at: usize| s.key.shown.to_drawn(at.saturating_sub(line.content));
            let mut rects = s.rects(drawn(range.start)..drawn(range.end.min(line.range.end)));
            if range.end > line.range.end {
                let last = s.rows.len() - 1;
                let sliver = px(5.);
                match rects.last_mut() {
                    Some(r) => r.size.width += sliver,
                    None => rects.push(Bounds::new(
                        point(s.x + s.x_of(s.key.shown.text.len()) - s.rows[last].x, s.gap_above + s.row_height * last as f32),
                        size(sliver, s.row_height),
                    )),
                }
            }
            out.extend(rects.into_iter().map(|r| r + point(px(0.), placed.y)));
        }
        out
    }
}

impl Key {
    fn new(md: &str, doc: &Doc, line: &Line, caret: Option<usize>, first: bool) -> Key {
        let look = match line.kind {
            Kind::Text => LineLook::Text,
            Kind::Heading(n) => LineLook::Heading(n),
            Kind::Code { .. } => LineLook::Code,
            Kind::Fence { .. } => LineLook::Fence,
            Kind::Rule => LineLook::Rule,
        };
        let in_prefix = caret.is_some_and(|c| line.range.start <= c && c < line.content);
        let prefix = if in_prefix {
            Some(Prefix::Raw(md[line.range.start..line.content].replace('\t', " ")))
        } else {
            line.item.map(|i| {
                let depth = line.containers.iter().filter(|c| matches!(c, Container::Item(_))).count();
                match doc.items[i].number {
                    Some(n) => Prefix::Number(format!("{n}.")),
                    None => Prefix::Bullet(["•", "◦", "▪"][(depth - 1).min(2)]),
                }
            })
        };
        Key {
            shown: Shown::new(md, doc, line, caret),
            look,
            quotes: line.quotes(),
            depth: line.depth(),
            prefix,
            first,
        }
    }
}

fn shape(key: Key, look: &Look, width: Pixels, window: &Window) -> Shaped {
    let em = look.size;
    let (font_size, row_height) = match key.look {
        LineLook::Heading(n) => {
            let k = heading_size(n);
            (em * k, look.line_height * (1. + (k - 1.) * 0.8))
        }
        LineLook::Code => (em * 0.9, look.line_height * 0.9),
        // The block's own top and bottom padding when hidden
        LineLook::Fence => (em * 0.8, look.line_height * 0.7),
        _ => (em, look.line_height),
    };
    let code = matches!(key.look, LineLook::Code | LineLook::Fence);
    let heading = matches!(key.look, LineLook::Heading(_));
    let base = if heading {
        c(INK).into()
    } else if key.quotes > 0 {
        c(MUTED).into()
    } else {
        look.color
    };
    let run = |len: usize, style: Style| {
        let marker = style & parse::MARKER != 0;
        let link = style & parse::LINK != 0;
        let mut font = look.font.clone();
        if code || style & parse::CODE != 0 {
            font.family = MONO.into();
        }
        if heading || style & parse::BOLD != 0 {
            font.weight = if heading { FontWeight::SEMIBOLD } else { FontWeight::BOLD };
        }
        if style & parse::ITALIC != 0 {
            font.style = FontStyle::Italic;
        }
        let color: Hsla = match () {
            _ if marker || style & parse::FAINT != 0 => c(LABEL).into(),
            _ if link => c(ACCENT).into(),
            _ if style & parse::CODE != 0 => c(STRONG).into(),
            _ => base,
        };
        let underlined = link || style & parse::UNDERLINE != 0;
        TextRun {
            len,
            font,
            color,
            background_color: None,
            underline: underlined.then(|| UnderlineStyle { thickness: px(1.), color: Some(color.opacity(0.7)), wavy: false }),
            strikethrough: (style & parse::STRIKE != 0).then(|| StrikethroughStyle { thickness: px(1.), color: Some(color) }),
        }
    };

    let system = window.text_system();
    let mut x = em * (key.quotes as f32 * QUOTE_INDENT + key.depth as f32 * LIST_INDENT);
    let mut prefix_x = px(0.);
    let prefix = key.prefix.as_ref().map(|p| {
        let (text, gap): (SharedString, _) = match p {
            Prefix::Bullet(s) => ((*s).into(), em * MARKER_GAP),
            Prefix::Number(s) => (s.clone().into(), em * MARKER_GAP),
            Prefix::Raw(s) => (s.clone().into(), px(0.)),
        };
        let size = if heading { em } else { font_size };
        let draw = |text: SharedString| {
            let mut style = run(text.len(), 0);
            style.color = c(if matches!(p, Prefix::Raw(_)) { LABEL } else { QUIET }).into();
            system.shape_line(text, size, &[style], None)
        };
        let shaped = draw(text);
        // Right against the text; wide ones push it along
        let mut room = shaped.width();
        let mut inset = px(0.);
        if matches!(p, Prefix::Bullet(_)) {
            // Under the digit of a number, so lists above each other line up
            let number = draw("1.".into());
            room = number.width();
            inset = (number.x_for_index(1) - shaped.width()) / 2.;
        }
        prefix_x = ((x - gap - room).max(px(0.)) + inset).max(px(0.));
        x = x.max(room + gap);
        shaped
    });
    let pad = if code { em * CODE_PAD } else { px(0.) };
    x += pad;

    let gap_above = if heading && !key.first { em * HEADING_GAP } else { px(0.) };
    let mut rows = vec![Row { start: 0, end: key.shown.text.len(), x: px(0.) }];
    let mut text = None;
    if !key.shown.text.is_empty() {
        let runs: Vec<TextRun> = key.shown.runs.iter().map(|(len, s)| run(*len, *s)).collect();
        let wrap = (width - x - pad).max(em * 4.);
        let shown: SharedString = key.shown.text.clone().into();
        text = match system.shape_text(shown, font_size, &runs, Some(wrap), None) {
            Ok(lines) => lines.into_iter().next(),
            Err(err) => {
                log::error!("shaping a line of the message failed: {err:#}");
                None
            }
        };
        if let Some(t) = &text {
            for b in t.wrap_boundaries() {
                let glyph = &t.runs()[b.run_ix].glyphs[b.glyph_ix];
                if let Some(last) = rows.last_mut() {
                    last.end = glyph.index;
                }
                rows.push(Row { start: glyph.index, end: key.shown.text.len(), x: glyph.position.x });
            }
        }
    }
    let height = gap_above + row_height * rows.len() as f32;
    Shaped { key, text, rows, row_height, x, gap_above, prefix, prefix_x, height }
}
