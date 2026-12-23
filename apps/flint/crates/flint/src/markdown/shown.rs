//! One line as it is drawn: its text with the markers the caret isn't on
//! left out, and the map between that and the source.

use super::parse::{Doc, Kind, Line, Mark, Style, MARKER};
use std::ops::Range;

/// A tab is drawn as this
const TAB: &str = "    ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    /// Drawn as it is
    Same,
    Tab,
    /// Left out; `true` when it comes before the text it formats
    Hidden(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Segment {
    source: Range<usize>,
    drawn: Range<usize>,
    piece: Piece,
}

/// A line's text after its quote and list markers. Offsets into the source
/// count from the start of that text, so the line can move without changing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    pub text: String,
    /// Runs of one style, by length, covering `text`
    pub runs: Vec<(usize, Style)>,
    segments: Vec<Segment>,
}

impl Shown {
    /// `caret`: where the caret is, if the text has it. Markers of whatever
    /// it's on or in are drawn.
    pub fn new(md: &str, doc: &Doc, line: &Line, caret: Option<usize>) -> Shown {
        let mut out = Shown::default();
        let range = line.content..line.range.end;
        let on = |owner: &Range<usize>| caret.is_some_and(|c| owner.start <= c && c <= owner.end);
        match &line.kind {
            Kind::Fence { block, .. } => {
                out.whole_line(md, &range, on(block));
                return out;
            }
            Kind::Rule => {
                out.whole_line(md, &range, on(&line.range));
                return out;
            }
            _ => {}
        }
        let mut at = range.start;
        for Mark { range: mark, owner, opens } in doc.marks_in(&range) {
            // Nested in one already dealt with, or on an earlier line
            let mark = mark.start.max(at)..mark.end.min(range.end);
            if mark.is_empty() {
                continue;
            }
            out.same(md, doc, &range, at..mark.start, 0);
            if on(owner) {
                out.same(md, doc, &range, mark.clone(), MARKER);
            } else {
                out.push(mark.start - range.start..mark.end - range.start, "", 0, Piece::Hidden(*opens));
            }
            at = mark.end;
        }
        out.same(md, doc, &range, at..range.end, 0);
        out
    }

    fn whole_line(&mut self, md: &str, range: &Range<usize>, show: bool) {
        let source = 0..range.len();
        if show {
            self.push(source, &md[range.clone()], MARKER, Piece::Same);
        } else {
            self.push(source, "", 0, Piece::Hidden(false));
        }
    }

    fn same(&mut self, md: &str, doc: &Doc, line: &Range<usize>, part: Range<usize>, extra: Style) {
        let mut start = part.start;
        while start < part.end {
            let style = doc.styles[start];
            let tab = md.as_bytes()[start] == b'\t';
            let mut end = start + 1;
            while !tab && end < part.end && doc.styles[end] == style && md.as_bytes()[end] != b'\t' {
                end += 1;
            }
            let source = start - line.start..end - line.start;
            // A marker keeps nothing of the look around it but its weight in the line
            let style = if extra != 0 { extra } else { style };
            if tab {
                self.push(source, TAB, style, Piece::Tab);
            } else {
                self.push(source, &md[start..end], style, Piece::Same);
            }
            start = end;
        }
    }

    fn push(&mut self, source: Range<usize>, text: &str, style: Style, piece: Piece) {
        if source.is_empty() {
            return;
        }
        let from = self.text.len();
        self.text.push_str(text);
        if !text.is_empty() {
            match self.runs.last_mut() {
                Some((len, s)) if *s == style => *len += text.len(),
                _ => self.runs.push((text.len(), style)),
            }
        }
        self.segments.push(Segment { source, drawn: from..self.text.len(), piece });
    }

    /// Where a place in the source is drawn. Inside a hidden marker, that's
    /// where the marker would be.
    pub fn to_drawn(&self, source: usize) -> usize {
        for s in &self.segments {
            if source < s.source.end {
                return match s.piece {
                    Piece::Same => s.drawn.start + source.saturating_sub(s.source.start),
                    _ => s.drawn.start,
                };
            }
        }
        self.text.len()
    }

    /// The place in the source for a place in the drawn text. Next to a hidden
    /// marker it's the side outside what the marker formats, so typing after a
    /// bold word isn't bold; after a heading's `# ` it's the text.
    pub fn to_source(&self, drawn: usize) -> usize {
        let mut best = 0;
        for s in &self.segments {
            if drawn < s.drawn.start {
                break;
            }
            match s.piece {
                Piece::Same if drawn <= s.drawn.end => best = s.source.start + drawn - s.drawn.start,
                Piece::Tab if drawn <= s.drawn.end => {
                    best = if drawn - s.drawn.start >= TAB.len() / 2 { s.source.end } else { s.source.start }
                }
                Piece::Hidden(true) if drawn == s.drawn.start => return s.source.start,
                Piece::Hidden(false) if drawn == s.drawn.start => best = s.source.end,
                _ => continue,
            }
            if drawn < s.drawn.end {
                break;
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::super::parse::{BOLD, LINK};
    use super::*;

    fn show(md: &str, line: usize, caret: Option<usize>) -> Shown {
        let doc = Doc::parse(md);
        Shown::new(md, &doc, &doc.lines[line], caret)
    }

    #[test]
    fn markers_show_only_under_the_caret() {
        let md = "a **bold** and [site](tel:1)";
        let away = show(md, 0, None);
        assert_eq!(away.text, "a bold and site");
        assert_eq!(away.runs, [(2, 0), (4, BOLD), (5, 0), (4, LINK)]);
        // Before, on and just after the bold word; the link stays as it was
        for caret in [2, 6, 10] {
            assert_eq!(show(md, 0, Some(caret)).text, "a **bold** and site", "{caret}");
        }
        assert_eq!(show(md, 0, Some(11)).text, "a bold and site");
        assert_eq!(show(md, 0, Some(12)).text, "a bold and site");
        assert_eq!(show(md, 0, Some(md.len())).text, "a bold and [site](tel:1)");
        assert_eq!(show(md, 0, Some(3)).runs[1], (2, MARKER));
    }

    #[test]
    fn heading_marker_shows_on_its_line() {
        let md = "# Title\ntext";
        assert_eq!(show(md, 0, Some(9)).text, "Title");
        assert_eq!(show(md, 0, Some(7)).text, "# Title");
        assert_eq!(show(md, 0, Some(9)).to_source(0), 2);
    }

    #[test]
    fn fences_and_rules_hide_whole() {
        let md = "```rust\nx\n```\n\n---";
        assert_eq!(show(md, 0, Some(8)).text, "```rust");
        assert_eq!(show(md, 0, None).text, "");
        assert_eq!(show(md, 2, Some(14)).text, "");
        assert_eq!(show(md, 4, None).text, "");
        assert_eq!(show(md, 4, Some(15)).text, "---");
    }

    #[test]
    fn list_and_quote_markers_are_left_to_the_layout() {
        assert_eq!(show("> - **a** b", 0, None).text, "a b");
        assert_eq!(show("- a\n  b", 1, None).text, "b");
    }

    #[test]
    fn offsets_map_both_ways() {
        // Source: é 🙂 are 2 and 4 bytes
        let md = "é **🙂x** z";
        let s = show(md, 0, None);
        assert_eq!(s.text, "é 🙂x z");
        assert_eq!(s.to_drawn(0), 0);
        assert_eq!(s.to_drawn(3), 3); // before `**`
        assert_eq!(s.to_drawn(4), 3); // inside it
        assert_eq!(s.to_drawn(5), 3); // the emoji
        assert_eq!(s.to_drawn(9), 7); // x
        assert_eq!(s.to_drawn(10), 8); // closing `**`
        assert_eq!(s.to_drawn(12), 8);
        assert_eq!(s.to_drawn(md.len()), s.text.len());
        // Outside the bold on both sides
        assert_eq!(s.to_source(3), 3);
        assert_eq!(s.to_source(7), 9);
        assert_eq!(s.to_source(8), 12);
        assert_eq!(s.to_source(s.text.len()), md.len());
    }

    #[test]
    fn every_drawn_place_maps_back_to_itself() {
        let md = "**a** *b*`c` \t[d **e**](tel:1) \\*f\\* ~~g~~**h**";
        for caret in std::iter::once(None).chain((0..=md.len()).map(Some)) {
            let s = show(md, 0, caret);
            for (i, _) in s.text.char_indices().chain([(s.text.len(), ' ')]) {
                let there = s.to_drawn(s.to_source(i));
                let in_tab = s.segments.iter().any(|t| t.piece == Piece::Tab && t.drawn.start < i && i < t.drawn.end);
                assert!(there == i || in_tab, "{caret:?} {i} → {} → {there} in {:?}", s.to_source(i), s.text);
            }
            assert_eq!(s.runs.iter().map(|r| r.0).sum::<usize>(), s.text.len());
            // The caret is never on something hidden
            if let Some(c) = caret {
                assert!(!s.segments.iter().any(|t| matches!(t.piece, Piece::Hidden(_)) && t.source.start < c && c < t.source.end));
            }
        }
    }
}
