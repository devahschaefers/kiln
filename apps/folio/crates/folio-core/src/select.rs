//! A text selection that can run across pages: an anchor where it began and a focus that moves
//! (a drag, a shift-click, shift-arrows). A double- or triple-click selects in words or lines,
//! and dragging on from there grows by whole words or lines.

use folio_engine::text::PageText;

/// A caret in the document: before character `caret` of `page`
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    pub page: u32,
    pub caret: u32,
}

impl Pos {
    pub fn new(page: usize, caret: usize) -> Pos {
        Pos { page: page as u32, caret: caret.min(u32::MAX as usize) as u32 }
    }
}

/// What a click selects
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Char,
    Word,
    Line,
}

impl Unit {
    /// By how many clicks in a row
    pub fn of_clicks(n: usize) -> Unit {
        match n {
            0 | 1 => Unit::Char,
            2 => Unit::Word,
            _ => Unit::Line,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    /// Where it began: for words and lines, the whole word or line first clicked
    pub anchor: (Pos, Pos),
    /// The end that moves
    pub focus: Pos,
    pub unit: Unit,
}

/// The span of `unit` around caret `c` on `t`
fn span(t: &PageText, page: usize, c: usize, unit: Unit) -> (Pos, Pos) {
    let n = t.chars.len();
    let (a, b) = match unit {
        Unit::Char => (c, c),
        // The character after the caret (or before it, at a line's end)
        Unit::Word => t.word_at(if c >= n { n.saturating_sub(1) } else { c }),
        Unit::Line => t.line_range(c.min(n.saturating_sub(1))),
    };
    (Pos::new(page, a), Pos::new(page, b))
}

impl Selection {
    /// A click (`clicks` in a row) at caret `c` of `page`
    pub fn click(t: &PageText, page: usize, c: usize, clicks: usize) -> Selection {
        let unit = Unit::of_clicks(clicks);
        let anchor = span(t, page, c, unit);
        Selection { anchor, focus: anchor.1, unit }
    }

    /// Everything in a document of `pages` pages
    pub fn all(pages: usize) -> Selection {
        let end = Pos::new(pages.saturating_sub(1), u32::MAX as usize);
        Selection { anchor: (Pos::new(0, 0), Pos::new(0, 0)), focus: end, unit: Unit::Char }
    }

    /// The pointer moved to caret `c` of `page` (a drag): the focus follows, in whole words or
    /// lines if the selection began that way
    pub fn drag(&mut self, t: &PageText, page: usize, c: usize) {
        let (a, b) = span(t, page, c, self.unit);
        self.focus = if (a, b) < self.anchor { a } else { b };
    }

    /// Shift-click: the focus moves there, the anchor stays
    pub fn extend_to(&mut self, focus: Pos) {
        self.focus = focus;
    }

    /// Start and end, in document order
    pub fn range(&self) -> (Pos, Pos) {
        let (a0, a1) = self.anchor;
        if self.focus < a0 { (self.focus, a1) } else { (a0, self.focus.max(a1)) }
    }

    pub fn is_empty(&self) -> bool {
        let (a, b) = self.range();
        a >= b
    }

    /// The characters selected on `page` (which has `n` characters), if any
    pub fn on_page(&self, page: usize, n: usize) -> Option<(usize, usize)> {
        let (a, b) = self.range();
        let p = page as u32;
        if p < a.page || p > b.page {
            return None;
        }
        let s = if p == a.page { (a.caret as usize).min(n) } else { 0 };
        let e = if p == b.page { (b.caret as usize).min(n) } else { n };
        (s < e).then_some((s, e))
    }

    /// The selected text, pages joined by line breaks; or the pages whose text isn't here yet
    pub fn text<'a>(&self, page: impl Fn(usize) -> Option<&'a PageText>) -> Result<String, Vec<usize>> {
        let (a, b) = self.range();
        let mut out = String::new();
        let mut missing = Vec::new();
        for p in a.page as usize..=b.page as usize {
            let Some(t) = page(p) else {
                missing.push(p);
                continue;
            };
            if let Some((s, e)) = self.on_page(p, t.chars.len()) {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(t.copy(s, e));
            }
        }
        if missing.is_empty() { Ok(out) } else { Err(missing) }
    }
}

/// The caret one step from `c` (left or right one character, up or down one line), across page
/// ends; `page(p)` is page p's text if it's here
pub fn step<'a>(c: Pos, dir: Step, pages: usize, page: impl Fn(usize) -> Option<&'a PageText>) -> Pos {
    let p = c.page as usize;
    let Some(t) = page(p) else { return c };
    let n = t.chars.len();
    let caret = (c.caret as usize).min(n);
    let prev_end = || (p > 0).then(|| page(p - 1).map(|t| Pos::new(p - 1, t.chars.len()))).flatten();
    let next_start = || (p + 1 < pages).then(|| Pos::new(p + 1, 0));
    match dir {
        Step::Left if caret > 0 => Pos::new(p, caret - 1),
        Step::Left => prev_end().unwrap_or(c),
        Step::Right if caret < n => Pos::new(p, caret + 1),
        Step::Right => next_start().unwrap_or(c),
        Step::Up => t.caret_line(caret, false).map(|k| Pos::new(p, k)).or_else(prev_end).unwrap_or(Pos::new(p, 0)),
        Step::Down => t.caret_line(caret, true).map(|k| Pos::new(p, k)).or_else(next_start).unwrap_or(Pos::new(p, n)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    Up,
    Down,
}

#[cfg(test)]
mod tests {
    use super::*;
    use folio_engine::text::{Glyph, SPACE_BEFORE};

    fn page(lines: &[&str]) -> PageText {
        let mut g = Vec::new();
        for (row, s) in lines.iter().enumerate() {
            let mut space = false;
            for (i, c) in s.chars().enumerate() {
                if c == ' ' {
                    space = true;
                    continue;
                }
                let (x, y) = (50. + i as f32 * 6., 100. + row as f32 * 14.);
                g.push(Glyph { c, r: [x, y, x + 5.5, y + 12.], flags: if space { SPACE_BEFORE } else { 0 } });
                space = false;
            }
        }
        PageText::build(600., 800., &g)
    }

    #[test]
    fn a_drag_selects_from_the_press_to_the_pointer_either_way() {
        let t = page(&["hello brave new", "world of text"]);
        let mut s = Selection::click(&t, 0, 2, 1);
        assert!(s.is_empty());
        s.drag(&t, 0, 7);
        assert_eq!(s.text(|_| Some(&t)).unwrap(), "llo br");
        // Back past the press: from the pointer to the press
        s.drag(&t, 0, 0);
        assert_eq!(s.text(|_| Some(&t)).unwrap(), "he");
    }

    #[test]
    fn double_and_triple_clicks_select_words_and_lines_and_drags_grow_by_them() {
        let t = page(&["hello brave new", "world of text"]);
        let mut s = Selection::click(&t, 0, 7, 2);
        assert_eq!(s.text(|_| Some(&t)).unwrap(), "brave");
        // Dragging on into "world": whole words
        s.drag(&t, 0, 14);
        assert_eq!(s.text(|_| Some(&t)).unwrap(), "brave new world");
        // And back before the first word: still whole words, and the first one stays
        s.drag(&t, 0, 1);
        assert_eq!(s.text(|_| Some(&t)).unwrap(), "hello brave");
        let s = Selection::click(&t, 0, 15, 3);
        assert_eq!(s.text(|_| Some(&t)).unwrap(), "world of text");
    }

    #[test]
    fn a_selection_runs_across_pages() {
        let a = page(&["first page ends", "here"]);
        let b = page(&["second page", "goes on"]);
        let get = |p: usize| [&a, &b].get(p).copied();
        let mut s = Selection::click(&a, 0, 13, 1);
        s.drag(&b, 1, 6);
        assert_eq!(s.text(get).unwrap(), "here\nsecond");
        assert_eq!(s.on_page(0, a.chars.len()), Some((13, 17)));
        assert_eq!(s.on_page(1, b.chars.len()), Some((0, 6)));
        assert_eq!(s.on_page(2, 10), None);
        // A page in between whose text hasn't come yet
        let mut s = Selection::click(&a, 0, 0, 1);
        s.extend_to(Pos::new(2, 3));
        assert_eq!(s.text(get), Err(vec![2]));
    }

    #[test]
    fn select_all_covers_every_page() {
        let a = page(&["one"]);
        let b = page(&["two"]);
        let s = Selection::all(2);
        assert_eq!(s.text(|p| [&a, &b].get(p).copied()).unwrap(), "one\ntwo");
    }

    #[test]
    fn shift_click_and_shift_arrows_move_the_focus_only() {
        let a = page(&["abc def", "ghi"]);
        let b = page(&["jkl"]);
        let get = |p: usize| [&a, &b].get(p).copied();
        let mut s = Selection::click(&a, 0, 1, 1);
        s.extend_to(Pos::new(0, 4));
        assert_eq!(s.text(get).unwrap(), "bc d");
        s.extend_to(step(s.focus, Step::Right, 2, get));
        assert_eq!(s.text(get).unwrap(), "bc de");
        // Down a line, then off the page's end onto the next
        s.extend_to(step(s.focus, Step::Down, 2, get));
        assert_eq!(s.focus, Pos::new(0, 9));
        s.extend_to(step(s.focus, Step::Down, 2, get));
        assert_eq!(s.focus, Pos::new(1, 0));
        s.extend_to(step(s.focus, Step::Right, 2, get));
        assert_eq!(s.text(get).unwrap(), "bc def ghi\nj");
        // Left from a page's start: the end of the page before
        assert_eq!(step(Pos::new(1, 0), Step::Left, 2, get), Pos::new(0, 9));
        // The anchor never moved
        assert_eq!(s.anchor.0, Pos::new(0, 1));
    }
}
