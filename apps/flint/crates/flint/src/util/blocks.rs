//! Nested blocks (quotes, lists) put together line by line, for the two
//! places that write them out as text: a message's plain part, and the
//! Markdown a draft's HTML becomes.

/// Containers deeper than this are written as this deep: no one reads them,
/// and each costs a pass over what's in it
const MAX_DEPTH: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    Page,
    Quote,
    /// Its first number, if it is a numbered one
    List(Option<u64>),
    Item,
}

/// How a block sits against the ones around it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// Lines that follow the ones above directly, as in a tight list
    Line,
    /// A blank line on either side
    Own,
}

#[derive(Debug)]
struct Frame {
    holder: Holder,
    out: String,
    /// Kind of the last block in it
    last: Option<Block>,
    /// Not even an unmarked block may join on to it
    apart: bool,
    /// Lists: the finished items, and whether blank lines go between them
    items: Vec<String>,
    loose: bool,
    /// The marker the last thing in it, a list, was written with
    list_marker: Option<(bool, bool)>,
}

impl Frame {
    fn new(holder: Holder) -> Self {
        Frame { holder, out: String::new(), last: None, apart: false, items: Vec::new(), loose: false, list_marker: None }
    }

    fn add(&mut self, text: &str, kind: Block) {
        // In a list but in no item of it (Gmail writes a list in a list that
        // way): it belongs to the last one
        if let Holder::List(_) = self.holder {
            let mut item = Frame::new(Holder::Item);
            if let Some(text) = self.items.pop().filter(|t| !t.is_empty()) {
                (item.out, item.last) = (text, Some(Block::Line));
            }
            item.add(text, kind);
            self.loose |= item.loose;
            self.items.push(item.out);
            return;
        }
        if let Some(last) = self.last {
            let together = !self.apart && last == Block::Line && kind == Block::Line;
            self.loose |= !together;
            self.out.push_str(if together { "\n" } else { "\n\n" });
        }
        self.out.push_str(text);
        self.last = Some(kind);
        self.apart = false;
        self.list_marker = None;
    }
}

/// The text so far, as a stack of what is open
#[derive(Debug)]
pub struct Blocks {
    frames: Vec<Frame>,
    /// Containers opened past the depth limit, and so left out
    skipped: Vec<Holder>,
    /// Two lists in a row get different markers, or Markdown reads one
    pub part_lists: bool,
}

impl Blocks {
    pub fn new() -> Self {
        Blocks { frames: vec![Frame::new(Holder::Page)], skipped: Vec::new(), part_lists: false }
    }

    fn top(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("the page is never closed")
    }

    pub fn holder(&self) -> Holder {
        self.skipped.last().or(self.frames.last().map(|f| &f.holder)).copied().unwrap_or(Holder::Page)
    }

    /// Is a container like that open?
    pub fn has(&self, is: impl Fn(Holder) -> bool) -> bool {
        self.skipped.iter().rev().any(|h| is(*h)) || self.frames.iter().rev().any(|f| is(f.holder))
    }

    pub fn add(&mut self, text: &str, kind: Block) {
        self.top().add(text, kind);
    }

    /// A blank line before whatever comes next
    pub fn part(&mut self) {
        self.top().apart = true;
    }

    /// Something in the block being filled needs a blank line around it, and
    /// so the list it is in has them between its items
    pub fn loosen(&mut self) {
        self.top().loose = true;
    }

    /// How anything but a paragraph sits here: in an item of a tight list,
    /// right under the text above it
    pub fn snug(&self) -> Block {
        match self.frames.last() {
            Some(f) if matches!(f.holder, Holder::Item | Holder::List(_)) && !f.loose => Block::Line,
            _ => Block::Own,
        }
    }

    pub fn open(&mut self, holder: Holder) {
        if self.frames.len() > MAX_DEPTH || !self.skipped.is_empty() {
            self.skipped.push(holder);
        } else {
            self.frames.push(Frame::new(holder));
        }
    }

    /// Close the innermost container, and put it in the one around it
    pub fn close(&mut self) {
        if self.skipped.pop().is_some() || self.frames.len() == 1 {
            return;
        }
        let Some(done) = self.frames.pop() else { return };
        let (part_lists, snug) = (self.part_lists, self.snug());
        let around = self.top();
        match done.holder {
            Holder::Page => {}
            Holder::Quote => {
                let quoted: Vec<String> = done.out.split('\n').map(quoted_line).collect();
                around.add(&quoted.join("\n"), snug);
                // A line right under a quote would be read as more of it
                around.apart = true;
            }
            Holder::Item => {
                around.loose |= done.loose;
                around.items.push(done.out);
                around.list_marker = None;
            }
            Holder::List(first) => {
                if done.items.is_empty() {
                    return;
                }
                let ordered = first.is_some();
                let other = part_lists && around.list_marker.is_some_and(|(o, other)| o == ordered && !other);
                let mut number = first.unwrap_or(0);
                let items: Vec<String> = done
                    .items
                    .iter()
                    .map(|item| {
                        let marker = match (ordered, other) {
                            (true, false) => format!("{number}. "),
                            (true, true) => format!("{number}) "),
                            (false, false) => "- ".into(),
                            (false, true) => "* ".into(),
                        };
                        number = number.saturating_add(1);
                        hanging(&marker, item)
                    })
                    .collect();
                // Only a list from 1 can start right under text
                let kind = if first.unwrap_or(1) == 1 { snug } else { Block::Own };
                around.add(&items.join(if done.loose { "\n\n" } else { "\n" }), kind);
                around.apart = true;
                around.list_marker = Some((ordered, other));
            }
        }
    }

    pub fn finish(mut self) -> String {
        self.skipped.clear();
        while self.frames.len() > 1 {
            self.close();
        }
        self.frames.pop().map(|f| f.out).unwrap_or_default()
    }
}

/// A line of a quote; one that is quoted already gets the mark right before its own
pub fn quoted_line(line: &str) -> String {
    match line {
        "" => ">".into(),
        l if l.starts_with('>') => format!(">{l}"),
        l => format!("> {l}"),
    }
}

/// `text` after `marker`, its other lines under its first
fn hanging(marker: &str, text: &str) -> String {
    let indent = " ".repeat(marker.len());
    let mut out = String::from(marker);
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
            if !line.is_empty() {
                out.push_str(&indent);
            }
        }
        out.push_str(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nests_and_keeps_each_line_marked() {
        let mut b = Blocks::new();
        b.add("Hi", Block::Own);
        b.open(Holder::Quote);
        b.add("one\n\ntwo", Block::Own);
        b.open(Holder::Quote);
        b.add("three", Block::Own);
        b.close();
        b.open(Holder::List(Some(9)));
        for item in ["a\nb", "c"] {
            b.open(Holder::Item);
            b.add(item, Block::Line);
            b.close();
        }
        b.close();
        assert_eq!(b.finish(), "Hi\n\n> one\n>\n> two\n>\n>> three\n>\n> 9. a\n>    b\n> 10. c");
    }

    /// Thousands of `>` in a row are read by no one and must not take minutes
    #[test]
    fn depth_is_bounded() {
        let mut b = Blocks::new();
        for _ in 0..100_000 {
            b.open(Holder::Quote);
        }
        b.add("deep", Block::Own);
        for _ in 0..100_000 {
            b.close();
        }
        b.add("out", Block::Own);
        assert_eq!(b.finish(), format!("{} deep\n\nout", ">".repeat(MAX_DEPTH)));
        // Also where the last one kept is a list
        let mut b = Blocks::new();
        for _ in 0..100 {
            b.open(Holder::List(None));
            b.open(Holder::Item);
        }
        b.add("deep", Block::Own);
        assert!(b.finish().ends_with("- deep"));
    }
}
