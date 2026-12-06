//! Text folding for search and sorting. Everything indexed or compared goes
//! through [`fold`], so the FTS index, the query and the ranking code all see
//! the same text: lowercase, accents stripped (NFKD minus combining marks),
//! punctuation turned into single spaces.

use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

/// `"Beyoncé — Déjà Vu (Remix)"` → `"beyonce deja vu remix"`
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = false;
    let mut push = |c: char, out: &mut String| {
        if c.is_alphanumeric() {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            if c.is_ascii() {
                out.push(c.to_ascii_lowercase());
            } else {
                out.extend(c.to_lowercase());
            }
        } else if !is_combining_mark(c) {
            gap = true;
        }
    };
    if s.is_ascii() {
        for c in s.chars() {
            push(c, &mut out);
        }
    } else {
        for c in s.nfkd() {
            push(c, &mut out);
        }
    }
    out
}

/// Joined forms of words that punctuation splits, so `acdc` finds "AC/DC",
/// `jayz` finds "JAY-Z" and `dont` finds "Don't": for each whitespace
/// separated chunk that folds into several words, the words run together.
pub fn compact_forms(s: &str) -> String {
    let mut out = String::new();
    for chunk in s.split_whitespace() {
        let f = fold(chunk);
        if f.contains(' ') {
            if !out.is_empty() {
                out.push(' ');
            }
            out.extend(f.chars().filter(|c| *c != ' '));
        }
    }
    out
}

/// Sort key for titles, artists and albums: folded, so "Émilie" sorts with "emilie"
pub fn sort_key(s: &str) -> String {
    fold(s)
}

/// Optimal string alignment distance (Damerau-Levenshtein with adjacent
/// transpositions), giving up early once it exceeds `max`
pub fn edit_distance(a: &str, b: &str, max: usize) -> Option<usize> {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > max {
        return None;
    }
    let w = b.len() + 1;
    let mut prev2 = vec![0usize; w];
    let mut prev: Vec<usize> = (0..w).collect();
    let mut cur = vec![0usize; w];
    for i in 1..=a.len() {
        cur[0] = i;
        let mut row_min = cur[0];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(prev2[j - 2] + 1);
            }
            cur[j] = v;
            row_min = row_min.min(v);
        }
        if row_min > max {
            return None;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    let d = prev[b.len()];
    (d <= max).then_some(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds() {
        assert_eq!(fold("Beyoncé — Déjà Vu (Remix)"), "beyonce deja vu remix");
        assert_eq!(fold("  AC/DC  "), "ac dc");
        assert_eq!(fold("Don't Stop Me Now"), "don t stop me now");
        assert_eq!(fold("Sigur Rós"), "sigur ros");
        assert_eq!(fold("ＡＢＣ"), "abc");
        assert_eq!(fold("ﬁne"), "fine");
        assert_eq!(fold("Motörhead"), "motorhead");
        assert_eq!(fold("!!!"), "");
        assert_eq!(fold("坂本 龍一"), "坂本 龍一");
    }

    #[test]
    fn compacts() {
        assert_eq!(compact_forms("AC/DC"), "acdc");
        assert_eq!(compact_forms("Don't Stop Me Now"), "dont");
        assert_eq!(compact_forms("JAY-Z & Kanye"), "jayz");
        assert_eq!(compact_forms("Plain Words"), "");
    }

    #[test]
    fn distances() {
        assert_eq!(edit_distance("metallica", "metallica", 2), Some(0));
        assert_eq!(edit_distance("metalica", "metallica", 2), Some(1));
        assert_eq!(edit_distance("mettalica", "metallica", 2), Some(2));
        assert_eq!(edit_distance("teh", "the", 1), Some(1));
        assert_eq!(edit_distance("radiohead", "radiohaed", 1), Some(1));
        assert_eq!(edit_distance("abc", "xyz", 1), None);
        assert_eq!(edit_distance("a", "abcdef", 2), None);
    }
}
