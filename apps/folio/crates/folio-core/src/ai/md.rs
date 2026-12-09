//! Answers' Markdown, read the way the answer view reads it: gpui-base parses with `markdown`
//! (GFM, plus `$…$` and `$$` math), and so does this, so what Folio finds here is what the view
//! draws. Two uses:
//! - the view's tables (Folio marks each row's end to fade a cut table: `tables.rs` in the app);
//! - what a selection copies as ([`plain`]): the text as it reads, never its markup, with a list's
//!   numbers or bullets and a table's cells apart (VERIFY-CLEAN4 M-2, N-5).

pub use markdown::mdast;
use markdown::mdast::Node;

use super::math;

/// The marker Folio puts at a table row's end (`tables.rs`): inline HTML that draws nothing and
/// never reaches the clipboard
pub const EDGE: &str = "<folio-edge/>";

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
/// apart and its rows a line apart; formulas in their plain reading (σ₈, E = mc²) and one that
/// couldn't be typeset as written; links as their words; no markers of any kind.
pub fn plain(md: &str) -> String {
    let md = md.replace(EDGE, "");
    let Some(root) = parse(&md) else { return md };
    let blocks: Vec<String> = root.children().map_or(&[][..], |c| &c[..]).iter().filter_map(block).collect();
    blocks.join("\n\n").trim_end().to_string()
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
        Node::Math(m) => math::tex(m.value.trim()),
        Node::Html(h) => h.value.clone(),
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
        Node::InlineMath(m) => out.push_str(&math::tex(m.value.trim())),
        Node::Html(h) => out.push_str(&h.value),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_copies_as_it_reads() {
        // Lists keep their numbers and bullets, nested ones a tab in; tables are tab-separated
        let md = "## Summary\n\nPlanck's result [p. 5](folio://page/5) has **three** parts, with `code`:\n\n1. First, the low-$\\ell$ one.\n2. Second:\n   - nested one\n   - nested two with $\\sigma_8$\n3. Third.\n\n> A quote and $E = mc^2$.\n\n|<folio-edge/> Term | Value <folio-edge/>|\n|---|---|\n| $H_0$ | 67.4 <folio-edge/>|\n\n- Bullet\n\n  |<folio-edge/> A | B <folio-edge/>|\n  |---|---|\n  | 1 | 2 <folio-edge/>|\n\n$$\nx^2\n$$\n\nDone.";
        let want = "Summary\n\nPlanck's result p. 5 has three parts, with code:\n\n1. First, the low-ℓ one.\n2. Second:\n\t• nested one\n\t• nested two with σ₈\n3. Third.\n\nA quote and E = mc².\n\nTerm\tValue\nH₀\t67.4\n\n• Bullet\n\tA\tB\n\t1\t2\n\nx²\n\nDone.";
        assert_eq!(plain(md), want);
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
