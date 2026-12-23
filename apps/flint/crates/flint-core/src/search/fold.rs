//! Comparing words the way the full-text index does: case and accents don't
//! count, and anything but letters and digits only separates words.

use icu_normalizer::DecomposingNormalizerBorrowed;
use std::borrow::Cow;

/// Lower-cased, without accents ("Élodie" → "elodie")
pub fn fold(s: &str) -> Cow<'_, str> {
    if s.is_ascii() {
        return match s.bytes().any(|b| b.is_ascii_uppercase()) {
            true => Cow::Owned(s.to_ascii_lowercase()),
            false => Cow::Borrowed(s),
        };
    }
    let lower = s.to_lowercase();
    let apart = DecomposingNormalizerBorrowed::new_nfd().normalize(&lower);
    Cow::Owned(apart.chars().filter(|c| !matches!(c, '\u{300}'..='\u{36f}')).collect())
}

/// The words of an already folded string
fn split(folded: &str) -> impl Iterator<Item = &str> {
    folded.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty())
}

/// The folded words of `s`
pub fn words(s: &str) -> Vec<String> {
    split(&fold(s)).map(str::to_string).collect()
}

/// Does `text` hold these (folded) words one after another? With `prefix`,
/// the last may be only the start of a word there.
pub fn has_run(text: &str, words: &[&str], prefix: bool) -> bool {
    let Some((last, head)) = words.split_last() else { return false };
    let text = fold(text);
    // Most text holds none of it: find that out before splitting
    if !text.contains(words[0]) {
        return false;
    }
    let there: Vec<&str> = split(&text).collect();
    there.windows(words.len()).any(|w| {
        let (end, start) = w.split_last().expect("a window is as long as words");
        start == head && if prefix { end.starts_with(last) } else { end == last }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_drops_case_and_accents() {
        assert_eq!(fold("Élodie CAFÉ"), "elodie cafe");
        assert_eq!(fold("Plain Text"), "plain text");
        assert_eq!(fold("日本語"), "日本語");
    }

    #[test]
    fn runs_are_whole_words_in_order() {
        let has = |t: &str, q: &str, p| {
            let w = words(q);
            has_run(t, &w.iter().map(String::as_str).collect::<Vec<_>>(), p)
        };
        assert!(has("Ann Lee", "ann", false));
        assert!(has("ann.lee@example.com", "lee@example.com", false));
        assert!(!has("Joanna", "ann", false) && !has("Joanna", "ann", true));
        assert!(!has("Anna", "ann", false) && has("Anna", "ann", true));
        assert!(has("Ann Marie Lee", "marie le", true) && !has("Ann Marie Lee", "ann le", true));
        assert!(has("José Núñez", "jose nunez", false) && has("Jose Nunez", "núñez", false));
        assert!(!has("anything", "", true));
    }
}
