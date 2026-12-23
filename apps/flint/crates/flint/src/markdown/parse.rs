//! Reads a message body into what the editor needs to draw it: for every
//! line, its block (heading, list item, quote, code…); for every byte, its
//! inline style; and where the markers are.

use crate::util::mailhtml::compose_events;
use pulldown_cmark::{CodeBlockKind, Event, Tag, TagEnd};
use std::ops::Range;

/// Inline styles, as bits
pub type Style = u16;
pub const BOLD: Style = 1;
pub const ITALIC: Style = 1 << 1;
pub const STRIKE: Style = 1 << 2;
pub const CODE: Style = 1 << 3;
pub const LINK: Style = 1 << 4;
pub const UNDERLINE: Style = 1 << 5;
/// Markup shown as typed: HTML tags, an image's address
pub const FAINT: Style = 1 << 6;
/// A marker shown because the caret is on it (set by `shown`, never here)
pub const MARKER: Style = 1 << 7;

/// Characters that say how text looks and aren't sent. Hidden unless the
/// caret is within `owner`, the whole thing they format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub range: Range<usize>,
    pub owner: Range<usize>,
    /// Comes before the text it formats
    pub opens: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Text,
    Heading(u8),
    /// A line of a code block; `block` is all of its source
    Code { block: Range<usize> },
    /// The ``` lines around one
    Fence { block: Range<usize>, open: bool, closed: bool },
    Rule,
}

/// What a line sits in, outermost first
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Quote,
    /// Index into [`Doc::items`]
    Item(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Its lines, last one included
    pub lines: Range<usize>,
    /// As shown and sent: a list counts from its first number whatever the
    /// source says of the rest. `None` for a bullet.
    pub number: Option<u64>,
    /// `-`, `*`, `+`, or what follows the number (`.` or `)`)
    pub mark: char,
    /// Columns in its first line of its marker and of its text
    pub mark_col: usize,
    pub text_col: usize,
}

impl Item {
    /// The marker of the item after this one
    pub fn next_marker(&self) -> String {
        match self.number {
            Some(n) => format!("{}{} ", n + 1, self.mark),
            None => format!("{} ", self.mark),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Without its line break
    pub range: Range<usize>,
    /// Where its text begins, after the quote and list markers
    pub content: usize,
    pub kind: Kind,
    pub containers: Vec<Container>,
    /// The item that begins on this line (the innermost)
    pub item: Option<usize>,
}

impl Line {
    pub fn quotes(&self) -> usize {
        self.containers.iter().filter(|c| **c == Container::Quote).count()
    }

    pub fn depth(&self) -> usize {
        self.containers.len() - self.quotes()
    }
}

#[derive(Debug, Default)]
pub struct Doc {
    pub lines: Vec<Line>,
    pub items: Vec<Item>,
    /// One per byte of the text
    pub styles: Vec<Style>,
    /// In order
    pub marks: Vec<Mark>,
}

impl Doc {
    pub fn parse(md: &str) -> Doc {
        Reader::new(md).read()
    }

    /// The line `offset` is on
    pub fn line_at(&self, offset: usize) -> usize {
        self.lines.partition_point(|l| l.range.start <= offset).saturating_sub(1)
    }

    /// The marks on a line
    pub fn marks_in(&self, range: &Range<usize>) -> &[Mark] {
        let from = self.marks.partition_point(|m| m.range.end <= range.start);
        let to = self.marks.partition_point(|m| m.range.start < range.end);
        &self.marks[from..to.max(from)]
    }
}

struct Reader<'a> {
    md: &'a str,
    doc: Doc,
}

impl<'a> Reader<'a> {
    fn new(md: &'a str) -> Self {
        let mut lines = Vec::new();
        let mut start = 0;
        for line in md.split('\n') {
            lines.push(Line {
                range: start..start + line.len(),
                content: start,
                kind: Kind::Text,
                containers: Vec::new(),
                item: None,
            });
            start += line.len() + 1;
        }
        Reader { md, doc: Doc { lines, styles: vec![0; md.len()], ..Doc::default() } }
    }

    /// The lines `range` covers, without blank ones at its end
    fn lines_of(&self, range: &Range<usize>) -> Range<usize> {
        let end = range.start + self.md[range.clone()].trim_end().len();
        self.doc.line_at(range.start)..self.doc.line_at(end.max(range.start)) + 1
    }

    fn style(&mut self, range: Range<usize>, style: Style) {
        for s in &mut self.doc.styles[range] {
            *s |= style;
        }
    }

    fn mark(&mut self, range: Range<usize>, owner: &Range<usize>, opens: bool) {
        if !range.is_empty() {
            self.doc.marks.push(Mark { range, owner: owner.clone(), opens });
        }
    }

    /// An element with a marker of `open` bytes before its text and `close` after
    fn wrap(&mut self, range: &Range<usize>, open: usize, close: usize, style: Style) {
        self.style(range.start + open..range.end - close, style);
        self.mark(range.start..range.start + open, range, true);
        self.mark(range.end - close..range.end, range, false);
    }

    fn read(mut self) -> Doc {
        let events = compose_events(self.md);
        // Lists being read: the next item's number
        let mut lists: Vec<Option<u64>> = Vec::new();
        // For each link, image and heading being read, where what's inside it ends so far
        let mut open: Vec<usize> = Vec::new();
        let mut underline: Vec<Range<usize>> = Vec::new();
        let mut headings: Vec<(usize, usize)> = Vec::new();
        // Where the last text ended: a `\` between it and the next is an escape
        let mut read_to = 0;
        for (ev, range) in events {
            // Where the text inside the element that ends here ended
            let inner = match ev {
                Event::End(TagEnd::Link | TagEnd::Image | TagEnd::Heading(_)) => open.pop(),
                _ => None,
            };
            if !matches!(ev, Event::Start(_)) {
                if let Some(o) = open.last_mut() {
                    *o = (*o).max(range.end);
                }
            }
            match ev {
                Event::Start(Tag::List(first)) => lists.push(first),
                Event::End(TagEnd::List(_)) => {
                    lists.pop();
                }
                Event::Start(Tag::Item) => {
                    let number = lists.last_mut().and_then(|n| n.as_mut()).map(|n| {
                        *n += 1;
                        *n - 1
                    });
                    let lines = self.lines_of(&range);
                    let ix = self.doc.items.len();
                    for l in lines.clone() {
                        self.doc.lines[l].containers.push(Container::Item(ix));
                    }
                    self.doc.items.push(Item { lines, number, mark: '-', mark_col: 0, text_col: 0 });
                }
                Event::Start(Tag::BlockQuote(_)) => {
                    for l in self.lines_of(&range) {
                        self.doc.lines[l].containers.push(Container::Quote);
                    }
                }
                Event::Start(Tag::Heading { level, .. }) => {
                    let line = self.doc.line_at(range.start);
                    self.doc.lines[line].kind = Kind::Heading(level as u8);
                    headings.push((line, 0));
                    open.push(range.start);
                }
                Event::End(TagEnd::Heading(_)) => {
                    if let (Some(h), Some(inner)) = (headings.last_mut(), inner) {
                        h.1 = inner;
                    }
                }
                Event::Start(Tag::CodeBlock(kind)) => self.code_block(&range, &kind),
                Event::Rule => {
                    let line = self.doc.line_at(range.start);
                    self.doc.lines[line].kind = Kind::Rule;
                }
                Event::Start(Tag::Paragraph) => {
                    underline.clear();
                    read_to = range.start;
                }
                Event::Start(Tag::Link { .. } | Tag::Image { .. }) => {
                    open.push(range.start + 1);
                }
                Event::End(TagEnd::Link) => {
                    // `[text](address)`: what follows the text; `<https://…>`: the `>`
                    self.wrap(&range, 1, range.end - inner.unwrap_or(range.end), LINK);
                    read_to = range.end;
                }
                Event::End(TagEnd::Image) => {
                    self.style(range.clone(), FAINT);
                    read_to = range.end;
                }
                Event::Start(Tag::Strong) => self.wrap(&range, 2, 2, BOLD),
                Event::Start(Tag::Emphasis) => self.wrap(&range, 1, 1, ITALIC),
                Event::Start(Tag::Strikethrough) => {
                    let tildes = if self.md[range.clone()].starts_with("~~") { 2 } else { 1 };
                    self.wrap(&range, tildes, tildes, STRIKE);
                }
                Event::Code(_) => {
                    let ticks = self.md[range.clone()].bytes().take_while(|b| *b == b'`').count();
                    self.wrap(&range, ticks, ticks, CODE);
                    read_to = range.end;
                }
                Event::Text(_) => {
                    let s = range.start;
                    if s > read_to && self.md.as_bytes()[s - 1] == b'\\' {
                        let next = self.md[s..].chars().next().map_or(0, char::len_utf8);
                        self.mark(s - 1..s, &(s - 1..s + next), true);
                    }
                    read_to = range.end;
                }
                Event::InlineHtml(tag) => {
                    if tag.eq_ignore_ascii_case("<u>") {
                        underline.push(range.clone());
                        self.style(range.clone(), FAINT);
                    } else if let (true, Some(start)) = (tag.eq_ignore_ascii_case("</u>"), underline.pop()) {
                        for s in &mut self.doc.styles[start.clone()] {
                            *s &= !FAINT;
                        }
                        self.wrap(&(start.start..range.end), start.len(), range.len(), UNDERLINE);
                    } else {
                        self.style(range.clone(), FAINT);
                    }
                    read_to = range.end;
                }
                Event::Html(_) => self.style(range, FAINT),
                Event::HardBreak => {
                    if self.md.as_bytes()[range.start] == b'\\' {
                        self.style(range.start..range.start + 1, FAINT);
                    }
                    read_to = range.end;
                }
                _ => {}
            }
        }
        for line in 0..self.doc.lines.len() {
            self.block_prefix(line);
        }
        for (line, inner_end) in headings {
            self.heading_marks(line, inner_end);
        }
        self.doc.marks.sort_by_key(|m| (m.range.start, m.range.end));
        self.doc
    }

    fn code_block(&mut self, range: &Range<usize>, kind: &CodeBlockKind) {
        let first = self.doc.line_at(range.start);
        // An unclosed block runs to the end, the line being typed included
        let at_end = range.end == self.md.len() && self.md.ends_with('\n');
        let last = if at_end { self.doc.lines.len() - 1 } else { self.doc.line_at(range.end.saturating_sub(1).max(range.start)) };
        let block = range.start..self.doc.lines[last].range.end;
        for l in first..=last {
            self.doc.lines[l].kind = Kind::Code { block: block.clone() };
        }
        if matches!(kind, CodeBlockKind::Indented) {
            // Blank lines after it aren't part of it
            for l in (first + 1..=last).rev() {
                if !self.md[self.doc.lines[l].range.clone()].trim().is_empty() {
                    break;
                }
                self.doc.lines[l].kind = Kind::Text;
            }
            return;
        }
        let fence = self.md.as_bytes()[range.start];
        let ticks = self.md[range.clone()].bytes().take_while(|b| *b == fence).count();
        let end = self.md[self.doc.lines[last].range.clone()].trim_end();
        let closing = end.bytes().rev().take_while(|b| *b == fence).count();
        // Only quote and list markers may come before the closing fence
        let before = end[..end.len() - closing].trim_start_matches([' ', '>']);
        // Four further in than the opening one and it's code
        let too_far = end.len() - closing > range.start - self.doc.lines[first].range.start + 3;
        let closed = last > first && closing >= ticks && before.is_empty() && !too_far;
        self.doc.lines[first].kind = Kind::Fence { block: block.clone(), open: true, closed };
        if closed {
            self.doc.lines[last].kind = Kind::Fence { block, open: false, closed };
        }
    }

    /// Step over the quote and list markers a line begins with
    fn block_prefix(&mut self, ix: usize) {
        let line = self.doc.lines[ix].clone();
        let text = &self.md.as_bytes()[line.range.clone()];
        let spaces = |from: usize, most: usize| text[from..].iter().take(most).take_while(|b| **b == b' ').count();
        let mut at = 0;
        let mut item = None;
        for c in &line.containers {
            match *c {
                Container::Quote => {
                    let skip = spaces(at, 3);
                    // Without its `>`, the line continues the paragraph above
                    if text.get(at + skip) == Some(&b'>') {
                        at += skip + 1;
                        at += spaces(at, 1);
                    }
                }
                Container::Item(i) if self.doc.items[i].lines.start == ix => {
                    at += spaces(at, usize::MAX);
                    let mark_col = at;
                    at += text[at..].iter().take_while(|b| b.is_ascii_digit()).count();
                    let mark = text.get(at).map_or('-', |b| *b as char);
                    at = (at + 1).min(text.len());
                    let gap = spaces(at, usize::MAX);
                    // More than four and the text is indented code
                    at += if gap > 4 { 1 } else { gap };
                    let it = &mut self.doc.items[i];
                    (it.mark, it.mark_col, it.text_col) = (mark, mark_col, at.max(mark_col + 2));
                    item = Some(i);
                }
                Container::Item(i) => {
                    let col = self.doc.items[i].text_col;
                    at += spaces(at, col.saturating_sub(at));
                }
            }
        }
        // Only `-` so far, no space after it: nothing to show as a list yet
        if item.is_some() && at == text.len() && text.last().is_some_and(|b| *b != b' ') {
            let line = &mut self.doc.lines[ix];
            line.containers.pop();
            line.item = None;
            line.content = line.range.start + self.doc.items[item.unwrap_or_default()].mark_col;
            return;
        }
        if let Kind::Code { block } = &line.kind {
            let first = self.doc.line_at(block.start);
            if !matches!(self.doc.lines[first].kind, Kind::Fence { .. }) {
                at += spaces(at, 4);
            }
        }
        let line = &mut self.doc.lines[ix];
        line.content = line.range.start + at;
        line.item = item;
    }

    fn heading_marks(&mut self, ix: usize, inner_end: usize) {
        let line = self.doc.lines[ix].clone();
        let text = &self.md[line.content..line.range.end];
        let lead = text.len() - text.trim_start().len();
        let hashes = lead + text[lead..].bytes().take_while(|b| *b == b'#').count();
        let gap = text[hashes..].len() - text[hashes..].trim_start().len();
        if gap == 0 {
            // `#` alone is on its way to being a heading, or a #tag
            self.doc.lines[ix].kind = Kind::Text;
            return;
        }
        let owner = line.range.clone();
        let start = line.content + hashes + gap;
        self.mark(line.content..start, &owner, false);
        // `## Title ##`
        if inner_end > start && self.md[inner_end..line.range.end].trim().starts_with('#') {
            self.mark(inner_end..line.range.end, &owner, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled(md: &str, style: Style) -> Vec<&str> {
        let doc = Doc::parse(md);
        let mut out = Vec::new();
        let mut start = None;
        for i in 0..=md.len() {
            match (i < md.len() && doc.styles[i] & style != 0, start) {
                (true, None) => start = Some(i),
                (false, Some(s)) => {
                    out.push(&md[s..i]);
                    start = None;
                }
                _ => {}
            }
        }
        out
    }

    fn marks(md: &str) -> Vec<&str> {
        Doc::parse(md).marks.iter().map(|m| &md[m.range.clone()]).collect()
    }

    fn contents(md: &str) -> Vec<&str> {
        Doc::parse(md).lines.iter().map(|l| &md[l.content..l.range.end]).collect()
    }

    #[test]
    fn inline_styles() {
        let md = "a **bold** *it* ~~no~~ `x*y*` [site](https://x.io) <u>under</u> 🙂 **é**";
        assert_eq!(styled(md, BOLD), ["bold", "é"]);
        assert_eq!(styled(md, ITALIC), ["it"]);
        assert_eq!(styled(md, STRIKE), ["no"]);
        assert_eq!(styled(md, CODE), ["x*y*"]);
        assert_eq!(styled(md, LINK), ["site"]);
        assert_eq!(styled(md, UNDERLINE), ["under"]);
        assert_eq!(
            marks(md),
            ["**", "**", "*", "*", "~~", "~~", "`", "`", "[", "](https://x.io)", "<u>", "</u>", "**", "**"]
        );
    }

    #[test]
    fn nested_and_odd_inline() {
        assert_eq!(styled("***both***", BOLD), ["both"]);
        assert_eq!(styled("***both***", ITALIC), ["**both**"]);
        assert_eq!(marks("[a **b**](x)"), ["[", "**", "**", "](x)"]);
        assert_eq!(marks("<https://x.io> `` a`b ``"), ["<", ">", "``", "``"]);
        assert_eq!(marks("2 * 3 * 4 and snake_case_name"), [""; 0]);
        assert_eq!(marks(r"\*not\*"), ["\\", "\\"]);
        assert_eq!(styled("a <b>x</b>", FAINT), ["<b>", "</b>"]);
        assert_eq!(styled("a <u>x", FAINT), ["<u>"]);
        // Across lines, as it's sent
        assert_eq!(styled("**a\nb**", BOLD), ["a\nb"]);
        assert_eq!(marks("[](x)"), ["[", "](x)"]);
    }

    #[test]
    fn headings() {
        let doc = Doc::parse("# One\n## Two ##\n#tag\n#\n# \ntext");
        let kinds: Vec<_> = doc.lines.iter().map(|l| l.kind.clone()).collect();
        assert_eq!(
            kinds,
            [Kind::Heading(1), Kind::Heading(2), Kind::Text, Kind::Text, Kind::Heading(1), Kind::Text]
        );
        assert_eq!(marks("## Two ##"), ["## ", " ##"]);
        // The owner is the line: on it, its marker shows
        assert_eq!(doc.marks[0].owner, 0..5);
    }

    #[test]
    fn lists() {
        let md = "3. a\n7. b\n   - c\n     more\n   - d\n\ntext\n- ";
        let doc = Doc::parse(md);
        assert_eq!(contents(md), ["a", "b", "c", "more", "d", "", "text", ""]);
        let depths: Vec<_> = doc.lines.iter().map(Line::depth).collect();
        assert_eq!(depths, [1, 1, 2, 2, 2, 0, 0, 1]);
        let numbers: Vec<_> = doc.lines.iter().map(|l| l.item.map(|i| doc.items[i].number)).collect();
        assert_eq!(numbers, [Some(Some(3)), Some(Some(4)), Some(None), None, Some(None), None, None, Some(None)]);
        assert_eq!(doc.items[1].lines, 1..5);
        assert_eq!((doc.items[2].mark_col, doc.items[2].text_col), (3, 5));
        assert_eq!(doc.items[1].next_marker(), "5. ");
    }

    #[test]
    fn a_dash_becomes_a_list_at_its_space() {
        for md in ["-", "- a\n-", "1.", "text\n-"] {
            assert_eq!(Doc::parse(md).lines.last().map(Line::depth), Some(0), "{md:?}");
        }
        for md in ["- ", "- a\n- ", "1. ", "text\n- "] {
            assert_eq!(Doc::parse(md).lines.last().map(Line::depth), Some(1), "{md:?}");
        }
    }

    #[test]
    fn quotes() {
        let md = "> a\n> > b\n> - c\nlazy\n\nout";
        let doc = Doc::parse(md);
        assert_eq!(contents(md), ["a", "b", "c", "lazy", "", "out"]);
        assert_eq!(doc.lines.iter().map(Line::quotes).collect::<Vec<_>>(), [1, 2, 1, 1, 0, 0]);
        assert_eq!(doc.lines[2].depth(), 1);
    }

    #[test]
    fn code() {
        let md = "```rust\nlet *a* = 1;\n\n```\nafter";
        let doc = Doc::parse(md);
        assert!(matches!(doc.lines[0].kind, Kind::Fence { open: true, closed: true, .. }));
        assert!(matches!(doc.lines[1].kind, Kind::Code { .. }));
        assert!(matches!(doc.lines[2].kind, Kind::Code { .. }));
        assert!(matches!(doc.lines[3].kind, Kind::Fence { open: false, .. }));
        assert_eq!(doc.lines[4].kind, Kind::Text);
        assert!(doc.marks.is_empty());
        // Being typed: the last line is in it
        let doc = Doc::parse("```\nx\n");
        assert!(matches!(doc.lines[0].kind, Kind::Fence { closed: false, .. }));
        assert!(matches!(doc.lines[2].kind, Kind::Code { .. }));
        // In a list
        let md = "- ```\n  a\n    b\n  ```\n- c";
        assert_eq!(contents(md), ["```", "a", "  b", "```", "c"]);
        // Indented
        let md = "a\n\n    b\n\nc";
        assert_eq!(contents(md), ["a", "", "b", "", "c"]);
        assert_eq!(Doc::parse(md).lines[3].kind, Kind::Text);
    }

    #[test]
    fn rules_and_dashes_under_text() {
        let doc = Doc::parse("Thanks\n---\nAnna");
        assert_eq!(doc.lines.iter().map(|l| l.kind.clone()).collect::<Vec<_>>(), [Kind::Text, Kind::Rule, Kind::Text]);
    }

    #[test]
    fn never_panics_on_half_typed_text() {
        let md = "# Hi 🙂\n> - **a\n> 1. `b` <u>x\n```\n- [l](http://é \\*\n===\n\n    c\n\t- d\n- - > e\n~~~\n~~~";
        let ends: Vec<usize> = md.char_indices().map(|(i, _)| i).chain([md.len()]).collect();
        for &a in &ends {
            for &b in ends.iter().filter(|b| **b >= a) {
                let doc = Doc::parse(&md[a..b]);
                for l in &doc.lines {
                    assert!(l.range.start <= l.content && l.content <= l.range.end, "{:?}", &md[a..b]);
                    assert!(md[a..b].is_char_boundary(l.content));
                }
                for m in &doc.marks {
                    assert!(md[a..b].get(m.range.clone()).is_some());
                }
            }
        }
    }
}
