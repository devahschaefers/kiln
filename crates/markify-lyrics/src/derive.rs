//! Word times for sources that only time whole lines (Spotify, most of
//! LRCLIB): each word gets a share of the line by how long it takes to sing,
//! not by how long it is to read.
//!
//! The estimate has three parts:
//! - A word's weight is its syllable count plus a small onset, so "I" and
//!   "everything" don't take the same time.
//! - Commas and dashes leave a breath after the word, and the last word of a
//!   line is held a little (singers lengthen phrase endings).
//! - Lines are usually timed start to next start, so a line before a pause
//!   looks slower than it was sung. The song's own median pace is the
//!   yardstick: a line much slower than that is sung at about the median
//!   pace and the rest of its span is the pause.

use crate::model::Word;

/// Weight added to every word for its onset
const ONSET: f64 = 0.4;
/// Breath after a comma, semicolon, colon or dash, in syllable units
const BREATH: f64 = 0.8;
/// The last word of a line is held this much longer
const FINAL_HOLD: f64 = 1.5;
/// A line this many times slower than the song's median is taken to end in
/// a pause
const SLOW_LINE: f64 = 1.5;
/// ... and is sung at the median pace times this
const SLOW_LINE_PACE: f64 = 1.2;
/// Share of a normally paced line that is sung (the rest is the breath
/// before the next line)
const SUNG_SHARE: f64 = 0.94;
/// No syllable unit lasts longer than this (ms), however long the line
const MAX_UNIT_MS: f64 = 650.0;

/// A rough syllable count: vowel groups for Latin script, one per character
/// for scripts that write a syllable (or more) per character
pub fn syllables(word: &str) -> u32 {
    let mut count = 0u32;
    let mut in_vowels = false;
    let mut letters = 0u32;
    let lower: Vec<char> = word.chars().flat_map(|c| c.to_lowercase()).filter(|c| c.is_alphanumeric()).collect();
    for (i, &c) in lower.iter().enumerate() {
        if c.is_ascii_digit() {
            count += 1;
            in_vowels = false;
            continue;
        }
        if !c.is_ascii() && !is_latin(c) {
            // CJK, kana, hangul and the like
            count += 1;
            in_vowels = false;
            continue;
        }
        letters += 1;
        let vowel = is_vowel(c) || (c == 'y' && i > 0);
        if vowel && !in_vowels {
            count += 1;
        }
        in_vowels = vowel;
    }
    // A silent final "e" ("time", "home"), but not "the", "table" or "maybe"
    let sounded_e = matches!(lower.iter().collect::<String>().as_str(), "maybe" | "recipe" | "karaoke");
    if letters > 3 && lower.len() >= 3 && !sounded_e {
        let n = lower.len();
        let (last, before) = (lower[n - 1], lower[n - 2]);
        let before2 = lower[n - 3];
        let le = before == 'l' && !is_vowel(before2);
        if last == 'e' && !is_vowel(before) && !le && count > 1 {
            count -= 1;
        }
    }
    count.max(1)
}

fn is_vowel(c: char) -> bool {
    matches!(
        c,
        'a' | 'e' | 'i' | 'o' | 'u' | 'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'é' | 'è' | 'ê' | 'ë' | 'í' | 'ì' | 'î' | 'ï' | 'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ú' | 'ù' | 'û' | 'ü' | 'æ' | 'œ'
    )
}

fn is_latin(c: char) -> bool {
    // Latin-1 Supplement through Latin Extended-B, and Cyrillic and Greek,
    // which also write several letters per syllable
    matches!(c as u32, 0x00C0..=0x024F | 0x0370..=0x052F)
}

/// True for a character that is a word on its own (no spaces around it in
/// its script)
pub fn is_spaceless(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF   // kana
        | 0x3400..=0x4DBF // CJK extension A
        | 0x4E00..=0x9FFF // CJK
        | 0xF900..=0xFAFF // CJK compatibility
        | 0x0E00..=0x0E7F // Thai
    )
}

/// True for a letter of a script written right to left (Hebrew, Arabic,
/// Syriac, Thaana, N'Ko and their presentation forms)
pub fn is_rtl(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF)
}

/// True when any of the text is written right to left
pub fn has_rtl(text: &str) -> bool {
    text.chars().any(is_rtl)
}

/// True when the text reads right to left: its first letter is of such a
/// script (the rule the Unicode bidi algorithm uses for a paragraph)
pub fn reads_rtl(text: &str) -> bool {
    text.chars().find(|c| c.is_alphabetic()).is_some_and(is_rtl)
}

/// One piece of a line: its text, and whether a space came before it
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub text: String,
    pub space_before: bool,
}

/// Split a line into the pieces that get their own time. Latin text splits
/// at spaces; scripts without spaces split into short runs so the fill
/// still moves through the line.
pub fn tokens(text: &str) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    for (wi, chunk) in text.split_whitespace().enumerate() {
        let mut current = String::new();
        let mut first = true;
        let flush = |current: &mut String, first: &mut bool, out: &mut Vec<Token>| {
            if !current.is_empty() {
                out.push(Token { text: std::mem::take(current), space_before: *first && wi > 0 });
                *first = false;
            }
        };
        for c in chunk.chars() {
            if is_spaceless(c) {
                flush(&mut current, &mut first, &mut out);
                current.push(c);
                flush(&mut current, &mut first, &mut out);
            } else if !c.is_alphanumeric() && current.is_empty() && !first {
                // Punctuation after a spaceless character stays with it
                if let Some(last) = out.last_mut() {
                    last.text.push(c);
                }
            } else {
                current.push(c);
            }
        }
        flush(&mut current, &mut first, &mut out);
    }
    if let Some(first) = out.first_mut() {
        first.space_before = false;
    }
    out
}

/// How many pieces [`tokens`] splits a line into, without making them
pub fn token_count(text: &str) -> usize {
    let mut count = 0;
    for chunk in text.split_whitespace() {
        // `open`: a run of letters is being collected; `first`: nothing of
        // this chunk has been counted yet
        let (mut open, mut first) = (false, true);
        for c in chunk.chars() {
            if is_spaceless(c) {
                count += 1 + open as usize;
                (open, first) = (false, false);
            } else if c.is_alphanumeric() || first {
                open = true;
            }
            // Other punctuation stays with the piece it follows
        }
        count += open as usize;
    }
    count
}

fn breath_after(token: &str) -> f64 {
    match token.chars().next_back() {
        Some(',' | ';' | ':' | '—' | '–' | '…' | '、' | '，') => BREATH,
        Some('.' | '!' | '?' | '。') => BREATH,
        _ => 0.0,
    }
}

fn has_sound(token: &str) -> bool {
    token.chars().any(|c| c.is_alphanumeric())
}

/// The sung length of `text` in syllable units, breaths included
pub fn units(text: &str) -> f64 {
    let toks = tokens(text);
    weights(&toks).iter().map(|w| w.0 + w.1).sum()
}

/// (sung units, breath after) per token; the last token has no breath
fn weights(toks: &[Token]) -> Vec<(f64, f64)> {
    let n = toks.len();
    toks.iter()
        .enumerate()
        .map(|(i, t)| {
            if !has_sound(&t.text) {
                return (0.2, 0.0);
            }
            let mut w = syllables(&t.text) as f64 + ONSET;
            if i + 1 == n {
                w *= FINAL_HOLD;
            }
            let breath = if i + 1 == n { 0.0 } else { breath_after(&t.text) };
            (w, breath)
        })
        .collect()
}

/// Milliseconds per syllable unit if the line were sung across its whole span
pub fn pace(text: &str, start: u32, end: u32) -> Option<f64> {
    let u = units(text);
    (u > 0.0 && end > start).then(|| (end - start) as f64 / u)
}

/// The median pace of a song's lines (ms per unit), the yardstick for
/// spotting lines that end in a pause
pub fn median_pace(lines: impl Iterator<Item = (f64, f64)>) -> Option<f64> {
    let mut paces: Vec<f64> = lines.filter(|(u, span)| *u >= 2.0 && *span > 0.0).map(|(u, span)| span / u).collect();
    if paces.is_empty() {
        return None;
    }
    paces.sort_by(|a, b| a.total_cmp(b));
    Some(paces[paces.len() / 2])
}

/// Words with estimated times for a line sung between `start` and `end`.
/// `median` is the song's median pace (see [`median_pace`]).
pub fn words(text: &str, start: u32, end: u32, median: Option<f64>) -> Vec<Word> {
    let toks = tokens(text);
    if toks.is_empty() {
        return Vec::new();
    }
    let weights = weights(&toks);
    let total: f64 = weights.iter().map(|w| w.0 + w.1).sum();
    let span = end.saturating_sub(start) as f64;
    if total <= 0.0 || span <= 0.0 {
        return toks.into_iter().map(|t| Word { text: t.text, start, end, syllables: Vec::new(), space_before: t.space_before }).collect();
    }
    let mut unit = span * SUNG_SHARE / total;
    if let Some(median) = median {
        if span / total > median * SLOW_LINE {
            unit = median * SLOW_LINE_PACE;
        }
    }
    unit = unit.min(MAX_UNIT_MS);

    let mut t = start as f64;
    let mut out = Vec::with_capacity(toks.len());
    for (tok, (sung, breath)) in toks.into_iter().zip(weights) {
        let s = t;
        let e = s + sung * unit;
        t = e + breath * unit;
        out.push(Word {
            text: tok.text,
            start: s.round() as u32,
            end: (e.round() as u32).min(end),
            syllables: Vec::new(),
            space_before: tok.space_before,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counting_tokens_agrees_with_making_them() {
        let pieces = ["Hello", "there,", "it's", "(echo)", "♪", "さくら", "の、花", "a", "é", "—", "!?", "ไทย", "x。y", "12", "", " ", "朝の光 and café", "…", "「はい」", "a—b"];
        for (i, a) in pieces.iter().enumerate() {
            assert_eq!(token_count(a), tokens(a).len(), "{a:?}");
            for b in &pieces {
                for joined in [format!("{a}{b}"), format!("{a} {b}"), format!("{b}  {a}{}", pieces[(i + 7) % pieces.len()])] {
                    assert_eq!(token_count(&joined), tokens(&joined).len(), "{joined:?}");
                }
            }
        }
    }

    #[test]
    fn counts_syllables() {
        for (word, n) in [
            ("I", 1),
            ("the", 1),
            ("time", 1),
            ("home", 1),
            ("window", 2),
            ("table", 2),
            ("everything", 4),
            ("hallelujah", 4),
            ("beautiful", 3),
            ("rhythm", 1),
            ("sky", 1),
            ("maybe", 2),
            ("don't", 1),
            ("café", 2),
            ("mmm", 1),
            ("24", 2),
            ("夜明け", 3),
        ] {
            assert_eq!(syllables(word), n, "{word}");
        }
    }

    #[test]
    fn tokens_keep_spacing() {
        let t = tokens("Slow  rain, on the roof");
        assert_eq!(t.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["Slow", "rain,", "on", "the", "roof"]);
        assert!(!t[0].space_before);
        assert!(t[1..].iter().all(|t| t.space_before));

        // Scripts without spaces: one piece per character, no spaces added
        let t = tokens("夜の雨、静か");
        assert_eq!(t.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["夜", "の", "雨、", "静", "か"]);
        assert!(t.iter().all(|t| !t.space_before));
    }

    #[test]
    fn words_fill_the_line_in_order() {
        let w = words("Morning paper folded on the stairs", 10_000, 14_000, None);
        assert_eq!(w.len(), 6);
        assert_eq!(w[0].start, 10_000);
        for pair in w.windows(2) {
            assert!(pair[0].end <= pair[1].start, "{pair:?}");
            assert!(pair[0].start < pair[0].end);
        }
        // Ends a little before the line does: a breath before the next one
        let last = w.last().unwrap();
        assert!(last.end <= 14_000 && last.end > 13_500, "{last:?}");
    }

    #[test]
    fn longer_words_take_longer() {
        let w = words("I remember everything", 0, 3000, None);
        let d: Vec<u32> = w.iter().map(|w| w.duration()).collect();
        assert!(d[0] < d[1], "{d:?}");
        // "everything" is longer and is also the held last word
        assert!(d[1] < d[2], "{d:?}");
    }

    #[test]
    fn a_comma_leaves_a_breath() {
        let w = words("Stay, stay", 0, 2000, None);
        let gap = w[1].start - w[0].end;
        assert!(gap > 150, "gap {gap}");
        let w = words("Stay stay", 0, 2000, None);
        assert_eq!(w[1].start, w[0].end);
    }

    #[test]
    fn a_line_before_a_pause_is_sung_at_the_songs_pace() {
        // Six lines at a steady pace, then one with the same words stretched
        // over a 12 second span (a pause follows it)
        let text = "Paper boats along the gutter";
        let u = units(text);
        let median = median_pace((0..6).map(|_| (u, 3000.0))).unwrap();
        let w = words(text, 20_000, 32_000, Some(median));
        let sung = w.last().unwrap().end - 20_000;
        assert!(sung < 4500, "sung for {sung} ms");
        assert!(sung > 2500, "sung for {sung} ms");
        // Without the yardstick the cap on a unit still keeps it from crawling
        let w = words(text, 20_000, 32_000, None);
        assert!(w.last().unwrap().end - 20_000 <= (u * MAX_UNIT_MS) as u32 + 1);
    }
}
