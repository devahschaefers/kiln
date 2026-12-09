//! Find in a page's text. Both the query and the text are folded first: runs of spaces and line
//! breaks are one space (a phrase can cross a line), ligatures are their letters ("ﬁ" is "fi"),
//! curly quotes are straight, and unless the case must match, letters are case-folded the way
//! Unicode does it (ß is "ss", a final sigma is σ). Matches are byte ranges of the original text.

/// What to look for and how
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    folded: String,
    pub case: bool,
    pub word: bool,
}

impl Query {
    /// None for a blank query
    pub fn new(q: &str, case: bool, word: bool) -> Option<Query> {
        let mut folded = String::new();
        fold_into(q, case, &mut folded, |_, _| {});
        let folded = folded.trim().to_string();
        (!folded.is_empty()).then_some(Query { folded, case, word })
    }
}

/// Fold one character, pushing what it becomes
fn fold_char(c: char, case: bool, out: &mut String) {
    match c {
        '\u{fb00}' => out.push_str("ff"),
        '\u{fb01}' => out.push_str("fi"),
        '\u{fb02}' => out.push_str("fl"),
        '\u{fb03}' => out.push_str("ffi"),
        '\u{fb04}' => out.push_str("ffl"),
        '\u{fb05}' | '\u{fb06}' => out.push_str("st"),
        '\u{2018}' | '\u{2019}' | '\u{201b}' | '\u{2032}' => out.push('\''),
        '\u{201c}' | '\u{201d}' | '\u{201f}' | '\u{2033}' => out.push('"'),
        '\u{2010}' | '\u{2011}' => out.push('-'),
        '\u{00ad}' => {}
        _ if case => out.push(c),
        'ß' | 'ẞ' => out.push_str("ss"),
        'ς' => out.push('σ'),
        'ſ' => out.push('s'),
        _ => out.extend(c.to_lowercase()),
    }
}

/// Fold `text` into `out`, calling `map(folded_byte, original_byte)` at each original character
/// that gives something
fn fold_into(text: &str, case: bool, out: &mut String, mut map: impl FnMut(usize, usize)) {
    let mut space = false;
    for (i, c) in text.char_indices() {
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            map(out.len(), i);
            out.push(' ');
        }
        space = false;
        let at = out.len();
        fold_char(c, case, out);
        if out.len() > at {
            map(at, i);
        }
    }
}

/// The matches of `q` in `text`, as byte ranges of `text`, in order
pub fn find(text: &str, q: &Query) -> Vec<(u32, u32)> {
    let mut folded = String::with_capacity(text.len());
    // (folded byte, original byte) at the start of each piece
    let mut map: Vec<(u32, u32)> = Vec::with_capacity(text.len());
    fold_into(text, q.case, &mut folded, |f, o| map.push((f as u32, o as u32)));
    let original_at = |f: usize| -> usize {
        // The piece holding folded byte `f`: where its character starts in the original
        let k = map.partition_point(|m| m.0 as usize <= f).saturating_sub(1);
        map.get(k).map_or(0, |m| m.1 as usize)
    };
    let original_end = |f: usize| -> usize {
        // The end of the original character holding the last folded byte before `f`
        let s = original_at(f - 1);
        s + text[s..].chars().next().map_or(0, char::len_utf8)
    };
    let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut out = Vec::new();
    for (f, m) in folded.match_indices(q.folded.as_str()) {
        let e = f + m.len();
        if q.word && (is_word(folded[..f].chars().next_back()) || is_word(folded[e..].chars().next())) {
            continue;
        }
        out.push((original_at(f) as u32, original_end(e) as u32));
    }
    out
}

/// How many matches, without where (the count for pages not in view)
pub fn count(text: &str, q: &Query) -> usize {
    find(text, q).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(s: &str) -> Query {
        Query::new(s, false, false).unwrap()
    }

    fn hits<'a>(text: &'a str, query: &Query) -> Vec<&'a str> {
        find(text, query).into_iter().map(|(a, b)| &text[a as usize..b as usize]).collect()
    }

    #[test]
    fn case_is_ignored_unless_asked() {
        let t = "The cat. the Cat. THE CAT";
        assert_eq!(hits(t, &q("the cat")), vec!["The cat", "the Cat", "THE CAT"]);
        assert_eq!(hits(t, &Query::new("Cat", true, false).unwrap()), vec!["Cat"]);
    }

    #[test]
    fn whole_words_only_when_asked() {
        let t = "other the then bathe the_x the";
        assert_eq!(find(t, &q("the")).len(), 6);
        let w = Query::new("the", false, true).unwrap();
        assert_eq!(find(t, &w), vec![(6, 9), (27, 30)]);
    }

    #[test]
    fn unicode_case_folds() {
        assert_eq!(hits("Die Straße endet", &q("STRASSE")), vec!["Straße"]);
        assert_eq!(hits("ΣΊΣΥΦΟΣ and σίσυφος", &q("σίσυφοσ")), vec!["ΣΊΣΥΦΟΣ", "σίσυφος"]);
        assert_eq!(hits("Élan, ÉLAN", &q("élan")), vec!["Élan", "ÉLAN"]);
        // Matches map back to whole characters of the original
        let t = "aßb";
        assert_eq!(find(t, &q("ss")), vec![(1, 3)]);
    }

    #[test]
    fn ligatures_match_their_letters_both_ways() {
        assert_eq!(hits("a ﬁeld of ﬂowers", &q("field")), vec!["ﬁeld"]);
        assert_eq!(hits("a field", &q("ﬁeld")), vec!["field"]);
        assert_eq!(hits("eﬃcient", &q("ffi")), vec!["ﬃ"]);
        // Part of a ligature: the whole ligature is the match
        assert_eq!(hits("ﬁt", &q("it")), vec!["ﬁt"]);
    }

    #[test]
    fn phrases_cross_line_breaks_and_quotes_fold() {
        assert_eq!(hits("cosmic\nmicrowave  background", &q("microwave background")), vec!["microwave  background"]);
        assert_eq!(hits("cosmic\nmicrowave", &q("cosmic microwave")), vec!["cosmic\nmicrowave"]);
        assert_eq!(hits("it’s “here”", &q("it's \"here\"")), vec!["it’s “here”"]);
    }

    #[test]
    fn blank_queries_and_texts_find_nothing() {
        assert!(Query::new("  \n ", false, false).is_none());
        assert!(find("", &q("x")).is_empty());
        assert_eq!(count("a a a", &q("a")), 3);
        assert_eq!(count("aaaa", &q("aa")), 2, "matches don't overlap");
    }
}
