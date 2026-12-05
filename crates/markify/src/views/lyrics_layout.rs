//! Where every word of the lyrics sits: lines wrapped into rows that fit the
//! column, measured once per lyrics and window width. The page then only
//! moves and recolors what was measured here.

use gpui_kit::*;
use hearth::theme::FONT;
use markify_lyrics::{derive, Line, LineKind, Lyrics, Side};

/// Background vocals are this much smaller than the lead
pub const BACKGROUND_SCALE: f32 = 0.64;
/// Row height as a multiple of the font size
pub const LEADING: f32 = 1.22;
/// Space between two lead lines, as a multiple of the lead font size
const LINE_GAP: f32 = 0.56;
/// A background line hugs the line it belongs to
const BACKGROUND_GAP: f32 = 0.10;
/// With a second voice on the page each side keeps to this share of the column
const DUET_SHARE: f32 = 0.80;
/// A sung word held at least this long, and no longer than this many
/// characters, is drawn letter by letter (as in Beautiful Lyrics)
const HELD_MS: u32 = 1000;
const HELD_MAX_CHARS: usize = 12;

pub fn lead_font() -> Font {
    Font { family: FONT.into(), features: FontFeatures::default(), weight: FontWeight::BOLD, style: FontStyle::Normal, fallbacks: None }
}

pub fn background_font() -> Font {
    Font { weight: FontWeight::SEMIBOLD, ..lead_font() }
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
    pub words: Vec<WordBox>,
    pub width: f32,
}

/// One lyric line, laid out
pub struct Block {
    pub rows: Vec<Row>,
    /// Font size at full scale
    pub size: f32,
    pub row_h: f32,
    pub height: f32,
    /// Space above it
    pub gap: f32,
    pub side: Side,
    pub kind: LineKind,
}

pub struct Page {
    pub blocks: Vec<Block>,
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

fn block(line: &Line, synced: bool, estimated: bool, size: f32, max: f32, window: &Window) -> Block {
    let background = line.kind == LineKind::Background;
    let size = if background { size * BACKGROUND_SCALE } else { size };
    let font = if background { background_font() } else { lead_font() };
    let row_h = (size * LEADING).round();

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
                held: synced && !estimated && w.duration() >= HELD_MS && (2..=HELD_MAX_CHARS).contains(&w.text.chars().count()),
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
    let edges: Vec<(f32, f32)> = spans.iter().map(|(s, e)| (x_at(*s), x_at(*e))).collect();

    let starts = wrap(&edges, max);
    let mut rows = Vec::with_capacity(starts.len());
    for (r, &from) in starts.iter().enumerate() {
        let to = starts.get(r + 1).copied().unwrap_or(pieces.len());
        if from >= to {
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
        rows.push(Row { width: edges[to - 1].1 - row_x, words });
    }
    Block { height: row_h * rows.len().max(1) as f32, rows, size, row_h, gap: 0.0, side: line.side, kind: line.kind }
}

/// Lay the lyrics out for a column `column` wide with lead lines at `size`
pub fn layout(lyrics: &Lyrics, column: f32, size: f32, window: &Window) -> Page {
    let duet = lyrics.has_duet();
    let max = if duet { column * DUET_SHARE } else { column };
    let synced = lyrics.is_synced();
    let mut blocks: Vec<Block> = Vec::with_capacity(lyrics.lines.len());
    for line in &lyrics.lines {
        let mut b = if line.is_interlude() {
            let h = (size * 0.9).round();
            Block { rows: Vec::new(), size, row_h: h, height: h, gap: 0.0, side: Side::Left, kind: LineKind::Interlude }
        } else {
            block(line, synced, line.estimated || lyrics.estimated_words, size, max, window)
        };
        b.gap = match (blocks.is_empty(), b.kind) {
            (true, _) => 0.0,
            (_, LineKind::Background) => size * BACKGROUND_GAP,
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
    Page { blocks }
}

/// Lead font size for a column: large, but never so large a normal line
/// needs three rows
pub fn font_size(column: f32, area_height: f32) -> f32 {
    (column * 0.052).min(area_height * 0.062).clamp(26.0, 50.0).round()
}

/// The text column inside an area `width` wide: its left edge and width
pub fn column(width: f32) -> (f32, f32) {
    let margin = (width * 0.09).clamp(28.0, 160.0);
    let column = (width - margin * 2.0).min(980.0);
    ((width - column) / 2.0, column)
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
    fn sizes() {
        let (x, col) = column(1440.);
        assert_eq!(col, 980.);
        assert_eq!(x, 230.);
        assert!(font_size(col, 820.) >= 44.0);
        // A small window still gets readable type and some margin
        let (x, col) = column(900.);
        assert!(x >= 28.0 && col <= 900.0 - 56.0);
        assert!(font_size(col, 520.) >= 26.0);
    }
}
