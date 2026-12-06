//! Spotify's own lyrics: the `color-lyrics/v2` JSON the official clients
//! read through spclient. It is line-synced at best (start per line; the
//! `syllables` array exists in the schema but has only ever been seen
//! empty), and comes with suggested colors.

use crate::assemble::{Raw, RawLine};
use crate::model::*;
use anyhow::{Context, Result};
use serde_json::Value;

fn ms(v: Option<&Value>) -> Option<u32> {
    match v? {
        Value::String(s) => s.trim().parse::<f64>().ok().map(clamp_ms),
        Value::Number(n) => n.as_f64().map(clamp_ms),
        _ => None,
    }
}

fn color(v: Option<&Value>) -> Option<u32> {
    // Signed 32-bit ARGB
    v?.as_i64().map(|c| (c as u32) & 0x00ff_ffff)
}

/// Syllables, should Spotify ever fill them in. The shape is a guess from
/// the field names other clients have recorded (`startTimeMs`, `endTimeMs`,
/// `numChars` or a text field), so anything unexpected yields no words and
/// the line is lit as a whole.
fn words_from_syllables(line_text: &str, syllables: &[Value], line_start: u32) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let chars: Vec<char> = line_text.chars().collect();
    let mut at = 0usize;
    let mut space_pending = false;
    for s in syllables.iter().take(limits::WORDS_PER_LINE * 4) {
        let Some(start) = ms(s.get("startTimeMs")) else { return Vec::new() };
        let end = ms(s.get("endTimeMs")).filter(|e| *e > start);
        let text: String = if let Some(t) = s.get("text").or_else(|| s.get("chars")).or_else(|| s.get("word")).and_then(Value::as_str) {
            t.to_string()
        } else if let Some(n) = s.get("numChars").and_then(Value::as_u64) {
            let n = (n as usize).min(chars.len().saturating_sub(at));
            let t: String = chars[at.min(chars.len())..(at + n).min(chars.len())].iter().collect();
            at += n;
            t
        } else {
            return Vec::new();
        };
        let space_before = space_pending || text.starts_with(char::is_whitespace);
        space_pending = text.ends_with(char::is_whitespace);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            space_pending = true;
            continue;
        }
        if let Some(prev) = out.last_mut() {
            if prev.end <= prev.start {
                prev.end = start;
            }
        }
        let syl = Syllable { text: trimmed.to_string(), start, end: end.unwrap_or(start) };
        match out.last_mut() {
            Some(prev) if !space_before => {
                // The same written word: another syllable of it
                if prev.syllables.is_empty() {
                    prev.syllables.push(Syllable { text: prev.text.trim().to_string(), start: prev.start, end: prev.end });
                }
                prev.text.push_str(trimmed);
                prev.end = syl.end;
                prev.syllables.push(syl);
            }
            _ => out.push(Word { text: trimmed.to_string(), start, end: syl.end, syllables: Vec::new(), space_before: !out.is_empty() }),
        }
    }
    for w in &mut out {
        w.text = w.text.trim().to_string();
    }
    if out.iter().any(|w| w.end <= w.start) || out.first().is_some_and(|w| w.start.saturating_add(1) < line_start) {
        return Vec::new();
    }
    out
}

/// Parse a `color-lyrics/v2` response body. A long song's is about 30 KB;
/// one past [`limits::DOC_BYTES`] is refused unread, since the JSON reader's
/// time goes with the size of what it is given.
pub fn parse(body: &[u8]) -> Result<Raw> {
    anyhow::ensure!(body.len() <= limits::DOC_BYTES, "color-lyrics: {} KB is too large", body.len() / 1024);
    let v: Value = serde_json::from_slice(body).context("color-lyrics: not JSON")?;
    let lyrics = v.get("lyrics").context("color-lyrics: no `lyrics`")?;
    let sync_type = lyrics.get("syncType").and_then(Value::as_str).unwrap_or("UNSYNCED");
    let mut sync = match sync_type {
        "LINE_SYNCED" => SyncKind::Line,
        "SYLLABLE_SYNCED" | "WORD_SYNCED" => SyncKind::Word,
        _ => SyncKind::Unsynced,
    };
    let provider = lyrics
        .get("providerDisplayName")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| lyrics.get("provider").and_then(Value::as_str))
        .unwrap_or("");
    let provider = if provider.is_empty() || provider.eq_ignore_ascii_case("spotify") {
        "Spotify".to_string()
    } else {
        format!("Spotify · {provider}")
    };
    let mut raw = Raw::new(sync, provider);
    raw.language = lyrics.get("language").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    raw.rtl = lyrics.get("isRtlLanguage").and_then(Value::as_bool).unwrap_or(false);
    if let Some(c) = v.get("colors") {
        if let (Some(background), Some(text), Some(highlight)) =
            (color(c.get("background")), color(c.get("text")), color(c.get("highlightText")))
        {
            raw.colors = Some(Colors { background, text, highlight });
        }
    }

    let mut any_words = false;
    let mut budget = Budget::new();
    for l in lyrics.get("lines").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
        let mut text = l.get("words").and_then(Value::as_str).unwrap_or("").trim().to_string();
        clip(&mut text, limits::LINE_CHARS);
        let start = if sync == SyncKind::Unsynced { None } else { ms(l.get("startTimeMs")) };
        let end = ms(l.get("endTimeMs")).filter(|e| *e > 0);
        let words = match (l.get("syllables").and_then(Value::as_array), start) {
            (Some(s), Some(start)) if !s.is_empty() => words_from_syllables(&text, s, start),
            _ => Vec::new(),
        };
        // The song ends at the first line past what a song may hold
        if !budget.take(&text, &words) {
            break;
        }
        any_words |= !words.is_empty();
        raw.lines.push(RawLine { start, end, text, words, side: Side::Left, background: false });
    }
    // The label alone doesn't make it word-synced: the words have to be there
    if sync == SyncKind::Word && !any_words {
        sync = SyncKind::Line;
    } else if sync == SyncKind::Line && any_words {
        sync = SyncKind::Word;
    }
    raw.sync = sync;
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assemble::assemble;

    // The shape of a real response, with text written for this test
    const LINE_SYNCED: &str = r#"{
      "lyrics": {
        "syncType": "LINE_SYNCED",
        "lines": [
          {"startTimeMs": "9120", "words": "Salt on the railing, gulls on the wire", "syllables": [], "endTimeMs": "0"},
          {"startTimeMs": "13480", "words": "Ferry horn folding the morning in two", "syllables": [], "endTimeMs": "0"},
          {"startTimeMs": "17900", "words": "♪", "syllables": [], "endTimeMs": "0"},
          {"startTimeMs": "31250", "words": "We said we'd write (we never do)", "syllables": [], "endTimeMs": "0"},
          {"startTimeMs": "36000", "words": "", "syllables": [], "endTimeMs": "0"}
        ],
        "provider": "MusixMatch",
        "providerLyricsId": "000000",
        "providerDisplayName": "Musixmatch",
        "syncLyricsUri": "",
        "isDenseTypeface": false,
        "alternatives": [],
        "language": "en",
        "isRtlLanguage": false,
        "capStatus": "NONE"
      },
      "colors": {"background": -9079435, "text": -16777216, "highlightText": -1},
      "hasVocalRemoval": false
    }"#;

    #[test]
    fn parses_line_synced() {
        let raw = parse(LINE_SYNCED.as_bytes()).unwrap();
        assert_eq!(raw.sync, SyncKind::Line);
        assert_eq!(raw.provider, "Spotify · Musixmatch");
        assert_eq!(raw.language.as_deref(), Some("en"));
        assert_eq!(raw.colors, Some(Colors { background: 0x757575, text: 0x000000, highlight: 0xffffff }));
        assert_eq!(raw.lines.len(), 5);
        assert_eq!(raw.lines[0].start, Some(9120));
        assert_eq!(raw.lines[0].end, None);

        let l = assemble(raw, Some(40_000));
        let kinds: Vec<LineKind> = l.lines.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            [LineKind::Interlude, LineKind::Lead, LineKind::Lead, LineKind::Interlude, LineKind::Lead, LineKind::Background]
        );
        assert_eq!(l.lines[1].end, 13_480);
        assert_eq!((l.lines[3].start, l.lines[3].end), (17_900, 31_000));
        // The empty last line ends the one before it
        assert_eq!(l.lines[4].end, 36_000);
        assert_eq!(l.lines[5].text, "we never do");
    }

    #[test]
    fn unsynced_has_no_times() {
        let body = r#"{"lyrics":{"syncType":"UNSYNCED","lines":[
            {"startTimeMs":"0","words":"A line with no clock","syllables":[],"endTimeMs":"0"},
            {"startTimeMs":"0","words":"And another","syllables":[],"endTimeMs":"0"}],
            "provider":"Spotify","language":"en"}}"#;
        let l = assemble(parse(body.as_bytes()).unwrap(), None);
        assert_eq!(l.sync, SyncKind::Unsynced);
        assert_eq!(l.provider, "Spotify");
        assert_eq!(l.lines.len(), 2);
        assert!(l.colors.is_none());
    }

    #[test]
    fn syllables_become_words_if_they_ever_arrive() {
        let body = r#"{"lyrics":{"syncType":"SYLLABLE_SYNCED","lines":[
            {"startTimeMs":"1000","endTimeMs":"2600","words":"Paper lanterns","syllables":[
              {"startTimeMs":"1000","endTimeMs":"1300","numChars":2},
              {"startTimeMs":"1300","endTimeMs":"1700","numChars":4},
              {"startTimeMs":"1700","endTimeMs":"2100","numChars":3},
              {"startTimeMs":"2100","endTimeMs":"2600","numChars":5}]}]}}"#;
        let raw = parse(body.as_bytes()).unwrap();
        assert_eq!(raw.sync, SyncKind::Word);
        let words = &raw.lines[0].words;
        assert_eq!(words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["Paper", "lanterns"]);
        assert_eq!(words[0].syllables.len(), 2);
        assert_eq!((words[1].start, words[1].end), (1700, 2600));
        assert!(words[1].space_before);
    }

    #[test]
    fn a_syllable_label_without_syllables_is_line_synced() {
        let body = r#"{"lyrics":{"syncType":"SYLLABLE_SYNCED","lines":[
            {"startTimeMs":"1000","words":"Only the line is timed","syllables":[{"odd":"shape"}],"endTimeMs":"0"}]}}"#;
        let raw = parse(body.as_bytes()).unwrap();
        assert_eq!(raw.sync, SyncKind::Line);
        assert!(raw.lines[0].words.is_empty());
    }

    #[test]
    fn lines_stop_at_the_song_budget() {
        let line = format!("{{\"startTimeMs\":\"1\",\"words\":\"{}\"}}", "a ".repeat(120));
        let body = format!("{{\"lyrics\":{{\"syncType\":\"LINE_SYNCED\",\"lines\":[{}]}}}}", vec![line.clone(); 900].join(","));
        let raw = parse(body.as_bytes()).unwrap();
        assert_eq!(raw.lines.len(), limits::WORDS / 120);
        // A long song, 2,000 words, is all there
        let line = "{\"startTimeMs\":\"1\",\"words\":\"one two three four five six seven eight nine ten\"}";
        let body = format!("{{\"lyrics\":{{\"syncType\":\"LINE_SYNCED\",\"lines\":[{}]}}}}", vec![line; 200].join(","));
        let l = assemble(parse(body.as_bytes()).unwrap(), None);
        assert_eq!(l.lines.iter().map(|l| crate::derive::token_count(&l.text)).sum::<usize>(), 2_000);
        assert!(body.len() < limits::DOC_BYTES / 8, "{} KB", body.len() / 1024);
        // A reply too long to be a song's is not read at all
        let long = format!("{{\"lyrics\":{{\"syncType\":\"LINE_SYNCED\",\"lines\":[{}]}}}}", vec![line; 5000].join(","));
        assert!(long.len() > limits::DOC_BYTES);
        assert!(parse(long.as_bytes()).unwrap_err().to_string().contains("too large"));
    }

    #[test]
    fn rejects_other_json() {
        assert!(parse(b"{}").is_err());
        assert!(parse(b"not json").is_err());
    }
}
