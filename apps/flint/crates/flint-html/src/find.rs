//! Finding text in a message: where a needle is in a text, and where that
//! is on a laid-out one.
//!
//! It compares as a reader would. Case and accents don't count, any stretch
//! of blank space is one space (mail is full of non-breaking ones), curly
//! quotes are straight ones, and invisible characters aren't there.

use crate::select::{text_layout, Rect};
use crate::MailDocument;
use icu_normalizer::DecomposingNormalizerBorrowed;
use std::ops::Range;

/// A text as it is compared, and which bytes of the original each folded
/// character stands for
#[derive(Default)]
struct Folded {
    chars: Vec<char>,
    from: Vec<Range<usize>>,
}

/// Takes up no room and says nothing: soft hyphens, zero-width marks
fn invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}')
}

fn accent(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}')
}

fn fold(text: &str) -> Folded {
    let nfd = DecomposingNormalizerBorrowed::new_nfd();
    let mut out = Folded::default();
    let mut buf = [0u8; 4];
    for (at, c) in text.char_indices() {
        let here = at..at + c.len_utf8();
        if invisible(c) {
            continue;
        }
        if accent(c) {
            // Written after its letter: part of it
            if let Some(last) = out.from.last_mut() {
                last.end = here.end;
            }
            continue;
        }
        if c.is_whitespace() {
            if out.chars.last() == Some(&' ') {
                out.from.last_mut().expect("as many as chars").end = here.end;
            } else {
                out.chars.push(' ');
                out.from.push(here);
            }
            continue;
        }
        let mut push = |c: char| {
            out.chars.push(c);
            out.from.push(here.clone());
        };
        match c {
            '‘' | '’' | '‛' => push('\''),
            '“' | '”' | '„' | '‟' => push('"'),
            _ if c.is_ascii() => push(c.to_ascii_lowercase()),
            _ => {
                let apart = nfd.normalize(c.encode_utf8(&mut buf)).into_owned();
                apart.chars().flat_map(char::to_lowercase).filter(|c| !accent(*c)).for_each(push);
            }
        }
    }
    out
}

/// Every place `needle` is in `text`, as byte ranges, in order and apart
pub fn matches(text: &str, needle: &str) -> Vec<Range<usize>> {
    let needle = fold(needle.trim()).chars;
    let Some(first) = needle.first() else { return Vec::new() };
    let text = fold(text);
    let mut out = Vec::new();
    let mut i = 0;
    while i + needle.len() <= text.chars.len() {
        if text.chars[i] == *first && text.chars[i..i + needle.len()] == needle[..] {
            let end = i + needle.len();
            out.push(text.from[i].start..text.from[end - 1].end);
            // One character can fold to several ("ß" to "ss" elsewhere):
            // never report the same one twice
            i = end;
            while i < text.from.len() && text.from[i].start < out.last().expect("just pushed").end {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    out
}

impl MailDocument {
    /// Every place `needle` is in the visible text, in reading order: the
    /// rectangles that cover each, one or more per line it runs over
    pub fn find(&self, needle: &str) -> Vec<Vec<Rect>> {
        let flows = self.flows();
        let mut out = Vec::new();
        for flow in flows.iter() {
            let Some(text) = self.doc.get_node(flow.id).and_then(text_layout) else { continue };
            for range in matches(&text.text, needle) {
                let mut rects = Vec::new();
                flow.cover(text, range.start, range.end, |r| rects.push(r));
                rects.retain(|r| r.width > 0.0);
                if !rects.is_empty() {
                    out.push(rects);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::select::Edge;
    use crate::{Appearance, RenderOptions};

    fn found<'a>(text: &'a str, needle: &str) -> Vec<&'a str> {
        matches(text, needle).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn finds_what_a_reader_would_call_the_same() {
        assert_eq!(found("Invoice, INVOICE; reinvoiced", "invoice"), ["Invoice", "INVOICE", "invoice"]);
        assert_eq!(found("Café, cafe\u{301} and CAFE", "café"), ["Café", "cafe\u{301}", "CAFE"]);
        assert_eq!(found("Café", "cafe"), ["Café"]);
        assert_eq!(found("two\u{a0} \n words", "two words"), ["two\u{a0} \n words"]);
        assert_eq!(found("don’t “quote”", "don't \"quote\""), ["don’t “quote”"]);
        assert_eq!(found("super\u{ad}cali zero\u{200b}width", "supercali"), ["super\u{ad}cali"]);
        assert_eq!(found("日本語の本", "本"), ["本", "本"]);
        assert_eq!(found("İstanbul ISTANBUL", "istanbul"), ["İstanbul", "ISTANBUL"]);
    }

    #[test]
    fn matches_are_apart_and_an_empty_needle_has_none() {
        assert_eq!(matches("aaaa", "aa"), [0..2, 2..4]);
        assert!(matches("anything", "").is_empty() && matches("a b", "  ").is_empty() && matches("", "x").is_empty());
        assert!(matches("short", "longer than the text").is_empty());
        // Typed with a space after it, before the next word
        assert_eq!(found("one two", "one "), ["one"]);
    }

    fn doc(html: &str) -> MailDocument {
        let opts = RenderOptions { width: 400.0, scale: 2.0, fetch: None, parts: None, appearance: Appearance::Original };
        MailDocument::new(html, &opts).unwrap()
    }

    #[test]
    fn each_match_is_covered_where_it_is_drawn() {
        let mut d = doc("<body style='margin:0;font:16px/20px sans-serif'><p style='margin:0'>alpha <b>be</b>ta</p><table><tr><td>x</td><td>Beta</td></tr></table><p>end</p></body>");
        let hits = d.find("beta");
        // Through a change of style, and in a table cell
        assert_eq!(hits.len(), 2);
        assert!(hits[0][0].y < 5.0 && hits[1][0].y >= 20.0, "{hits:?}");
        assert!(d.find("missing").is_empty());
        // Just as selecting those words would show it
        let first = hits[0].iter().map(|r| (r.x, r.x + r.width)).fold((f32::MAX, f32::MIN), |(a, b), (x, y)| (a.min(x), b.max(y)));
        let picked = d.select(Edge::At(first.0 + 1.0, 10.0), Edge::At(first.1 - 1.0, 10.0));
        assert_eq!(picked.text, "beta");
    }

    #[test]
    fn a_match_over_two_lines_has_a_rectangle_on_each() {
        let d = doc("<body style='margin:0;font:16px/20px sans-serif'><p style='margin:0;width:60px'>alpha gammas</p></body>");
        let hits = d.find("alpha gammas");
        assert_eq!(hits.len(), 1);
        assert!(hits[0].len() >= 2 && hits[0][1].y > hits[0][0].y, "{hits:?}");
    }

    #[test]
    fn hidden_text_is_not_found_and_a_button_is() {
        let d = doc("<body><div style='display:none'>secret</div><p>go <a style='display:inline-block;padding:9px'>secret</a></p></body>");
        assert_eq!(d.find("secret").len(), 1);
    }
}
