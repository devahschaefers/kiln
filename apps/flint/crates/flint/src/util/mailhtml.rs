//! HTML for display and for compose.
//!
//! Display (`sanitize_for_display`): a message's text/html part is
//! attacker-controlled, so it goes through ammonia (an allowlist sanitizer):
//! scripts, styles, forms, event handlers and unknown tags go; links keep
//! only http/https/mailto. Remote images are blocked by default: an `<img>` whose src is not `data:`/`cid:` is removed and
//! counted, so the thread view can offer "Load images". Layout tables are
//! flattened into blocks, since the text view lays tables out as data grids
//! and nearly every table in mail is layout.
//!
//! Compose: the GPUI editor is a plain text area where the user writes the
//! usual Markdown shortcuts (`#`, `-`, `1.`, `>`,
//! fences, `**bold**`). `markdown_to_html` makes the text/html part,
//! `markdown_to_text` the text/plain part. A draft's HTML is turned back into
//! editable text by `util/from_html.rs`.

use crate::util::blocks::{Block, Blocks, Holder};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

pub struct SanitizedHtml {
    pub html: String,
    /// Elements whose remote image was removed (0 when images are allowed)
    #[cfg_attr(not(test), allow(dead_code))]
    pub blocked_images: usize,
}

fn is_inline_scheme(url: &str) -> bool {
    let u = url.trim_start().to_ascii_lowercase();
    u.starts_with("data:") || u.starts_with("cid:")
}

pub fn sanitize_for_display(html: &str, allow_remote_images: bool) -> SanitizedHtml {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let blocked = Arc::new(AtomicUsize::new(0));
    let tags: HashSet<&str> = [
        "a", "b", "strong", "i", "em", "u", "s", "del", "strike", "code", "pre", "blockquote",
        "p", "div", "span", "br", "hr", "ul", "ol", "li", "h1", "h2", "h3", "h4", "h5", "h6",
        "img", "table", "thead", "tbody", "tfoot", "tr", "td", "th", "center", "font", "small",
        "big", "sup", "sub", "mark",
    ]
    .into_iter()
    .collect();

    let counter = blocked.clone();
    let cleaned = ammonia::Builder::default()
        .tags(tags)
        .rm_tags(["style", "script"])
        .clean_content_tags(["style", "script", "title", "head"].into_iter().collect())
        .generic_attributes(HashSet::new())
        .tag_attributes(
            [
                ("a", ["href", "title"].into_iter().collect::<HashSet<_>>()),
                ("img", ["src", "alt", "title", "width", "height"].into_iter().collect()),
            ]
            .into_iter()
            .collect(),
        )
        .url_schemes(["http", "https", "mailto", "data", "cid"].into_iter().collect())
        .link_rel(Some("noreferrer noopener"))
        .attribute_filter(move |element, attribute, value| {
            if element == "img" && attribute == "src" && !allow_remote_images && !is_inline_scheme(value) {
                counter.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            if element == "a" && attribute == "href" && is_inline_scheme(value) {
                return None;
            }
            Some(value.into())
        })
        .clean(html)
        .to_string();

    SanitizedHtml { html: post_process(&cleaned), blocked_images: blocked.load(Ordering::Relaxed) }
}

/// Flatten tables, drop images with nothing to show (no src, or tracking pixels)
fn post_process(html: &str) -> String {
    static TABLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)<(/?)(?:table|thead|tbody|tfoot|tr|td|th|center)\b[^>]*>").unwrap()
    });
    static IMG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<img\b[^>]*>").unwrap());
    static SRC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\bsrc=""#).unwrap());
    static TINY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\b(?:width|height)="[0-2]""#).unwrap());
    let flat = TABLE.replace_all(html, "<${1}div>");
    let flat = unwrap_inline_code(&flat);
    IMG.replace_all(&flat, |c: &regex::Captures| {
        let tag = &c[0];
        if !SRC.is_match(tag) || TINY.is_match(tag) {
            String::new()
        } else {
            tag.to_string()
        }
    })
    .into_owned()
}

/// GPUI Kit's text view (0.9) paints inline code as a box over the whole
/// paragraph, hiding its text. Inline `<code>` outside `<pre>` is unwrapped
/// to plain text until that is fixed upstream; code blocks are unaffected.
fn unwrap_inline_code(html: &str) -> String {
    static PRE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<pre\b.*?</pre>").unwrap());
    static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)</?code\b[^>]*>").unwrap());
    let mut out = String::with_capacity(html.len());
    let mut last = 0;
    for m in PRE.find_iter(html) {
        out.push_str(&CODE.replace_all(&html[last..m.start()], ""));
        out.push_str(m.as_str());
        last = m.end();
    }
    out.push_str(&CODE.replace_all(&html[last..], ""));
    out
}

// ---------- compose ----------

fn md_options() -> pulldown_cmark::Options {
    use pulldown_cmark::Options;
    Options::ENABLE_STRIKETHROUGH
}

/// Characters of `md` that Markdown would read as something no one writing
/// mail means by them, each to be hidden from the parser:
///
/// - `<` of HTML. `if a<b and c>d`, `Vec<String>` and `<name>` are what they
///   say. Only addresses (`<https://…>`, `<ann@x.com>`), `<u>`, and a link's
///   `](<…>)` keep theirs.
/// - `&` of an entity: `&copy;` isn't ©
/// - `:` of a reference's definition, `[1]: https://…`: the line would vanish
///
/// Links and images that aren't to be any are undone later ([`undo_links`]).
fn literal_marks(md: &str) -> Vec<usize> {
    static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^<(?:(?i:https?|mailto|tel):[^\s<>[:cntrl:]]*|[A-Za-z0-9.!#$%&'*+/=?^_`{|}~-]+@[A-Za-z0-9.-]+)>").unwrap()
    });
    static ENTITY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^&(?:#[0-9]+|#[xX][0-9a-fA-F]+|[A-Za-z][A-Za-z0-9]*);").unwrap());
    static MARKERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\s>*+\-0-9.)]*$").unwrap());
    let bytes = md.as_bytes();
    let mut out = Vec::new();
    // Where the address being passed over ends, and the last `\`-escape
    let (mut address_end, mut escaped) = (0, None);
    for (i, b) in md.bytes().enumerate() {
        match b {
            b'\\' if escaped != Some(i) => escaped = Some(i + 1),
            _ if escaped == Some(i) || i < address_end => {}
            b'<' => {
                let rest = &md[i..];
                if let Some(address) = ADDRESS.find(rest) {
                    address_end = i + address.end();
                    continue;
                }
                let tag = ["<u>", "</u>"].into_iter().find(|t| rest.get(..t.len()).is_some_and(|r| r.eq_ignore_ascii_case(t)));
                // Alone on its line, it would start a block of HTML
                let alone = tag.is_some_and(|t| {
                    let line = md[..i].rfind('\n').map_or(0, |n| n + 1);
                    rest[t.len()..].lines().next().is_none_or(|l| l.trim().is_empty()) && MARKERS.is_match(&md[line..i])
                });
                if tag.is_none() || alone {
                    out.push(i);
                }
            }
            b'&' if ENTITY.is_match(&md[i..]) => out.push(i),
            b':' if i > 0 && bytes[i - 1] == b']' => out.push(i),
            b'(' if i > 0 && bytes[i - 1] == b']' => {
                let address = md[i + 1..].trim_start_matches('<');
                if is_link(address) || is_image(address) {
                    address_end = i + 1 + address_len(&md[i + 1..]);
                }
            }
            _ => {}
        }
    }
    out
}

fn starts_with_one_of(address: &str, schemes: &[&str]) -> bool {
    schemes.iter().any(|s| address.get(..s.len()).is_some_and(|a| a.eq_ignore_ascii_case(s)))
}

/// `address` can be a link's: only the web, mail and phone numbers are, never
/// `javascript:`, `data:`, a file, or an address with no scheme
pub fn is_link(address: &str) -> bool {
    starts_with_one_of(address.trim_start(), &["http://", "https://", "mailto:", "tel:"])
}

/// `address` can be an image's: on the web, or a file of the mail itself
pub fn is_image(address: &str) -> bool {
    starts_with_one_of(address.trim_start(), &["http://", "https://", "cid:"])
}

/// How long the address at the start of `s`, after a link's `](`, is: 0 when it never ends.
/// (Markdown has no `<` in one between `<>`, and no more than 32 brackets in one another.)
fn address_len(s: &str) -> usize {
    if let Some(inside) = s.strip_prefix('<') {
        return inside.find(['<', '>', '\n']).filter(|i| !inside[*i..].starts_with('<')).map_or(0, |i| i + 1);
    }
    let mut depth = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' if depth == 32 => return 0,
            '(' => depth += 1,
            ')' if depth == 0 => return i,
            ')' => depth -= 1,
            c if c.is_whitespace() => return i,
            _ => {}
        }
    }
    0
}

/// `md` with each of [`literal_marks`] replaced by a character that means nothing, and what those stand for. None when there's
/// nothing to replace.
fn masked(md: &str) -> Option<(String, Vec<(char, char)>)> {
    let marks = literal_marks(md);
    if marks.is_empty() {
        return None;
    }
    let mut free = (1u8..9).chain(14..32).filter(|c| !md.as_bytes().contains(c));
    let mut bytes = md.as_bytes().to_vec();
    let mut stand_ins: Vec<(char, char)> = Vec::new();
    for i in marks {
        let real = bytes[i] as char;
        let known = stand_ins.iter().find(|(_, r)| *r == real).map(|(c, _)| *c);
        let Some(c) = known.or_else(|| {
            let c = free.next()? as char;
            stand_ins.push((c, real));
            Some(c)
        }) else {
            continue;
        };
        bytes[i] = c as u8;
    }
    Some((String::from_utf8(bytes).ok()?, stand_ins))
}

/// Put back what [`masked`] took out, wherever an event has text
fn unmasked(ev: pulldown_cmark::Event<'_>, stand_ins: &[(char, char)]) -> pulldown_cmark::Event<'static> {
    use pulldown_cmark::{CodeBlockKind, CowStr, Event, Tag};
    let real = |s: CowStr<'_>| -> CowStr<'static> {
        match s.contains(|c: char| stand_ins.iter().any(|(m, _)| *m == c)) {
            true => s.chars().map(|c| stand_ins.iter().find(|(m, _)| *m == c).map_or(c, |(_, r)| *r)).collect::<String>().into(),
            false => s.into_static(),
        }
    };
    match ev {
        Event::Text(s) => Event::Text(real(s)),
        Event::Code(s) => Event::Code(real(s)),
        Event::Html(s) => Event::Html(real(s)),
        Event::InlineHtml(s) => Event::InlineHtml(real(s)),
        Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
            Event::Start(Tag::Link { link_type, dest_url: real(dest_url), title: real(title), id: real(id) })
        }
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
            Event::Start(Tag::Image { link_type, dest_url: real(dest_url), title: real(title), id: real(id) })
        }
        Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(real(info)))),
        other => other.into_static(),
    }
}

type Placed<'a> = (pulldown_cmark::Event<'a>, std::ops::Range<usize>);

/// Any HTML left is text too, but for `<u>` and the `</u>` that ends it (in
/// the same block, and not half inside something else)
fn html_as_text(events: &mut [Placed<'_>]) {
    use pulldown_cmark::{Event, Tag, TagEnd};
    // The `<u>`s open, by how many elements around each were
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut paired = Vec::new();
    let mut depth = 0;
    for (i, (ev, _)) in events.iter().enumerate() {
        match ev {
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                open.retain(|(d, _)| *d < depth);
                depth -= 1;
            }
            Event::InlineHtml(tag) if tag.eq_ignore_ascii_case("<u>") => open.push((depth, i)),
            Event::InlineHtml(tag) if tag.eq_ignore_ascii_case("</u>") => {
                if let Some((_, start)) = open.pop_if(|(d, _)| *d == depth) {
                    paired.extend([start, i]);
                }
            }
            _ => {}
        }
    }
    paired.sort_unstable();
    for (i, (ev, _)) in events.iter_mut().enumerate() {
        match ev {
            Event::InlineHtml(s) if paired.binary_search(&i).is_err() => *ev = Event::Text(std::mem::replace(s, "".into())),
            Event::Html(s) => *ev = Event::Text(std::mem::replace(s, "".into())),
            Event::Start(Tag::HtmlBlock) => *ev = Event::Start(Tag::Paragraph),
            Event::End(TagEnd::HtmlBlock) => *ev = Event::End(TagEnd::Paragraph),
            _ => {}
        }
    }
}

/// Links and images with an address that can't be one ([`is_link`], [`is_image`]) are what was
/// typed: `[x](javascript:…)`, `<data:…>`, `![x](file:…)`
fn undo_links(md: &str, events: &mut [Placed<'_>]) {
    use pulldown_cmark::{Event, LinkType, Tag, TagEnd};
    // The links and images open, and which of them are being undone
    let mut open: Vec<Option<LinkType>> = Vec::new();
    // Where what was read last ends
    let mut read = 0;
    for (ev, range) in events.iter_mut() {
        let undone = match ev {
            Event::Start(Tag::Link { link_type, dest_url, .. }) => {
                open.push((*link_type != LinkType::Email && !is_link(dest_url)).then_some(*link_type));
                open[open.len() - 1].map(|_| range.start..range.start + 1)
            }
            Event::Start(Tag::Image { link_type, dest_url, .. }) => {
                open.push((!is_image(dest_url)).then_some(*link_type));
                open[open.len() - 1].map(|_| range.start..range.start + 2)
            }
            // The rest of it, from the `]` or the `>`
            Event::End(TagEnd::Link | TagEnd::Image) => open.pop().flatten().map(|kind| {
                let close = if kind == LinkType::Autolink { '>' } else { ']' };
                md[read..range.end].find(close).map_or(read, |i| read + i)..range.end
            }),
            _ => None,
        };
        if let Some(typed) = undone {
            *ev = Event::Text(md[typed.clone()].to_string().into());
            *range = typed;
        }
        read = match ev {
            Event::Start(Tag::Image { .. }) => range.start + 2,
            Event::Start(_) => range.start,
            _ => range.end,
        };
    }
}

/// What the composer's Markdown means, with each event's place in the source. Sending and the
/// editor (`crate::markdown`) both read this, so what's shown while writing is what's sent.
///
/// It is CommonMark, except that a line of `-` or `=` under text doesn't make the text a
/// heading: in mail that's a rule, a sign-off (`--`) or a list being started, never a title.
/// And that nothing typed is lost: HTML, entities and link definitions are only text
/// ([`literal_marks`]); the one tag is `<u>`, which Markdown has no mark for.
pub fn compose_events(md: &str) -> Vec<Placed<'_>> {
    let mut events = match masked(md) {
        None => read_events(md, md),
        Some((hidden, stand_ins)) => read_events(md, &hidden).into_iter().map(|(ev, r)| (unmasked(ev, &stand_ins), r)).collect(),
    };
    undo_links(md, &mut events);
    html_as_text(&mut events);
    events
}

/// The events of `parsed`, which is `md` but for characters hidden in it
fn read_events<'a>(md: &'a str, parsed: &'a str) -> Vec<Placed<'a>> {
    use pulldown_cmark::{Event, Tag, TagEnd};
    let mut out = Vec::new();
    // The underline of the heading being undone
    let mut underline: Option<std::ops::Range<usize>> = None;
    for (ev, range) in pulldown_cmark::Parser::new_ext(parsed, md_options()).into_offset_iter() {
        match ev {
            Event::Start(Tag::Heading { .. }) if !md[range.clone()].trim_start().starts_with('#') => {
                let end = range.start + md[range.clone()].trim_end().len();
                let mark = md.as_bytes()[end - 1];
                let len = md.as_bytes()[range.start..end].iter().rev().take_while(|b| **b == mark).count();
                underline = Some(end - len..end);
                out.push((Event::Start(Tag::Paragraph), range));
            }
            Event::End(TagEnd::Heading(_)) if underline.is_some() => {
                let line = underline.take().unwrap_or_default();
                let dashes = md.as_bytes()[line.start] == b'-';
                if dashes && line.len() >= 3 {
                    out.push((Event::End(TagEnd::Paragraph), range));
                    out.push((Event::Rule, line));
                } else if dashes && line.len() == 1 && md[line.end..].starts_with(' ') {
                    // A list under the text, nothing in it yet
                    let item = line.start..line.end + 1;
                    out.push((Event::End(TagEnd::Paragraph), range));
                    out.push((Event::Start(Tag::List(None)), item.clone()));
                    out.push((Event::Start(Tag::Item), item.clone()));
                    out.push((Event::End(TagEnd::Item), item.clone()));
                    out.push((Event::End(TagEnd::List(false)), item));
                } else {
                    out.push((Event::SoftBreak, line.start..line.start));
                    out.push((Event::Text(md[line.clone()].into()), line));
                    out.push((Event::End(TagEnd::Paragraph), range));
                }
            }
            ev => out.push((ev, range)),
        }
    }
    out
}

pub fn markdown_to_html(md: &str) -> String {
    use pulldown_cmark::{Event, HeadingLevel, Tag, TagEnd};
    // `# Title` is the message's largest heading, an h2 (the subject is its title), and so on down
    let lower = |level| match level {
        HeadingLevel::H1 => HeadingLevel::H2,
        HeadingLevel::H2 => HeadingLevel::H3,
        HeadingLevel::H3 => HeadingLevel::H4,
        HeadingLevel::H4 => HeadingLevel::H5,
        HeadingLevel::H5 | HeadingLevel::H6 => HeadingLevel::H6,
    };
    let events = compose_events(md).into_iter().map(|(ev, _)| match ev {
        // One Enter is one line break, as in the rich editor
        Event::SoftBreak => Event::HardBreak,
        Event::Start(Tag::Heading { level, id, classes, attrs }) => {
            Event::Start(Tag::Heading { level: lower(level), id, classes, attrs })
        }
        Event::End(TagEnd::Heading(level)) => Event::End(TagEnd::Heading(lower(level))),
        other => other,
    });
    let mut out = String::new();
    pulldown_cmark::html::push_html(&mut out, events);
    out.truncate(out.trim_end().len());
    out
}

/// The text/plain part: what the reader sees, without Markdown syntax. Every
/// line of a quote has its `>`, and what's in a list lines up under its item.
pub fn markdown_to_text(md: &str) -> String {
    use pulldown_cmark::{Event, Tag, TagEnd};
    let mut blocks = Blocks::new();
    // The block being read, and where the links and images in it start
    let mut line = String::new();
    let mut links: Vec<(usize, String)> = Vec::new();
    // Text right in a tight list's item, with no paragraph around it
    let bare = |blocks: &mut Blocks, line: &mut String| {
        if !line.is_empty() {
            blocks.add(&std::mem::take(line), Block::Line);
        }
    };
    for (ev, _) in compose_events(md) {
        match ev {
            Event::Text(t) | Event::Code(t) | Event::InlineMath(t) | Event::DisplayMath(t) => line.push_str(&t),
            Event::SoftBreak | Event::HardBreak => line.push('\n'),
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => links.push((line.len(), dest_url.to_string())),
            // Nothing to read in it: then its address
            Event::End(TagEnd::Link | TagEnd::Image) => match links.pop() {
                Some((start, url)) if line.len() == start => line.push_str(&url),
                _ => {}
            },
            Event::Start(tag) => {
                let holder = match tag {
                    Tag::List(first) => Holder::List(first),
                    Tag::Item => Holder::Item,
                    Tag::BlockQuote(_) => Holder::Quote,
                    Tag::Paragraph => {
                        blocks.loosen();
                        continue;
                    }
                    Tag::Heading { .. } | Tag::CodeBlock(_) => {
                        bare(&mut blocks, &mut line);
                        continue;
                    }
                    _ => continue,
                };
                bare(&mut blocks, &mut line);
                blocks.open(holder);
            }
            Event::End(TagEnd::Paragraph) => blocks.add(&std::mem::take(&mut line), Block::Own),
            Event::End(TagEnd::Heading(_)) => blocks.add(&std::mem::take(&mut line), blocks.snug()),
            Event::End(TagEnd::CodeBlock) => {
                let code = std::mem::take(&mut line);
                blocks.add(code.strip_suffix('\n').unwrap_or(&code), blocks.snug());
            }
            Event::End(TagEnd::List(_) | TagEnd::Item | TagEnd::BlockQuote(_)) => {
                bare(&mut blocks, &mut line);
                blocks.close();
            }
            Event::Rule => {
                bare(&mut blocks, &mut line);
                blocks.add("---", blocks.snug());
            }
            _ => {}
        }
    }
    bare(&mut blocks, &mut line);
    let out = blocks.finish();
    out.trim_end().trim_start_matches('\n').to_string()
}

/// Entities as the characters they stand for
pub fn decode_entities(s: &str) -> String {
    static ENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"&(#[xX][0-9a-fA-F]+|#[0-9]+|[a-zA-Z][a-zA-Z0-9]*);").unwrap());
    ENT.replace_all(s, |c: &regex::Captures| {
        let body = &c[1];
        if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
            return u32::from_str_radix(hex, 16).ok().and_then(char::from_u32).map(String::from).unwrap_or_default();
        }
        if let Some(dec) = body.strip_prefix('#') {
            return dec.parse::<u32>().ok().and_then(char::from_u32).map(String::from).unwrap_or_default();
        }
        match body {
            "amp" => "&",
            "lt" => "<",
            "gt" => ">",
            "quot" => "\"",
            "apos" => "'",
            "nbsp" => " ",
            _ => return named_entity(&c[0]),
        }
        .to_string()
    })
    .into_owned()
}

/// The Markdown parser has the whole table of them
fn named_entity(entity: &str) -> String {
    match pulldown_cmark::Parser::new(entity).nth(1) {
        Some(pulldown_cmark::Event::Text(t)) => t.to_string(),
        _ => entity.to_string(),
    }
}

pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::from_html::html_to_markdown;

    #[test]
    fn blocks_remote_images_and_scripts() {
        let s = sanitize_for_display(
            r#"<p onclick="x()">Hi<script>evil()</script></p><img src="https://t.co/p.gif" width="600"><img src="data:image/png;base64,AA" width="10"><a href="javascript:x">j</a><a href="https://ok">ok</a>"#,
            false,
        );
        assert_eq!(s.blocked_images, 1);
        assert!(!s.html.contains("script") && !s.html.contains("onclick"));
        assert!(!s.html.contains("t.co"));
        assert!(s.html.contains("data:image/png"));
        assert!(s.html.contains(r#"href="https://ok""#));
        assert!(!s.html.contains("javascript"));
    }

    #[test]
    fn allows_images_on_request_but_drops_pixels() {
        let s = sanitize_for_display(
            r#"<img src="https://h/a.png" width="300"><img src="https://h/p.gif" width="1" height="1">"#,
            true,
        );
        assert_eq!(s.blocked_images, 0);
        assert!(s.html.contains("a.png") && !s.html.contains("p.gif"));
    }

    #[test]
    fn unwraps_inline_code_only() {
        let s = sanitize_for_display("<p>Run <code>x</code></p><pre><code>y</code></pre>", false);
        assert_eq!(s.html, "<p>Run x</p><pre><code>y</code></pre>");
    }

    #[test]
    fn flattens_tables() {
        let s = sanitize_for_display("<table><tr><td>a</td><td>b</td></tr></table>", false);
        assert_eq!(s.html, "<div><div><div><div>a</div><div>b</div></div></div></div>");
    }

    #[test]
    fn markdown_round_trip() {
        let md = "# Plan\n\nHello **there**\nsecond line\n\n- one\n- two\n\n> quoted";
        let html = markdown_to_html(md);
        assert!(html.starts_with("<h2>Plan</h2>"));
        assert!(html.contains("<strong>there</strong><br />"));
        assert!(html.contains("<li>one</li>"));
        let text = markdown_to_text(md);
        assert_eq!(text, "Plan\n\nHello there\nsecond line\n\n- one\n- two\n\n> quoted");
        let back = html_to_markdown(&html);
        assert!(back.starts_with("# Plan\n\nHello **there**\nsecond line"), "{back}");
        assert!(back.contains("- one\n- two"), "{back}");
    }

    #[test]
    fn headings_keep_their_levels() {
        let md = "# One\n\n## Two\n\n### Three";
        let html = markdown_to_html(md);
        assert_eq!(html, "<h2>One</h2>\n<h3>Two</h3>\n<h4>Three</h4>");
        assert_eq!(html_to_markdown(&html), md);
    }

    /// What was typed is what is sent, in both parts and after a reopen
    #[test]
    fn nothing_that_looks_like_html_is_lost() {
        for md in [
            "if a<b and c>d", "use Vec<String> here", "call <name> at <time>", "<name>", "a <!-- b --> c", "<!-- never closed", "<div>hello</div>\nworld",
            "<div>\nhello\n</div>", "std::vec<foo::Bar>", "<script>x</script>", "<pre>\n\nstill here", "<br>", "<img src=x>", "a </u> b", "a <u> b", "<u>\n\nx",
            "<?php x ?>", "<![CDATA[x]]>", "&copy; &amp; &#65; AT&T", "[1]: https://x.io", "see [1]\n\n[1]: <b>", "x](<b>", "<B>loud</B>", "a<b", "< b>", "<>",
        ] {
            assert_eq!(markdown_to_text(md), md, "text");
            let html = markdown_to_html(md);
            let shown = decode_entities(&html.replace("<p>", "").replace("</p>", "\n").replace("<br />\n", "\n"));
            assert_eq!(shown.trim_end(), md, "html {html:?}");
            let back = html_to_markdown(&html);
            assert_eq!((markdown_to_text(&back), markdown_to_html(&back)), (md.to_string(), html), "reopened as {back:?}");
        }
        // Links that lead nowhere a link in mail should
        for md in ["[x](javascript:alert(1))", "[x](JavaScript:alert)", "[x](<javascript:a b>)", "[a](file:///etc/passwd)", "[a](x.html)", "[a](#b)", "[a]()", "[x](data:text/html,<b>)",
            "[x](vbscript:&copy;)", "[x [y](http://ok.io)](js:x)", "<ftp://x.io/a>", "[x](cid:a@b)", "[x](java\tscript:a)"] {
            let html = markdown_to_html(md);
            assert!(!html.to_lowercase().contains("href=\"") || html.contains("href=\"http://ok.io\""), "{html}");
            if !md.contains("ok.io") {
                assert_eq!(markdown_to_text(md), md);
                assert_eq!(html, format!("<p>{}</p>", escape_html(md)), "{md}");
            }
        }
        // Nor do autolinks and images, whatever is around them
        for md in ["[t](<data:text/html,x>)", "<data:text/html,x>", "<javascript:alert(1)>", "![x](javascript:alert(1))", "![x](data:image/png;base64,AA)", "![](DATA:x)",
            "![a *b*](file:///x)", "![x](y.png)", "`[a](http://(`](javascript:x) [b](javascript:y) <data:z>", "[a\\]](js:x)", "![![x](data:a)](data:b)", "[[x](js:a)](js:b)", "> [a](js:x) b"] {
            let html = markdown_to_html(md);
            assert!(!html.contains("href=") && !html.contains("<img"), "{md} {html}");
            let shown = md.replace(['*', '`'], "").replace("\\]", "]");
            assert_eq!(markdown_to_text(md), shown, "{md}");
        }
        assert_eq!(markdown_to_html("**a [b](js:x) c** d"), "<p><strong>a [b](js:x) c</strong> d</p>");
        assert_eq!(markdown_to_html("[![a](data:x)](http://x.io)"), "<p><a href=\"http://x.io\">![a](data:x)</a></p>");
        assert_eq!(markdown_to_html("![a](cid:b) ![c](https://x.io/d)"), "<p><img src=\"cid:b\" alt=\"a\" /> <img src=\"https://x.io/d\" alt=\"c\" /></p>");
        for md in ["[x](HTTPS://x.io)", "[x](mailto:a@x.io)", "[x](tel:+123)", "[x](<http://x.io/a b>)"] {
            assert!(markdown_to_html(md).contains("<a href="), "{md}");
        }
        // Next to what is Markdown
        let md = "**<b>** *a<b* `c<d>` <u>e<f></u> [g<h>](<http://i/j k>) \\<k>\n\n    <l>\n\n```<m>\n<n>\n```";
        assert_eq!(
            markdown_to_html(md),
            "<p><strong>&lt;b&gt;</strong> <em>a&lt;b</em> <code>c&lt;d&gt;</code> <u>e&lt;f&gt;</u> <a href=\"http://i/j%20k\">g&lt;h&gt;</a> &lt;k&gt;</p>\n<pre><code>&lt;l&gt;\n</code></pre>\n<pre><code class=\"language-&lt;m&gt;\">&lt;n&gt;\n</code></pre>"
        );
        assert_eq!(markdown_to_text(md), "<b> a<b c<d> e<f> g<h> <k>\n\n<l>\n\n<n>");
        // Addresses are still links
        assert_eq!(markdown_to_html("<https://x.io/?a=1&b;c> <a@x.io>"), "<p><a href=\"https://x.io/?a=1&amp;b;c\">https://x.io/?a=1&amp;b;c</a> <a href=\"mailto:a@x.io\">a@x.io</a></p>");
        assert_eq!(markdown_to_html("[a](http://x?a=1&amp;b=2) [b](http://[::1]:80/)"), "<p><a href=\"http://x?a=1&amp;b=2\">a</a> <a href=\"http://%5B::1%5D:80/\">b</a></p>");
    }

    /// Bad links in one another, and other things that could take long to read
    #[test]
    fn deep_nesting_takes_no_time() {
        let start = std::time::Instant::now();
        for (open, close) in [("[", "](js:x)"), ("![", "](data:x)"), ("[", "](cid:x)"), ("<data:", ">"), ("[<u>", "](js:x)"), ("[", "](http://x)"), ("`[a](http://(`[", "](js:x)"), ("[a](<http://x", ")"), ("[a](http://x", "")] {
            let md = format!("{}w{}", open.repeat(5000), close.repeat(5000));
            let html = markdown_to_html(&md);
            assert!(!html.contains("\"js:") && !html.contains("\"data:") && !html.contains("\"cid:"));
            if !open.contains(['`', '(']) && !close.contains("http") {
                assert_eq!(markdown_to_text(&md), md, "nothing is lost");
            }
        }
        // Reading it anew for each took minutes
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    }

    /// Whatever is typed, only good addresses go out, and every word does
    #[test]
    fn no_bad_address_gets_out() {
        let bits = [
            "[", "![", "]", "](", ")", "(", "<", ">", "`", "``", "\\", "\n", "\n\n", "> ", "- ", "*", "_", " ", "&", "&#58;", "\"", "javascript:", "data:", "http://", "cid:", "mailto:", "<u>", "</u>", "w1", "w2", "w3", "é", "\u{1}",
        ];
        let mut n = 7u64;
        for _ in 0..30_000 {
            let mut md = String::new();
            for _ in 0..14 {
                n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                md.push_str(bits[(n >> 33) as usize % bits.len()]);
            }
            let mut all = String::new();
            for (ev, range) in compose_events(&md) {
                use pulldown_cmark::{CodeBlockKind, Event, Tag};
                match &ev {
                    Event::Text(t) | Event::Code(t) | Event::InlineHtml(t) | Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(t))) => all.push_str(t),
                    Event::Start(Tag::Link { dest_url, title, .. } | Tag::Image { dest_url, title, .. }) => all.extend([dest_url, title].map(|s| s.to_string())),
                    _ => {}
                }
                assert!(md.get(range).is_some(), "{md:?}");
                match ev {
                    pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { link_type, dest_url, .. }) if link_type != pulldown_cmark::LinkType::Email => assert!(is_link(&dest_url), "{md:?}"),
                    pulldown_cmark::Event::Start(pulldown_cmark::Tag::Image { dest_url, .. }) => assert!(is_image(&dest_url), "{md:?}"),
                    _ => {}
                }
            }
            let html = markdown_to_html(&md);
            for bad in ["href=\"javascript", "href=\"data", "src=\"javascript", "src=\"data"] {
                assert!(!html.contains(bad), "{md:?} {html}");
            }
            for word in ["javascript:", "data:", "w1", "w2", "w3"] {
                assert!(all.matches(word).count() >= md.matches(word).count(), "{md:?} {all:?}");
            }
        }
    }

    #[test]
    fn underlines_pair_up_within_what_they_are_in() {
        assert_eq!(markdown_to_html("a <u>b\nc</u>"), "<p>a <u>b<br />\nc</u></p>");
        assert_eq!(markdown_to_html("**a <u>b** c</u>"), "<p><strong>a &lt;u&gt;b</strong> c&lt;/u&gt;</p>");
        assert_eq!(markdown_to_html("<u>a\n\nb</u>"), "<p>&lt;u&gt;a</p>\n<p>b&lt;/u&gt;</p>");
        assert_eq!(markdown_to_text("- <u>a</u>\n- <u>b"), "- a\n- <u>b");
    }

    /// (as typed, the plain part)
    #[test]
    fn the_plain_part_keeps_its_shape() {
        for (md, text) in [
            ("> q1\n> q2\n>\n> q3\n\nafter", "> q1\n> q2\n>\n> q3\n\nafter"),
            ("> a\nlazy", "> a\n> lazy"),
            ("> - x\n>   y\n> - z\n>\n> > in\n> > in", "> - x\n>   y\n> - z\n>\n>> in\n>> in"),
            ("> ```\n> a\n>\n>   b\n> ```", "> a\n>\n>   b"),
            ("- a\n- b\n\n  para in b\n- c", "- a\n\n- b\n\n  para in b\n\n- c"),
            ("1. a\n\n   ```\n   c\n   ```\n2. b", "1. a\n\n   c\n\n2. b"),
            ("9. nine\n   - x\n10. ten\n    more", "9. nine\n   - x\n10. ten\n    more"),
            ("Hi,\n- x\n- y\n\nbye", "Hi,\n\n- x\n- y\n\nbye"),
            ("    indented\n\ntext", "indented\n\ntext"),
            ("```\na\n\n\n\nb\n```", "a\n\n\n\nb"),
            ("![pic](http://x/y.png) ![](http://x/z.png) [](http://x)", "pic http://x/z.png http://x"),
            ("", ""),
        ] {
            assert_eq!(markdown_to_text(md), text, "{md:?}");
        }
    }

    #[test]
    fn dashes_under_text_are_not_a_heading() {
        assert_eq!(markdown_to_html("Thanks\n---\nAnna"), "<p>Thanks</p>\n<hr />\n<p>Anna</p>");
        assert_eq!(markdown_to_html("Thanks\n-- \nAnna"), "<p>Thanks<br />\n--</p>\n<p>Anna</p>");
        assert_eq!(markdown_to_html("Total\n==="), "<p>Total<br />\n===</p>");
        assert_eq!(markdown_to_html("List:\n- "), "<p>List:</p>\n<ul>\n<li></li>\n</ul>");
        assert_eq!(markdown_to_text("Thanks\n---\nAnna"), "Thanks\n\n---\n\nAnna");
        assert_eq!(html_to_markdown("<p>Thanks</p>\n<hr />\n<p>Anna</p>"), "Thanks\n\n---\n\nAnna");
    }

    #[test]
    fn nested_lists_survive_a_saved_draft() {
        for md in ["1. one\n   - a\n   - b\n2. two", "- one\n  1. a\n     - deep\n  2. b\n- two"] {
            let html = markdown_to_html(md);
            let back = html_to_markdown(&html);
            assert_eq!(back, md);
            assert_eq!(markdown_to_html(&back), html);
        }
    }

    #[test]
    fn rich_editor_html_to_markdown() {
        let md = html_to_markdown(
            "<p>Hi &amp; bye</p><ol><li><p>a</p></li><li><p>b</p></li></ol><pre><code>x = 1</code></pre><p><a href=\"https://x.io\">x</a></p>",
        );
        assert_eq!(md, "Hi & bye\n\n1. a\n2. b\n\n```\nx = 1\n```\n\n[x](https://x.io)");
    }
}
