//! Text helpers for lyrics: rough syllable counts (to judge whether a
//! source's word times can be right), splitting a line into the pieces the
//! page sets, and spotting right-to-left script.
//!
//! Nothing here makes up word times: a source that only times lines is
//! shown a line at a time. The one guess is [`sung_length`], which tells a
//! line that is sung and then rests (start to next start across a break)
//! from one that is sung the whole way, so the break can show as one.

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

/// Split a line into the pieces the page sets and wraps between. Latin
/// text splits at spaces; scripts without spaces split a character at a
/// time.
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
        Some(',' | ';' | ':' | '—' | '–' | '…' | '、' | '，' | '.' | '!' | '?' | '。') => BREATH,
        _ => 0.0,
    }
}

fn has_sound(token: &str) -> bool {
    token.chars().any(|c| c.is_alphanumeric())
}

/// The sung length of `text` in syllable units, breaths included. Longer
/// words weigh more, commas leave a breath, and the last word is held.
pub fn units(text: &str) -> f64 {
    let toks = tokens(text);
    let n = toks.len();
    toks.iter()
        .enumerate()
        .map(|(i, t)| {
            if !has_sound(&t.text) {
                return 0.2;
            }
            let last = i + 1 == n;
            let w = (syllables(&t.text) as f64 + ONSET) * if last { FINAL_HOLD } else { 1.0 };
            w + if last { 0.0 } else { breath_after(&t.text) }
        })
        .sum()
}

/// The median pace of a song's lines (ms per unit), from each line's
/// (units, span in ms): the yardstick for spotting lines that end in a pause
pub fn median_pace(lines: impl Iterator<Item = (f64, f64)>) -> Option<f64> {
    let mut paces: Vec<f64> = lines.filter(|(u, span)| *u >= 2.0 && *span > 0.0).map(|(u, span)| span / u).collect();
    if paces.is_empty() {
        return None;
    }
    paces.sort_by(|a, b| a.total_cmp(b));
    Some(paces[paces.len() / 2])
}

/// About how long (ms) a line-timed line of `text` takes to sing, when its
/// `span` (start to next start) is much slower than the song's `median`
/// pace or slower than anyone sings: the rest of the span is then a pause.
/// `None` when the line is sung across its span.
pub fn sung_length(text: &str, span: u32, median: Option<f64>) -> Option<u32> {
    let u = units(text);
    if u <= 0.0 || span == 0 {
        return None;
    }
    let pace = span as f64 / u;
    let unit = match median {
        Some(m) if pace > m * SLOW_LINE => m * SLOW_LINE_PACE,
        _ => pace,
    }
    .min(MAX_UNIT_MS);
    let sung = (u * unit).round() as u32;
    (sung < span).then_some(sung)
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
    fn a_line_before_a_pause_is_sung_at_the_songs_pace() {
        // Six lines at a steady pace, then one with the same words stretched
        // over a 12 second span (a pause follows it)
        let text = "Paper boats along the gutter";
        let u = units(text);
        let median = median_pace((0..6).map(|_| (u, 3000.0))).unwrap();
        assert_eq!(sung_length(text, 3000, Some(median)), None, "a steady line is sung throughout");
        let sung = sung_length(text, 12_000, Some(median)).unwrap();
        assert!((2500..4500).contains(&sung), "sung for {sung} ms");
        // Without the yardstick the cap on a unit still keeps it from crawling
        assert!(sung_length(text, 12_000, None).unwrap() <= (u * MAX_UNIT_MS) as u32 + 1);
        // Longer words take longer, and a comma leaves a breath
        assert!(units("I remember everything") > units("I see it all"));
        assert!(units("Stay, stay") > units("Stay stay"));
    }
}
