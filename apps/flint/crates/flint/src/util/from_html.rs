//! A draft's HTML as the Markdown the composer edits, for drafts written in
//! Gmail, Apple Mail or an older Flint. (One written here comes back from
//! what was typed: `views/compose.rs`.)
//!
//! Only what the composer has a way to write is kept: headings, lists,
//! quotes, code, bold, italic, underline, strikethrough, links and images;
//! of anything else, the text. Text that Markdown would read as marks is
//! escaped, and only then: each block is read back to see that it says what
//! the HTML did ([`spelled`]).

use crate::util::blocks::{Block, Blocks, Holder};
use crate::util::mailhtml::{compose_events, decode_entities, is_image, is_link};
use pulldown_cmark::{Event, Tag, TagEnd};
use regex::Regex;
use std::sync::LazyLock;

/// An address longer than this is a picture's own bytes: no one can edit
/// around that much text
const MAX_URL: usize = 2000;

/// What text can look like, in the order its marks are nested
const BOLD: usize = 0;
const ITALIC: usize = 1;
const STRIKE: usize = 2;
const UNDERLINE: usize = 3;
const MARKS: [(&str, &str); 4] = [("**", "**"), ("*", "*"), ("~~", "~~"), ("<u>", "</u>")];

/// A stretch of a line of text
#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Text(String),
    Code(String),
    Break,
    Open(usize),
    Close(usize),
    LinkOpen,
    LinkClose(String),
    Image { alt: String, src: String },
}

enum Token {
    Text(String),
    /// Lowercased name, and what follows it
    Open(String, String),
    Close(String),
}

/// HTML as tags and text; comments, and what's in a stylesheet or script, left out
fn tokens(html: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut rest = html;
    let mut text = String::new();
    while let Some(at) = rest.find('<') {
        text.push_str(&rest[..at]);
        rest = &rest[at..];
        let name_at = if rest.starts_with("</") { 2 } else { 1 };
        let name: String = rest[name_at..].chars().take_while(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map_or("", |end| &rest[end + 3..]);
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            rest = rest.find('>').map_or("", |end| &rest[end + 1..]);
        } else if name.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let end = tag_end(rest);
            let attributes = rest[name_at + name.len()..end].trim_end_matches('>').to_string();
            rest = &rest[end..];
            if !text.is_empty() {
                out.push(Token::Text(std::mem::take(&mut text)));
            }
            if name_at == 2 {
                out.push(Token::Close(name));
            } else if matches!(name.as_str(), "style" | "script" | "title") {
                let close = format!("</{name}");
                let at = rest.char_indices().find(|(i, c)| *c == '<' && rest.get(*i..i + close.len()).is_some_and(|r| r.eq_ignore_ascii_case(&close)));
                rest = at.map_or("", |(i, _)| &rest[i..]);
            } else {
                out.push(Token::Open(name, attributes));
            }
        } else {
            text.push('<');
            rest = &rest[1..];
        }
    }
    text.push_str(rest);
    if !text.is_empty() {
        out.push(Token::Text(text));
    }
    out
}

/// Just past the `>` ending the tag `s` starts with; one in quotes doesn't
fn tag_end(s: &str) -> usize {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (None, '>') => return i + 1,
            // A quote only opens after `=`; elsewhere it's a stray
            (None, '"' | '\'') if s[..i].trim_end().ends_with('=') => quote = Some(c),
            (Some(q), c) if q == c => quote = None,
            _ => {}
        }
    }
    // A quote that never closes: the first `>` after all
    s.find('>').map_or(s.len(), |i| i + 1)
}

fn attribute(attributes: &str, name: &str) -> Option<String> {
    static ATTRIBUTE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"([a-zA-Z][a-zA-Z0-9:_-]*)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))"#).unwrap());
    let found = ATTRIBUTE.captures_iter(attributes).find(|c| c[1].eq_ignore_ascii_case(name))?;
    let value = found.get(2).or(found.get(3)).or(found.get(4))?;
    Some(decode_entities(value.as_str()))
}

fn mark_of(tag: &str) -> Option<usize> {
    Some(match tag {
        "strong" | "b" => BOLD,
        "em" | "i" => ITALIC,
        "s" | "del" | "strike" => STRIKE,
        "u" | "ins" => UNDERLINE,
        _ => return None,
    })
}

/// Reads the HTML and writes the Markdown
struct Writer {
    blocks: Blocks,
    /// The line being filled
    line: Vec<Piece>,
    /// How many elements deep each mark is on, and those that are, outermost first
    depth: [usize; 4],
    on: Vec<usize>,
    /// The links open: their addresses, `None` for what goes nowhere
    links: Vec<Option<String>>,
    /// In a heading, its level
    heading: usize,
    /// In `<code>`, or in `<pre>`: the text so far
    code: Option<String>,
    pre: Option<(String, String)>,
    /// Only a line break since the item's start: the paragraph after it is
    /// one of a list with blank lines
    item_opened: bool,
    line_after_item: bool,
}

/// Stored draft HTML (ours, or another program's) as editable Markdown
pub fn html_to_markdown(html: &str) -> String {
    let mut blocks = Blocks::new();
    blocks.part_lists = true;
    let mut w = Writer {
        blocks,
        line: Vec::new(),
        depth: [0; 4],
        on: Vec::new(),
        links: Vec::new(),
        heading: 0,
        code: None,
        pre: None,
        item_opened: false,
        line_after_item: false,
    };
    for token in tokens(html) {
        w.read(token);
    }
    w.end_code();
    w.end_pre();
    w.end_block(Block::Line);
    w.blocks.finish().trim_matches('\n').trim_end().to_string()
}

impl Writer {
    fn read(&mut self, token: Token) {
        let opened = std::mem::take(&mut self.item_opened);
        let after = std::mem::take(&mut self.line_after_item);
        match token {
            Token::Text(t) => {
                self.line_after_item = opened && t.trim().is_empty() && t.contains('\n');
                self.text(&decode_entities(&t));
            }
            Token::Open(tag, attributes) => {
                if tag == "p" && after {
                    self.blocks.loosen();
                }
                self.open(&tag, &attributes);
            }
            Token::Close(tag) => self.close(&tag),
        }
    }

    fn text(&mut self, text: &str) {
        if let Some((_, code)) = &mut self.pre {
            code.push_str(text);
            return;
        }
        // Space of any length is one space, and none at the start of a line
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            if c != '\u{a0}' && !c.is_whitespace() {
                out.push(c);
            } else if !out.ends_with(' ') {
                out.push(' ');
            }
        }
        if let Some(code) = &mut self.code {
            code.push_str(&out);
            return;
        }
        let said = self.line.iter().rev().find(|p| !matches!(p, Piece::Open(_) | Piece::Close(_) | Piece::LinkOpen | Piece::LinkClose(_)));
        let starts = match said {
            None | Some(Piece::Break) => true,
            Some(Piece::Text(t)) => t.ends_with(' '),
            _ => false,
        };
        let out = if starts { out.trim_start() } else { &out };
        if !out.is_empty() {
            self.line.push(Piece::Text(out.to_string()));
        }
    }

    fn open(&mut self, tag: &str, attributes: &str) {
        if let Some((language, code)) = &mut self.pre {
            match tag {
                "br" => code.push('\n'),
                "code" => {
                    let class = attribute(attributes, "class").unwrap_or_default();
                    if let Some(l) = class.split_whitespace().find_map(|c| c.strip_prefix("language-")) {
                        *language = l.to_string();
                    }
                }
                _ => {}
            }
            return;
        }
        if let Some(mark) = mark_of(tag) {
            self.depth[mark] += 1;
            if self.depth[mark] == 1 {
                self.on.push(mark);
                self.line.push(Piece::Open(mark));
            }
            return;
        }
        match tag {
            "p" => {
                self.end_block(Block::Line);
                self.around_paragraph();
            }
            "div" => {
                self.end_block(Block::Line);
                if attributes.contains("imgph") {
                    self.line.push(Piece::Text("[image]".into()));
                }
            }
            "tr" | "table" | "center" | "section" | "article" | "header" | "footer" | "dl" | "dt" | "dd" | "address" => self.end_block(Block::Line),
            "td" | "th" => self.text(" "),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.end_block(Block::Line);
                // The composer's `#` is an h2
                self.heading = (tag.as_bytes()[1] - b'0').max(2) as usize - 1;
            }
            "br" => self.line.push(Piece::Break),
            "hr" => {
                self.end_block(Block::Line);
                self.blocks.add("---", self.blocks.snug());
            }
            "blockquote" => {
                self.end_block(Block::Line);
                self.blocks.open(Holder::Quote);
            }
            "ul" | "ol" => {
                self.end_block(Block::Line);
                let first = attribute(attributes, "start").and_then(|s| s.trim().parse().ok()).filter(|n| *n < 1_000_000_000);
                self.blocks.open(Holder::List((tag == "ol").then(|| first.unwrap_or(1))));
            }
            "li" => {
                self.end_block(Block::Line);
                while self.blocks.holder() == Holder::Item {
                    self.end_container(|h| h == Holder::Item);
                }
                // An item of no list is a line like any other
                if matches!(self.blocks.holder(), Holder::List(_)) {
                    self.blocks.open(Holder::Item);
                    self.item_opened = true;
                }
            }
            "pre" => {
                self.end_block(Block::Line);
                self.pre = Some(Default::default());
            }
            "code" | "tt" => self.code = Some(self.code.take().unwrap_or_default()),
            "a" => {
                let href = attribute(attributes, "href").filter(|h| is_link(h));
                let href = href.filter(|_| self.links.iter().all(Option::is_none));
                if href.is_some() {
                    self.line.push(Piece::LinkOpen);
                }
                self.links.push(href);
            }
            "img" => {
                let get = |name| attribute(attributes, name).unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
                let (alt, src) = (get("alt"), get("src"));
                self.line.push(match src.len() {
                    0 => Piece::Text(alt),
                    1..=MAX_URL if is_image(&src) => Piece::Image { alt, src },
                    _ if alt.is_empty() => Piece::Text("[image]".into()),
                    _ => Piece::Text(alt),
                });
            }
            _ => {}
        }
    }

    fn close(&mut self, tag: &str) {
        if tag == "pre" {
            return self.end_pre();
        }
        if self.pre.is_some() {
            return;
        }
        if let Some(mark) = mark_of(tag) {
            if self.depth[mark] == 1 {
                self.on.retain(|m| *m != mark);
                self.line.push(Piece::Close(mark));
            }
            self.depth[mark] = self.depth[mark].saturating_sub(1);
            return;
        }
        match tag {
            "p" => {
                self.end_block(Block::Line);
                self.around_paragraph();
            }
            "div" | "tr" | "table" | "center" | "section" | "article" | "header" | "footer" | "dl" | "dt" | "dd" | "address" => self.end_block(Block::Line),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.end_block(Block::Line);
                self.heading = 0;
            }
            "blockquote" => {
                self.end_block(Block::Line);
                self.end_container(|h| h == Holder::Quote);
            }
            "ul" | "ol" => {
                self.end_block(Block::Line);
                self.end_container(|h| matches!(h, Holder::List(_)));
            }
            "li" => {
                self.end_block(Block::Line);
                if self.blocks.holder() == Holder::Item {
                    self.blocks.close();
                }
            }
            "code" | "tt" => self.end_code(),
            "a" => {
                if let Some(Some(url)) = self.links.pop() {
                    self.line.push(Piece::LinkClose(url));
                }
            }
            _ => {}
        }
    }

    /// Close what is open up to the innermost container `is`, if there is one
    fn end_container(&mut self, is: impl Fn(Holder) -> bool) {
        if !self.blocks.has(&is) {
            return;
        }
        loop {
            let holder = self.blocks.holder();
            self.blocks.close();
            if is(holder) {
                return;
            }
        }
    }

    fn end_code(&mut self) {
        if let Some(code) = self.code.take().filter(|c| !c.is_empty()) {
            self.line.push(Piece::Code(code));
        }
    }

    fn end_pre(&mut self) {
        let Some((language, code)) = self.pre.take() else { return };
        let code = code.replace("\r\n", "\n").replace('\u{a0}', " ");
        // The line break right after the tag isn't part of it
        let code = code.strip_prefix('\n').unwrap_or(&code);
        let code = code.strip_suffix('\n').unwrap_or(code);
        let longest = code.lines().map(|l| l.trim_start().bytes().take_while(|b| *b == b'`').count()).max().unwrap_or(0);
        let fence = "`".repeat((longest + 1).max(3));
        self.blocks.add(&format!("{fence}{language}\n{code}\n{fence}"), self.blocks.snug());
    }

    /// A `<p>` has space around it, but as the one thing an item holds
    fn around_paragraph(&mut self) {
        if self.blocks.snug() == Block::Own {
            self.blocks.part();
        }
    }

    /// The line so far as a block, or as several where there was a blank line
    /// in it. Marks that go on past it are closed, and opened on the next.
    fn end_block(&mut self, kind: Block) {
        self.end_code();
        let mut line = std::mem::take(&mut self.line);
        if let Some(url) = self.links.iter().flatten().next() {
            line.push(Piece::LinkClose(url.clone()));
        }
        line.extend(self.on.iter().rev().map(|m| Piece::Close(*m)));
        self.line.extend(self.on.iter().map(|m| Piece::Open(*m)));
        if self.links.iter().any(Option::is_some) {
            self.line.push(Piece::LinkOpen);
        }

        if self.heading > 0 {
            line.iter_mut().filter(|p| **p == Piece::Break).for_each(|p| *p = Piece::Text(" ".into()));
        }
        let line = tidied(&line, true);
        let blank = |p: &Piece| *p == Piece::Break;
        let Some(first) = line.iter().position(|p| !blank(p)) else {
            // A <br> alone in a block is a blank line
            if !line.is_empty() {
                self.blocks.part();
            }
            return;
        };
        if first > 0 {
            self.blocks.part();
        }
        let last = line.iter().rposition(|p| !blank(p)).unwrap_or(first);
        let kind = if self.heading > 0 { self.blocks.snug() } else { kind };
        for (i, part) in parts(&line[first..=last]).iter().enumerate() {
            if i > 0 {
                self.blocks.part();
            }
            let text = spelled(part, self.heading);
            if !text.is_empty() {
                self.blocks.add(&text, kind);
            }
        }
        // One <br> at the end only ends the line; more make a blank one
        if line.len() - last > 2 {
            self.blocks.part();
        }
    }
}

/// A line cut where it has two breaks in a row, the marks on there closed
/// before and opened after
fn parts(line: &[Piece]) -> Vec<Vec<Piece>> {
    let mut parts = vec![Vec::new()];
    let mut open: Vec<Piece> = Vec::new();
    let mut breaks = 0;
    for (i, p) in line.iter().enumerate() {
        if *p == Piece::Break {
            breaks += 1;
            continue;
        }
        let part = parts.last_mut().expect("there is always one");
        match std::mem::take(&mut breaks) {
            0 => {}
            1 => part.push(Piece::Break),
            _ => {
                let link = line[i..].iter().find(|p| matches!(p, Piece::LinkClose(_)));
                part.extend(open.iter().rev().filter_map(|p| match p {
                    Piece::Open(m) => Some(Piece::Close(*m)),
                    _ => link.cloned(),
                }));
                parts.push(open.clone());
            }
        }
        match p {
            Piece::Open(_) | Piece::LinkOpen => open.push(p.clone()),
            Piece::Close(m) => open.retain(|p| *p != Piece::Open(*m)),
            Piece::LinkClose(_) => open.retain(|p| *p != Piece::LinkOpen),
            _ => {}
        }
        parts.last_mut().expect("there is always one").push(p.clone());
    }
    parts
}

/// How a stretch of text looks, to compare
#[derive(Debug, Clone, Default, PartialEq)]
struct Look {
    marks: [bool; 4],
    code: bool,
    link: Option<String>,
}

/// Text with its looks: every character but spaces (marks can't have one at
/// their ends, so spaces move out of them), a line break as one
type Said = Vec<(String, Look)>;

/// An image in it: nothing any text could say
fn image_said(alt: &str, src: &str) -> String {
    format!("\u{0}{alt}\u{0}{src}\u{0}")
}

fn say(said: &mut Said, text: &str, look: &Look) {
    let text: String = text.chars().filter(|c| *c == '\n' || !c.is_whitespace()).collect();
    match said.last_mut() {
        _ if text.is_empty() => {}
        Some((last, l)) if l == look => last.push_str(&text),
        _ => said.push((text, look.clone())),
    }
}

/// What the pieces say
fn meant(pieces: &[Piece]) -> Said {
    let mut said = Said::new();
    let mut look = Look::default();
    for (i, p) in pieces.iter().enumerate() {
        match p {
            Piece::Text(t) => say(&mut said, t, &look),
            Piece::Code(t) => say(&mut said, t, &Look { code: true, ..look.clone() }),
            Piece::Break => say(&mut said, "\n", &Look::default()),
            Piece::Open(m) => look.marks[*m] = true,
            Piece::Close(m) => look.marks[*m] = false,
            Piece::LinkOpen => {
                look.link = pieces[i..].iter().find_map(|p| match p {
                    Piece::LinkClose(url) => Some(url.clone()),
                    _ => None,
                })
            }
            Piece::LinkClose(_) => look.link = None,
            Piece::Image { alt, src } => say(&mut said, &image_said(alt, src), &look),
        }
    }
    said
}

/// What one paragraph (or heading) of Markdown says; None if it's anything else
fn read_back(md: &str, heading: usize) -> Option<Said> {
    let mut said = Said::new();
    let mut look = Look::default();
    let mut images: Vec<(String, String)> = Vec::new();
    let mut blocks = 0;
    for (ev, _) in compose_events(md) {
        let on = matches!(ev, Event::Start(_));
        match ev {
            Event::Start(Tag::Paragraph) if heading == 0 => blocks += 1,
            Event::Start(Tag::Heading { level, .. }) if level as usize == heading => blocks += 1,
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_)) => {}
            Event::Start(Tag::Strong) | Event::End(TagEnd::Strong) => look.marks[BOLD] = on,
            Event::Start(Tag::Emphasis) | Event::End(TagEnd::Emphasis) => look.marks[ITALIC] = on,
            Event::Start(Tag::Strikethrough) | Event::End(TagEnd::Strikethrough) => look.marks[STRIKE] = on,
            Event::InlineHtml(tag) => look.marks[UNDERLINE] = !tag.starts_with("</"),
            Event::Start(Tag::Link { dest_url, .. }) => look.link = Some(dest_url.to_string()),
            Event::End(TagEnd::Link) => look.link = None,
            Event::Start(Tag::Image { dest_url, .. }) => images.push((String::new(), dest_url.to_string())),
            Event::End(TagEnd::Image) => {
                let (alt, src) = images.pop()?;
                say(&mut said, &image_said(&alt, &src), &look);
            }
            Event::Text(t) => match images.last_mut() {
                Some((alt, _)) => alt.push_str(&t),
                None => say(&mut said, &t, &look),
            },
            Event::Code(t) => say(&mut said, &t, &Look { code: true, ..look.clone() }),
            Event::SoftBreak | Event::HardBreak => say(&mut said, "\n", &Look::default()),
            _ => return None,
        }
    }
    (blocks == 1).then_some(said)
}

/// The text said, whatever it looks like
fn only_text(said: &Said) -> String {
    said.iter().map(|(t, _)| t.as_str()).collect()
}

/// Pieces without marks around nothing, and with the spaces and line breaks
/// at the ends of what's marked outside the marks
fn tidied(pieces: &[Piece], marks: bool) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let opens = |p: &Piece| matches!(p, Piece::Open(_) | Piece::LinkOpen);
    for p in pieces {
        match p {
            Piece::Open(_) | Piece::Close(_) if !marks => {}
            // On again as soon as it is off: it never was
            Piece::Open(m) if out.last() == Some(&Piece::Close(*m)) => {
                out.pop();
            }
            Piece::Close(_) | Piece::LinkClose(_) => {
                let mut moved = Vec::new();
                loop {
                    match out.last_mut() {
                        Some(Piece::Break) => moved.extend(out.pop()),
                        Some(Piece::Text(t)) if t.ends_with(' ') => {
                            moved.push(Piece::Text(" ".into()));
                            t.truncate(t.trim_end().len());
                            if !t.is_empty() {
                                break;
                            }
                            out.pop();
                        }
                        _ => break,
                    }
                }
                let empty = match (out.last(), p) {
                    (Some(Piece::Open(a)), Piece::Close(b)) => a == b,
                    (Some(Piece::LinkOpen), Piece::LinkClose(_)) => true,
                    _ => false,
                };
                if empty {
                    out.pop();
                } else {
                    out.push(p.clone());
                }
                out.extend(moved.into_iter().rev());
            }
            Piece::Break | Piece::Text(_) if out.last().is_some_and(opens) => {
                let before = out.iter().rposition(|p| !opens(p)).map_or(0, |i| i + 1);
                match p {
                    Piece::Text(t) => {
                        let own = t.trim_start();
                        if own.len() < t.len() {
                            out.insert(before, Piece::Text(" ".into()));
                        }
                        if !own.is_empty() {
                            out.push(Piece::Text(own.into()));
                        }
                    }
                    _ => out.insert(before, Piece::Break),
                }
            }
            _ => out.push(p.clone()),
        }
    }
    // Space around a line says nothing
    let space = |p: Option<&Piece>| matches!(p, Some(Piece::Text(t)) if t.trim().is_empty());
    while space(out.first()) {
        out.remove(0);
    }
    while space(out.last()) {
        out.pop();
    }
    out
}

/// A block's pieces as Markdown (after `#`s, for a heading): plainly if that
/// reads back as the same, else with every character that could be a mark
/// escaped, else without the marks themselves
fn spelled(pieces: &[Piece], heading: usize) -> String {
    let prefix = if heading > 0 { format!("{} ", "#".repeat(heading)) } else { String::new() };
    let marked = tidied(pieces, true);
    let want = meant(&marked);
    if want.is_empty() {
        return String::new();
    }
    let write = |pieces: &[Piece], escape: bool| format!("{prefix}{}", written(pieces, escape, heading > 0));
    for escape in [false, true] {
        let md = write(&marked, escape);
        if read_back(&md, heading).is_some_and(|said| said == want) {
            return md;
        }
    }
    let plain = tidied(pieces, false);
    let md = write(&plain, true);
    if read_back(&md, heading).is_some_and(|said| only_text(&said) == only_text(&want)) {
        return md;
    }
    log::debug!("[compose] a line of a draft may read differently");
    md
}

/// `text` so that Markdown takes none of it for a mark
fn escaped(text: &str, line_start: bool) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    for (i, c) in text.char_indices() {
        let mark = match c {
            '\\' | '`' | '*' | '_' | '[' | ']' | '~' | '<' => true,
            '#' | '>' | '-' | '+' | '=' => line_start && i == 0,
            '.' | ')' => line_start && digits > 0 && i == digits,
            _ => false,
        };
        if mark {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn written(pieces: &[Piece], escape: bool, one_line: bool) -> String {
    let mut out = String::new();
    for p in pieces {
        match p {
            Piece::Text(t) => {
                let start = out.is_empty() || out.ends_with('\n');
                let t = if start || out.ends_with(' ') { t.trim_start() } else { t };
                out.push_str(&if escape { escaped(t, start) } else { t.to_string() });
            }
            Piece::Code(t) => {
                let longest = t.split(|c| c != '`').map(str::len).max().unwrap_or(0);
                let ticks = "`".repeat(longest + 1);
                let pad = if t.starts_with(['`', ' ']) || t.ends_with(['`', ' ']) { " " } else { "" };
                out.push_str(&format!("{ticks}{pad}{t}{pad}{ticks}"));
            }
            Piece::Break => {
                out.truncate(out.trim_end_matches(' ').len());
                out.push(if one_line { ' ' } else { '\n' });
            }
            Piece::Open(m) => out.push_str(MARKS[*m].0),
            Piece::Close(m) => out.push_str(MARKS[*m].1),
            Piece::LinkOpen => out.push('['),
            Piece::LinkClose(url) => out.push_str(&format!("]({})", target(url))),
            Piece::Image { alt, src } => out.push_str(&format!("![{}]({})", escaped(alt, false), target(src))),
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// A link's address as it is written: in `<>` if it wouldn't end where it should
fn target(url: &str) -> String {
    let mut depth = 0i32;
    let balanced = url.chars().all(|c| {
        depth += match c {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        depth >= 0
    }) && depth == 0;
    let plain = |c: char| !(c.is_whitespace() || c.is_control() || matches!(c, '\\' | '&' | ']' | '<'));
    if balanced && url.chars().all(plain) {
        return url.to_string();
    }
    let mut out = String::from("<");
    for c in url.chars() {
        match c {
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' => {}
            c => out.push(c),
        }
    }
    out.push('>');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::mailhtml::{markdown_to_html, markdown_to_text};

    /// Markdown whose HTML must come back as Markdown that makes it again
    const WRITTEN: &[&str] = &[
        "Hi **there** and *here*, ~~not~~ <u>under</u> `code` [link](https://x.io/a_b?c=1&d=2)",
        "one\ntwo\n\nthree",
        "# One\n\n## Two *it*\n\ntext",
        // Loose lists, and what an item can hold
        "- a\n\n- b\n\n  para in b\n\n- c",
        "1. a\n\n   ```\n   c\n     d\n   ```\n\n2. b",
        "- a\n  - b\n\n  - c\n- d",
        "- a\n  > quoted\n- b\n  ```\n  code\n  ```",
        "1. one\n   - a\n     more\n   - b\n2. two",
        "- one\n  1. a\n     - deep\n  2. b\n- two",
        // Numbers other than 1
        "5. five\n6. six",
        "99. a\n100. b\n     - c",
        // Two lists in a row, and lists after text
        "- a\n- b\n\n* c\n\n1. d\n\n1) e",
        "Hi,\n- x\n- y\n\nbye",
        // Images
        "![pic](http://x/y.png)",
        "see ![a pic](cid:chart@x) and [![](http://x/y.png)](http://x)",
        // Quotes, with anything in them
        "> q1\n> q2\n>\n> q3\n\nafter",
        "> - x\n> - y\n>\n>> deeper\n>> still\n>\n> 3. z",
        "> # Title\n>\n> ```rust\n> let x = 1;\n>\n> // y\n> ```",
        "> a\n\nb\n\n> c",
        // Code
        "```rust\nx\n\n  y ``` z\n```",
        "````\n```\nnot the end\n```\n````",
        "`` a`b `` and ``` `` ```",
        "Thanks\n\n---\n\nAnna",
        "**bold**text and a**b**c",
        "***both*** and **a *b* c**",
    ];

    #[test]
    fn what_it_writes_makes_the_same_mail() {
        for md in WRITTEN {
            let html = markdown_to_html(md);
            let back = html_to_markdown(&html);
            assert_eq!(markdown_to_html(&back), html, "{md:?} came back as {back:?}");
            assert_eq!(markdown_to_text(&back), markdown_to_text(md), "{md:?} came back as {back:?}");
        }
    }

    /// Text that only looks like Markdown stays that text
    #[test]
    fn text_is_escaped_where_it_would_be_read_as_marks() {
        for text in [
            "*literal*", "1986. A year", "3) three", "- a dash", "# not a title", "> not a quote", "```", "---", "-", "_x_ and snake_case", "a * b * c",
            "[x](y)", "[1]: https://x.io", "![x](y)", "<https://x.io>", "<u>no</u>", "<ann@x.com>", "if a<b and c>d", "Vec<String>", "<name>", "<!-- b -->",
            "&copy; &amp; AT&T", r"C:\new\*file", r"\*", "~~gone~~", "`tick", "2*3*4 = 24", "a\\", "+ 1", "#hashtag", "** a", "=== x",
        ] {
            let html = format!("<p>{}</p>", text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"));
            let md = html_to_markdown(&html);
            assert_eq!(markdown_to_text(&md), text, "{md:?}");
            assert_eq!(markdown_to_html(&md), html, "{md:?}");
            // And in the middle of things
            let html = format!("<ul><li>x</li><li>{t}<br>{t}</li></ul><blockquote><b>b</b> {t}</blockquote>", t = &html[3..html.len() - 4]);
            let md = html_to_markdown(&html);
            assert_eq!(markdown_to_text(&md), format!("- x\n- {text}\n  {text}\n\n> b {text}"), "{md:?}");
        }
    }

    /// (HTML other programs write, the Markdown)
    #[test]
    fn drafts_from_elsewhere() {
        for (html, md) in [
            // Gmail: a line is a div, a blank one a div with a break
            (r#"<div dir="ltr">Hi Ann,<div><br></div><div>One line</div><div>and another</div><div><br></div><div>Bye<br></div></div>"#, "Hi Ann,\n\nOne line\nand another\n\nBye"),
            ("<div>a<br><br>b<br>c<br><br><br></div><div>d</div>", "a\n\nb\nc\n\nd"),
            (r#"<ul><li style="x">a</li><ul><li>b</li><li>c</li></ul><li>d</li></ul>"#, "- a\n  - b\n  - c\n- d"),
            (r#"<ol start="5"><li>five</li><li value="9">six</li></ol>"#, "5. five\n6. six"),
            // Spaces at the ends of bold text, and bold over several lines
            ("<b>Note: </b>text <i> it</i>.", "**Note:** text *it*."),
            ("<b><div>a</div><div>b</div></b><div>c</div>", "**a**\n**b**\nc"),
            ("<b>a<br><br>b</b>", "**a**\n\n**b**"),
            ("<b>a</b><b>b</b><i></i><b><strong>c</strong></b>", "**abc**"),
            ("<b>x<br></b>y", "**x**\ny"),
            // Marks Markdown has no way to put there go, the text doesn't
            ("a<b>:b.</b>c", "a:b.c"),
            ("<h1>Big</h1><h3>Small<br>er</h3>", "# Big\n\n## Small er"),
            ("<blockquote><p>q</p></blockquote>text", "> q\n\ntext"),
            ("<ul><li>a<blockquote>q</blockquote>b</li></ul>", "- a\n  > q\n\n  b"),
            (r#"<a href="https://x.io/a b(c">t</a> <a name=x>no</a> <a href='mailto:a@x.com'>a@x.com</a>"#, "[t](<https://x.io/a b(c>) no [a@x.com](mailto:a@x.com)"),
            (r#"<img src="http://x/y.png" alt="a [b]"><img alt="only"><img src="cid:c@x">"#, r"![a \[b\]](http://x/y.png)only![](cid:c@x)"),
            ("<table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table>", "a b\nc"),
            ("<style>p{}</style><!-- <b>x</b> --><title>t</title>a &mdash; b&nbsp;&#8217;c&hellip; 1 < 2", "a — b ’c… 1 < 2"),
            (r#"<div class="imgph" title="a > b">x</div>"#, "[image]x"),
            ("<pre>\na\n  b</pre>", "```\na\n  b\n```"),
            ("</p></li></ul>x</b><li>y", "x\ny"),
            // In a list, but in none of its items
            ("<ol start=3>one<li>two</li>more<blockquote>q</blockquote></ol>", "3. one\n4. two\n   more\n   > q"),
            (r#"<a href="javascript:alert(1)">x</a> <a href="page.html">y</a>"#, "x y"),
            ("", ""),
            ("<div><br></div>", ""),
        ] {
            assert_eq!(html_to_markdown(html), md, "{html}");
        }
        assert_eq!(html_to_markdown(r#"<img src="data:image/png;base64,AA"> <img src="javascript:x" alt="b"> <img src="x.png">"#), "[image] b [image]");
        let huge = format!(r#"a <img src="data:image/png;base64,{}"> b"#, "A".repeat(5000));
        assert_eq!(html_to_markdown(&huge), "a [image] b");
    }

    /// Any HTML: no panic, no hang, no text lost
    #[test]
    fn broken_html_is_read_without_harm() {
        let bits = [
            "<p>", "</p>", "<div>", "</div>", "<ul>", "</ul>", "<ol start=3>", "</ol>", "<li>", "</li>", "<blockquote>", "</blockquote>", "<pre>", "</pre>",
            "<code>", "</code>", "<b>", "</b>", "<i>", "</i>", "<u>", "</u>", "<a href=x>", "</a>", "<br>", "<hr>", "<h2>", "</h2>", "< ", ">", "\"", "&lt;", "&amp;",
            " ", "\n", "*", "_", "`", "- ", "1. ", "[", "](", ")", "é", "w1", "w2", "w3",
        ];
        let mut n = 11u64;
        for _ in 0..4000 {
            let mut html = String::new();
            for _ in 0..14 {
                n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                html.push_str(bits[(n >> 33) as usize % bits.len()]);
            }
            let md = html_to_markdown(&html);
            let again = markdown_to_text(&md);
            for word in ["w1", "w2", "w3"] {
                assert_eq!(again.matches(word).count(), html.matches(word).count(), "{html:?} -> {md:?} -> {again:?}");
            }
        }
    }
}
