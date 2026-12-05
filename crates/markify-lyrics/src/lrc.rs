//! LRC, the plain-text format LRCLIB serves: `[mm:ss.xx]` before each line.
//! Also read: several stamps on one line, `[offset:±ms]`, the "enhanced"
//! word stamps `<mm:ss.xx>`, voice prefixes (`v1:` / `v2:`, and the older
//! `M:` / `F:` / `D:`), and `[bg: …]` background lines.

use crate::assemble::{Raw, RawLine};
use crate::model::*;

/// "mm:ss.xx", "mm:ss:xx", "mm:ss" or "h:mm:ss.xx" → milliseconds
fn stamp(s: &str) -> Option<u32> {
    let s = s.trim();
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    let num = |p: &str| -> Option<f64> {
        if p.chars().all(|c| c.is_ascii_digit() || c == '.') {
            p.parse::<f64>().ok()
        } else {
            None
        }
    };
    let secs = match parts.as_slice() {
        [m, s] => num(m)? * 60.0 + num(s)?,
        // "mm:ss:xx" (hundredths after a colon) or "h:mm:ss.xx"
        [a, b, c] if !c.contains('.') && c.len() <= 3 && a.len() <= 2 && b.len() == 2 && num(b)? < 60.0 && c.len() == 2 => {
            num(a)? * 60.0 + num(b)? + num(c)? / 100.0
        }
        [h, m, s] => num(h)? * 3600.0 + num(m)? * 60.0 + num(s)?,
        _ => return None,
    };
    Some(clamp_ms(secs * 1000.0))
}

fn apply_offset(ms: u32, offset: i64) -> u32 {
    // A positive offset means the lyrics show earlier
    (ms as i64).saturating_sub(offset).clamp(0, MAX_MS as i64) as u32
}

/// Leading `[..]` groups of a line: the stamps, and whatever follows them
fn leading_tags(line: &str) -> (Vec<&str>, &str) {
    let mut rest = line.trim_start();
    let mut tags = Vec::new();
    while let Some(after) = rest.strip_prefix('[') {
        let Some(close) = after.find(']') else { break };
        tags.push(&after[..close]);
        rest = after[close + 1..].trim_start_matches(' ');
    }
    (tags, rest)
}

fn voice(text: &str) -> (Option<Side>, &str) {
    for (prefix, side) in [("v1:", Side::Left), ("v2:", Side::Right), ("M:", Side::Left), ("F:", Side::Right), ("D:", Side::Left)] {
        if let Some(rest) = text.strip_prefix(prefix) {
            return (Some(side), rest.trim_start());
        }
        // Lowercase voice tags in the wild
        if prefix.starts_with('v') {
            if let Some(rest) = text.strip_prefix(&prefix.to_uppercase()) {
                return (Some(side), rest.trim_start());
            }
        }
    }
    (None, text)
}

/// The text of a line with `<mm:ss.xx>` word stamps: the words they time,
/// and the end time a trailing stamp gives
fn enhanced(text: &str, line_start: u32, offset: i64) -> Option<(Vec<Word>, Option<u32>)> {
    if !text.contains('<') {
        return None;
    }
    // Pieces: (stamp before it, text)
    let mut pieces: Vec<(Option<u32>, String)> = Vec::new();
    let mut rest = text;
    let mut pending: Option<u32> = None;
    let mut found = false;
    while !rest.is_empty() {
        match rest.find('<') {
            Some(open) => {
                let before = &rest[..open];
                // A stamp is short, so its `>` is near: looking no further
                // keeps a line of stray `<` from being searched to its end
                // once for each of them
                let near = &rest.as_bytes()[open..rest.len().min(open + STAMP_BYTES + 2)];
                let close = near.iter().position(|b| *b == b'>');
                match close.and_then(|close| stamp(&rest[open + 1..open + close]).map(|ms| (ms, close))) {
                    Some((ms, close)) => {
                        if !before.is_empty() || pending.is_some() {
                            pieces.push((pending.take(), before.to_string()));
                        }
                        pending = Some(apply_offset(ms, offset));
                        found = true;
                        rest = &rest[open + close + 1..];
                    }
                    // Not a stamp ("<3"): the bracket is text
                    None => {
                        pieces.push((pending.take(), rest[..open + 1].to_string()));
                        rest = &rest[open + 1..];
                    }
                }
            }
            None => {
                pieces.push((pending.take(), rest.to_string()));
                break;
            }
        }
    }
    if !found {
        return None;
    }
    let trailing = pending;

    // A stamp starts a run of text; split runs into words at spaces. A stamp
    // in the middle of a written word starts a new syllable of it.
    let mut words: Vec<Word> = Vec::new();
    let mut starts: Vec<u32> = Vec::new();
    let mut after_space = true;
    'pieces: for (at, text) in pieces {
        let mut time = at;
        let leading_space = text.starts_with(char::is_whitespace);
        let trailing_space = text.ends_with(char::is_whitespace);
        let chunks: Vec<&str> = text.split_whitespace().collect();
        for (i, chunk) in chunks.iter().enumerate() {
            let new_word = after_space || leading_space || i > 0;
            let start = time.take();
            if (new_word || words.is_empty()) && words.len() >= limits::WORDS_PER_LINE {
                // No real line is this long: the rest is dropped
                break 'pieces;
            }
            if new_word || words.is_empty() {
                let s = start.or(starts.last().copied()).unwrap_or(line_start);
                starts.push(s);
                words.push(Word { text: chunk.to_string(), start: s, end: s, syllables: Vec::new(), space_before: !words.is_empty() });
            } else if let Some(w) = words.last_mut() {
                match start {
                    Some(s) if w.syllables.len() < limits::SYLLABLES_PER_WORD => {
                        if w.syllables.is_empty() {
                            w.syllables.push(Syllable { text: w.text.clone(), start: w.start, end: s });
                        }
                        w.syllables.push(Syllable { text: chunk.to_string(), start: s, end: s });
                        w.text.push_str(chunk);
                    }
                    Some(_) => w.text.push_str(chunk),
                    None => w.text.push_str(chunk),
                }
            }
            after_space = false;
        }
        if trailing_space || (chunks.is_empty() && leading_space) {
            after_space = true;
        }
    }
    if words.is_empty() {
        return Some((words, trailing));
    }
    // Ends: each piece runs to the next stamp
    let mut marks: Vec<u32> = Vec::new();
    for w in &words {
        marks.push(w.start);
        for s in w.syllables.iter().skip(1) {
            marks.push(s.start);
        }
    }
    let last_end = trailing.unwrap_or_else(|| marks.last().copied().unwrap_or(line_start).saturating_add(600));
    let ends = next_later(&marks, last_end);
    let mut k = 0;
    for w in &mut words {
        if w.syllables.is_empty() {
            w.end = ends[k];
            k += 1;
        } else {
            for s in &mut w.syllables {
                s.end = ends[k];
                k += 1;
            }
            w.end = w.syllables.last().map(|s| s.end).unwrap_or(w.start);
        }
    }
    Some((words, trailing))
}

/// For each mark, the first later one in the line that is a later time, or
/// `last_end` when none is. One pass from the right, keeping the marks that
/// can still be someone's answer: a line of 20,000 words used to search
/// from the front for each of them.
fn next_later(marks: &[u32], last_end: u32) -> Vec<u32> {
    let mut ends = vec![0; marks.len()];
    let mut later: Vec<u32> = Vec::new();
    for (i, mark) in marks.iter().copied().enumerate().rev() {
        while later.last().is_some_and(|m| *m <= mark) {
            later.pop();
        }
        ends[i] = later.last().copied().unwrap_or(last_end.max(mark.saturating_add(1)));
        later.push(mark);
    }
    ends
}

/// The longest thing between `<` and `>` that is read as a stamp
const STAMP_BYTES: usize = 24;

/// Parse LRC text. Lines without a stamp make it unsynced plain text. Text
/// past the [`limits`] is not read: a song ends at the first line that would
/// take it past them, which is what keeps a line under 32 stamps from being
/// copied out 32 times for as long as the document lasts.
pub fn parse(text: &str, provider: &str) -> Raw {
    let mut offset: i64 = 0;
    let mut lines: Vec<RawLine> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    let mut any_words = false;
    let mut budget = Budget::new();

    'doc: for line in head(text, limits::DOC_BYTES).lines() {
        if budget.spent() || plain.len() >= limits::LINES {
            break;
        }
        let line = head(line.trim_end_matches('\r'), limits::LRC_LINE_BYTES);
        let (tags, body) = leading_tags(line);
        let mut stamps: Vec<u32> = Vec::new();
        let mut background = false;
        let mut body = body;
        for (i, tag) in tags.iter().enumerate() {
            if let Some(ms) = stamp(tag) {
                if stamps.len() < limits::STAMPS_PER_LINE {
                    stamps.push(ms);
                }
            } else if let Some(value) = tag.strip_prefix("offset:") {
                offset = value.trim().parse::<i64>().unwrap_or(0);
            } else if let Some(inner) = tag.strip_prefix("bg:") {
                // "[bg: echo text]": the text is inside the tag
                if i + 1 == tags.len() && body.trim().is_empty() {
                    background = true;
                    body = inner;
                }
            }
            // Other tags ([ar:], [ti:], [length:], ...) are metadata
        }
        if tags.is_empty() {
            // Blank lines too: in plain text they separate the stanzas
            plain.push(line.trim().to_string());
            continue;
        }
        if background && stamps.is_empty() {
            // Timed by its own word stamps, or by the line before it
            let start = lines.last().and_then(|l| l.start);
            let (side, text) = (lines.last().map(|l| l.side).unwrap_or_default(), body.trim());
            let mut bg = RawLine { start, text: text.to_string(), side, background: true, ..Default::default() };
            clip(&mut bg.text, limits::LINE_CHARS);
            if let Some((words, end)) = enhanced(text, start.unwrap_or(0), offset) {
                bg.start = words.first().map(|w| w.start).or(start);
                bg.end = end;
                bg.words = words;
                any_words = true;
            }
            if budget.take(&bg.text, &bg.words) {
                lines.push(bg);
            }
            continue;
        }
        if stamps.is_empty() {
            continue;
        }
        let (side, body) = voice(body.trim());
        // Word stamps are read once, however many times the line is stamped
        let timed = enhanced(body, apply_offset(stamps[0], offset), offset);
        let mut text = match &timed {
            Some((words, _)) => words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "),
            None => body.trim().to_string(),
        };
        clip(&mut text, limits::LINE_CHARS);
        for s in stamps {
            // Asked for each stamp: every one of them is a line of the song
            if !budget.take(&text, timed.as_ref().map(|t| t.0.as_slice()).unwrap_or(&[])) {
                break 'doc;
            }
            let start = apply_offset(s, offset);
            let mut l = RawLine { start: Some(start), text: text.clone(), side: side.unwrap_or_default(), ..Default::default() };
            if let Some((words, end)) = &timed {
                l.end = *end;
                any_words |= !words.is_empty();
                l.words = words.clone();
            }
            lines.push(l);
        }
    }

    if lines.is_empty() {
        let mut raw = Raw::new(SyncKind::Unsynced, provider);
        raw.lines = plain.into_iter().map(|text| RawLine { text, ..Default::default() }).collect();
        return raw;
    }
    let mut raw = Raw::new(if any_words { SyncKind::Word } else { SyncKind::Line }, provider);
    raw.lines = lines;
    raw
}

/// Plain lyrics, one line per row
pub fn parse_plain(text: &str, provider: &str) -> Raw {
    let mut raw = Raw::new(SyncKind::Unsynced, provider);
    // Blank lines stay: they are the breaks between stanzas
    raw.lines = head(text, limits::DOC_BYTES).lines().take(limits::LINES).map(str::trim).map(|l| RawLine { text: l.to_string(), ..Default::default() }).collect();
    raw
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assemble::assemble;

    #[test]
    fn stamps() {
        assert_eq!(stamp("00:17.12"), Some(17_120));
        assert_eq!(stamp("03:20.3"), Some(200_300));
        assert_eq!(stamp("01:02.345"), Some(62_345));
        assert_eq!(stamp("1:05"), Some(65_000));
        assert_eq!(stamp("00:17:12"), Some(17_120));
        assert_eq!(stamp("1:00:05.5"), Some(3_605_500));
        assert_eq!(stamp("ar:Someone"), None);
        assert_eq!(stamp("offset:+200"), None);
        assert_eq!(stamp(""), None);
    }

    #[test]
    fn plain_lrc() {
        let text = "[ti:A title]\n[ar:Somebody]\n[00:12.00]First light on the kitchen floor\n[00:15.50] Radio low, the kettle sings\n\n[00:19.00]\n[00:30.00][01:10.00]Round again, round again\n";
        let raw = parse(text, "LRCLIB");
        assert_eq!(raw.sync, SyncKind::Line);
        let starts: Vec<u32> = raw.lines.iter().filter_map(|l| l.start).collect();
        assert_eq!(starts, [12_000, 15_500, 19_000, 30_000, 70_000]);
        assert_eq!(raw.lines[1].text, "Radio low, the kettle sings");

        let l = assemble(raw, Some(90_000));
        // The repeated line sits at both times, and the empty stamp is a gap
        let texts: Vec<(u32, &str)> = l.lines.iter().filter(|l| !l.is_interlude()).map(|l| (l.start, l.text.as_str())).collect();
        assert_eq!(texts[2], (30_000, "Round again, round again"));
        assert_eq!(texts[3], (70_000, "Round again, round again"));
        assert!(l.lines.iter().any(|l| l.is_interlude() && l.start == 19_000 && l.end == 29_750));
    }

    #[test]
    fn offset_shifts_everything() {
        let raw = parse("[offset:+500]\n[00:10.00]Early by half a second", "x");
        assert_eq!(raw.lines[0].start, Some(9_500));
        let raw = parse("[offset:-250]\n[00:10.00]Late by a quarter", "x");
        assert_eq!(raw.lines[0].start, Some(10_250));
    }

    #[test]
    fn enhanced_words() {
        let text = "[00:05.00]<00:05.00>Slow <00:05.60>water <00:06.40>un<00:06.70>der <00:07.10>bridges<00:08.00>";
        let raw = parse(text, "x");
        assert_eq!(raw.sync, SyncKind::Word);
        let l = &raw.lines[0];
        assert_eq!(l.text, "Slow water under bridges");
        assert_eq!(l.end, Some(8_000));
        let w: Vec<(&str, u32, u32)> = l.words.iter().map(|w| (w.text.as_str(), w.start, w.end)).collect();
        assert_eq!(w, [("Slow", 5_000, 5_600), ("water", 5_600, 6_400), ("under", 6_400, 7_100), ("bridges", 7_100, 8_000)]);
        // "un<stamp>der" is one written word with two timed parts
        assert_eq!(l.words[2].syllables.len(), 2);
        assert_eq!(l.words[2].syllables[1], Syllable { text: "der".into(), start: 6_700, end: 7_100 });
        assert!(l.words[1].space_before && l.words[3].space_before);
    }

    #[test]
    fn enhanced_without_a_trailing_stamp_and_with_odd_brackets() {
        let raw = parse("[00:01.00]<00:01.00>I <00:01.30>heart <3 <00:02.00>you", "x");
        let l = &raw.lines[0];
        assert_eq!(l.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["I", "heart", "<3", "you"]);
        assert!(l.words.last().unwrap().end > 2_000);
        assert_eq!(l.end, None);
    }

    #[test]
    fn voices_and_background() {
        let text = "[00:01.00]v1: Did you leave the key\n[00:04.00]v2: Under the blue stone\n[bg: <00:05.00>blue <00:05.50>stone<00:06.20>]\n[00:08.00]D: We both know where";
        let raw = parse(text, "x");
        assert_eq!(raw.lines[0].side, Side::Left);
        assert_eq!(raw.lines[1].side, Side::Right);
        let bg = &raw.lines[2];
        assert!(bg.background);
        assert_eq!(bg.side, Side::Right);
        assert_eq!((bg.start, bg.end), (Some(5_000), Some(6_200)));
        assert_eq!(raw.lines[3].text, "We both know where");

        let l = assemble(raw, None);
        assert!(l.has_duet());
        assert_eq!(l.lines[2].kind, LineKind::Background);
    }

    #[test]
    fn a_long_song_keeps_every_word() {
        // 2,000 timed words, a long rap: nothing near the budgets
        let doc: String = (0..200).map(|l| format!("[{:02}:{:02}.00]{}\n", l * 3 / 60, l * 3 % 60, (0..10).map(|w| format!("<{:02}:{:02}.{:02}>word ", l * 3 / 60, l * 3 % 60, w * 9)).collect::<String>())).collect();
        let raw = parse(&doc, "x");
        assert_eq!(raw.lines.iter().map(|l| l.words.len()).sum::<usize>(), 2_000);
        let l = assemble(raw, None);
        assert_eq!(l.sync, SyncKind::Word);
        assert_eq!(l.lines.iter().filter(|l| !l.is_interlude()).map(|l| l.words.len()).sum::<usize>(), 2_000);
    }

    #[test]
    fn stamped_lines_stop_at_the_song_budget() {
        // One chorus under 32 stamps is 32 lines; a document of them used
        // to come out as 4,000 lines of 300 words
        let line = format!("{}{}\n", "[1:1]".repeat(limits::STAMPS_PER_LINE), "a ".repeat(limits::WORDS_PER_LINE));
        let raw = parse(&line.repeat(300), "x");
        let words: usize = raw.lines.iter().map(|l| crate::derive::token_count(&l.text)).sum();
        // 66 whole lines of 300 fit in 20,000 words
        let fit = limits::WORDS / limits::WORDS_PER_LINE;
        assert_eq!((raw.lines.len(), words), (fit, fit * limits::WORDS_PER_LINE));
        // Timed words: each line carries its own copy of them
        let line = format!("{}{}\n", "[1:1]".repeat(limits::STAMPS_PER_LINE), "<0:1>a ".repeat(limits::WORDS_PER_LINE));
        let raw = parse(&line.repeat(100), "x");
        assert_eq!(raw.lines.iter().map(|l| l.words.len()).sum::<usize>(), fit * limits::WORDS_PER_LINE);
        // A real chorus under three stamps is three lines
        assert_eq!(parse("[00:10.00][01:10.00][02:10.00]Round again\n[00:20.00]Once", "x").lines.len(), 4);
    }

    #[test]
    fn no_stamps_is_plain_text() {
        let raw = parse("Just words\n\nNo clock at all", "x");
        assert_eq!(raw.sync, SyncKind::Unsynced);
        // The blank line is kept: it separates two stanzas
        assert_eq!(raw.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["Just words", "", "No clock at all"]);
        assert_eq!(parse_plain(" a \n\n b ", "x").lines.len(), 3);
    }
}
