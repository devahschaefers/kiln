//! LRCLIB's "lyricsfile": a YAML document that can time every word.
//!
//! The format isn't documented. What the live check saw (2026-12-05):
//!
//! ```yaml
//! version: '1.0'
//! metadata: { title, artist, album, duration_ms, instrumental, language }
//! lines:
//! - text: the whole line
//!   start_ms: 14030
//!   end_ms: 17670
//!   words:            # only on records with `hasWordSync`
//!   - text: 'each '   # with its trailing space
//!     start_ms: 14030 # no end: a word runs to the next one
//! ```
//!
//! The reader takes what it recognizes and ignores the rest, so a field
//! added later can't break it.

use crate::assemble::{Raw, RawLine};
use crate::derive;
use crate::model::*;
use anyhow::{Context, Result};
use serde_yaml::Value;

/// A word with no end of its own is sung for at most this long per syllable,
/// and at least [`MIN_CAP_MS`]: the rest of the way to the next word is a
/// held note or a breath, and nothing says which
const CAP_PER_SYLLABLE_MS: f64 = 800.0;
const MIN_CAP_MS: f64 = 1200.0;

fn ms(v: Option<&Value>) -> Option<u32> {
    let v = v?;
    let n = v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))?;
    (n.is_finite() && n >= 0.0).then(|| clamp_ms(n))
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// Whether each word has a space before it, read off the line's own text;
/// `None` when the words don't spell the line
fn spacing_from_line(line: &str, words: &[String]) -> Option<Vec<bool>> {
    let mut rest = line;
    let mut out = Vec::with_capacity(words.len());
    for w in words {
        let trimmed = rest.trim_start();
        let skipped = trimmed.len() != rest.len();
        rest = trimmed.strip_prefix(w.trim())?;
        out.push(skipped);
    }
    Some(out)
}

/// How deep the document's `[` and `{` nest, counted without reading it as
/// YAML (so a bracket inside a quoted string counts too). A real lyricsfile
/// is written without any; a song's text adds one here and there.
fn nesting(doc: &str) -> usize {
    let (mut depth, mut deepest) = (0usize, 0usize);
    for b in doc.bytes() {
        match b {
            b'[' | b'{' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// How many of the document's characters can start or end a piece of YAML:
/// line ends, and the indicators (`- ? : , [ ] { }` and the rest). Counted
/// without reading it as YAML, so the ones in a song's text count too. The
/// YAML reader's time goes with this number: a document made of nothing but
/// brackets or dashes costs ten times what a song of the same size does.
fn marks(doc: &str) -> usize {
    doc.bytes().filter(|b| matches!(b, b'\n' | b'-' | b'?' | b':' | b',' | b'[' | b']' | b'{' | b'}' | b'#' | b'&' | b'*' | b'!' | b'|' | b'>' | b'\'' | b'"' | b'%' | b'@' | b'`')).count()
}

/// Whether the document names a node (`&name`) and uses a name (`*name`)
/// the way YAML reads as an anchor and an alias. An alias stands for
/// everything under its anchor, so a short document can say a long one:
/// 300 words written once and used by 4,000 lines were 1.2 million words,
/// and took over a second. No lyricsfile has needed one. Looked for without
/// reading the YAML, and widely: any `&` and any `*` that start a word. A
/// song's text may hold either; one that holds both this way is read from
/// the record's line-synced text instead.
fn has_aliases(doc: &str) -> bool {
    let bytes = doc.as_bytes();
    let starts_word = |mark: u8| {
        bytes.iter().enumerate().any(|(i, b)| {
            *b == mark
                && bytes.get(i + 1).is_some_and(|n| !n.is_ascii_whitespace())
                // After a space or a line end of any kind (YAML has some
                // outside ASCII), or straight after a flow indicator
                && (i == 0 || bytes[i - 1].is_ascii_whitespace() || !bytes[i - 1].is_ascii() || matches!(bytes[i - 1], b'[' | b'{' | b',' | b':'))
        })
    };
    starts_word(b'*') && starts_word(b'&')
}

/// Read a lyricsfile. Word timing makes it [`SyncKind::Word`], line times
/// alone [`SyncKind::Line`], neither [`SyncKind::Unsynced`]. A document past
/// the [`limits`] is refused before the YAML reader sees it: that reader's
/// time grows with the square of the nesting depth, with the number of
/// pieces the document is made of, and with whatever its aliases stand for.
pub fn parse(doc: &str, provider: &str) -> Result<Raw> {
    anyhow::ensure!(doc.len() <= limits::DOC_BYTES, "lyricsfile: {} KB is too large", doc.len() / 1024);
    let deepest = nesting(doc);
    anyhow::ensure!(deepest <= limits::NESTING, "lyricsfile: brackets nest {deepest} deep");
    let marks = marks(doc);
    anyhow::ensure!(marks <= limits::LYRICSFILE_MARKS, "lyricsfile: {marks} structural characters are too many");
    anyhow::ensure!(!has_aliases(doc), "lyricsfile: aliases are not read");
    let root: Value = serde_yaml::from_str(doc).context("lyricsfile: not YAML")?;
    let mut raw = Raw::new(SyncKind::Unsynced, provider);
    if let Some(meta) = root.get("metadata") {
        raw.instrumental = meta.get("instrumental").and_then(Value::as_bool).unwrap_or(false);
        raw.language = meta.get("language").and_then(Value::as_str).map(str::to_string).filter(|s| !s.is_empty());
    }
    let lines = root.get("lines").and_then(Value::as_sequence).map(Vec::as_slice).unwrap_or(&[]);
    let (mut timed_lines, mut timed_words) = (0, 0);
    let mut budget = Budget::new();
    for l in lines {
        let mut line_text = text(l.get("text"));
        clip(&mut line_text, limits::LINE_CHARS);
        let start = ms(l.get("start_ms"));
        let end = ms(l.get("end_ms")).filter(|e| start.is_some_and(|s| *e > s));

        // Words that carry a time
        let read: Vec<(String, u32, Option<u32>)> = l
            .get("words")
            .and_then(Value::as_sequence)
            .map(|ws| ws.iter().take(limits::WORDS_PER_LINE).filter_map(|w| Some((text(w.get("text")), ms(w.get("start_ms"))?, ms(w.get("end_ms"))))).collect())
            .unwrap_or_default();
        let read: Vec<_> = read.into_iter().filter(|(t, _, _)| !t.trim().is_empty()).collect();
        let texts: Vec<String> = read.iter().map(|(t, _, _)| t.clone()).collect();
        let spacing = spacing_from_line(&line_text, &texts).unwrap_or_else(|| {
            // The words' own edges say where the spaces are, when they say anything
            let hinted = texts.iter().any(|t| t.trim().len() != t.len());
            (0..texts.len())
                .map(|i| i > 0 && (!hinted || texts[i].starts_with(char::is_whitespace) || texts[i - 1].ends_with(char::is_whitespace)))
                .collect()
        });

        let mut words = Vec::with_capacity(read.len());
        for (i, (t, w_start, w_end)) in read.iter().enumerate() {
            let t = t.trim();
            let cap = (derive::syllables(t) as f64 * CAP_PER_SYLLABLE_MS).max(MIN_CAP_MS) as u32;
            let next = read.get(i + 1).map(|n| n.1).or(end).filter(|n| *n > *w_start);
            let w_end = w_end.filter(|e| *e > *w_start).unwrap_or_else(|| next.unwrap_or(u32::MAX).min(w_start.saturating_add(cap)));
            words.push(Word { text: t.to_string(), start: *w_start, end: w_end, syllables: Vec::new(), space_before: i > 0 && spacing[i] });
        }
        // The song ends at the first line past what a song may hold
        if !budget.take(&line_text, &words) {
            break;
        }
        let start = start.or(words.first().map(|w| w.start));
        timed_lines += start.is_some() as usize;
        timed_words += !words.is_empty() as usize;
        raw.lines.push(RawLine { start, end, text: line_text, words, ..Default::default() });
    }
    raw.sync = match (timed_words > 0, timed_lines > 0) {
        (true, _) => SyncKind::Word,
        (false, true) => SyncKind::Line,
        (false, false) => SyncKind::Unsynced,
    };
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assemble::assemble;

    // Original text, in the shape LRCLIB serves
    const WORDS: &str = "version: '1.0'
metadata:
  title: Paper Lanterns
  artist: The Test Pressing
  duration_ms: 20000
  instrumental: false
  language: en
lines:
- text: Lanterns on the water tonight
  start_ms: 4000
  end_ms: 7000
  words:
  - text: 'Lanterns '
    start_ms: 4000
  - text: 'on '
    start_ms: 4800
  - text: 'the '
    start_ms: 5050
  - text: 'water '
    start_ms: 5300
  - text: tonight
    start_ms: 5900
- text: Every one a let-ter home
  start_ms: 7000
  end_ms: 10500
  words:
  - text: 'Every '
    start_ms: 7000
  - text: 'one '
    start_ms: 7600
  - text: 'a '
    start_ms: 8000
  - text: let-
    start_ms: 8200
  - text: 'ter '
    start_ms: 8500
  - text: home
    start_ms: 8900
    end_ms: 10400
";

    #[test]
    fn words_and_their_times() {
        let raw = parse(WORDS, "LRCLIB").unwrap();
        assert_eq!(raw.sync, SyncKind::Word);
        assert_eq!(raw.language.as_deref(), Some("en"));
        let first = &raw.lines[0];
        assert_eq!(first.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["Lanterns", "on", "the", "water", "tonight"]);
        // A word runs to the next one
        assert_eq!((first.words[0].start, first.words[0].end), (4000, 4800));
        // The last to the line's end
        assert_eq!((first.words[4].start, first.words[4].end), (5900, 7000));
        // A word split in two keeps its halves together
        let second = &raw.lines[1];
        assert!(!second.words[4].space_before && second.words[3].space_before);
        // Its own end wins
        assert_eq!(second.words[5].end, 10400);

        let lyrics = assemble(raw, Some(20000));
        assert_eq!(lyrics.sync, SyncKind::Word);
        let line = lyrics.lines.iter().find(|l| l.start == 7000).unwrap();
        assert_eq!(line.text, "Every one a let-ter home");
        assert!(!line.words.is_empty());
    }

    #[test]
    fn a_word_is_not_held_across_a_long_wait() {
        let doc = "lines:\n- text: Wait for it\n  start_ms: 1000\n  end_ms: 9000\n  words:\n  - text: 'Wait '\n    start_ms: 1000\n  - text: 'for '\n    start_ms: 6000\n  - text: it\n    start_ms: 6300\n";
        let raw = parse(doc, "LRCLIB").unwrap();
        let w = &raw.lines[0].words;
        assert_eq!(w[0].end, 2200, "capped, not five seconds long");
        assert_eq!(w[1].end, 6300);
        assert_eq!(w[2].end, 7500);
    }

    #[test]
    fn line_times_only() {
        let doc = "version: '1.0'\nmetadata:\n  instrumental: false\nlines:\n- text: One line here\n  start_ms: 50\n  end_ms: 6510\n- text: And another one\n  start_ms: 6510\n  end_ms: 9000\n";
        let raw = parse(doc, "LRCLIB").unwrap();
        assert_eq!(raw.sync, SyncKind::Line);
        assert_eq!(raw.lines.len(), 2);
        assert_eq!((raw.lines[0].start, raw.lines[0].end), (Some(50), Some(6510)));
        // Lit a line at a time: no word times are made up
        let lyrics = assemble(raw, None);
        assert_eq!(lyrics.sync, SyncKind::Line);
        assert!(lyrics.lines.iter().all(|l| l.words.is_empty()));
    }

    /// A song of `lines` lines of ten timed words, the way LRCLIB writes one
    fn song(lines: u32) -> String {
        let mut doc = String::from("version: '1.0'\nmetadata:\n  instrumental: false\nlines:\n");
        for l in 0..lines {
            doc.push_str(&format!("- text: It's one, two - three four five six seven eight nine\n  start_ms: {}\n  end_ms: {}\n  words:\n", l * 3000, l * 3000 + 2900));
            for (w, word) in ["It's", "one,", "two", "-", "three", "four", "five", "six", "seven", "eight"].iter().enumerate() {
                doc.push_str(&format!("  - text: '{} '\n    start_ms: {}\n", word.replace('\'', "''"), l * 3000 + w as u32 * 250));
            }
        }
        doc
    }

    #[test]
    fn a_long_song_keeps_every_word() {
        // 2,000 timed words, a long rap: well inside every limit
        let doc = song(200);
        assert!(marks(&doc) * 2 < limits::LYRICSFILE_MARKS, "{} marks", marks(&doc));
        let raw = parse(&doc, "LRCLIB").unwrap();
        assert_eq!(raw.lines.iter().map(|l| l.words.len()).sum::<usize>(), 2_000);
        let lyrics = assemble(raw, None);
        assert_eq!(lyrics.sync, SyncKind::Word);
        assert_eq!(lyrics.lines.iter().filter(|l| !l.is_interlude()).map(|l| l.words.len()).sum::<usize>(), 2_000);
        // Twice that still reads; a document of nothing but structure does not
        assert_eq!(parse(&song(400), "LRCLIB").unwrap().lines.len(), 400);
        let dense = format!("lines:\n{}", "- text: a\n  start_ms: 1\n".repeat(limits::LYRICSFILE_MARKS / 5 + 1));
        assert!(dense.len() <= limits::DOC_BYTES);
        assert!(parse(&dense, "x").unwrap_err().to_string().contains("structural"));
    }

    #[test]
    fn aliases_are_refused_and_a_songs_own_marks_are_not() {
        // 300 words written once, and a line that is all of them, 100 times
        let words = "{text: a, start_ms: 1},".repeat(300);
        let doc = format!("w: &w [{words}]\nlines:\n{}", "- {start_ms: 1, words: *w}\n".repeat(100));
        assert!(parse(&doc, "x").unwrap_err().to_string().contains("aliases"));
        // However they are written: in a flow, behind a tag, as a key, as
        // a merge, after a line end that isn't a line feed
        for doc in [
            "a: &a [x]\nlines: [*a]\n",
            "a: !!seq &a [x]\nlines:\n- words: *a\n",
            "&a k: v\n*a : w\n",
            "base: &b {start_ms: 1}\nlines:\n- <<: *b\n",
            "{\"a\":&a [x],\"lines\":*a}",
            "a: &a [x]\rlines:\r  *a\r",
            "a: &a [x]\u{85}lines:\u{85}  *a\u{2028}",
        ] {
            assert!(parse(doc, "x").unwrap_err().to_string().contains("aliases"), "{doc:?}");
        }
        // Lyrics may say `&` and `*` wherever they like
        for text in ["Rock & roll", "'*NSYNC & friends'", "'Stars: *twinkle*'", "\"R&B, *sigh*\"", "'&c. and so on'", "you *know* it"] {
            let doc = format!("lines:\n- text: {text}\n  start_ms: 1000\n- text: Salt & vinegar\n  start_ms: 2000\n");
            let raw = parse(&doc, "x").unwrap_or_else(|e| panic!("{text}: {e:#}"));
            assert_eq!(raw.lines.len(), 2, "{text}");
        }
    }

    #[test]
    fn lines_stop_at_the_song_budget() {
        // One word is timed, so every other line's words are worked out
        // from its text: 300 of them a line
        let text = "a ".repeat(limits::WORDS_PER_LINE);
        let doc = format!("lines:\n{}", format!("- text: {}\n  start_ms: 1\n", text.trim_end()).repeat(200));
        let raw = parse(&doc, "x").unwrap();
        assert_eq!(raw.lines.len(), limits::WORDS / limits::WORDS_PER_LINE);
    }

    #[test]
    fn odd_documents_do_not_panic() {
        assert!(parse(": : :\n\t- [", "x").is_err());
        for doc in ["", "lines: 7", "lines:\n- 3\n- text: null\n  words: nope\n", "metadata: []\nlines: []\n", "lines:\n- text: Only text\n"] {
            let raw = parse(doc, "x").unwrap();
            assert_eq!(raw.sync, SyncKind::Unsynced, "{doc:?}");
        }
        // Times as strings, a word without a time (dropped), unknown fields
        let doc = "lines:\n- text: Two words\n  start_ms: '1000'\n  end_ms: 2000.0\n  singer: v2\n  words:\n  - text: 'Two '\n    start_ms: 1000\n    confidence: 0.9\n  - text: words\n";
        let raw = parse(doc, "x").unwrap();
        assert_eq!(raw.lines[0].start, Some(1000));
        assert_eq!(raw.lines[0].words.len(), 1);
    }
}
