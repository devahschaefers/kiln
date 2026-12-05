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

/// Read a lyricsfile. Word timing makes it [`SyncKind::Word`], line times
/// alone [`SyncKind::Line`], neither [`SyncKind::Unsynced`]. A document past
/// the [`limits`] is refused before the YAML reader sees it: that reader's
/// time grows with the square of the nesting depth.
pub fn parse(doc: &str, provider: &str) -> Result<Raw> {
    anyhow::ensure!(doc.len() <= limits::DOC_BYTES, "lyricsfile: {} KB is too large", doc.len() / 1024);
    let deepest = nesting(doc);
    anyhow::ensure!(deepest <= limits::NESTING, "lyricsfile: brackets nest {deepest} deep");
    let root: Value = serde_yaml::from_str(doc).context("lyricsfile: not YAML")?;
    let mut raw = Raw::new(SyncKind::Unsynced, provider);
    if let Some(meta) = root.get("metadata") {
        raw.instrumental = meta.get("instrumental").and_then(Value::as_bool).unwrap_or(false);
        raw.language = meta.get("language").and_then(Value::as_str).map(str::to_string).filter(|s| !s.is_empty());
    }
    let lines = root.get("lines").and_then(Value::as_sequence).cloned().unwrap_or_default();
    let (mut timed_lines, mut timed_words) = (0, 0);
    for l in lines.iter().take(limits::LINES) {
        let line_text = text(l.get("text"));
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
        assert!(!lyrics.estimated_words);
        let line = lyrics.lines.iter().find(|l| l.start == 7000).unwrap();
        assert_eq!(line.text, "Every one a let-ter home");
        assert!(!line.estimated);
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
        let lyrics = assemble(raw, None);
        assert!(lyrics.estimated_words);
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
