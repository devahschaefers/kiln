//! Page citations in answers. The model is asked to cite as `[p. 12]` or `[p. 12: "exact
//! words"]`; these (and the usual variants: `p 12`, `pp. 12–14`, `page 12`, `p. 3, 7`, in
//! brackets or parentheses) become Markdown links to `folio://page/12` (with `?q=` and the
//! words), which the panel follows: it goes to the page and flashes the words, or the page.
//! Citations in code are left alone, and so is a bracket that is already a link.

/// Where a citation points
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cite {
    /// 1-based
    pub page: usize,
    /// Words to find on the page
    pub quote: Option<String>,
}

const SCHEME: &str = "folio://page/";

pub fn url(c: &Cite) -> String {
    match &c.quote {
        Some(q) => format!("{SCHEME}{}?q={}", c.page, encode(q)),
        None => format!("{SCHEME}{}", c.page),
    }
}

/// A citation link's target
pub fn parse(url: &str) -> Option<Cite> {
    let rest = url.strip_prefix(SCHEME)?;
    let (page, q) = match rest.split_once('?') {
        Some((p, q)) => (p, q.strip_prefix("q=").map(decode)),
        None => (rest, None),
    };
    let page = page.parse::<usize>().ok().filter(|&p| p > 0)?;
    Some(Cite { page, quote: q.filter(|q| !q.trim().is_empty()) })
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h << 4 | l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A citation found at the start of `s` (just after its opening bracket): its pages as written
/// ("12–14" or "3, 7"), each page number with its text, the quote, and the length consumed up
/// to and including the closing bracket
struct Found {
    /// The word as written ("p.", "pp.", "page") and each listed item: (text, first page)
    word: String,
    items: Vec<(String, usize)>,
    quote: Option<String>,
    len: usize,
}

fn scan(s: &str, close: char) -> Option<Found> {
    let lower = s.to_ascii_lowercase();
    let word_len = ["pages", "page", "pp.", "pp", "p.", "p"].iter().find(|w| lower.starts_with(*w)).map(|w| w.len())?;
    let word = s[..word_len].to_string();
    let mut i = word_len;
    let rest = &s[i..];
    let ws = rest.len() - rest.trim_start_matches([' ', '\u{a0}']).len();
    if ws == 0 && !word.ends_with('.') {
        return None; // "p12" isn't a citation, nor is "page12"
    }
    i += ws;
    let mut items = Vec::new();
    loop {
        let r = &s[i..];
        let digits = r.len() - r.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits == 0 || digits > 6 {
            return None;
        }
        let first: usize = r[..digits].parse().ok()?;
        let mut end = digits;
        // A range: 12–14, 12-14, 12—14
        let after = &r[end..];
        if let Some(dash) = ['\u{2013}', '-', '\u{2014}'].iter().find(|d| after.starts_with(**d)) {
            let a2 = &after[dash.len_utf8()..];
            let d2 = a2.len() - a2.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if d2 > 0 && d2 <= 6 {
                end += dash.len_utf8() + d2;
            }
        }
        if first == 0 {
            return None;
        }
        items.push((r[..end].to_string(), first));
        i += end;
        // Another: ", 7", " and 7", " & 7"
        let r = &s[i..];
        let sep = [", ", ",", " and ", " & "].iter().find(|p| r.starts_with(**p) && r[p.len()..].starts_with(|c: char| c.is_ascii_digit()));
        match sep {
            Some(p) => i += p.len(),
            None => break,
        }
    }
    let mut quote = None;
    let r = &s[i..];
    if let Some(r2) = r.strip_prefix(':').or_else(|| r.strip_prefix(',')) {
        let lead = r2.len() - r2.trim_start().len();
        let body = &r2[lead..];
        let (open, shut) = match body.chars().next()? {
            '"' => ('"', '"'),
            '\u{201c}' => ('\u{201c}', '\u{201d}'),
            '\'' => ('\'', '\''),
            _ => return None,
        };
        let inner = &body[open.len_utf8()..];
        let q_end = inner.find(shut)?;
        if q_end > 400 {
            return None;
        }
        quote = Some(inner[..q_end].to_string());
        i += 1 + lead + open.len_utf8() + q_end + shut.len_utf8();
    }
    s[i..].starts_with(close).then_some(Found { word, items, quote, len: i + close.len_utf8() })
}

fn emit(f: &Found, pages: usize, out: &mut String) {
    for (n, (text, page)) in f.items.iter().enumerate() {
        // A no-break space: "p." and its number never part at a line's end
        let label = if n == 0 { format!("{}\u{a0}{text}", f.word) } else { text.clone() };
        if n > 0 {
            out.push_str(", ");
        }
        // A page the document doesn't have stays as written, not a link
        if *page > pages {
            out.push_str(&label);
            continue;
        }
        // The quote belongs to the citation, and points at its first page
        let c = Cite { page: *page, quote: if n == 0 { f.quote.clone() } else { None } };
        out.push_str(&format!("[{}]({})", label.replace(['[', ']'], ""), url(&c)));
    }
}

/// `md` with its citations turned into links
pub fn link(md: &str) -> String {
    link_within(md, usize::MAX)
}

/// [`link`], for a document of `pages` pages: a citation of a page past its end isn't a link.
///
/// It runs on an answer whose math is already in the view's forms (`math::render`): `$…$` and
/// `$$` blocks are left alone, so a citation never becomes a link inside a formula (VERIFY-CLEAN3
/// L-1: Folio's own `folio://` address showed in one), and `\$` and `\[` are text.
pub fn link_within(md: &str, pages: usize) -> String {
    let mut out = String::with_capacity(md.len() + 64);
    let mut fence: Option<&str> = None;
    for line in md.split_inclusive('\n') {
        // Fences and displays in a quote count too
        let t = line.trim_start_matches([' ', '>']);
        if let Some(f) = fence {
            out.push_str(line);
            if t.trim_end() == f || (f != "$$" && t.starts_with(f)) {
                fence = None;
            }
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(&t[..3]);
            out.push_str(line);
            continue;
        }
        if t.trim_end() == "$$" {
            fence = Some("$$");
            out.push_str(line);
            continue;
        }
        link_line(line, pages, &mut out);
    }
    out
}

fn link_line(line: &str, pages: usize, out: &mut String) {
    let mut i = 0;
    let mut code = false;
    let b = line.as_bytes();
    let mut math = false;
    while i < line.len() {
        let c = b[i];
        if c == b'`' && !math {
            code = !code;
        } else if c == b'\\' && !code {
            // An escape: the next character is text ("\$", "\[")
            let next = line[i + 1..].chars().next().map_or(0, char::len_utf8);
            out.push_str(&line[i..i + 1 + next]);
            i += 1 + next;
            continue;
        } else if c == b'$' && !code {
            math = !math;
        } else if !code && !math && (c == b'[' || c == b'(') {
            let close = if c == b'[' { ']' } else { ')' };
            let prev = line[..i].chars().next_back();
            if let Some(f) = (prev != Some('!') && prev != Some(']')).then(|| scan(&line[i + 1..], close)).flatten() {
                let end = i + 1 + f.len;
                // Already a link: "[p. 3](...)"; none of its pages in the document: as written
                if f.items.iter().all(|(_, p)| *p > pages) {
                    out.push_str(&line[i..end]);
                    i = end;
                    continue;
                }
                if !(c == b'[' && line[end..].starts_with('(')) {
                    if c == b'(' {
                        out.push('(');
                        emit(&f, pages, out);
                        out.push(')');
                    } else {
                        emit(&f, pages, out);
                    }
                    i = end;
                    continue;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8().max(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// After math is in the view's forms, a citation inside a formula stays as written, and an
    /// escaped bracket is text (VERIFY-CLEAN3 L-1, L-3)
    #[test]
    fn citations_inside_math_or_escapes_stay_as_written() {
        assert_eq!(link("$x [p. 5]$ and [p. 5]"), "$x [p. 5]$ and [p.\u{a0}5](folio://page/5)");
        assert_eq!(link("$$\nx [p. 5]\n$$\n\nthen [p. 5]"), "$$\nx [p. 5]\n$$\n\nthen [p.\u{a0}5](folio://page/5)");
        assert_eq!(link("costs \\$5 [p. 5] and \\$6"), "costs \\$5 [p.\u{a0}5](folio://page/5) and \\$6");
        assert_eq!(link("\\[p. 5\\]"), "\\[p. 5\\]");
        assert_eq!(link("> $$\n> x [p. 5]\n> $$\n"), "> $$\n> x [p. 5]\n> $$\n");
    }

    #[test]
    fn the_usual_ways_of_citing_become_links() {
        assert_eq!(link("See [p. 12]."), "See [p.\u{a0}12](folio://page/12).");
        assert_eq!(link("See (p. 12)."), "See ([p.\u{a0}12](folio://page/12)).");
        assert_eq!(link("[pp. 12\u{2013}14] and [page 3]"), "[pp.\u{a0}12\u{2013}14](folio://page/12) and [page\u{a0}3](folio://page/3)");
        assert_eq!(link("[p 7] [P. 8]"), "[p\u{a0}7](folio://page/7) [P.\u{a0}8](folio://page/8)");
        assert_eq!(link("[p. 3, 7]"), "[p.\u{a0}3](folio://page/3), [7](folio://page/7)");
        assert_eq!(link("[pp. 3 and 9-10]"), "[pp.\u{a0}3](folio://page/3), [9-10](folio://page/9)");
    }

    #[test]
    fn a_quote_rides_along_to_find_on_the_page() {
        let l = link("It says so [p. 5: \"the χ² test\"].");
        assert_eq!(l, "It says so [p.\u{a0}5](folio://page/5?q=the%20%CF%87%C2%B2%20test).");
        let url = l.split(['(', ')']).nth(1).unwrap();
        assert_eq!(parse(url), Some(Cite { page: 5, quote: Some("the χ² test".into()) }));
        assert_eq!(link("[p. 5: \u{201c}curly\u{201d}]"), "[p.\u{a0}5](folio://page/5?q=curly)");
        assert_eq!(parse("folio://page/9"), Some(Cite { page: 9, quote: None }));
        assert_eq!(parse("folio://page/0"), None);
        assert_eq!(parse("https://example.com"), None);
        assert_eq!(parse("folio://page/2?q=a%2"), Some(Cite { page: 2, quote: Some("a%2".into()) }));
    }

    #[test]
    fn code_links_and_lookalikes_are_left_alone() {
        for s in [
            "`[p. 3]` in code",
            "```\n[p. 3]\n```\n",
            "already [p. 3](https://x)",
            "![p. 3](img.png)",
            "[p12] [pages] [p. 0] (p.) [p. 3 more] [page 1234567]",
            "the (p < 0.05) result and [p. x]",
            "an [unfinished [p. 3",
        ] {
            assert_eq!(link(s), s, "{s}");
        }
        // Outside the code on the same line it still links
        assert_eq!(link("`x` [p. 2]"), "`x` [p.\u{a0}2](folio://page/2)");
        assert_eq!(link("```\n[p. 3]\n```\n[p. 4]"), "```\n[p. 3]\n```\n[p.\u{a0}4](folio://page/4)");
    }

    #[test]
    fn pages_past_the_end_are_not_links() {
        assert_eq!(link_within("See [p. 9999] and [p. 3].", 12), "See [p. 9999] and [p.\u{a0}3](folio://page/3).");
        assert_eq!(link_within("(pp. 3, 40)", 12), "([pp.\u{a0}3](folio://page/3), 40)");
        assert_eq!(link("[p. 9999]"), "[p.\u{a0}9999](folio://page/9999)");
    }
}
