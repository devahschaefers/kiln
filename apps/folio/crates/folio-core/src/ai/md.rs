//! Answers' Markdown, read the way the answer view reads it: gpui-base parses with `markdown`
//! (GFM, plus `$…$` and `$$` math), and so does this, so what Folio finds here is what the view
//! draws. Two uses:
//! - the view's tables (Folio marks each row's end to fade a cut table: `tables.rs` in the app);
//! - what a selection copies as ([`plain`]): the text as it reads, never its markup, with a list's
//!   numbers or bullets and a table's cells apart (VERIFY-CLEAN4 M-2, N-5).

pub use markdown::mdast;
use markdown::mdast::Node;

/// The marker Folio puts at a table row's end (`tables.rs`): inline HTML that draws nothing and
/// never reaches the clipboard
pub const EDGE: &str = "<folio-edge/>";

/// The line break Folio puts in a long table cell (`tables.rs` in the app): the view breaks the
/// line there, and a copy reads it as the space it replaced
pub const WRAP: &str = "<br class=\"folio-wrap\">";

/// `md` parsed as the answer view parses it
pub fn parse(md: &str) -> Option<Node> {
    let mut o = markdown::ParseOptions::gfm();
    o.constructs.math_text = true;
    o.constructs.math_flow = true;
    markdown::to_mdast(md, &o).ok()
}

/// Every node under `n` (and `n`), parents first
pub fn walk<'a>(n: &'a Node, f: &mut impl FnMut(&'a Node)) {
    f(n);
    if let Some(c) = n.children() {
        for c in c {
            walk(c, f);
        }
    }
}

/// A selection of an answer (its Markdown, as the view copies a selection's source) as the
/// text to paste: paragraphs and headings as they read, a blank line apart; a list's items one
/// a line, numbered as shown or with "•", nested ones a tab further in; a table's cells a tab
/// apart and its rows a line apart; a formula as its TeX, in `$…$` or a `$$` block, since a
/// formula is its TeX (VERIFY-CLEAN5 M-2: no plain reading survives a matrix or `aligned`); a
/// link as its words and, unless it is a citation, its address in brackets (N-7); a line break as
/// one; no markers or tags of any kind.
pub fn plain(md: &str) -> String {
    let md = signs(&md.replace(EDGE, "").replace(WRAP, " "));
    let Some(root) = parse(&md) else { return md };
    let blocks: Vec<String> = root.children().map_or(&[][..], |c| &c[..]).iter().filter_map(block).collect();
    blocks.join("\n\n").trim_end().to_string()
}

/// `md` with each dollar sign that isn't a formula's (`math::DOLLAR`: a dollar, then a word
/// joiner) escaped, and the joiners gone. The view hands back a selection's source where it
/// copies a block whole, and its words as shown (the escape gone) where it rebuilds part of one;
/// the joiner marks the sign either way, so a price never pairs with the next dollar as a formula
fn signs(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut chars = md.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '$' if chars.peek() == Some(&'\u{2060}') && !out.ends_with('\\') => out.push_str("\\$"),
            '\u{2060}' => {}
            c => out.push(c),
        }
    }
    out
}

fn block(n: &Node) -> Option<String> {
    let s = match n {
        Node::Paragraph(_) | Node::Heading(_) => inline(n),
        Node::Blockquote(q) => q.children.iter().filter_map(block).collect::<Vec<_>>().join("\n\n"),
        Node::List(l) => {
            let mut lines = Vec::new();
            for (k, item) in l.children.iter().enumerate() {
                let Node::ListItem(item) = item else { continue };
                let mut mark = if l.ordered { format!("{}. ", l.start.unwrap_or(1) as usize + k) } else { "• ".to_string() };
                match item.checked {
                    Some(true) => mark.push_str("☑ "),
                    Some(false) => mark.push_str("☐ "),
                    None => {}
                }
                let body = item.children.iter().filter_map(block).collect::<Vec<_>>().join("\n");
                for (i, line) in body.lines().enumerate() {
                    lines.push(if i == 0 { format!("{mark}{line}") } else { format!("\t{line}") });
                }
                if body.is_empty() {
                    lines.push(mark.trim_end().to_string());
                }
            }
            lines.join("\n")
        }
        Node::Table(t) => t
            .children
            .iter()
            .map(|row| row.children().map_or(&[][..], |c| &c[..]).iter().map(|c| inline(c).trim().to_string()).collect::<Vec<_>>().join("\t"))
            .collect::<Vec<_>>()
            .join("\n"),
        Node::Code(c) => c.value.clone(),
        Node::Math(m) => format!("$$\n{}\n$$", m.value.trim()),
        Node::Html(h) => untagged(&h.value).trim().to_string(),
        Node::ThematicBreak(_) | Node::Definition(_) | Node::Yaml(_) | Node::Toml(_) => return None,
        _ => match n.children() {
            Some(c) => c.iter().filter_map(block).collect::<Vec<_>>().join("\n\n"),
            None => inline(n),
        },
    };
    (!s.trim().is_empty()).then_some(s)
}

/// A block's inline content as it reads
fn inline(n: &Node) -> String {
    let mut out = String::new();
    inline_into(n, &mut out);
    out
}

fn inline_into(n: &Node, out: &mut String) {
    match n {
        // A soft line break inside a paragraph is a space, as the view flows it
        Node::Text(t) => out.push_str(&t.value.replace(['\r', '\n'], " ")),
        Node::InlineCode(c) => out.push_str(&c.value),
        Node::InlineMath(m) => {
            out.push('$');
            out.push_str(m.value.trim());
            out.push('$');
        }
        // `<br>` is a line break; any other tag is markup
        Node::Html(h) if is_break(&h.value) => out.push('\n'),
        Node::Html(h) => out.push_str(&untagged(&h.value)),
        Node::Link(l) => {
            let start = out.len();
            for c in &l.children {
                inline_into(c, out);
            }
            let words = out[start..].trim();
            if !l.url.starts_with("folio:") && !l.url.is_empty() && words != l.url && l.url.strip_prefix("mailto:") != Some(words) {
                out.push_str(&format!(" ({})", l.url));
            }
        }
        Node::Break(_) => out.push('\n'),
        Node::Image(i) => out.push_str(&i.alt),
        Node::FootnoteReference(f) => out.push_str(&format!("[^{}]", f.label.as_deref().unwrap_or(&f.identifier))),
        _ => {
            if let Some(c) = n.children() {
                for c in c {
                    inline_into(c, out);
                }
            }
        }
    }
}

fn is_break(html: &str) -> bool {
    let t = html.trim().to_ascii_lowercase();
    matches!(t.as_str(), "<br>" | "<br/>" | "<br />")
}

/// HTML without its tags (and with `<br>` as a line break)
fn untagged(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('>') else {
            out.push_str(&rest[open..]);
            return out;
        };
        if is_break(&rest[open..open + close + 1]) {
            out.push('\n');
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_copies_as_it_reads() {
        // Lists keep their numbers and bullets, nested ones a tab in; tables are tab-separated
        let md = "## Summary\n\nPlanck's result [p. 5](folio://page/5) has **three** parts, with `code`:\n\n1. First, the low-$\\ell$ one.\n2. Second:\n   - nested one\n   - nested two with $\\sigma_8$\n3. Third.\n\n> A quote and $E = mc^2$.\n\n|<folio-edge/> Term | Value <folio-edge/>|\n|---|---|\n| $H_0$ | 67.4 <folio-edge/>|\n\n- Bullet\n\n  |<folio-edge/> A | B <folio-edge/>|\n  |---|---|\n  | 1 | 2 <folio-edge/>|\n\n$$\nx^2\n$$\n\nDone.";
        let want = "Summary\n\nPlanck's result p. 5 has three parts, with code:\n\n1. First, the low-$\\ell$ one.\n2. Second:\n\t• nested one\n\t• nested two with $\\sigma_8$\n3. Third.\n\nA quote and $E = mc^2$.\n\nTerm\tValue\n$H_0$\t67.4\n\n• Bullet\n\tA\tB\n\t1\t2\n\n$$\nx^2\n$$\n\nDone.";
        assert_eq!(plain(md), want);
    }

    /// VERIFY-CLEAN5 M-2: a formula is its TeX, delimiters and all, whatever it holds
    #[test]
    fn a_dollar_sign_stays_one_as_source_or_as_shown() {
        // A price and `$$` in prose as written (source), and as the view rebuilds part of them
        // (shown: the escapes gone)
        let source = "Three: a price of \\$\u{2060}5, and $x$ after it, and \\$\u{2060}\\$\u{2060} alone.";
        let shown = "Three: a price of $\u{2060}5, and $x$ after it, and $\u{2060}$\u{2060} alone.";
        for md in [source, shown] {
            assert_eq!(plain(md), "Three: a price of $5, and $x$ after it, and $$ alone.");
        }
    }

    #[test]
    fn a_formula_copies_as_its_tex() {
        let md = "> Quoted: the matrix $\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix}$ is diagonal.\n\n$$\n\\begin{aligned} x &= 1 \\\\ y &= 2 \\end{aligned}\n$$\n\n$$\nf(x) = \\begin{cases} x^2 & \\text{if } x \\ge 0 \\\\ -x & \\text{otherwise} \\end{cases}\n$$\n\nWith $N_{eff}$ and $\\sigma_8$.";
        let want = "Quoted: the matrix $\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix}$ is diagonal.\n\n$$\n\\begin{aligned} x &= 1 \\\\ y &= 2 \\end{aligned}\n$$\n\n$$\nf(x) = \\begin{cases} x^2 & \\text{if } x \\ge 0 \\\\ -x & \\text{otherwise} \\end{cases}\n$$\n\nWith $N_{eff}$ and $\\sigma_8$.";
        assert_eq!(plain(md), want);
    }

    /// VERIFY-CLEAN5 N-7: a link keeps its address (a citation doesn't need one); `<br>` is a line
    /// break and other tags are markup
    #[test]
    fn links_keep_their_address_and_tags_go() {
        assert_eq!(plain("See [the docs](https://example.com/a) and [p. 5](folio://page/5)."), "See the docs (https://example.com/a) and p. 5.");
        assert_eq!(plain("Bare <https://example.com> and <me@example.com>."), "Bare https://example.com and me@example.com.");
        assert_eq!(plain("One<br>two<br/>three, <b>bold</b>, <span class=\"x\">in</span>."), "One\ntwo\nthree, bold, in.");
        assert_eq!(plain("<div>\nblock\n</div>"), "block");
        // The joiner between two dollars that aren't math goes
        assert_eq!(plain("use \\$\u{2060}\\$ to delimit"), "use $$ to delimit");
    }

    #[test]
    fn no_marker_ever_reaches_the_clipboard() {
        for md in ["<folio-edge/>", "| a<folio-edge/> |\n|---|\n| b <folio-edge/>|", "<folio-edge/> Term Value <folio-edge/>", "> |<folio-edge/> Q | R <folio-edge/>|\n> |---|---|\n> | 1 | 2 <folio-edge/>|"] {
            let p = plain(md);
            assert!(!p.contains("folio-edge") && !p.contains('<'), "{md:?} copied as {p:?}");
        }
        // A numbered list that starts later keeps its numbers
        assert_eq!(plain("4. four\n5. five"), "4. four\n5. five");
        // Escapes are the characters they stand for; a formula that couldn't be typeset stays TeX
        assert_eq!(plain("It costs \\$5, see \\[1\\] and `$\\frac{a}{$`."), "It costs $5, see [1] and $\\frac{a}{$.");
    }
}
