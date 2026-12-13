//! A page's text: its characters in reading order, each with its box, grouped into lines, and
//! the text a copy gives (sensible spaces and line breaks, words joined again where a line break
//! split them, ligatures spelled out). Built in the worker from pdfium's characters, so the app
//! only ever looks things up.
//!
//! Reading order: characters are gathered into runs along a baseline in the order the page draws
//! them; a run ends where the next character drops to another line or jumps far to the right
//! (the next column). Runs are then ordered by cutting the page at its widest white gaps, columns
//! before rows (an X-Y cut): a gutter splits two columns, a gap across the page splits a title
//! from the body. Within a region, runs on one baseline make one line, read left to right.
//!
//! Coordinates are points from the page's top-left corner (rotation applied).

use std::collections::{HashMap, HashSet};

/// A character drawn rotated (vertical text, a margin note): its run keeps the page's order
pub const ROTATED: u8 = 1;
/// The page had a space (or a gap pdfium marked) before this character
pub const SPACE_BEFORE: u8 = 2;
/// A hyphen put there only to break a word at the line's end: never copied
pub const SOFT_HYPHEN: u8 = 4;
/// A space pdfium inferred from a gap (none was in the page's text)
pub const GENERATED: u8 = 8;

/// The narrowest gap between columns, in line heights (a line's box is ~1.2 em, and gutters
/// can be as narrow as ~1 em: A&A's are 11 pt with 9 pt type); justified text's widest word
/// spaces stay under it
const GUTTER: f32 = 0.65;

/// A character as the engine reports it
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub c: char,
    /// x0, y0, x1, y1
    pub r: [f32; 4],
    pub flags: u8,
}

/// A character of the page in reading order
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TChar {
    pub c: char,
    pub r: [f32; 4],
    /// Bytes of `text` it gives (0: a hyphen taken out when the word was joined again; more than
    /// its own length: a ligature spelled out)
    pub len: u8,
}

/// A line: characters `start..end`, and the box around them
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TLine {
    pub start: u32,
    pub end: u32,
    pub r: [f32; 4],
    pub vertical: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageText {
    /// The page's size in points
    pub w: f32,
    pub h: f32,
    pub chars: Vec<TChar>,
    pub lines: Vec<TLine>,
    /// What copying the whole page gives
    pub text: String,
    /// Where each character's text starts in `text`; one more entry, `text.len()`. Between a
    /// character's own text and the next one's is what separates them (a space, a line break).
    pub offs: Vec<u32>,
    /// Characters past the most a page holds ([`MAX_CHARS`]) that were left out
    pub clipped: u32,
}

/// The most characters a page's text holds (a page drawn as millions of tiny glyphs, a map's
/// labels say, is cut there, and says so)
pub const MAX_CHARS: usize = 200_000;

/// A coordinate as a 16-bit fraction of the page's side (0.01 pt on a big page): boxes are kept
/// on this grid, so they cross to the app in 8 bytes and come back exactly
pub fn to_grid(v: f32, side: f32) -> u16 {
    if side <= 0. { 0 } else { ((v / side).clamp(0., 1.) * 65535.).round() as u16 }
}

pub fn from_grid(q: u16, side: f32) -> f32 {
    f32::from(q) / 65535. * side
}

fn snap(r: [f32; 4], w: f32, h: f32) -> [f32; 4] {
    [from_grid(to_grid(r[0], w), w), from_grid(to_grid(r[1], h), h), from_grid(to_grid(r[2], w), w), from_grid(to_grid(r[3], h), h)]
}

/// A position between characters: before character `i` (0..=count)
pub type Caret = usize;

fn h(r: &[f32; 4]) -> f32 {
    r[3] - r[1]
}

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

fn y_overlap(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    a[3].min(b[3]) - a[1].max(b[1])
}

fn is_hyphen(c: char) -> bool {
    matches!(c, '-' | '\u{2010}' | '\u{00ad}')
}

/// A document's own title, fit to show: one line, trimmed; empty when it's no title at all (a
/// tool's placeholder, a file name, a path, a run of symbols)
pub fn tidy_title(raw: &str) -> String {
    let t = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let t = t.trim_matches(|c: char| c.is_control() || c == '\u{feff}');
    let lower = t.to_lowercase();
    let placeholder = ["untitled", "title", "no title", "document", "microsoft word", "slide 1", "(anonymous)", "none"];
    let filey = [".pdf", ".doc", ".docx", ".tex", ".dvi", ".ps", ".indd", ".rtf", ".odt", ".pptx", ".ppt", ".xls"]
        .iter()
        .any(|e| lower.ends_with(e))
        // One word with an extension: a file's name ("PDF32000.book")
        || !t.contains(' ') && t.rsplit_once('.').is_some_and(|(a, e)| !a.is_empty() && (2..=5).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()));
    if t.chars().filter(|c| c.is_alphanumeric()).count() < 3
        || placeholder.contains(&lower.as_str())
        || lower.starts_with("microsoft word - ")
        || lower.starts_with("microsoft powerpoint - ")
        || filey
        || t.contains('/') && !t.contains(' ')
        || t.contains('\\')
    {
        return String::new();
    }
    if t.chars().count() > 160 {
        let cut: String = t.chars().take(159).collect();
        return format!("{}…", cut.trim_end());
    }
    t.to_string()
}

/// What a character gives when copied: ligatures spelled out, the rest as it is
pub fn spell(c: char) -> &'static str {
    match c {
        '\u{fb00}' => "ff",
        '\u{fb01}' => "fi",
        '\u{fb02}' => "fl",
        '\u{fb03}' => "ffi",
        '\u{fb04}' => "ffl",
        '\u{fb05}' | '\u{fb06}' => "st",
        _ => "",
    }
}

/// A run of characters along one baseline, in drawing order
struct Run {
    glyphs: Vec<usize>,
    r: [f32; 4],
    /// The tallest character's band (superscripts and subscripts don't widen it)
    band: [f32; 4],
    vertical: bool,
}

impl Run {
    fn new(i: usize, g: &Glyph) -> Run {
        Run { glyphs: vec![i], r: g.r, band: g.r, vertical: g.flags & ROTATED != 0 }
    }

    fn push(&mut self, i: usize, g: &Glyph) {
        self.glyphs.push(i);
        self.r = union(self.r, g.r);
        if h(&g.r) > h(&self.band) {
            self.band = g.r;
        }
    }
}

/// Gather characters into runs, in the page's drawing order
fn runs(glyphs: &[Glyph]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for (i, g) in glyphs.iter().enumerate() {
        let joins = out.last().is_some_and(|run| {
            let last = &glyphs[*run.glyphs.last().unwrap()];
            if run.vertical || g.flags & ROTATED != 0 {
                // Rotated text: one run while the characters stay close to each other
                let reach = (last.r[2] - last.r[0]).max(h(&last.r)) * 2.;
                return run.vertical == (g.flags & ROTATED != 0)
                    && (g.r[0] - last.r[2]).max(last.r[0] - g.r[2]) < reach
                    && (g.r[1] - last.r[3]).max(last.r[1] - g.r[3]) < reach;
            }
            let bh = h(&run.band).max(0.1);
            let same_line = y_overlap(&run.band, &g.r) >= 0.4 * bh.min(h(&g.r).max(0.1));
            let back = g.r[2] <= last.r[0] - 0.1 * bh;
            let jump = g.r[0] - last.r[2] > GUTTER * bh;
            same_line && !back && !jump
        });
        if joins {
            out.last_mut().unwrap().push(i, g);
        } else {
            out.push(Run::new(i, g));
        }
    }
    out
}

fn median(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return 1.;
    }
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}

/// The white gaps at least `min` wide in the projection of `items` on one axis (`lo`, `hi`: an
/// item's extent), as (from, to)
fn gaps(items: &[usize], runs: &[Run], lo: usize, hi: usize, min: f32) -> Vec<(f32, f32)> {
    let mut spans: Vec<(f32, f32)> = items.iter().map(|&i| (runs[i].r[lo], runs[i].r[hi])).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    let Some(first) = spans.first() else { return out };
    let mut reach = first.1;
    for s in &spans[1..] {
        if s.0 - reach >= min {
            out.push((reach, s.0));
        }
        reach = reach.max(s.1);
    }
    out
}

/// A part of the page read as a unit: its runs, and whether it's a table (read row by row)
struct Region {
    runs: Vec<usize>,
    table: bool,
}

/// Order runs into regions, top to bottom and column by column (an X-Y cut). The page is cut
/// into bands at white gaps across it; neighbouring bands that share a gutter are one band again
/// (two columns whose paragraph breaks happen to line up), and a band with a gutter is cut into
/// its columns, each ordered the same way. A band with neither is a region. A band whose two
/// sides the page draws by turns, row after row, with a narrow side, is a table.
fn xy_cut(items: Vec<usize>, runs: &[Run], line_h: f32, cut: f32, out: &mut Vec<Region>) {
    if items.len() <= 1 {
        if !items.is_empty() {
            out.push(Region { runs: items, table: false });
        }
        return;
    }
    let mid = |i: usize, a: usize| (runs[i].r[a] + runs[i].r[a + 2]) / 2.;
    // A gutter has a column of text on each side: a strip of numbers, bullets or labels beside
    // the text isn't one (it's read with its lines)
    let gutters = |band: &[usize]| {
        let x0 = band.iter().map(|&i| runs[i].r[0]).fold(f32::MAX, f32::min);
        let x1 = band.iter().map(|&i| runs[i].r[2]).fold(f32::MIN, f32::max);
        let mut g = gaps(band, runs, 0, 2, GUTTER * line_h);
        g.retain(|&(a, b)| a - x0 >= 4. * line_h && x1 - b >= 4. * line_h);
        g
    };
    // Bands, top to bottom
    let cuts = gaps(&items, runs, 1, 3, cut);
    let mut bands: Vec<Vec<usize>> = vec![Vec::new(); cuts.len() + 1];
    for i in items {
        let y = mid(i, 1);
        bands[cuts.partition_point(|c| c.1 <= y)].push(i);
    }
    // Each band: its runs, and its gutters (x from, x to)
    type Band = (Vec<usize>, Vec<(f32, f32)>);
    let mut merged: Vec<Band> = Vec::new();
    for band in bands.into_iter().filter(|b| !b.is_empty()) {
        let g = gutters(&band);
        if let Some(last) = merged.last_mut() {
            let shared = last.1.iter().any(|a| g.iter().any(|b| a.0 < b.1 && b.0 < a.1));
            if shared {
                last.0.extend(band);
                last.1 = gutters(&last.0);
                continue;
            }
        }
        merged.push((band, g));
    }
    let whole = merged.len() == 1;
    for (band, g) in merged {
        // The widest gutter splits the band into what's left and right of it
        match g.iter().max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0))) {
            Some(&(a, b)) => {
                let x = (a + b) / 2.;
                if is_table(&band, runs, x, line_h) {
                    out.push(Region { runs: band, table: true });
                    continue;
                }
                let (left, right): (Vec<usize>, Vec<usize>) = band.into_iter().partition(|&i| mid(i, 0) < x);
                xy_cut(left, runs, line_h, cut, out);
                xy_cut(right, runs, line_h, cut, out);
            }
            None if whole => out.push(Region { runs: band, table: false }),
            None => xy_cut(band, runs, line_h, cut, out),
        }
    }
}

/// Whether a band split at `x` is a table: the page draws its two sides by turns (a row's cells,
/// then the next row's), and one side is narrow. Two columns of prose are drawn one after the
/// other, and even when they're drawn line by line across both, both are wide.
fn is_table(band: &[usize], runs: &[Run], x: f32, line_h: f32) -> bool {
    let mut order = band.to_vec();
    order.sort_unstable();
    let left = |i: usize| (runs[i].r[0] + runs[i].r[2]) / 2. < x;
    let switches = order.windows(2).filter(|w| left(w[0]) != left(w[1])).count();
    let (l, r): (Vec<usize>, Vec<usize>) = order.iter().partition(|&&i| left(i));
    // The narrowest column: between the white gaps down the band
    let x0 = band.iter().map(|&i| runs[i].r[0]).fold(f32::MAX, f32::min);
    let x1 = band.iter().map(|&i| runs[i].r[2]).fold(f32::MIN, f32::max);
    let g = gaps(band, runs, 0, 2, GUTTER * line_h);
    let edges: Vec<f32> = std::iter::once(x0).chain(g.iter().flat_map(|g| [g.0, g.1])).chain([x1]).collect();
    let narrowest = edges.chunks(2).map(|c| c[1] - c[0]).fold(f32::MAX, f32::min);
    let narrow = narrowest < 15. * line_h;
    narrow && switches >= 4 && switches * 2 >= l.len().min(r.len())
}

/// A line being laid out: its characters (indices into the glyphs) in reading order, and what
/// follows it when that's already known (in a table: a space within a cell, a tab, a line break)
struct Line {
    glyphs: Vec<usize>,
    r: [f32; 4],
    band: f32,
    vertical: bool,
    sep: Option<&'static str>,
}

/// Runs that share a baseline as one line. It reads by words (pieces of runs between gaps), left
/// to right; words stacked over each other (an exponent over a subscript, a fraction's numerator
/// over its bar over its denominator) read top to bottom, each whole.
fn line_of(rs: &[usize], runs: &[Run], gs: &[Glyph]) -> Line {
    let mut r = runs[rs[0]].r;
    let mut band = 0f32;
    // A word: its glyphs, x0, x1 and y middle
    type Word = (Vec<usize>, f32, f32, f32);
    let mut words: Vec<Word> = Vec::new();
    for &ri in rs {
        let run = &runs[ri];
        r = union(r, run.r);
        let bh = h(&run.band).max(0.1);
        band = band.max(bh);
        let mut word: Vec<usize> = Vec::new();
        let mut flush = |w: &mut Vec<usize>| {
            if !w.is_empty() {
                let x0 = w.iter().map(|&i| gs[i].r[0]).fold(f32::MAX, f32::min);
                let x1 = w.iter().map(|&i| gs[i].r[2]).fold(f32::MIN, f32::max);
                let y0 = w.iter().map(|&i| gs[i].r[1]).fold(f32::MAX, f32::min);
                let y1 = w.iter().map(|&i| gs[i].r[3]).fold(f32::MIN, f32::max);
                words.push((std::mem::take(w), x0, x1, (y0 + y1) / 2.));
            }
        };
        for &gi in &run.glyphs {
            if let Some(&p) = word.last() {
                if gs[gi].flags & SPACE_BEFORE != 0 || gs[gi].r[0] - gs[p].r[2] > 0.15 * bh {
                    flush(&mut word);
                }
            }
            word.push(gi);
        }
        flush(&mut word);
    }
    words.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut clusters: Vec<Vec<Word>> = Vec::new();
    for w in words {
        let stacked = clusters.last().is_some_and(|c| {
            c.iter().any(|m| m.2.min(w.2) - m.1.max(w.1) > 0.5 * (m.2 - m.1).min(w.2 - w.1).max(0.1))
        });
        if stacked {
            clusters.last_mut().unwrap().push(w);
        } else {
            clusters.push(vec![w]);
        }
    }
    let mut glyphs = Vec::new();
    for mut c in clusters {
        c.sort_by(|a, b| a.3.total_cmp(&b.3));
        for w in c {
            glyphs.extend(w.0);
        }
    }
    Line { glyphs, r, band: band.max(0.1), vertical: false, sep: None }
}

/// Group runs into rows by baseline (runs overlapping 40 % of the lower one's height), top to
/// bottom; each row is (runs, band)
fn rows_of(region: &[usize], runs: &[Run]) -> Vec<(Vec<usize>, [f32; 4])> {
    let mut order: Vec<usize> = region.iter().copied().filter(|&i| !runs[i].vertical).collect();
    order.sort_by(|&a, &b| {
        let (ra, rb) = (&runs[a], &runs[b]);
        (ra.band[1] + ra.band[3]).total_cmp(&(rb.band[1] + rb.band[3]))
    });
    let mut rows: Vec<(Vec<usize>, [f32; 4])> = Vec::new();
    for i in order {
        let run = &runs[i];
        if let Some(l) = rows.last_mut() {
            let bh = h(&l.1).min(h(&run.band)).max(0.1);
            if y_overlap(&l.1, &run.band) >= 0.4 * bh {
                l.0.push(i);
                if h(&run.band) > h(&l.1) {
                    l.1 = run.band;
                }
                continue;
            }
        }
        rows.push((vec![i], run.band));
    }
    rows
}

/// The lines of a region: runs on one baseline joined, top to bottom; rotated runs as they are,
/// where they fall
fn region_lines(region: &[usize], runs: &[Run], gs: &[Glyph]) -> Vec<Line> {
    let mut lines: Vec<Line> = rows_of(region, runs).iter().map(|(rs, _)| line_of(rs, runs, gs)).collect();
    for &i in region.iter().filter(|&&i| runs[i].vertical) {
        let run = &runs[i];
        let at = lines.partition_point(|l| l.r[1] + l.r[3] <= run.r[1] + run.r[3]);
        lines.insert(at, Line { glyphs: run.glyphs.clone(), r: run.r, band: h(&run.band).max(0.1), vertical: true, sep: None });
    }
    lines
}

/// A table's lines, row by row: each row's cells left to right, separated by tabs; a cell's
/// wrapped lines joined by spaces. Columns are the white gaps down the whole table; a row starts
/// where the first column has text (or after a wider gap), and lines with nothing in the first
/// column carry on the row above.
fn table_lines(region: &[usize], runs: &[Run], gs: &[Glyph], line_h: f32) -> Vec<Line> {
    let cols: Vec<f32> = gaps(region, runs, 0, 2, GUTTER * line_h).iter().map(|g| (g.0 + g.1) / 2.).collect();
    let col_of = |i: usize| cols.partition_point(|&x| x < (runs[i].r[0] + runs[i].r[2]) / 2.);
    let n = cols.len() + 1;
    // Rows of the table: for each column, the pieces (runs on one printed line) in it
    let mut table: Vec<Vec<Vec<Vec<usize>>>> = Vec::new();
    let mut prev: Option<[f32; 4]> = None;
    for (rs, band) in rows_of(region, runs) {
        let mut cells: Vec<Vec<usize>> = vec![Vec::new(); n];
        for i in rs {
            cells[col_of(i)].push(i);
        }
        let gap = prev.map_or(f32::MAX, |p| band[1] - p[3]);
        let new_row = table.is_empty() || !cells[0].is_empty() || gap > 0.9 * line_h;
        if new_row {
            table.push(vec![Vec::new(); n]);
        }
        let row = table.last_mut().unwrap();
        for (c, cell) in cells.into_iter().enumerate() {
            if !cell.is_empty() {
                row[c].push(cell);
            }
        }
        prev = Some(band);
    }
    let mut out: Vec<Line> = Vec::new();
    for row in table {
        let used: Vec<usize> = (0..n).filter(|&c| !row[c].is_empty()).collect();
        for (k, &c) in used.iter().enumerate() {
            let pieces = &row[c];
            for (pi, piece) in pieces.iter().enumerate() {
                let mut line = line_of(piece, runs, gs);
                line.sep = Some(if pi + 1 < pieces.len() {
                    " "
                } else if let Some(&next) = used.get(k + 1) {
                    ["\t", "\t\t", "\t\t\t", "\t\t\t\t"][(next - c - 1).min(3)]
                } else {
                    "\n"
                });
                out.push(line);
            }
        }
    }
    // Rotated runs (a table's sideways header) come after it
    for &i in region.iter().filter(|&&i| runs[i].vertical) {
        let run = &runs[i];
        out.push(Line { glyphs: run.glyphs.clone(), r: run.r, band: h(&run.band).max(0.1), vertical: true, sep: Some("\n") });
    }
    out
}

/// The page's words, lowercased: those written with a hyphen ("well-known"), and all of them
/// (letters only), for deciding what a hyphen at a line's end is
struct Words {
    hyphenated: HashSet<String>,
    /// How many times each is written (a line-end fragment counts itself once)
    all: HashMap<String, u32>,
}

fn page_words(lines: &[Vec<Line>], glyphs: &[Glyph]) -> Words {
    let mut w = Words { hyphenated: HashSet::new(), all: HashMap::new() };
    for l in lines.iter().flatten() {
        let mut word = String::new();
        let mut prev: Option<usize> = None;
        let flush = |word: &mut String, w: &mut Words| {
            let t = word.trim_matches('-').to_lowercase();
            if t.contains('-') {
                w.hyphenated.insert(t.clone());
            }
            for part in t.split('-').filter(|p| p.chars().count() >= 2) {
                *w.all.entry(part.to_string()).or_default() += 1;
            }
            word.clear();
        };
        for &gi in &l.glyphs {
            let g = &glyphs[gi];
            let gap = prev.is_some_and(|p| g.flags & SPACE_BEFORE != 0 || g.r[0] - glyphs[p].r[2] > 0.15 * l.band);
            let letter = g.c.is_alphanumeric() || !spell(g.c).is_empty();
            if gap || !(letter || g.c == '-') {
                flush(&mut word, &mut w);
            }
            if letter {
                match spell(g.c) {
                    "" => word.push(g.c),
                    s => word.push_str(s),
                }
            } else if g.c == '-' {
                word.push('-');
            }
            prev = Some(gi);
        }
        flush(&mut word, &mut w);
    }
    w
}

/// The word a line-end hyphen follows: letters and digits, and hyphens inside it ("end-of")
fn word_before(s: &str) -> String {
    let w: Vec<char> = s.chars().rev().take_while(|c| c.is_alphanumeric() || *c == '-').collect();
    let w: String = w.into_iter().rev().collect();
    w.trim_start_matches('-').to_string()
}

/// Whether a hyphen at a line's end, between `before` and `after` (the next line's first
/// letters), is part of the word. It's only there for the break when a lowercase letter follows
/// and the page writes the joined word, or doesn't write the pair as words of their own
/// ("mis- sion" → "mission"); it stays in a compound ("end-of- line", "polarization- sensitive"
/// where the page has "polarization" and "sensitive" but not "polarizationsensitive", or writes
/// "polarization-sensitive").
fn keeps_hyphen(before: &str, after: &str, next_lower: bool, words: &Words) -> bool {
    if before.is_empty() || after.is_empty() {
        return true;
    }
    let seen = |w: &str| words.all.get(w).copied().unwrap_or(0);
    // The page writes the joined word (also in capitals: "IA32_INTER- RUPT" where it has
    // "INTERRUPT"); the last part of a compound counts on its own ("end-of- line")
    let tail = before.rsplit('-').next().unwrap_or(before);
    let (b, a) = (tail.to_lowercase(), after.to_lowercase());
    if seen(&format!("{b}{a}")) > 0 {
        return false;
    }
    // A word in capitals broken in two reads like a lowercase one
    let caps = |w: &str| w.chars().filter(|c| c.is_alphabetic()).count() >= 2 && !w.chars().any(char::is_lowercase);
    if !(next_lower || caps(tail) && caps(after)) || before.contains('-') {
        return true;
    }
    if words.hyphenated.contains(&format!("{b}-{a}")) {
        return true;
    }
    // Both halves written elsewhere as words of their own
    b.chars().count() >= 3 && a.chars().count() >= 3 && seen(&b) >= 2 && seen(&a) >= 2
}

/// Which way most of a page's text runs on screen, when that isn't left to right
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Turn {
    /// Top to bottom (a quarter turn clockwise): lines follow each other right to left
    Down,
    /// Bottom to top: lines follow each other left to right
    Up,
    /// Upside down
    Over,
}

impl Turn {
    /// A box on screen into the text's own frame (where it reads left to right), on a page `w`
    /// by `h`
    fn into_text(self, r: [f32; 4], w: f32, h: f32) -> [f32; 4] {
        match self {
            Turn::Down => [r[1], w - r[2], r[3], w - r[0]],
            Turn::Up => [h - r[3], r[0], h - r[1], r[2]],
            Turn::Over => [w - r[2], h - r[3], w - r[0], h - r[1]],
        }
    }

    /// Back from the text's frame to the screen
    fn onto_page(self, r: [f32; 4], w: f32, h: f32) -> [f32; 4] {
        match self {
            Turn::Down => [w - r[3], r[0], w - r[1], r[2]],
            Turn::Up => [r[1], h - r[2], r[3], h - r[0]],
            Turn::Over => [w - r[2], h - r[3], w - r[0], h - r[1]],
        }
    }

    /// The text frame's size
    fn size(self, w: f32, h: f32) -> (f32, f32) {
        if self == Turn::Over { (w, h) } else { (h, w) }
    }
}

/// The way most of the page's text runs, if it's mostly turned (a landscape table on a portrait
/// page, or a page whose /Rotate shows its text sideways or upside down)
fn page_turn(gs: &[Glyph]) -> Option<Turn> {
    let turned = gs.iter().filter(|g| g.flags & ROTATED != 0).count();
    if turned * 2 < gs.len() || gs.len() < 2 {
        return None;
    }
    let (mut down, mut up, mut left) = (0usize, 0usize, 0usize);
    let mid = |g: &Glyph| ((g.r[0] + g.r[2]) / 2., (g.r[1] + g.r[3]) / 2.);
    for p in gs.windows(2) {
        if p[0].flags & p[1].flags & ROTATED == 0 {
            continue;
        }
        let ((ax, ay), (bx, by)) = (mid(&p[0]), mid(&p[1]));
        let (dx, dy) = (bx - ax, by - ay);
        let size = h(&p[0].r).max(p[0].r[2] - p[0].r[0]).max(0.1);
        if dx.abs().max(dy.abs()) > 3. * size {
            continue;
        }
        if dy.abs() > dx.abs() {
            if dy > 0. { down += 1 } else { up += 1 }
        } else if dx < 0. {
            left += 1;
        }
    }
    let most = down.max(up).max(left);
    if most == 0 {
        None
    } else if most == down {
        Some(Turn::Down)
    } else if most == up {
        Some(Turn::Up)
    } else {
        Some(Turn::Over)
    }
}

impl PageText {
    /// Lay out a page's characters (in the order the page draws them) for reading and copying.
    /// A page whose text mostly runs another way is laid out in the text's own frame.
    pub fn build(w: f32, h_pt: f32, glyphs: &[Glyph]) -> PageText {
        // At most MAX_CHARS drawn characters (spaces don't count)
        let shown_n = glyphs.iter().filter(|g| !g.c.is_whitespace()).count();
        let (glyphs, clipped) = if shown_n > MAX_CHARS {
            let mut k = 0;
            let cut = glyphs.iter().position(|g| {
                k += usize::from(!g.c.is_whitespace());
                k > MAX_CHARS
            });
            (&glyphs[..cut.unwrap_or(glyphs.len())], (shown_n - MAX_CHARS) as u32)
        } else {
            (glyphs, 0)
        };
        let mut page = PageText::build_turned(w, h_pt, glyphs);
        page.clipped = clipped;
        for c in &mut page.chars {
            c.r = snap(c.r, w, h_pt);
        }
        for l in &mut page.lines {
            l.r = snap(l.r, w, h_pt);
        }
        page
    }

    fn build_turned(w: f32, h_pt: f32, glyphs: &[Glyph]) -> PageText {
        let shown: Vec<Glyph> = glyphs.iter().copied().filter(|g| !g.c.is_whitespace()).collect();
        let Some(turn) = page_turn(&shown) else { return PageText::build_upright(w, h_pt, glyphs) };
        let (tw, th) = turn.size(w, h_pt);
        let turned: Vec<Glyph> = glyphs
            .iter()
            .map(|g| {
                if g.c.is_whitespace() {
                    *g
                } else {
                    Glyph { c: g.c, r: turn.into_text(g.r, w, h_pt), flags: g.flags ^ ROTATED }
                }
            })
            .collect();
        let mut page = PageText::build_upright(tw, th, &turned);
        page.w = w;
        page.h = h_pt;
        for c in &mut page.chars {
            c.r = turn.onto_page(c.r, w, h_pt);
        }
        for l in &mut page.lines {
            l.r = turn.onto_page(l.r, w, h_pt);
            l.vertical = turn != Turn::Over && !l.vertical;
        }
        page
    }

    fn build_upright(w: f32, h_pt: f32, glyphs: &[Glyph]) -> PageText {
        // Spaces only mark the gap before the next character; controls are dropped
        let mut gs: Vec<Glyph> = Vec::with_capacity(glyphs.len());
        // A space in the page's text, or only one pdfium inferred (which it also does where the
        // baseline shifts: "χ" then a touching exponent "2")
        let (mut space, mut real) = (false, false);
        for g in glyphs {
            if g.c.is_whitespace() || g.c == '\u{fffe}' || g.c == '\u{feff}' {
                space = true;
                real |= g.flags & GENERATED == 0;
                continue;
            }
            if g.c.is_control() || g.r[2] < g.r[0] || g.r[3] < g.r[1] {
                continue;
            }
            let mut g = *g;
            let apart = gs.last().is_some_and(|p: &Glyph| g.r[0] - p.r[2] > 0.1 * h(&p.r).max(h(&g.r)));
            if space && (real || apart) {
                g.flags |= SPACE_BEFORE;
            }
            real = false;
            if g.c == '\u{00ad}' {
                g.flags |= SOFT_HYPHEN;
            }
            space = false;
            gs.push(g);
        }
        let mut page = PageText { w, h: h_pt, ..Default::default() };
        if gs.is_empty() {
            page.offs.push(0);
            return page;
        }
        let runs = runs(&gs);
        let line_h = median(runs.iter().filter(|r| !r.vertical).map(|r| h(&r.band)).collect());
        let mut regions = Vec::new();
        // Bands part at white wider than the page's usual space between lines (half a line, or
        // more where the lines are set loosely)
        // Sideways runs (a margin stamp, a rotated label) aren't part of the page's flow: they
        // are laid out after it, each a block of its own (VERIFY-M4 L-7: arXiv's stamp in the
        // middle of an abstract)
        let all: Vec<usize> = (0..runs.len()).filter(|&i| !runs[i].vertical).collect();
        let sideways: Vec<usize> = (0..runs.len()).filter(|&i| runs[i].vertical).collect();
        let rows = rows_of(&all, &runs);
        let leading = median(rows.windows(2).map(|w| w[1].1[1] - w[0].1[3]).filter(|&g| g > 0. && g < 2. * line_h).collect());
        let cut = (1.4 * leading).clamp(0.5 * line_h, 0.9 * line_h);
        xy_cut(all, &runs, line_h, cut, &mut regions);
        // A table's header row, a line of a few words just above it, is its first row
        for k in (1..regions.len()).rev() {
            let (head, table) = (&regions[k - 1], &regions[k]);
            if !table.table || head.table {
                continue;
            }
            let rows = rows_of(&head.runs, &runs);
            let top = table.runs.iter().map(|&i| runs[i].r[1]).fold(f32::MAX, f32::min);
            let bottom = head.runs.iter().map(|&i| runs[i].r[3]).fold(f32::MIN, f32::max);
            if rows.len() == 1 && head.runs.len() >= 2 && top - bottom < 1.5 * line_h && top > bottom {
                let head = regions.remove(k - 1);
                regions[k - 1].runs.extend(head.runs);
            }
        }
        if !sideways.is_empty() {
            regions.push(Region { runs: sideways, table: false });
        }
        let regions: Vec<Vec<Line>> = regions
            .iter()
            .map(|r| if r.table { table_lines(&r.runs, &runs, &gs, line_h) } else { region_lines(&r.runs, &runs, &gs) })
            .collect();
        let words = page_words(&regions, &gs);

        // Lay the text out: what separates each character from the next
        let total: usize = regions.iter().flatten().map(|l| l.glyphs.len()).sum();
        page.chars.reserve(total);
        page.offs.reserve(total + 1);
        let mut text = String::with_capacity(total + total / 5);
        for (ri, region) in regions.iter().enumerate() {
            let right = region.iter().filter(|l| !l.vertical).map(|l| l.r[2]).fold(f32::MIN, f32::max);
            let left = region.iter().filter(|l| !l.vertical).map(|l| l.r[0]).fold(f32::MAX, f32::min);
            let many = region.len() >= 2;
            for (li, line) in region.iter().enumerate() {
                let start = page.chars.len() as u32;
                let gap_of = |p: &Glyph, g: &Glyph| if line.vertical { (g.r[1] - p.r[3]).max(p.r[1] - g.r[3]) } else { g.r[0] - p.r[2] };
                // Letter-spaced type ("E A R T H  A S  A R T"): a space is a gap well past the
                // line's own spacing between letters, not just past a fraction of its size
                let tracking = {
                    let gaps: Vec<f32> = line.glyphs.windows(2).filter(|w| gs[w[1]].flags & SPACE_BEFORE == 0).map(|w| gap_of(&gs[w[0]], &gs[w[1]])).collect();
                    if gaps.len() >= 3 { median(gaps).max(0.) } else { 0. }
                };
                for (k, &gi) in line.glyphs.iter().enumerate() {
                    let g = &gs[gi];
                    if k > 0 {
                        let p = &gs[line.glyphs[k - 1]];
                        let gap = gap_of(p, g);
                        let w = if line.vertical { g.r[2] - g.r[0] } else { line.band };
                        if g.flags & SPACE_BEFORE != 0 || gap > (0.15 * w).max(1.8 * tracking) {
                            text.push(' ');
                        }
                    }
                    page.offs.push(text.len() as u32);
                    let at = text.len();
                    // A soft hyphen inside a line is drawn: it copies as a hyphen
                    match (g.c, spell(g.c)) {
                        ('\u{00ad}', _) => text.push('-'),
                        (c, "") => text.push(c),
                        (_, s) => text.push_str(s),
                    }
                    page.chars.push(TChar { c: g.c, r: g.r, len: (text.len() - at) as u8 });
                }
                let end = page.chars.len() as u32;
                page.lines.push(TLine { start, end, r: line.r, vertical: line.vertical });

                // Between this line and the next: a space if the line runs on (it reaches the
                // region's right edge), else a line break
                let next = region.get(li + 1).or_else(|| regions.get(ri + 1).and_then(|r| r.first()));
                let Some(next) = next else { continue };
                let last = &gs[*line.glyphs.last().unwrap()];
                // A table cell's lines run on (and a word broken there is joined like any other);
                // its other separators (a tab, the row's end) are as they are
                let in_cell = line.sep == Some(" ");
                if let Some(sep) = line.sep.filter(|_| !(in_cell && is_hyphen(last.c))) {
                    text.push_str(sep);
                    continue;
                }
                let last_region_line = li + 1 == region.len();
                let first = &gs[next.glyphs[0]];
                let level = !line.vertical && !next.vertical && many;
                // A full line, or a ragged one the next line's first word wouldn't have fitted
                // on (the break was the text wrapping, not the writer's)
                let first_word = {
                    let mut x1 = gs[next.glyphs[0]].r[2];
                    for &i in &next.glyphs[1..] {
                        if gs[i].flags & SPACE_BEFORE != 0 || gs[i].r[0] - x1 > 0.15 * next.band {
                            break;
                        }
                        x1 = gs[i].r[2];
                    }
                    x1 - gs[next.glyphs[0]].r[0]
                };
                // ("Would have fitted" with room to spare: the region's widest line can hang past
                // the measure by a little, and a word that fits by a point or two was still
                // wrapped, as on images p. 10, "surreal to / the sublime", VERIFY-M4 L-4)
                let wrapped = line.r[2] + 0.25 * line.band + first_word > right - 0.3 * line.band;
                // Only a region of three lines or more has a measure to wrap at. Two lines alone
                // run on only as a wrapped paragraph does, the first within a letter or two of
                // the region's width: a name over a longer title is a signature, broken by the writer ("Lawrence Friedl / NASA
                // Earth Science", images p. 10, VERIFY-M4b)
                let full = level
                    && if region.len() >= 3 || last_region_line {
                        line.r[2] >= right - 1.5 * line.band || (wrapped && !last_region_line)
                    } else {
                        line.r[2] >= right - line.band
                    };
                // The same size of type (a footnote or caption, a little smaller, is apart)
                // Down past a gap into another region (a footnote, or the text going on below a
                // figure) only the same size runs on: a footnote can be within a point of the body
                let below = last_region_line && next.r[1] > line.r[3];
                let similar = (next.band / line.band - 1.).abs() < if below { 0.06 } else { 0.12 };
                let ends_sentence = matches!(last.c, '.' | ':' | '!' | '?' | ';');
                // A table of contents' line: dot leaders, or a number set far off at the end
                let leaders = line.glyphs.windows(3).any(|w| w.iter().all(|&i| gs[i].c == '.'));
                let set_off = line.glyphs.len() >= 2 && last.c.is_ascii_digit() && {
                    let k = line.glyphs.iter().rposition(|&i| !gs[i].c.is_ascii_digit()).unwrap_or(0);
                    let word_start = line.glyphs[(k + 1).min(line.glyphs.len() - 1)];
                    k + 1 < line.glyphs.len() && gs[word_start].r[0] - gs[line.glyphs[k]].r[2] > 2. * line.band
                };
                // A new paragraph: after a sentence, the next line set in (or in another region)
                let indented = !last_region_line && next.r[0] > left + 0.8 * line.band;
                // The next line is a list's item: a bullet, or a number set off by a wide gap
                let item = matches!(first.c, '•' | '◦' | '▪' | '‣' | '–' | '—' | '∙' | '·') || {
                    let k = next.glyphs.iter().position(|&i| !(gs[i].c.is_ascii_digit() || gs[i].c == '.')).unwrap_or(next.glyphs.len());
                    (1..=6).contains(&k)
                        && k < next.glyphs.len()
                        && gs[next.glyphs[k]].r[0] - gs[next.glyphs[k - 1]].r[2] > next.band
                };
                let runs_on = in_cell || (full && similar && !leaders && !set_off && !item && !(ends_sentence && (last_region_line || indented)));
                // A hyphen pdfium says breaks a word here, or the writer's soft hyphen
                let soft = last.flags & SOFT_HYPHEN != 0;
                if is_hyphen(last.c) && (runs_on || soft) {
                    let own = page.chars.last().map_or(0, |c| c.len as usize);
                    let before = &text[..text.len() - own];
                    if soft || before.ends_with(|c: char| c.is_alphanumeric()) {
                        // A word broken at the line's end: joined again, without the hyphen if
                        // it's only there for the break
                        let before = word_before(before);
                        let after: String = next
                            .glyphs
                            .iter()
                            .enumerate()
                            .take_while(|(k, &i)| gs[i].c.is_alphabetic() && (*k == 0 || gs[i].flags & SPACE_BEFORE == 0))
                            .map(|(_, &i)| gs[i].c)
                            .collect();
                        // The next line goes on with a hyphen ("polarization- sensitive-bolometer-only",
                        // "end- of-line"): a compound broken at one of its hyphens, which stays
                        let compound = next.glyphs.get(after.chars().count()).is_some_and(|&i| is_hyphen(gs[i].c) && gs[i].flags & SPACE_BEFORE == 0);
                        let drop = last.c == '\u{00ad}' || !compound && !keeps_hyphen(&before, &after, first.c.is_lowercase(), &words);
                        if drop {
                            let c = page.chars.last_mut().unwrap();
                            text.truncate(text.len() - c.len as usize);
                            c.len = 0;
                        }
                        continue;
                    }
                }
                text.push(if runs_on { ' ' } else { '\n' });
            }
        }
        page.offs.push(text.len() as u32);
        page.text = text;
        page
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    /// The text of characters `a..b`
    pub fn copy(&self, a: usize, b: usize) -> &str {
        let b = b.min(self.chars.len());
        if a >= b {
            return "";
        }
        let s = self.offs[a] as usize;
        let e = self.offs[b - 1] as usize + self.chars[b - 1].len as usize;
        &self.text[s..e.max(s)]
    }

    /// The characters a byte range of `text` covers (a find match)
    pub fn chars_of(&self, s: usize, e: usize) -> (usize, usize) {
        let n = self.chars.len();
        let end_of = |i: usize| self.offs[i] as usize + self.chars[i].len as usize;
        // The first character whose own text ends after `s`, and the first that starts at `e` or later
        let a = bisect(n, |i| end_of(i) <= s);
        let b = bisect(n, |i| (self.offs[i] as usize) < e);
        (a, b.max(a))
    }

    /// The line holding character `i`
    pub fn line_of(&self, i: usize) -> usize {
        bisect(self.lines.len(), |l| self.lines[l].end as usize <= i).min(self.lines.len().saturating_sub(1))
    }

    /// The caret nearest a point: on the nearest line, before the first character whose middle
    /// is past the point
    pub fn hit(&self, x: f32, y: f32) -> Option<Caret> {
        let dist = |r: &[f32; 4]| {
            let dx = (r[0] - x).max(x - r[2]).max(0.);
            let dy = (r[1] - y).max(y - r[3]).max(0.);
            // Being level with a line matters more than being beside it
            dx + dy * 4.
        };
        let line = self.lines.iter().min_by(|a, b| dist(&a.r).total_cmp(&dist(&b.r)))?;
        let (s, e) = (line.start as usize, line.end as usize);
        if s >= e {
            return Some(s);
        }
        // The nearest character, then before or after it along the way the line runs (right,
        // down, up or left on screen)
        let mid = |i: usize| {
            let r = &self.chars[i].r;
            ((r[0] + r[2]) / 2., (r[1] + r[3]) / 2.)
        };
        let k = (s..e).min_by(|&a, &b| dist(&self.chars[a].r).total_cmp(&dist(&self.chars[b].r)))?;
        let (dx, dy) = if e - s < 2 {
            if line.vertical { (0., 1.) } else { (1., 0.) }
        } else {
            let (a, b) = if k + 1 < e { (mid(k), mid(k + 1)) } else { (mid(k - 1), mid(k)) };
            (b.0 - a.0, b.1 - a.1)
        };
        let (cx, cy) = mid(k);
        Some(if (x - cx) * dx + (y - cy) * dy > 0. { k + 1 } else { k })
    }

    /// Whether a point is on a line of text (where the cursor becomes an I-beam)
    pub fn over_text(&self, x: f32, y: f32) -> bool {
        let pad = 1.5;
        self.lines.iter().any(|l| x >= l.r[0] - pad && x <= l.r[2] + pad && y >= l.r[1] - pad && y <= l.r[3] + pad)
    }

    /// Whether nothing separates characters `i` and `i + 1` (no space, no line break)
    fn joined(&self, i: usize) -> bool {
        i + 1 < self.chars.len() && self.offs[i] as usize + self.chars[i].len as usize == self.offs[i + 1] as usize
    }

    /// The word around character `i` (letters and digits run together; anything else alone)
    pub fn word_at(&self, i: usize) -> (usize, usize) {
        let n = self.chars.len();
        if i >= n {
            return (n, n);
        }
        let word = |c: char| c.is_alphanumeric() || c == '_' || !spell(c).is_empty();
        if !word(self.chars[i].c) {
            return (i, i + 1);
        }
        let mut a = i;
        while a > 0 && self.joined(a - 1) && word(self.chars[a - 1].c) {
            a -= 1;
        }
        let mut b = i + 1;
        while b < n && self.joined(b - 1) && word(self.chars[b].c) {
            b += 1;
        }
        (a, b)
    }

    /// The line around character `i`
    pub fn line_range(&self, i: usize) -> (usize, usize) {
        if self.lines.is_empty() {
            return (0, 0);
        }
        let l = &self.lines[self.line_of(i)];
        (l.start as usize, l.end as usize)
    }

    /// The caret one line up or down from `c`, about level with it
    pub fn caret_line(&self, c: Caret, down: bool) -> Option<Caret> {
        if self.lines.is_empty() {
            return None;
        }
        let i = c.min(self.chars.len().saturating_sub(1));
        let l = self.line_of(i);
        let target = if down { l + 1 } else { l.checked_sub(1)? };
        let line = self.lines.get(target)?;
        let x = if c < self.chars.len() { self.chars[c].r[0] } else { self.chars[i].r[2] };
        let (s, e) = (line.start as usize, line.end as usize);
        Some(self.chars[s..e].iter().position(|ch| (ch.r[0] + ch.r[2]) / 2. > x).map_or(e, |k| s + k).max(s))
    }

    /// The boxes to highlight for characters `a..b`: one per line they touch
    pub fn rects(&self, a: usize, b: usize) -> Vec<[f32; 4]> {
        let mut out = self.line_boxes(a, b);
        // Lines of one block meet: the white between them (less than about half a line) is
        // filled, so a selection is one shape at any zoom, not stripes
        for k in 1..out.len() {
            let (a, b) = (out[k - 1], out[k]);
            let gap = b[1] - a[3];
            let level = a[2] > a[0] && b[2] > b[0] && a[0] < b[2] && b[0] < a[2];
            if level && gap > 0. && gap < 0.6 * (a[3] - a[1]).min(b[3] - b[1]) {
                out[k - 1][3] = b[1];
            }
        }
        out
    }

    /// Each line's own box for characters `a..b` (what a mark on the words covers: an underline
    /// goes under each line, not in the gap below it)
    pub fn line_boxes(&self, a: usize, b: usize) -> Vec<[f32; 4]> {
        let b = b.min(self.chars.len());
        if a >= b {
            return Vec::new();
        }
        let mut out = Vec::new();
        let first = self.line_of(a);
        for line in &self.lines[first..] {
            let (s, e) = ((line.start as usize).max(a), (line.end as usize).min(b));
            if line.start as usize >= b {
                break;
            }
            if s >= e {
                continue;
            }
            let r = self.chars[s..e].iter().fold(self.chars[s].r, |acc, c| union(acc, c.r));
            // The line's full height, so a selection reads as one band
            out.push(if line.vertical { [line.r[0], r[1], line.r[2], r[3]] } else { [r[0], line.r[1], r[2], line.r[3]] });
        }
        out
    }
}

/// The first index in `0..n` for which `before` is false (`before` is true then false)
fn bisect(n: usize, before: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if before(mid) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_title_is_shown_only_when_it_is_one() {
        assert_eq!(tidy_title("  Planck 2018 results.\n VI. Cosmological   parameters "), "Planck 2018 results. VI. Cosmological parameters");
        for junk in ["", "  ", "untitled", "Untitled", "Microsoft Word - thesis.docx", "paper.pdf", "main.tex", "PDF32000.book", "/tmp/x/out", "C:\\docs\\a b", "--", "Document"] {
            assert_eq!(tidy_title(junk), "", "{junk:?}");
        }
        assert_eq!(tidy_title("PDF Reference, sixth edition"), "PDF Reference, sixth edition");
        assert_eq!(tidy_title("James B. Eads"), "James B. Eads");
        assert_eq!(tidy_title("Version 1.2"), "Version 1.2");
        let long = "word ".repeat(80);
        let t = tidy_title(&long);
        assert!(t.ends_with('…') && t.chars().count() <= 160, "{t}");
    }

    use super::*;

    /// Characters set in a monospaced 10 pt face, 6 pt apart, a line 12 pt high from `top`
    fn set(s: &str, x: f32, top: f32) -> Vec<Glyph> {
        let mut out = Vec::new();
        let mut space = false;
        for (i, c) in s.chars().enumerate() {
            let x0 = x + i as f32 * 6.;
            if c == ' ' {
                space = true;
                continue;
            }
            out.push(Glyph { c, r: [x0, top, x0 + 5.5, top + 12.], flags: if space { SPACE_BEFORE } else { 0 } });
            space = false;
        }
        out
    }

    fn page(lines: &[(&str, f32, f32)]) -> PageText {
        let g: Vec<Glyph> = lines.iter().flat_map(|(s, x, y)| set(s, *x, *y)).collect();
        PageText::build(600., 800., &g)
    }

    #[test]
    fn words_get_spaces_and_wrapped_lines_run_on() {
        let p = page(&[
            ("The quick brown fox jumps", 50., 100.),
            ("over the lazy dog and runs", 50., 114.),
            ("away.", 50., 128.),
            ("Next paragraph.", 50., 150.),
        ]);
        assert_eq!(p.text, "The quick brown fox jumps over the lazy dog and runs away.\nNext paragraph.");
        assert_eq!(p.copy(3, 8), "quick");
        assert_eq!(p.copy(0, p.chars.len()), p.text);
    }

    #[test]
    fn spaces_come_from_gaps_when_the_page_has_none() {
        // Words placed one by one, no space characters
        let mut g = set("Hello", 50., 100.);
        g.extend(set("world", 50. + 5. * 6. + 4., 100.));
        let p = PageText::build(600., 800., &g);
        assert_eq!(p.text, "Hello world");
        // Kerning-sized gaps don't make spaces
        let mut g = set("ab", 50., 100.);
        g.extend(set("cd", 50. + 12. + 0.5, 100.));
        assert_eq!(PageText::build(600., 800., &g).text, "abcd");
    }

    #[test]
    fn short_lines_end_with_a_line_break() {
        // (A full line runs on into the next: "short" ends that paragraph)
        let p = page(&[("Title", 50., 100.), ("A line that is quite long", 50., 114.), ("short", 50., 128.)]);
        assert_eq!(p.text, "Title\nA line that is quite long short");
        // A sentence ends a full line and the next is set in: a new paragraph
        let p = page(&[("This ends a sentence.", 50., 100.), ("New paragraph set in", 62., 114.), ("and done", 50., 128.)]);
        assert_eq!(p.text, "This ends a sentence.\nNew paragraph set in and done");
    }

    #[test]
    fn words_split_by_a_hyphen_at_a_line_end_are_joined() {
        let p = page(&[("a long long docu-", 50., 100.), ("ment and a well-", 50., 114.), ("known well-known", 50., 128.)]);
        // "docu-ment": joined; "well-known" is written whole on the page, so its hyphen stays
        assert_eq!(p.text, "a long long document and a well-known well-known");
        // The hyphen is still a character (it's drawn and can be selected), it just copies as nothing
        let hy = p.chars.iter().position(|c| c.c == '-').unwrap();
        assert_eq!(p.chars[hy].len, 0);
        // A capital after the break (a double name): the hyphen stays, the halves are joined
        let p = page(&[("see Smith-", 50., 100.), ("Jones et al.", 50., 114.)]);
        assert_eq!(p.text, "see Smith-Jones et al.");
        // A dash after a space isn't a broken word
        let p = page(&[("first part and -", 50., 100.), ("second part here", 50., 114.)]);
        assert_eq!(p.text, "first part and - second part here");
    }

    #[test]
    fn two_columns_are_read_one_after_the_other() {
        // Drawn line by line across both columns, as some PDFs do
        let mut g = Vec::new();
        // Columns of prose are wide (here 40 characters, 20 line heights)
        let left = ["Left column one goes on as prose does here", "Left column two goes on as prose does here", "Left column end."];
        let right = ["Right column one goes on as prose does too", "Right column two goes on as prose does too", "Right column end."];
        for (i, (l, r)) in left.iter().zip(right).enumerate() {
            let y = 200. + i as f32 * 14.;
            g.extend(set(l, 50., y));
            g.extend(set(r, 330., y));
        }
        // A title across both, drawn last
        g.extend(set("A Title Across The Page", 200., 150.));
        let p = PageText::build(600., 800., &g);
        assert_eq!(
            p.text,
            "A Title Across The Page\nLeft column one goes on as prose does here Left column two goes on as prose does here Left column end.\nRight column one goes on as prose does too Right column two goes on as prose does too Right column end."
        );
    }

    #[test]
    fn numbers_and_labels_beside_lines_are_read_with_them() {
        // A list's numbers in their own strip: not a column
        let p = page(&[
            ("1", 50., 100.),
            ("Introduction to the subject at hand", 80., 100.),
            ("2", 50., 114.),
            ("Methods used throughout this work", 80., 114.),
        ]);
        assert_eq!(p.text, "1 Introduction to the subject at hand\n2 Methods used throughout this work");
        // Contents with dot leaders and page numbers: a line each
        let p = page(&[("Scope . . . . . . . . 4", 50., 100.), ("Terms . . . . . . . . 9", 50., 114.), ("Notation          12", 50., 128.)]);
        assert_eq!(p.text, "Scope . . . . . . . . 4\nTerms . . . . . . . . 9\nNotation 12");
    }

    #[test]
    fn a_paragraph_continues_into_the_next_column() {
        let p = page(&[("the paragraph goes", 50., 200.), ("on and on until the", 50., 214.), ("and ends here.", 320., 200.), ("New one.", 335., 214.)]);
        assert_eq!(p.text, "the paragraph goes on and on until the and ends here.\nNew one.");
    }

    #[test]
    fn a_footnote_in_smaller_type_is_not_run_into_the_text() {
        let mut g = set("body text that fills the", 50., 100.);
        g.extend(set("line all the way across", 50., 114.));
        // 10 pt type, 0.83 of the body's
        for (i, c) in "1A footnote here.".chars().enumerate() {
            if c != ' ' {
                let x = 50. + i as f32 * 5.;
                g.push(Glyph { c, r: [x, 140., x + 4.5, 150.], flags: 0 });
            }
        }
        let p = PageText::build(600., 800., &g);
        assert!(p.text.starts_with("body text that fills the line all the way across\n1A"), "{}", p.text);
    }

    #[test]
    fn a_footnote_a_point_smaller_below_a_gap_is_apart_but_text_past_a_figure_runs_on() {
        let mut g = set("body text that fills the", 50., 100.);
        g.extend(set("line all the way across", 50., 114.));
        // 11 pt type under 12 pt, below a gap, as an A&A footnote at a column's foot
        let foot = |g: &mut Vec<Glyph>, s: &str, y: f32| {
            for (i, c) in s.chars().enumerate() {
                if c != ' ' {
                    let x = 50. + i as f32 * 5.5;
                    g.push(Glyph { c, r: [x, y, x + 5., y + 11.], flags: if s[..s.char_indices().nth(i).unwrap().0].ends_with(' ') { SPACE_BEFORE } else { 0 } });
                }
            }
        };
        foot(&mut g, "7We use roman letters", 160.);
        let p = PageText::build(600., 800., &g);
        assert!(p.text.starts_with("body text that fills the line all the way across\n7We"), "{}", p.text);
        // The same size of type going on below a gap (a figure between): one paragraph
        let mut g = set("body text that fills the", 50., 100.);
        g.extend(set("line all the way across", 50., 114.));
        g.extend(set("and goes on after it", 50., 300.));
        let p = PageText::build(600., 800., &g);
        assert!(p.text.contains("across and goes"), "{}", p.text);
    }

    /// A page cut from a real PDF (tests/glyphs: what `folio-engine-probe glyphs` prints)
    fn real(src: &str) -> PageText {
        let mut lines = src.lines().filter(|l| !l.starts_with('#'));
        let size: Vec<f32> = lines.next().unwrap().split(' ').skip(1).map(|v| v.parse().unwrap()).collect();
        let g: Vec<Glyph> = lines
            .map(|l| {
                let f: Vec<&str> = l.split(' ').collect();
                let c = if f[0] == "_" { ' ' } else { f[0].chars().next().unwrap() };
                let n: Vec<f32> = f[1..5].iter().map(|v| v.parse().unwrap()).collect();
                Glyph { c, r: [n[0], n[1], n[2], n[3]], flags: f[5].parse().unwrap() }
            })
            .collect();
        PageText::build(size[0], size[1], &g)
    }

    #[test]
    fn an_exponent_over_a_subscript_reads_whole_and_finds() {
        // paper.pdf p. 11: χ, an exponent 2, and under it the subscript "eff", with line breaks
        // pdfium made up where the baseline shifts
        let p = real(include_str!("../tests/glyphs/exponent-over-subscript.txt"));
        assert!(p.text.contains("give χ2eff = 0."), "{}", p.text);
        assert!(!p.text.contains("χ 2") && !p.text.contains("χ e"), "{}", p.text);
    }

    #[test]
    fn a_stacked_fraction_reads_word_by_word() {
        // spec.pdf p. 134: miterLength over a bar over lineWidth = 1 over sin(φ/2)
        let p = real(include_str!("../tests/glyphs/fraction.txt"));
        assert!(p.text.contains("miterLength"), "{}", p.text);
        assert!(p.text.contains("lineWidth"), "{}", p.text);
        assert!(p.text.contains("sin"), "{}", p.text);
        let numer = p.text.find("miterLength").unwrap();
        assert!(numer < p.text.find("lineWidth").unwrap(), "numerator first: {}", p.text);
    }

    #[test]
    fn tables_copy_row_by_row_with_tabs() {
        // spec.pdf p. 104, Table 40: Key, Type, Value; a value wraps onto a second line
        let p = real(include_str!("../tests/glyphs/key-type-value-table.txt"));
        assert!(p.text.contains("Key\tType\tValue\n"), "{}", p.text);
        assert!(
            p.text.contains("C0\tarray\t(Optional) An array of n numbers that shall define the function result when x = 0.0. Default value: [0.0].\nC1\tarray"),
            "{}",
            p.text
        );
        assert!(p.text.contains("\nN\tnumber\t(Required) The interpolation exponent."), "{}", p.text);
        // paper.pdf p. 15, Table 1: six columns of numbers, one row each
        let p = real(include_str!("../tests/glyphs/numbers-table.txt"));
        assert!(p.text.contains("Parameter\tPlik best fit\tPlik [1]\tCamSpec [2]\t([2] − [1])/σ1\tCombined\n"), "{}", p.text);
        assert!(p.text.contains("0.022383\t0.02237 ± 0.00015\t0.02229 ± 0.00015\t−0.5\t0.02233 ± 0.00015\n"), "{}", p.text);
    }

    #[test]
    fn a_line_end_hyphen_stays_in_a_compound_and_goes_in_a_broken_word() {
        // Justified: every line reaches the right edge
        let p = page(&[
            ("the polarization of sensitive ones, polariza-", 50., 100.),
            ("tion here and so on for the polarization-", 50., 114.),
            ("sensitive ones and so on and on for an end-of-", 50., 128.),
            ("line marker and so on and so on and a two-", 50., 142.),
            ("element array and two element arrays and so", 50., 156.),
        ]);
        // "polariza-tion": "tion" isn't a word of its own; "polarization-sensitive": both halves
        // are; "end-of-line": already a compound; "two-element": both are words
        assert!(p.text.contains("polarization here"), "{}", p.text);
        assert!(p.text.contains("polarization-sensitive"), "{}", p.text);
        assert!(p.text.contains("end-of-line"), "{}", p.text);
        assert!(p.text.contains("two-element"), "{}", p.text);
        // Broken at one hyphen of a longer compound: the hyphen stays (VERIFY-M4 L-2)
        let p = page(&[
            ("lists the results for the many polarization-", 50., 100.),
            ("sensitive-bolometer-only maps and the end-", 50., 114.),
            ("of-line markers and so on for the rest of it", 50., 128.),
        ]);
        assert!(p.text.contains("polarization-sensitive-bolometer-only"), "{}", p.text);
        assert!(p.text.contains("end-of-line"), "{}", p.text);
        // In capitals, joined when the page writes the whole word
        let p = page(&[
            ("the IA32_INTERRUPT_SSP_TABLE field and the IA32_INTER-", 50., 100.),
            ("RUPT_SSP_TABLE_ADDR field must be set to it for us", 50., 114.),
        ]);
        assert!(p.text.contains("IA32_INTERRUPT_SSP_TABLE_ADDR"), "{}", p.text);
        // ...and when it doesn't, as a lowercase word would be; inside a compound, the last part
        let p = page(&[
            ("for the field and the other one IA32_INTER-", 50., 100.),
            ("RUPT_SSP field and the notification for it", 50., 114.),
        ]);
        assert!(p.text.contains("IA32_INTERRUPT_SSP"), "{}", p.text);
        let p = page(&[
            ("the interrupt and then it sends us a user-inter-", 50., 100.),
            ("rupt notification for it and so on", 50., 114.),
        ]);
        assert!(p.text.contains("user-interrupt notification"), "{}", p.text);
        // pdfium's own break hyphen (code 2) and a soft hyphen are decided the same way
        let mut g = set("a docu", 50., 100.);
        g.push(Glyph { c: '-', r: [86., 100., 90., 112.], flags: SOFT_HYPHEN });
        g.extend(set("ment and non\u{ad}negative", 50., 114.));
        let p = PageText::build(600., 800., &g);
        assert_eq!(p.text, "a document and non-negative", "a soft hyphen inside a line is drawn, so it copies");
    }

    #[test]
    fn a_ragged_right_paragraph_runs_on_but_short_lines_stay() {
        // Not justified: lines end where words stop fitting (the next line's first word is longer
        // than the room left), so they run on; a short line followed by a word that would have
        // fitted is a real break
        let p = page(&[
            ("words that wrap at the end of a line", 50., 100.),
            ("because the next one is wide", 50., 114.),
            ("extraordinarily long and so on until", 50., 128.),
            ("the end.", 50., 142.),
            ("Short line", 50., 156.),
            ("and more", 50., 170.),
        ]);
        assert!(p.text.starts_with("words that wrap at the end of a line because the next one is wide extraordinarily long"), "{}", p.text);
        assert!(p.text.contains("Short line\nand more"), "{}", p.text);
    }

    #[test]
    fn two_short_lines_alone_keep_their_break() {
        // A signature set apart from the text above it: the name and the title under it
        let p = page(&[
            ("The end of the foreword, which runs across the page and stops here.", 50., 100.),
            ("Lawrence Friedl", 360., 200.),
            ("NASA Earth Science", 360., 214.),
        ]);
        assert!(p.text.ends_with("Lawrence Friedl\nNASA Earth Science"), "{:?}", p.text);
        // Two lines that are a wrapped paragraph still run on
        let p = page(&[
            ("The end of the foreword, which runs across the page and stops here.", 50., 100.),
            ("A short paragraph whose first line wraps", 50., 200.),
            ("onto a second.", 50., 214.),
        ]);
        assert!(p.text.ends_with("first line wraps onto a second."), "{:?}", p.text);
    }

    #[test]
    fn spaces_pdfium_made_up_count_only_where_there_is_a_gap() {
        let g = vec![
            Glyph { c: 'h', r: [50., 100., 56., 112.], flags: 0 },
            Glyph { c: ' ', r: [0.; 4], flags: GENERATED },
            Glyph { c: '2', r: [56., 96., 59.5, 104.], flags: 0 },
            Glyph { c: ' ', r: [0.; 4], flags: GENERATED },
            Glyph { c: 'v', r: [64., 100., 70., 112.], flags: 0 },
        ];
        assert_eq!(PageText::build(600., 800., &g).text, "h2 v");
    }

    #[test]
    fn a_page_turned_sideways_or_over_reads_from_its_first_line() {
        // Three lines of text running down the page (a quarter turn clockwise): the first line is
        // the rightmost
        let mut g = Vec::new();
        for (k, line) in ["first line", "second line", "third line"].iter().enumerate() {
            let x = 300. - k as f32 * 16.;
            for (i, c) in line.chars().enumerate() {
                let y = 100. + i as f32 * 6.;
                g.push(if c == ' ' { Glyph { c, r: [0.; 4], flags: 0 } } else { Glyph { c, r: [x, y, x + 12., y + 5.5], flags: ROTATED } });
            }
        }
        let p = PageText::build(600., 800., &g);
        assert_eq!(p.text, "first line second line third line", "full lines of one paragraph, in order");
        assert!(p.lines.iter().all(|l| l.vertical));
        // A press below the middle of "first" lands after it
        let f = p.chars[4].r;
        assert_eq!(p.hit((f[0] + f[2]) / 2., f[3] + 1.), Some(5));
        // Upside down: drawn left from the right, lines going up
        let mut g = Vec::new();
        for (k, line) in ["one", "two"].iter().enumerate() {
            let y = 700. - k as f32 * 14.;
            for (i, c) in line.chars().enumerate() {
                let x = 500. - i as f32 * 6.;
                g.push(Glyph { c, r: [x - 5.5, y - 12., x, y], flags: ROTATED });
            }
        }
        assert_eq!(PageText::build(600., 800., &g).text, "one two");
    }

    #[test]
    fn a_page_with_more_characters_than_a_page_holds_says_how_many_were_left_out() {
        let g: Vec<Glyph> = (0..MAX_CHARS + 25)
            .map(|i| {
                let (x, y) = ((i % 500) as f32 * 1.2, (i / 500) as f32 * 2.);
                Glyph { c: 'x', r: [x, y, x + 1., y + 1.8], flags: 0 }
            })
            .collect();
        let p = PageText::build(600., 800., &g);
        assert_eq!(p.chars.len(), MAX_CHARS);
        assert_eq!(p.clipped, 25);
        // And it crosses to the app within a frame
        use crate::protocol::Message;
        let m = crate::protocol::FromWorker::Text { doc: 1, page: 0, text: Box::new(p) };
        assert!(m.encode().len() < crate::protocol::MAX_FRAME, "{} bytes", m.encode().len());
    }

    #[test]
    fn ligatures_copy_as_letters() {
        let mut g = set("e", 50., 100.);
        g.push(Glyph { c: '\u{fb01}', r: [56., 100., 61.5, 112.], flags: 0 });
        g.extend(set("ld", 62., 100.));
        let p = PageText::build(600., 800., &g);
        assert_eq!(p.text, "efild");
        assert_eq!(p.chars.len(), 4);
        assert_eq!(p.copy(1, 2), "fi");
        assert_eq!(p.chars_of(1, 3), (1, 2), "a match inside the ligature covers it");
    }

    #[test]
    fn superscripts_stay_on_their_line() {
        let mut g = set("Smith", 50., 100.);
        g.push(Glyph { c: '2', r: [80.5, 97., 84., 104.], flags: 0 });
        g.extend(set(" and", 84., 100.));
        let p = PageText::build(600., 800., &g);
        assert_eq!(p.lines.len(), 1);
        assert_eq!(p.text, "Smith2 and");
    }

    #[test]
    fn hits_land_between_the_nearest_characters() {
        let p = page(&[("one two", 50., 100.), ("three four", 50., 114.)]);
        // Left half of 't' in "two" (x 74..79.5): before it
        assert_eq!(p.hit(75., 105.), Some(3));
        assert_eq!(p.hit(78., 105.), Some(4));
        // Past a line's end: its end; far below everything: the last line
        assert_eq!(p.hit(300., 105.), Some(6));
        assert_eq!(p.hit(300., 500.), Some(15));
        assert_eq!(p.hit(10., 500.), Some(6), "the start of the nearest line");
        assert!(p.over_text(60., 118.));
        assert!(!p.over_text(60., 160.));
    }

    #[test]
    fn words_and_lines_around_a_character() {
        let p = page(&[("hello, world", 50., 100.), ("again", 50., 114.)]);
        assert_eq!(p.word_at(1), (0, 5));
        assert_eq!(p.copy(0, 5), "hello");
        assert_eq!(p.word_at(5), (5, 6), "punctuation alone");
        assert_eq!(p.line_range(7), (0, 11));
        assert_eq!(p.line_range(11), (11, 16));
        assert_eq!(p.caret_line(2, true), Some(13));
        assert_eq!(p.caret_line(13, false), Some(2));
        assert_eq!(p.caret_line(13, true), None);
    }

    #[test]
    fn a_selection_is_one_band_per_line() {
        let p = page(&[("one two", 50., 100.), ("three four", 50., 114.)]);
        let r = p.rects(4, 11);
        assert_eq!(r.len(), 2);
        // Boxes are kept on the page's 16-bit grid (within 0.01 pt here)
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01);
        assert!(near(r[0], [80., 100., 91.5, 112.]), "{:?}", r[0]);
        assert!(near(r[1], [50., 114., 79.5, 126.]), "{:?}", r[1]);
        assert!(p.rects(3, 3).is_empty());
    }

    #[test]
    fn a_page_without_text_has_none() {
        let p = PageText::build(600., 800., &[]);
        assert!(p.is_empty());
        assert_eq!(p.hit(10., 10.), None);
        assert_eq!(p.copy(0, 5), "");
        assert_eq!(p.offs, vec![0]);
    }

    #[test]
    fn rotated_margin_text_is_its_own_line() {
        let mut g = set("Body text here", 100., 100.);
        for (i, c) in "arXiv".chars().enumerate() {
            let y = 400. - i as f32 * 6.;
            g.push(Glyph { c, r: [20., y - 5.5, 32., y], flags: ROTATED });
        }
        let p = PageText::build(600., 800., &g);
        assert_eq!(p.lines.len(), 2);
        assert!(p.text.contains("arXiv"), "{}", p.text);
        assert!(p.text.contains("Body text here"));
    }

    /// A run of letters going up the page (as a margin stamp is drawn): bottom to top from `y`,
    /// each `step` apart, a space where the text has one
    fn upward(s: &str, x: f32, y: f32, step: f32) -> Vec<Glyph> {
        let mut out = Vec::new();
        let mut space = false;
        let mut at = y;
        for c in s.chars() {
            if c == ' ' {
                space = true;
                at -= step;
                continue;
            }
            out.push(Glyph { c, r: [x, at - 5., x + 9., at], flags: ROTATED | if space { SPACE_BEFORE } else { 0 } });
            space = false;
            at -= step + 1.3;
        }
        out
    }

    #[test]
    fn a_sideways_stamp_comes_after_the_page_and_tracked_capitals_stay_whole() {
        // arXiv's stamp up the left margin, beside an abstract: the abstract reads through, the
        // stamp comes after it (VERIFY-M4 L-7)
        let mut g = set("We present results from the final mission and", 60., 100.);
        g.extend(set("combine them with the lensing reconstruction to", 60., 114.));
        g.extend(set("improve the measurement of the optical depth.", 60., 128.));
        g.extend(upward("arXiv:1807 v4", 20., 150., 5.));
        let p = PageText::build(600., 800., &g);
        assert!(p.text.contains("lensing reconstruction to improve the"), "{}", p.text);
        assert!(p.text.ends_with("depth.\narXiv:1807 v4"), "{}", p.text);
        // Capitals set with tracking: one word, its letters 1.3 apart (VERIFY-M4 L-4, "E ARTH")
        let p = PageText::build(600., 800., &upward("EARTH AS ART", 20., 160., 5.));
        assert_eq!(p.text, "EARTH AS ART");
    }
}
