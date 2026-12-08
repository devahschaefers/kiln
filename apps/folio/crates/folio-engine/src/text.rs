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

use std::collections::HashSet;

/// A character drawn rotated (vertical text, a margin note): its run keeps the page's order
pub const ROTATED: u8 = 1;
/// The page had a space (or a gap pdfium marked) before this character
pub const SPACE_BEFORE: u8 = 2;
/// A hyphen put there only to break a word at the line's end: never copied
pub const SOFT_HYPHEN: u8 = 4;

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

/// Order runs into regions, top to bottom and column by column (an X-Y cut). The page is cut
/// into bands at white gaps across it; neighbouring bands that share a gutter are one band again
/// (two columns whose paragraph breaks happen to line up), and a band with a gutter is cut into
/// its columns, each ordered the same way. A band with neither is a region.
fn xy_cut(items: Vec<usize>, runs: &[Run], line_h: f32, out: &mut Vec<Vec<usize>>) {
    if items.len() <= 1 {
        if !items.is_empty() {
            out.push(items);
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
    let cuts = gaps(&items, runs, 1, 3, 0.5 * line_h);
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
                let (left, right): (Vec<usize>, Vec<usize>) = band.into_iter().partition(|&i| mid(i, 0) < x);
                xy_cut(left, runs, line_h, out);
                xy_cut(right, runs, line_h, out);
            }
            None if whole => out.push(band),
            None => xy_cut(band, runs, line_h, out),
        }
    }
}

/// A line being laid out: its characters (indices into the glyphs), left to right
struct Line {
    glyphs: Vec<usize>,
    r: [f32; 4],
    band: f32,
    vertical: bool,
}

/// The lines of a region: runs on one baseline joined, top to bottom
fn region_lines(region: &[usize], runs: &[Run], glyphs: &[Glyph]) -> Vec<Line> {
    let mut order: Vec<usize> = region.to_vec();
    order.sort_by(|&a, &b| {
        let (ra, rb) = (&runs[a], &runs[b]);
        (ra.band[1] + ra.band[3]).total_cmp(&(rb.band[1] + rb.band[3]))
    });
    // Each line: its runs, box, band, vertical
    type Building = (Vec<usize>, [f32; 4], [f32; 4], bool);
    let mut lines: Vec<Building> = Vec::new();
    for i in order {
        let run = &runs[i];
        if !run.vertical {
            if let Some(l) = lines.last_mut().filter(|l| !l.3) {
                let bh = h(&l.2).min(h(&run.band)).max(0.1);
                if y_overlap(&l.2, &run.band) >= 0.4 * bh {
                    l.0.extend(&run.glyphs);
                    l.1 = union(l.1, run.r);
                    if h(&run.band) > h(&l.2) {
                        l.2 = run.band;
                    }
                    continue;
                }
            }
        }
        lines.push((run.glyphs.clone(), run.r, run.band, run.vertical));
    }
    lines
        .into_iter()
        .map(|(mut g, r, band, vertical)| {
            if !vertical {
                g.sort_by(|&a, &b| (glyphs[a].r[0] + glyphs[a].r[2]).total_cmp(&(glyphs[b].r[0] + glyphs[b].r[2])));
            }
            Line { glyphs: g, r, band: h(&band).max(0.1), vertical }
        })
        .collect()
}

/// Words written with a hyphen somewhere on the page ("well-known"), lowercased: a word split
/// at a line's end that's also written whole with its hyphen keeps it
fn hyphenated_words(lines: &[Vec<Line>], glyphs: &[Glyph]) -> HashSet<String> {
    let mut set = HashSet::new();
    for l in lines.iter().flatten() {
        let mut word = String::new();
        let mut has_hyphen = false;
        let mut prev: Option<usize> = None;
        let flush = |w: &mut String, hy: &mut bool, set: &mut HashSet<String>| {
            if *hy && !w.ends_with('-') && !w.starts_with('-') {
                set.insert(w.to_lowercase());
            }
            w.clear();
            *hy = false;
        };
        for &gi in &l.glyphs {
            let g = &glyphs[gi];
            let gap = prev.is_some_and(|p| g.flags & SPACE_BEFORE != 0 || g.r[0] - glyphs[p].r[2] > 0.15 * l.band);
            if gap || !(g.c.is_alphanumeric() || g.c == '-') {
                flush(&mut word, &mut has_hyphen, &mut set);
            }
            if g.c.is_alphanumeric() || g.c == '-' {
                has_hyphen |= g.c == '-';
                word.push(g.c);
            }
            prev = Some(gi);
        }
        flush(&mut word, &mut has_hyphen, &mut set);
    }
    set
}

/// The letters just before position `end` in `s` (the word a hyphen ends)
fn word_before(s: &str) -> String {
    let w: Vec<char> = s.chars().rev().take_while(|c| c.is_alphabetic()).collect();
    w.into_iter().rev().collect()
}

impl PageText {
    /// Lay out a page's characters (in the order the page draws them) for reading and copying
    pub fn build(w: f32, h_pt: f32, glyphs: &[Glyph]) -> PageText {
        // Spaces only mark the gap before the next character; controls are dropped
        let mut gs: Vec<Glyph> = Vec::with_capacity(glyphs.len());
        let mut space = false;
        for g in glyphs {
            if g.c.is_whitespace() || g.c == '\u{fffe}' || g.c == '\u{feff}' {
                space = true;
                continue;
            }
            if g.c.is_control() || g.r[2] < g.r[0] || g.r[3] < g.r[1] {
                continue;
            }
            let mut g = *g;
            if space {
                g.flags |= SPACE_BEFORE;
            }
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
        xy_cut((0..runs.len()).collect(), &runs, line_h, &mut regions);
        let regions: Vec<Vec<Line>> = regions.iter().map(|r| region_lines(r, &runs, &gs)).collect();
        let compounds = hyphenated_words(&regions, &gs);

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
                for (k, &gi) in line.glyphs.iter().enumerate() {
                    let g = &gs[gi];
                    if k > 0 {
                        let p = &gs[line.glyphs[k - 1]];
                        let gap = if line.vertical { (g.r[1] - p.r[3]).max(p.r[1] - g.r[3]) } else { g.r[0] - p.r[2] };
                        let w = if line.vertical { g.r[2] - g.r[0] } else { line.band };
                        if g.flags & SPACE_BEFORE != 0 || gap > 0.15 * w {
                            text.push(' ');
                        }
                    }
                    page.offs.push(text.len() as u32);
                    let at = text.len();
                    let soft = g.flags & SOFT_HYPHEN != 0 && k + 1 < line.glyphs.len();
                    if !soft {
                        match spell(g.c) {
                            "" => text.push(g.c),
                            s => text.push_str(s),
                        }
                    }
                    page.chars.push(TChar { c: g.c, r: g.r, len: (text.len() - at) as u8 });
                }
                let end = page.chars.len() as u32;
                page.lines.push(TLine { start, end, r: line.r, vertical: line.vertical });

                // Between this line and the next: a space if the line runs on (it reaches the
                // region's right edge), else a line break
                let next = region.get(li + 1).or_else(|| regions.get(ri + 1).and_then(|r| r.first()));
                let Some(next) = next else { continue };
                let last_region_line = li + 1 == region.len();
                let last = &gs[*line.glyphs.last().unwrap()];
                let first = &gs[next.glyphs[0]];
                let full = !line.vertical && !next.vertical && many && line.r[2] >= right - 1.5 * line.band;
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
                let runs_on = full && similar && !leaders && !set_off && !item && !(ends_sentence && (last_region_line || indented));
                let soft = last.flags & SOFT_HYPHEN != 0 || last.c == '\u{00ad}';
                if is_hyphen(last.c) && (runs_on || soft) {
                    let own = page.chars.last().map_or(0, |c| c.len as usize);
                    let before = &text[..text.len() - own];
                    if soft || before.ends_with(|c: char| c.is_alphanumeric()) {
                        // A word broken at the line's end: joined again, without the hyphen if
                        // it's only there for the break (a lowercase letter follows, and the page
                        // doesn't write the word with a hyphen elsewhere: "well-known")
                        let before = word_before(before);
                        let after: String = next
                            .glyphs
                            .iter()
                            .enumerate()
                            .take_while(|(k, &i)| gs[i].c.is_alphabetic() && (*k == 0 || gs[i].flags & SPACE_BEFORE == 0))
                            .map(|(_, &i)| gs[i].c)
                            .collect();
                        let compound = compounds.contains(&format!("{before}-{after}").to_lowercase());
                        if soft || (first.c.is_lowercase() && !before.is_empty() && !compound) {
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
        let past = |c: &TChar| if line.vertical { (c.r[1] + c.r[3]) / 2. > y } else { (c.r[0] + c.r[2]) / 2. > x };
        Some(self.chars[s..e].iter().position(past).map_or(e, |k| s + k))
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
        let left = ["Left column one", "Left column two", "Left column end."];
        let right = ["Right column one", "Right column two", "Right column end."];
        for (i, (l, r)) in left.iter().zip(right).enumerate() {
            let y = 200. + i as f32 * 14.;
            g.extend(set(l, 50., y));
            g.extend(set(r, 320., y));
        }
        // A title across both, drawn last
        g.extend(set("A Title Across The Page", 200., 150.));
        let p = PageText::build(600., 800., &g);
        assert_eq!(
            p.text,
            "A Title Across The Page\nLeft column one Left column two Left column end.\nRight column one Right column two Right column end."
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
        assert_eq!(r[0], [80., 100., 91.5, 112.]);
        assert_eq!(r[1], [50., 114., 79.5, 126.]);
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
}
