//! Where every word of the lyrics sits: lines wrapped into rows that fit the
//! column, measured once per lyrics and window width. The page then only
//! moves and recolors what was measured here.

use gpui_kit::*;
use hearth::theme::FONT;
use markify_lyrics::{derive, Line, LineKind, Lyrics, Side};

/// The line being sung is this much larger than a resting one. Layout is
/// measured at this size, so a line never outgrows its column when it lights.
pub const ACTIVE_SCALE: f32 = 1.04;
/// Background vocals are this much smaller than the lead
pub const BACKGROUND_SCALE: f32 = 0.72;
/// Row height as a multiple of the resting font size. Tight, so the rows of
/// one wrapped line hold together...
pub const LEADING: f32 = 1.12;
/// ...and the space between two lines is what separates them
const LINE_GAP: f32 = 0.72;
/// A background line tucks under the line it belongs to (rows overlap a
/// little: its baseline lands about 1.08 of its own size below the lead's)
const BACKGROUND_GAP: f32 = 0.0;
/// The lead measure: this many points or ems, whichever is less
const MEASURE: f32 = 920.0;
const MEASURE_EMS: f32 = 16.25;
/// With a second voice the column is wider and each side keeps to this share
const DUET_COLUMN: f32 = 1040.0;
const DUET_SHARE: f32 = 0.62;
/// Plain lyrics are read, not followed: text size, set lighter and closer
pub const PLAIN_SIZE: f32 = 30.0;
const PLAIN_LEADING: f32 = 1.32;
const PLAIN_MEASURE: f32 = 640.0;
/// The space a stanza break leaves in plain lyrics
const STANZA_GAP: f32 = 22.0;
/// A sung word held at least this long, and no longer than this many
/// characters, is drawn letter by letter (as in Beautiful Lyrics)
const HELD_MS: u32 = 1000;
const HELD_MAX_CHARS: usize = 12;

pub fn lead_font() -> Font {
    Font { family: FONT.into(), features: FontFeatures::default(), weight: FontWeight::BOLD, style: FontStyle::Normal, fallbacks: None }
}

/// Lighter as well as smaller: a second voice, not a second headline
pub fn background_font() -> Font {
    Font { weight: FontWeight::MEDIUM, ..lead_font() }
}

pub fn plain_font() -> Font {
    Font { weight: FontWeight::MEDIUM, ..lead_font() }
}

pub fn shape(window: &Window, text: SharedString, font: &Font, size: f32, color: Hsla) -> ShapedLine {
    let run = TextRun { len: text.len(), font: font.clone(), color, background_color: None, underline: None, strikethrough: None };
    window.text_system().shape_line(text, px(size), &[run], None)
}

pub struct Letter {
    pub text: SharedString,
    /// From the word's left edge, at full size
    pub x: f32,
    pub w: f32,
}

pub struct WordBox {
    /// Index into the line's `words` (for its times); `None` for untimed text
    pub index: Option<usize>,
    pub text: SharedString,
    /// From the row's left edge, at full size
    pub x: f32,
    pub w: f32,
    /// Filled for held words only
    pub letters: Vec<Letter>,
}

pub struct Row {
    /// Empty for a row that is painted whole (right-to-left text)
    pub words: Vec<WordBox>,
    /// The whole row as one string, for when no word needs its own paint
    pub text: SharedString,
    pub width: f32,
}

/// One lyric line, laid out
pub struct Block {
    pub rows: Vec<Row>,
    pub font: Font,
    /// Font size at full scale
    pub size: f32,
    pub row_h: f32,
    pub height: f32,
    /// Space above it
    pub gap: f32,
    pub side: Side,
    pub kind: LineKind,
}

/// Everything in it is in window points, zoom applied, so painting needs
/// no zoom
pub struct Page {
    pub blocks: Vec<Block>,
    /// The text column: its left edge in the area, and its width
    pub left: f32,
    pub column: f32,
    /// The resting size of a lead line
    pub size: f32,
    /// The zoom its type was set at ([`lyric_zoom`]): what the interface
    /// zoom gives the words in this window
    pub zoom: f32,
}

/// How a kind of lyrics is set
struct Setting {
    font: Font,
    /// Font size the block is measured at
    size: f32,
    row_h: f32,
    max: f32,
}

/// Row starts for words with the given left and right edges (measured on one
/// unbroken line), fitting `max`
fn greedy(edges: &[(f32, f32)], max: f32) -> Vec<usize> {
    let mut starts = vec![0];
    let mut row_x = edges.first().map(|e| e.0).unwrap_or(0.0);
    for (i, (left, right)) in edges.iter().enumerate() {
        if i > *starts.last().unwrap() && right - row_x > max {
            starts.push(i);
            row_x = *left;
        }
    }
    starts
}

/// Wrap into as few rows as `max` allows, then pull the rows toward equal
/// length so a line never ends in one stranded word
pub fn wrap(edges: &[(f32, f32)], max: f32) -> Vec<usize> {
    let rows = greedy(edges, max);
    if rows.len() < 2 {
        return rows;
    }
    let total = edges.last().unwrap().1 - edges[0].0;
    let (mut lo, mut hi) = (total / rows.len() as f32, max);
    let mut best = rows.clone();
    for _ in 0..14 {
        let mid = (lo + hi) / 2.0;
        let attempt = greedy(edges, mid);
        if attempt.len() == rows.len() {
            best = attempt;
            hi = mid;
        } else {
            lo = mid;
        }
    }
    best
}

/// A line that wraps into two rows breaks at its comma, if it has one
/// near enough the middle: "And the radio, / does it still drift at night?"
/// reads the way it is sung, where the even split ("And the radio, does /
/// it still drift at night?") only looks tidy. `pause[i]` says word `i` ends
/// a phrase. The shorter row keeps at least [`PHRASE_SHARE`] of the line.
pub fn wrap_phrases(edges: &[(f32, f32)], max: f32, pause: &[bool]) -> Vec<usize> {
    let rows = wrap(edges, max);
    if rows.len() != 2 {
        return rows;
    }
    let (start, end) = (edges[0].0, edges[edges.len() - 1].1);
    let total = end - start;
    let mut best: Option<(f32, usize)> = None;
    for at in 1..edges.len() {
        if !pause.get(at - 1).copied().unwrap_or(false) {
            continue;
        }
        let (first, second) = (edges[at - 1].1 - start, end - edges[at].0);
        if first > max || second > max || first.min(second) < total * PHRASE_SHARE {
            continue;
        }
        let uneven = (first - second).abs();
        if best.is_none_or(|(u, _)| uneven < u) {
            best = Some((uneven, at));
        }
    }
    match best {
        Some((_, at)) => vec![0, at],
        None => rows,
    }
}

const PHRASE_SHARE: f32 = 0.3;

fn ends_phrase(word: &str) -> bool {
    word.trim_end_matches(['"', '”', '’', ')']).ends_with([',', ';', ':', '?', '!', '—', '–', '…'])
}

fn block(line: &Line, synced: bool, set: &Setting, window: &Window) -> Block {
    let block = block_at(line, synced, set, set.size, window);
    let widest = block.rows.iter().map(|r| r.width).fold(0.0, f32::max);
    if widest > set.max * 1.01 {
        // One word longer than the measure: this line alone is set smaller
        let size = (set.size * set.max / widest * 0.99).max(set.size * SMALLEST);
        return block_at(line, synced, set, size, window);
    }
    block
}

/// A line with a word too long for the measure shrinks to fit, this far
const SMALLEST: f32 = 0.4;

fn block_at(line: &Line, synced: bool, set: &Setting, size: f32, window: &Window) -> Block {
    let (font, row_h, max) = (set.font.clone(), set.row_h, set.max);

    // The words: the line's own, or pieces of its text when it has none
    struct Piece {
        index: Option<usize>,
        text: String,
        space_before: bool,
        held: bool,
    }
    let pieces: Vec<Piece> = if line.words.is_empty() {
        derive::tokens(&line.text).into_iter().map(|t| Piece { index: None, text: t.text, space_before: t.space_before, held: false }).collect()
    } else {
        line.words
            .iter()
            .enumerate()
            .map(|(i, w)| Piece {
                index: Some(i),
                text: w.text.clone(),
                space_before: w.space_before && i > 0,
                held: synced && w.duration() >= HELD_MS && (2..=HELD_MAX_CHARS).contains(&w.text.chars().count()),
            })
            .collect()
    };

    // Measure on one unbroken line, so spacing and kerning are the font's
    let mut text = String::new();
    let mut spans = Vec::with_capacity(pieces.len());
    for p in &pieces {
        if p.space_before && !text.is_empty() {
            text.push(' ');
        }
        let start = text.len();
        text.push_str(&p.text);
        spans.push((start, text.len()));
    }
    let shaped = shape(window, text.clone().into(), &font, size, Hsla::default());
    let x_at = |i: usize| -> f32 {
        if i >= text.len() {
            shaped.width().into()
        } else {
            shaped.x_for_index(i).into()
        }
    };
    // Right-to-left text is laid out by the shaper, from the other side and
    // with any Latin in it turned round, so a word's place on the unbroken
    // line says nothing about its place in a row. Such a line is wrapped by
    // its words' widths and painted a row at a time, never word by word.
    let whole = derive::has_rtl(&text);
    let edges: Vec<(f32, f32)> = if whole {
        let space: f32 = shape(window, " ".into(), &font, size, Hsla::default()).width().into();
        let mut x = 0.0;
        let mut edges = Vec::with_capacity(spans.len());
        for p in &pieces {
            if p.space_before && x > 0.0 {
                x += space;
            }
            let w: f32 = shape(window, p.text.clone().into(), &font, size, Hsla::default()).width().into();
            edges.push((x, x + w));
            x += w;
        }
        edges
    } else {
        spans.iter().map(|(s, e)| (x_at(*s), x_at(*e))).collect()
    };

    let pause: Vec<bool> = pieces.iter().map(|p| ends_phrase(&p.text)).collect();
    let starts = wrap_phrases(&edges, max, &pause);
    let mut rows = Vec::with_capacity(starts.len());
    for (r, &from) in starts.iter().enumerate() {
        let to = starts.get(r + 1).copied().unwrap_or(pieces.len());
        if from >= to {
            continue;
        }
        let row_text: SharedString = text[spans[from].0..spans[to - 1].1].to_string().into();
        if whole {
            let width: f32 = shape(window, row_text.clone(), &font, size, Hsla::default()).width().into();
            rows.push(Row { width, text: row_text, words: Vec::new() });
            continue;
        }
        let row_x = edges[from].0;
        let mut words = Vec::with_capacity(to - from);
        for i in from..to {
            let (left, right) = edges[i];
            let mut letters = Vec::new();
            if pieces[i].held {
                let (start, _) = spans[i];
                let word = &pieces[i].text;
                let mut at = 0;
                for ch in word.chars() {
                    let l = x_at(start + at) - left;
                    at += ch.len_utf8();
                    let r = x_at(start + at) - left;
                    letters.push(Letter { text: ch.to_string().into(), x: l, w: (r - l).max(0.0) });
                }
            }
            words.push(WordBox { index: pieces[i].index, text: pieces[i].text.clone().into(), x: left - row_x, w: right - left, letters });
        }
        rows.push(Row { width: edges[to - 1].1 - row_x, text: row_text, words });
    }
    Block { height: row_h * rows.len().max(1) as f32, rows, font, size, row_h, gap: 0.0, side: line.side, kind: line.kind }
}

/// The side of the first sung line after line `i`: an interlude's dots wait
/// where the next voice comes in
fn next_side(lyrics: &Lyrics, i: usize) -> Side {
    lyrics.lines[i..].iter().find(|l| l.kind == LineKind::Lead).map(|l| l.side).unwrap_or(Side::Left)
}

/// Lay the lyrics out for an area `width` by `height` window points at
/// interface zoom `zoom`, the words kept clear of `reach` window points at
/// the right (the close button). The page is divided by the window, as at
/// 100%; the zoom sets the size of the words, as far as [`lyric_zoom`] lets
/// it.
pub fn layout(lyrics: &Lyrics, width: f32, height: f32, zoom: f32, reach: f32, window: &Window) -> Page {
    let synced = lyrics.is_synced();
    let duet = lyrics.has_duet();
    let zoom = lyric_zoom(zoom, width, height, duet, synced, reach);
    let size = base_size(width, height, synced) * zoom;
    let (left, column) = column_at(width, height, size, duet, synced, zoom, reach);
    let lead = if synced {
        Setting { font: lead_font(), size: size * ACTIVE_SCALE, row_h: (size * LEADING).round(), max: if duet { column * DUET_SHARE } else { column } }
    } else {
        Setting { font: plain_font(), size, row_h: (size * PLAIN_LEADING).round(), max: column }
    };
    let background = Setting {
        font: background_font(),
        size: lead.size * BACKGROUND_SCALE,
        row_h: (lead.row_h * BACKGROUND_SCALE).round(),
        max: lead.max,
    };

    let mut blocks: Vec<Block> = Vec::with_capacity(lyrics.lines.len());
    for line in &lyrics.lines {
        let mut b = if line.is_interlude() {
            // Three dots in a line's place, or (in plain text) a stanza break
            let h = if synced { lead.row_h } else { STANZA_GAP * zoom };
            Block { rows: Vec::new(), font: lead.font.clone(), size: lead.size, row_h: h, height: h, gap: 0.0, side: next_side(lyrics, blocks.len()), kind: LineKind::Interlude }
        } else {
            let set = if line.kind == LineKind::Background { &background } else { &lead };
            block(line, synced, set, window)
        };
        b.gap = match (blocks.is_empty(), b.kind, synced) {
            (true, ..) => 0.0,
            // Plain lines follow each other like prose; the stanza gap is a block of its own
            (_, _, false) => 0.0,
            (_, LineKind::Background, _) => size * BACKGROUND_GAP,
            _ => size * LINE_GAP,
        };
        // A right-to-left script reads from the other side
        if lyrics.rtl {
            b.side = match b.side {
                Side::Left => Side::Right,
                Side::Right => Side::Left,
            };
        }
        blocks.push(b);
    }
    Page { blocks, left, column, size, zoom }
}

/// Resting size of a lead line for an area: display type, scaled with the
/// window
pub fn font_size(width: f32, height: f32) -> f32 {
    let base = (width * 0.034 + height * 0.012).clamp(28.0, 48.0);
    // A window larger than a laptop's gets a little more, so the type keeps
    // its share of the page: a point for every 100 pt of width past 1500,
    // as far as the height can carry it
    let more = ((width - 1500.0) / 100.0).min((height - 900.0) / 40.0).clamp(0.0, 8.0);
    (base + more).round()
}

/// The resting size of a line at 100%
fn base_size(width: f32, height: f32, synced: bool) -> f32 {
    if synced {
        font_size(width, height)
    } else {
        PLAIN_SIZE
    }
}

/// Zoomed in, the words grow with the zoom until a line would hold fewer
/// than this many ems, or its type stand taller than this share of the
/// page's height; past that, more slowly
const MIN_EMS: f32 = 10.0;
const MAX_SIZE_SHARE: f32 = 0.1;

/// How much of the interface zoom `zoom` the words take in an area this
/// big: all of it, until the column would hold fewer than [`MIN_EMS`] or a
/// line would stand taller than [`MAX_SIZE_SHARE`] of the page, and past
/// that the square root of the rest (`hearth::zoom::soft_cap`), so lines wrap
/// more but every step still makes them bigger. Zooming out always applies.
pub fn lyric_zoom(zoom: f32, width: f32, height: f32, duet: bool, synced: bool, reach: f32) -> f32 {
    let (margin, cover) = proportions(width, height, duet);
    // The most room the words can have: all that's left once the measure
    // has taken up the slack
    let room = width - margin - margin.max(reach) - cover.map(|(c, gap)| c + gap).unwrap_or(0.0);
    let room = room * if duet && synced { DUET_SHARE } else { 1.0 };
    hearth::zoom::soft_cap(zoom, base_size(width, height, synced), (room / MIN_EMS).min(height * MAX_SIZE_SHARE))
}

/// How the page is divided: where the text may go, and where the cover
/// stands when there is room for one
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stage {
    /// Left edge of the text, and how much width it may take
    pub left: f32,
    pub room: f32,
    /// The cover's left edge and size. On a wide window one voice leaves
    /// half the page empty; the song's cover, title and artist stand
    /// there, to the left of the words. Two voices need the whole width.
    pub cover: Option<(f32, f32)>,
}

/// A window at least this wide (and this tall) has room for the cover, as
/// long as it is wider than it is tall: in a portrait window the cover,
/// centered in the height, would float far below the line being sung
/// (which sits at [`super::ANCHOR`]), and the width is what the words need
const COVER_MIN_WIDTH: f32 = 1280.0;
const COVER_MIN_HEIGHT: f32 = 600.0;

/// Of the width left over beside one voice (and its cover), this share goes
/// to the left. Lines are set ragged right and most are shorter than the
/// measure, so a little less than half looks centered.
const BIAS: f32 = 0.42;

/// The title and artist under the cover beside the words take this much
/// height (with the gap above them)
pub const COMPANION_TEXT: f32 = 78.0;

/// Where the cover beside the words starts, for a page `height` tall, a
/// cover `size` across and its title set at `zoom` (`extra` for its second
/// line): cover, title and artist as one block, a little above center
pub fn companion_top(height: f32, size: f32, zoom: f32, extra: f32) -> f32 {
    ((height - (size + (COMPANION_TEXT + extra) * zoom)) / 2.0 - 8.0).max(40.0)
}

/// The cover beside the words, `cover` across as the stage has it, as
/// large as it can be with its title (set at `zoom`, `extra` for a second
/// line) and artist under it clear of a bar `bar` tall: smaller where the
/// words' type is large, and gone (None) under 120 points
pub fn companion_size(height: f32, cover: f32, zoom: f32, extra: f32, bar: f32) -> Option<f32> {
    let text = (COMPANION_TEXT + extra) * zoom;
    let room = (height - bar - 40.0).min(height - 2.0 * bar + 16.0) - text;
    let size = cover.min(room.floor());
    (size >= 120.0).then_some(size)
}

/// A second line of the title under the cover takes this much (20 pt at
/// GPUI's line height, 1.618)
pub const COMPANION_LINE: f32 = 33.0;

/// The title under the cover is set at this size, bold
pub const COMPANION_TITLE: f32 = 20.0;

/// The height the title's second line takes, when the title (`title_w`
/// points wide at [`COMPANION_TITLE`], set at `zoom`) is wider than the
/// cover `size` window points across: none, or [`COMPANION_LINE`]
pub fn companion_extra(title_w: f32, size: f32, zoom: f32) -> f32 {
    if title_w * zoom > size {
        COMPANION_LINE
    } else {
        0.0
    }
}

/// The width lines keep to, for lines `size` across set at `zoom`
fn measure(size: f32, duet: bool, synced: bool, zoom: f32) -> f32 {
    if !synced {
        PLAIN_MEASURE * zoom
    } else if duet {
        DUET_COLUMN * zoom
    } else {
        (size * MEASURE_EMS).min(MEASURE * zoom)
    }
}

/// The page's margin at each side, and the cover and the gap after it when
/// one stands beside the words
fn proportions(width: f32, height: f32, duet: bool) -> (f32, Option<(f32, f32)>) {
    if !duet && width >= COVER_MIN_WIDTH && height >= COVER_MIN_HEIGHT && width >= height {
        let cover = (width * 0.22).clamp(260.0, 400.0).min(height * 0.42).round();
        let margin = (width * 0.065).clamp(56.0, 120.0).round();
        let gap = (width * 0.06).clamp(56.0, 110.0).round();
        (margin, Some((cover, gap)))
    } else {
        ((width * 0.12).clamp(48.0, 200.0).round(), None)
    }
}

/// How the page is divided at 100%
#[cfg(test)]
pub fn stage(width: f32, height: f32, duet: bool, synced: bool) -> Stage {
    stage_at(width, height, duet, synced, 1.0, 0.0)
}

/// How the page is divided for words set at `zoom` ([`lyric_zoom`]), kept
/// clear of `reach` at the right
pub fn stage_at(width: f32, height: f32, duet: bool, synced: bool, zoom: f32, reach: f32) -> Stage {
    let measure = measure(base_size(width, height, synced) * zoom, duet, synced, zoom);
    let (margin, cover) = proportions(width, height, duet);
    let right = margin.max(reach);
    match cover {
        Some((cover, gap)) => {
            // Cover and words stand together near the middle of the window
            let free = (width - margin - right - cover - gap - measure).max(0.0);
            let x = margin + (free * BIAS).round();
            let left = x + cover + gap;
            Stage { left, room: width - left - right, cover: Some((x, cover)) }
        }
        None => {
            let free = (width - margin - right - measure).max(0.0);
            // Two voices face each other across the middle of the window
            let left = margin + (free * if duet { 0.5 } else { BIAS }).round();
            Stage { left, room: width - left - right, cover: None }
        }
    }
}

/// The text column inside an area at 100%: its left edge and width. Lines
/// keep to a short measure; two voices get a wider column to face each
/// other across.
#[cfg(test)]
pub fn column(width: f32, height: f32, size: f32, duet: bool, synced: bool) -> (f32, f32) {
    column_at(width, height, size, duet, synced, 1.0, 0.0)
}

/// [`column`] for lines `size` across set at `zoom`, clear of `reach`
pub fn column_at(width: f32, height: f32, size: f32, duet: bool, synced: bool, zoom: f32, reach: f32) -> (f32, f32) {
    let stage = stage_at(width, height, duet, synced, zoom, reach);
    (stage.left, measure(size, duet, synced, zoom).min(stage.room))
}

/// How far the wheel may move the page from where it rests (`rest`, the
/// offset auto-follow gives it): the (up, down) limits of the extra offset.
/// Each block comes as (gap, height, open), `open` being the share of its
/// size it is heading for, so a folded interlude takes no room.
///
/// Synced lyrics stop where auto-follow leaves them at the end of the song:
/// the last line that takes room centered on `anchor`, the credit under it.
/// Upwards, the top of the page comes down no further than the middle.
/// Plain text is a page to read: it goes no higher than where it rests,
/// and stops with its end (`foot` below the last line, the credit and the
/// bar's room included) at the bottom of the area.
pub fn scroll_bounds(blocks: impl IntoIterator<Item = (f32, f32, f32)>, rest: f32, height: f32, synced: bool, anchor: f32, foot: f32) -> (f32, f32) {
    let mut y = 0.0;
    let mut last_center = None;
    for (gap, h, open) in blocks {
        y += gap * open;
        if open > 0.0 {
            last_center = Some(y + h * open * 0.5);
        }
        y += h * open;
    }
    if synced {
        let end = last_center.map(|c| c - anchor).unwrap_or(rest);
        (-rest - height * 0.5, end - rest)
    } else {
        (0.0, y + foot - height - rest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Edges for words of the given widths with a space of 10 between them
    fn edges(widths: &[f32]) -> Vec<(f32, f32)> {
        let mut x = 0.0;
        widths
            .iter()
            .map(|w| {
                let e = (x, x + w);
                x += w + 10.0;
                e
            })
            .collect()
    }

    #[::core::prelude::v1::test]
    fn short_lines_stay_on_one_row() {
        assert_eq!(wrap(&edges(&[50., 60., 40.]), 400.), [0]);
        assert_eq!(wrap(&edges(&[500.]), 400.), [0], "one long word can't be broken");
    }

    #[::core::prelude::v1::test]
    fn rows_are_balanced() {
        // Greedy would put five words on the first row and strand the sixth
        let e = edges(&[60., 60., 60., 60., 60., 60.]);
        assert_eq!(greedy(&e, 345.), [0, 5]);
        assert_eq!(wrap(&e, 345.), [0, 3]);
    }

    #[::core::prelude::v1::test]
    fn wrapping_never_exceeds_the_column_or_adds_rows() {
        let e = edges(&[120., 30., 90., 200., 40., 40., 150., 80., 60.]);
        for max in [220.0f32, 300., 420., 700.] {
            let rows = wrap(&e, max);
            assert_eq!(rows.len(), greedy(&e, max).len());
            for (r, &from) in rows.iter().enumerate() {
                let to = rows.get(r + 1).copied().unwrap_or(e.len());
                assert!(e[to - 1].1 - e[from].0 <= max + 0.01, "max {max}: row {r}");
            }
        }
    }

    #[::core::prelude::v1::test]
    fn two_rows_break_at_the_comma() {
        // Ten words of equal width with gaps: "a b c, d e f g h i j"
        let edges: Vec<(f32, f32)> = (0..10).map(|i| (i as f32 * 60.0, i as f32 * 60.0 + 50.0)).collect();
        let mut pause = vec![false; 10];
        assert_eq!(wrap_phrases(&edges, 400.0, &pause), vec![0, 5], "no comma: the even split");
        // A comma after the fourth word is near enough the middle
        pause[3] = true;
        assert_eq!(wrap_phrases(&edges, 400.0, &pause), vec![0, 4]);
        // Unless the longer row would no longer fit
        assert_eq!(wrap_phrases(&edges, 330.0, &pause), vec![0, 5]);
        // A comma after the first word would strand it
        let mut pause = vec![false; 10];
        pause[0] = true;
        assert_eq!(wrap_phrases(&edges, 500.0, &pause), vec![0, 5]);
        // Of two commas the one nearer the middle wins
        pause[3] = true;
        pause[6] = true;
        assert_eq!(wrap_phrases(&edges, 500.0, &pause), vec![0, 4]);
        // One row and three rows are left alone
        assert_eq!(wrap_phrases(&edges, 1000.0, &pause), vec![0]);
        assert_eq!(wrap_phrases(&edges, 230.0, &pause).len(), 3);
        assert!(ends_phrase("radio,") && ends_phrase("night?”") && !ends_phrase("radio"));
    }

    #[::core::prelude::v1::test]
    fn sizes() {
        // A full window: 48 pt lines on a 780 pt measure, beside the cover,
        // the two of them a little left of center
        let size = font_size(1440., 900.);
        assert_eq!(size, 48.);
        let wide = stage(1440., 900., false, true);
        assert_eq!(wide.cover, Some((123., 317.)));
        assert_eq!(column(1440., 900., size, false, true), (526., 780.));
        assert!(wide.left + 780. <= 1440. - 94.);
        // Two voices face each other across a wider column in the middle,
        // and no cover
        assert_eq!(stage(1440., 900., true, true).cover, None);
        assert_eq!(column(1440., 900., size, true, true), (200., 1040.));
        // Plain lyrics are text, not display, and still stand with the cover
        let plain = stage(1440., 900., false, false);
        assert_eq!(column(1440., 900., PLAIN_SIZE, false, false), (plain.left, 640.));
        let (x, cover) = plain.cover.expect("a cover beside plain lyrics");
        assert!(x > 94. && 1440. - (plain.left + 640.) > x && cover == 317.);
        // A large window gets larger type, a larger cover and a longer
        // measure, and neither side is left empty
        let size = font_size(1920., 1080.);
        assert_eq!(size, 52.);
        let large = stage(1920., 1080., false, true);
        let (x, cover) = large.cover.expect("a cover at 1920");
        let (left, col) = column(1920., 1080., size, false, true);
        assert_eq!((cover, col), (400., 845.));
        assert!(x > 200. && 1920. - (left + col) > x && 1920. - (left + col) < x * 1.6);
        assert_eq!(font_size(2560., 1440.), 56.);
        assert_eq!(font_size(1920., 700.), 48.);
        // The narrowest window with a cover still gives the words their room
        let narrow = stage(1280., 600., false, true);
        let (_, cover) = narrow.cover.expect("a cover at 1280");
        assert!(cover <= 600. * 0.42 + 0.5 && narrow.room >= 700.);
        // Below that the words have the page to themselves
        assert_eq!(stage(1279., 900., false, true).cover, None);
        assert_eq!(stage(1440., 599., false, true).cover, None);
        // And in a portrait window, however wide, with the same column as
        // a window that size has without a cover
        assert!(stage(1400., 1400., false, true).cover.is_some());
        let tall = stage(1400., 2356., false, true);
        assert_eq!(tall.cover, None);
        let size = font_size(1400., 2356.);
        let (x, col) = column(1400., 2356., size, false, true);
        assert!(x >= 1400. * 0.12 - 0.5 && x + col <= 1400. - 1400. * 0.12 + 0.5, "centered in its margins: {x} + {col}");
        // A small window still gets readable type and some margin
        let size = font_size(900., 520.);
        assert!((28.0..=40.0).contains(&size));
        let (x, col) = column(900., 520., size, false, true);
        assert!(x >= 48.0 && x + col <= 900.0 - 48.0);
        // A narrow one never gets a column wider than itself
        let (x, col) = column(420., 600., 28., true, true);
        assert!(x + col <= 420.0 - 48.0 + 0.01 && col > 200.0);
    }

    #[::core::prelude::v1::test]
    fn the_wheel_stops_at_the_end_of_the_words() {
        // Synced: four 60pt lines 40pt apart, a folded interlude between the
        // second and third, an area 900 tall with the anchor at 324
        let lines = [(0.0, 60.0, 1.0), (40.0, 60.0, 1.0), (40.0, 60.0, 0.0), (40.0, 60.0, 1.0), (40.0, 60.0, 1.0)];
        // The last line's center is 3 * 100 + 30 = 330 down the page: the
        // folded interlude takes no room
        let rest = 0.0;
        let (up, down) = scroll_bounds(lines, rest, 900.0, true, 324.0, 0.0);
        assert_eq!(down, 330.0 - 324.0, "the last line rests on the anchor");
        assert_eq!(up, -450.0, "the top of the page comes down to the middle");
        // At the end of the song auto-follow is already there: no further
        let (_, down) = scroll_bounds(lines, 6.0, 900.0, true, 324.0, 0.0);
        assert_eq!(down, 0.0);
        // A long song: the bound is relative to where the page rests now
        let long: Vec<_> = (0..60).map(|i| (if i == 0 { 0.0 } else { 40.0 }, 60.0, 1.0)).collect();
        let end = 59.0 * 100.0 + 30.0 - 324.0;
        let (_, down) = scroll_bounds(long.iter().copied(), 1000.0, 900.0, true, 324.0, 0.0);
        assert_eq!(down, end - 1000.0);
        // An open interlude after the last line (the song's outro) counts
        let outro = [(0.0, 60.0, 1.0), (40.0, 60.0, 1.0)];
        assert_eq!(scroll_bounds(outro, 0.0, 900.0, true, 324.0, 0.0).1, 100.0 + 30.0 - 324.0);
        // Nothing to show: nowhere to go
        assert_eq!(scroll_bounds([], 0.0, 900.0, true, 324.0, 0.0).1, 0.0);

        // Plain text: 30 rows of 40 under a resting offset of -88, ending
        // `foot` (credit and bar) above the bottom of the area
        let plain: Vec<_> = (0..30).map(|_| (0.0, 40.0, 1.0)).collect();
        let (up, down) = scroll_bounds(plain.iter().copied(), -88.0, 900.0, false, 324.0, 200.0);
        assert_eq!(up, 0.0, "no higher than where it rests");
        assert_eq!(down, 1200.0 + 200.0 - 900.0 + 88.0);
        // Text that fits the window has no room to move (the caller keeps 0)
        let short: Vec<_> = (0..5).map(|_| (0.0, 40.0, 1.0)).collect();
        assert!(scroll_bounds(short.iter().copied(), -88.0, 900.0, false, 324.0, 200.0).1 < 0.0);
    }
}
