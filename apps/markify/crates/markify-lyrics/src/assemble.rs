//! From what a parser read to the finished [`Lyrics`]: lines in order with
//! ends, background vocals split out, the source's word times checked, and
//! instrumental gaps marked. A line the source timed only as a whole keeps
//! no words: the page lights it as a whole.

use crate::derive;
use crate::model::*;

/// A gap this long between timed vocals is an interlude. (Beautiful Lyrics
/// uses two seconds; dots that come and go in a second and a half fidget,
/// so the bar here is a little higher.)
const INTERLUDE_MIN_MS: u32 = 3000;
/// A line timed only from start to next start is taken to end in a pause
/// when its sung length leaves at least this much of its span (a guessed
/// end has to leave a longer gap than a given one before it is trusted)
const PAUSE_MIN_MS: u32 = 4800;
/// Dots leave a little before the next line starts
const INTERLUDE_ENDS_EARLY_MS: u32 = 250;
/// A line with no known end and nothing after it lasts this long
const LAST_LINE_MS: u32 = 6000;
/// A line may start this long after the track is said to end (lengths differ
/// a little between releases); later than that it belongs to another
/// recording, or to nobody
const PAST_END_MS: u32 = 10_000;

/// One line as a parser read it
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawLine {
    pub start: Option<u32>,
    /// `None` (or not after `start`) when the source doesn't say
    pub end: Option<u32>,
    pub text: String,
    /// Source-timed words; empty when the source only timed the line
    pub words: Vec<Word>,
    pub side: Side,
    pub background: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Raw {
    pub sync: SyncKind,
    pub lines: Vec<RawLine>,
    pub provider: String,
    pub language: Option<String>,
    pub rtl: bool,
    pub instrumental: bool,
    pub colors: Option<Colors>,
}

impl Raw {
    pub fn new(sync: SyncKind, provider: impl Into<String>) -> Self {
        Raw { sync, lines: Vec::new(), provider: provider.into(), language: None, rtl: false, instrumental: false, colors: None }
    }
}

/// A line that only marks music: "♪", "(instrumental)", or nothing
pub fn is_music_marker(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.chars().all(|c| matches!(c, '♪' | '♫' | '♬' | '♩' | '*' | '-' | '–' | '—' | '.' | '…' | ' ')) {
        return true;
    }
    let inner = t.trim_matches(|c| matches!(c, '(' | ')' | '[' | ']')).trim().to_lowercase();
    matches!(inner.as_str(), "instrumental" | "instrumental break" | "interlude" | "music" | "solo" | "guitar solo" | "intro" | "outro")
}

/// "main text (echo)" → ("main text", Some("echo")); "(all echo)" → ("", Some("all echo"))
pub fn split_background(text: &str) -> (String, Option<String>) {
    let t = text.trim();
    if !t.ends_with(')') {
        return (t.to_string(), None);
    }
    // The last balanced group
    let mut depth = 0i32;
    let mut open = None;
    for (i, c) in t.char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' => {
                depth -= 1;
                if depth == 0 {
                    open = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(open) = open else { return (t.to_string(), None) };
    let inner = t[open + 1..t.len() - 1].trim();
    let lead = t[..open].trim_end();
    if inner.is_empty() || !inner.chars().any(|c| c.is_alphanumeric()) {
        return (t.to_string(), None);
    }
    // A wholly parenthesized line with more groups inside stays one voice
    if lead.is_empty() {
        return (String::new(), Some(inner.replace(['(', ')'], "")));
    }
    // "a (b) c (d)": only peel the trailing group when the lead has none left
    if lead.contains('(') {
        return (t.to_string(), None);
    }
    (lead.to_string(), Some(inner.to_string()))
}

fn join(words: &[Word]) -> String {
    let mut s = String::new();
    for (i, w) in words.iter().enumerate() {
        if i > 0 && w.space_before {
            s.push(' ');
        }
        s.push_str(&w.text);
    }
    s
}

/// How far a word may start from where even singing would put it, as a
/// share of the line, before its time is doubted
const WORD_DRIFT: f64 = 0.45;
/// Past this share nothing excuses it
const WORD_DRIFT_MAX: f64 = 0.62;
/// Words can't follow each other faster than this (ms)
const WORD_RUSH_MS: u32 = 120;

/// Whether a line's word times from the source can be right. Machine-aligned
/// records sometimes pin the first word to the line's start and cram the
/// rest into its last half second; such a line is better lit as a whole.
fn plausible(words: &[Word], start: u32, end: u32) -> bool {
    if words.windows(2).any(|p| p[1].start < p[0].start) {
        return false;
    }
    if words.iter().any(|w| w.start.saturating_add(500) < start || (end > start && w.start > end.saturating_add(500))) {
        return false;
    }
    let (first, last) = (words[0].start, words[words.len() - 1].start);
    if words.len() < 3 || last <= first {
        return true;
    }
    // Compare where each word starts with where its share of the line's
    // syllables would put it
    let units: Vec<f64> = words.iter().map(|w| derive::syllables(&w.text) as f64 + 0.4).collect();
    let total: f64 = units[..units.len() - 1].iter().sum();
    let mut before = 0.0;
    let mut drift: f64 = 0.0;
    for (w, u) in words.iter().zip(&units) {
        let expected = before / total.max(0.001);
        let actual = w.start.saturating_sub(first) as f64 / last.saturating_sub(first).max(1) as f64;
        drift = drift.max((actual - expected).abs());
        before += u;
    }
    let rushed = words.windows(2).any(|p| p[1].start.saturating_sub(p[0].start) < WORD_RUSH_MS);
    drift <= WORD_DRIFT || (!rushed && drift <= WORD_DRIFT_MAX)
}

/// Straight quotes to typographic ones: every `'` is an apostrophe (lyrics
/// elide far more often than they quote), and `"` opens after a space or an
/// opening bracket and closes anywhere else
pub fn typographic(text: &str) -> String {
    if !text.contains(['\'', '"']) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 4);
    let mut prev: Option<char> = None;
    for c in text.chars() {
        let c = match c {
            '\'' => '\u{2019}',
            '"' if prev.is_none_or(|p| p.is_whitespace() || matches!(p, '(' | '[' | '\u{2014}' | '\u{2013}')) => '\u{201c}',
            '"' => '\u{201d}',
            c => c,
        };
        out.push(c);
        prev = Some(c);
    }
    out
}

/// Where a trailing parenthesized group starts in a line's words, when the
/// line ends with one and has sung words before it
fn echo_from(words: &[Word]) -> Option<usize> {
    if !words.last()?.text.trim_end_matches([',', '.', '!', '?']).ends_with(')') {
        return None;
    }
    let at = words.iter().rposition(|w| w.text.starts_with('('))?;
    let closed_earlier = words[..at].iter().any(|w| w.text.contains(['(', ')']));
    let nested = words[at..].iter().map(|w| w.text.matches('(').count()).sum::<usize>() != 1;
    let sung = words[at..].iter().any(|w| w.text.chars().any(char::is_alphanumeric));
    (at > 0 && !closed_earlier && !nested && sung).then_some(at)
}

/// Bring every time a source gave into a sane range before anything is
/// computed from it. Records are crowd-sourced: a stamp can be a typo days
/// long, and nothing after this may overflow or light a line for hours.
/// Times are held under [`MAX_MS`]; with the track's length known, lines
/// that start well after its end are dropped and nothing ends later than
/// that.
fn sanitize(lines: &mut Vec<RawLine>, duration_ms: Option<u32>) {
    let limit = match duration_ms {
        Some(d) if d > 0 => d.saturating_add(PAST_END_MS).min(MAX_MS),
        _ => MAX_MS,
    };
    lines.retain(|l| l.start.is_none_or(|s| s <= limit));
    for l in lines.iter_mut() {
        l.end = l.end.map(|e| e.min(limit));
        // A word that starts past the limit can't be placed: the line is
        // lit as a whole instead
        if l.words.iter().any(|w| w.start > limit) {
            l.words.clear();
        }
        for w in &mut l.words {
            w.end = w.end.min(limit);
            for s in &mut w.syllables {
                s.start = s.start.min(limit);
                s.end = s.end.min(limit);
            }
        }
    }
}

/// Hold whatever a parser read to the [`limits`]: lines this long, this many
/// words in each, and this many lines, words and bytes in the whole song.
/// A song past the last three ends at the first line that doesn't fit.
/// Everything after this point, the page included, works on a song of a
/// bounded size.
fn bound(lines: &mut Vec<RawLine>) {
    let mut budget = Budget::new();
    let mut kept = 0;
    for l in lines.iter_mut() {
        clip(&mut l.text, limits::LINE_CHARS);
        l.words.truncate(limits::WORDS_PER_LINE);
        // Words that together, with the spaces between them, run past the
        // line's length go too
        let mut room = limits::LINE_CHARS + 1;
        let fit = l.words.iter().take_while(|w| {
            let n = w.text.chars().count() + 1;
            let fits = n <= room;
            room = room.saturating_sub(n);
            fits
        });
        let fit = fit.count();
        l.words.truncate(fit);
        for w in &mut l.words {
            w.syllables.truncate(limits::SYLLABLES_PER_WORD);
        }
        // A script without spaces is a word a character: such a line is cut
        // where its words run out
        if l.words.is_empty() && derive::token_count(&l.text) > limits::WORDS_PER_LINE {
            clip(&mut l.text, limits::WORDS_PER_LINE);
        }
        if !budget.take(&l.text, &l.words) {
            break;
        }
        kept += 1;
    }
    lines.truncate(kept);
}

/// For each line, the first later start among the lines after it. `lines`
/// are in start order. A lead line looks only at lead lines; a background
/// line at any. One pass from the end: looking ahead from every line took
/// time with the square of the lines when many share a start.
fn next_starts(lines: &[RawLine]) -> Vec<Option<u32>> {
    // The nearest start after the line being looked at, and the nearest
    // one later than that
    #[derive(Clone, Copy, Default)]
    struct Ahead(Option<u32>, Option<u32>);
    impl Ahead {
        fn later_than(self, start: u32) -> Option<u32> {
            self.0.filter(|s| *s > start).or(self.1)
        }
        fn add(&mut self, start: u32) {
            if self.0.is_none_or(|s| start < s) {
                *self = Ahead(Some(start), self.0);
            }
        }
    }
    let (mut any, mut lead) = (Ahead::default(), Ahead::default());
    let mut out = vec![None; lines.len()];
    for (i, l) in lines.iter().enumerate().rev() {
        let start = l.start.unwrap_or(0);
        out[i] = if l.background { any } else { lead }.later_than(start);
        any.add(start);
        if !l.background {
            lead.add(start);
        }
    }
    out
}

/// Build the finished lyrics. `duration_ms` is the track's length when known.
pub fn assemble(raw: Raw, duration_ms: Option<u32>) -> Lyrics {
    let Raw { sync, lines: mut raw_lines, provider, language, rtl, instrumental, colors } = raw;
    bound(&mut raw_lines);
    // Only Spotify says which way a song reads. For the rest, the lines
    // say it themselves: most of them start with a right-to-left letter.
    let worded = raw_lines.iter().filter(|l| l.text.chars().any(char::is_alphabetic)).count();
    let rtl = rtl || (worded > 0 && raw_lines.iter().filter(|l| crate::derive::reads_rtl(&l.text)).count() * 2 > worded);
    let mut out = Lyrics { sync, lines: Vec::new(), provider, language, rtl, instrumental, colors };

    // Typographic quotes: at display sizes a straight apostrophe is a stick
    for l in &mut raw_lines {
        l.text = typographic(&l.text);
        for w in &mut l.words {
            w.text = typographic(&w.text);
            for part in &mut w.syllables {
                part.text = typographic(&part.text);
            }
        }
    }

    if sync == SyncKind::Unsynced {
        // Plain text keeps its stanzas: a blank line (or a run of them)
        // becomes one untimed gap between two sung lines
        let mut gap_pending = false;
        for l in raw_lines {
            let text = l.text.trim();
            if text.is_empty() {
                gap_pending = !out.lines.is_empty();
                continue;
            }
            if gap_pending {
                out.lines.push(Line { kind: LineKind::Interlude, ..Default::default() });
                gap_pending = false;
            }
            out.lines.push(Line {
                start: 0,
                end: 0,
                text: text.to_string(),
                words: Vec::new(),
                side: l.side,
                kind: if l.background { LineKind::Background } else { LineKind::Lead },
            });
        }
        return out;
    }

    raw_lines.retain(|l| l.start.is_some());
    sanitize(&mut raw_lines, duration_ms);
    raw_lines.sort_by_key(|l| l.start);

    // 1. Ends. A line without one runs to the next lead line's start; music
    // markers ("♪") become explicit gaps.
    struct Step {
        start: u32,
        end: u32,
        text: String,
        words: Vec<Word>,
        side: Side,
        background: bool,
        marker: bool,
        /// The source gave no end: the line runs to the next one's start
        open_ended: bool,
    }
    let mut steps: Vec<Step> = Vec::with_capacity(raw_lines.len());
    let next_starts = next_starts(&raw_lines);
    for (l, next) in raw_lines.into_iter().zip(next_starts) {
        let start = l.start.unwrap_or(0);
        let word_end = l.words.last().map(|w| w.end).filter(|e| *e > start);
        let known = l.end.filter(|e| *e > start).or(word_end);
        let fallback = next.or(duration_ms.filter(|d| *d > start).map(|d| d.min(start.saturating_add(LAST_LINE_MS * 2)))).unwrap_or(start.saturating_add(LAST_LINE_MS));
        let mut end = known.unwrap_or(fallback);
        if known.is_none() && next.is_none() {
            end = end.min(start.saturating_add(LAST_LINE_MS * 2));
        }
        let text = if l.words.is_empty() { l.text.trim().to_string() } else { join(&l.words) };
        let marker = l.words.is_empty() && is_music_marker(&text);
        let open_ended = known.is_none() && next.is_some();
        steps.push(Step { start, end, text, words: l.words, side: l.side, background: l.background, marker, open_ended });
    }

    // 2. The song's pace, to tell a line that ends in a pause from one sung
    // across its span
    let median = derive::median_pace(steps.iter().filter(|s| !s.marker).map(|s| (derive::units(&s.text), s.end.saturating_sub(s.start) as f64)));

    // 3. Lines, with the source's words where it timed them; a trailing
    // "(echo)" becomes a background line
    let mut lines: Vec<Line> = Vec::with_capacity(steps.len() + 8);
    let mut markers: Vec<(u32, u32)> = Vec::new();
    for s in steps {
        if s.marker {
            markers.push((s.start, s.end));
            continue;
        }
        let kind = if s.background { LineKind::Background } else { LineKind::Lead };
        // The source's own word times, unless they can't be right
        if !s.words.is_empty() && plausible(&s.words, s.start, s.end) {
            let end = s.end.max(s.words.last().map(|w| w.end).unwrap_or(0));
            // A trailing "(echo)" is a background vocal with its own times
            match (!s.background).then(|| echo_from(&s.words)).flatten() {
                Some(at) => {
                    let (lead, echo) = s.words.split_at(at);
                    let mut echo: Vec<Word> = echo.to_vec();
                    for w in &mut echo {
                        w.text = w.text.replace(['(', ')'], "");
                    }
                    echo[0].space_before = false;
                    let lead_end = lead.last().map(|w| w.end).unwrap_or(s.start).max(s.start.saturating_add(1));
                    lines.push(Line { start: s.start, end: lead_end, text: join(lead), words: lead.to_vec(), side: s.side, kind: LineKind::Lead });
                    lines.push(Line { start: echo[0].start, end, text: join(&echo), words: echo, side: s.side, kind: LineKind::Background });
                }
                None => lines.push(Line { start: s.start, end, text: s.text, words: s.words, side: s.side, kind }),
            }
            continue;
        }
        // Timed only as a whole (or with word times that can't be right):
        // no words, so nothing on the page moves faster than the source
        // says. An echo shares its line's span. A line that runs to the
        // next one's start across a long rest lets go when it has been sung.
        let span = s.end.saturating_sub(s.start);
        let end = match derive::sung_length(&s.text, span, median) {
            Some(sung) if s.open_ended && span - sung >= PAUSE_MIN_MS => s.start + sung,
            _ => s.end,
        };
        let (lead, echo) = if s.background { (s.text.clone(), None) } else { split_background(&s.text) };
        let whole = |text: String, kind: LineKind| Line { start: s.start, end, text, words: Vec::new(), side: s.side, kind };
        match echo {
            None => lines.push(whole(lead, kind)),
            Some(echo) if lead.is_empty() => lines.push(whole(echo, LineKind::Background)),
            Some(echo) => {
                lines.push(whole(lead, LineKind::Lead));
                lines.push(whole(echo, LineKind::Background));
            }
        }
    }

    // The source timed words only if a line kept some
    if out.sync == SyncKind::Word && !lines.iter().any(|l| !l.words.is_empty()) {
        out.sync = SyncKind::Line;
    }

    // 4. Interludes: explicit markers, the intro, and long silences
    let mut gaps: Vec<(u32, u32)> = Vec::new();
    let last_vocal_start = lines.iter().map(|l| l.start).max().unwrap_or(0);
    for (start, end) in markers {
        // A marker after the last line only ends that line
        if end.saturating_sub(start) >= INTERLUDE_MIN_MS && start < last_vocal_start {
            gaps.push((start, end.saturating_sub(INTERLUDE_ENDS_EARLY_MS)));
        }
    }
    let leads: Vec<usize> = (0..lines.len()).filter(|i| lines[*i].kind == LineKind::Lead).collect();
    let anchors: Vec<usize> = if leads.is_empty() { (0..lines.len()).collect() } else { leads };
    if let Some(&first) = anchors.first() {
        let first_start = lines.iter().map(|l| l.start).min().unwrap_or(lines[first].start);
        if first_start >= INTERLUDE_MIN_MS && !gaps.iter().any(|g| g.0 < first_start) {
            gaps.push((0, first_start.saturating_sub(INTERLUDE_ENDS_EARLY_MS)));
        }
    }
    // The end of a group is the latest sung end of the lead and its backgrounds
    for pair in anchors.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let sung_end = lines[a..b].iter().map(|l| l.sung_end().min(l.end)).max().unwrap_or(lines[a].end);
        let next_start = lines[b].start;
        let covered = gaps.iter().any(|g| g.0 < next_start && g.1 > sung_end);
        if !covered && next_start.saturating_sub(sung_end) >= INTERLUDE_MIN_MS {
            // Let the last word ring before the dots arrive
            let start = sung_end.saturating_add(300);
            gaps.push((start, next_start.saturating_sub(INTERLUDE_ENDS_EARLY_MS)));
        }
    }
    for (start, end) in gaps {
        if end > start {
            lines.push(Line { start, end, text: String::new(), words: Vec::new(), side: Side::Left, kind: LineKind::Interlude });
        }
    }

    // 5. In time order; a lead line and its backgrounds stay together
    lines.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| order(a.kind).cmp(&order(b.kind))));

    // A line doesn't stay lit across an interlude that follows it
    for i in 0..lines.len() {
        if lines[i].is_interlude() {
            let gap_start = lines[i].start;
            for l in lines[..i].iter_mut().rev().take(4) {
                if !l.is_interlude() && l.end > gap_start && l.start < gap_start {
                    l.end = gap_start.max(l.sung_end().min(l.end));
                }
            }
        }
    }
    out.lines = lines;
    out
}

fn order(kind: LineKind) -> u8 {
    match kind {
        LineKind::Interlude => 0,
        LineKind::Lead => 1,
        LineKind::Background => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_line(start: u32, text: &str) -> RawLine {
        RawLine { start: Some(start), text: text.into(), ..Default::default() }
    }

    fn line_synced(lines: &[(u32, &str)]) -> Lyrics {
        let mut raw = Raw::new(SyncKind::Line, "test");
        raw.lines = lines.iter().map(|(s, t)| raw_line(*s, t)).collect();
        assemble(raw, Some(200_000))
    }

    #[test]
    fn a_song_says_which_way_it_reads() {
        // No source flag: most lines start with a right-to-left letter
        let hebrew = line_synced(&[(1000, "אור הבוקר"), (4000, "I count the steps"), (8000, "“נחזור” בדרך הארוכה"), (12000, "♪")]);
        assert!(hebrew.rtl);
        // One borrowed line doesn't turn an English song round
        let english = line_synced(&[(1000, "Morning light"), (4000, "حبيبي"), (8000, "On the window")]);
        assert!(!english.rtl);
        // Nothing to go by
        assert!(!line_synced(&[(1000, "♪ ♪"), (4000, "123")]).rtl);
        assert!(crate::derive::has_rtl("baby, כל הלילה") && !crate::derive::reads_rtl("baby, כל הלילה"));
        assert!(!crate::derive::has_rtl("朝の光 and café"));
    }

    #[test]
    fn splits_trailing_echo() {
        assert_eq!(split_background("Hold the door (hold it)"), ("Hold the door".into(), Some("hold it".into())));
        assert_eq!(split_background("(Whole line of echo)"), (String::new(), Some("Whole line of echo".into())));
        assert_eq!(split_background("No echo here"), ("No echo here".into(), None));
        assert_eq!(split_background("Odd (one) and (two)"), ("Odd (one) and (two)".into(), None));
        assert_eq!(split_background("Empty ()"), ("Empty ()".into(), None));
    }

    #[test]
    fn music_markers() {
        for m in ["♪", "", "  ", "♪ ♪ ♪", "(Instrumental)", "[Guitar solo]", "..."] {
            assert!(is_music_marker(m), "{m:?}");
        }
        for m in ["Oh", "♪ la la ♪", "Instrumental hearts"] {
            assert!(!is_music_marker(m), "{m:?}");
        }
    }

    #[test]
    fn line_synced_gets_ends_and_an_intro_but_no_words() {
        let l = line_synced(&[
            (12_000, "Kettle on, the window fogged"),
            (15_000, "Tuesday wearing Sunday's clothes"),
            (18_000, "Nobody is keeping score"),
            (21_000, "Nobody at all (at all)"),
        ]);
        assert_eq!(l.sync, SyncKind::Line);
        // Nothing finer than the line is made up: the whole line is what
        // lights, from its start to the next line's
        assert!(l.lines.iter().all(|l| l.words.is_empty()), "{:?}", l.lines);
        // The intro is an interlude that leaves just before the first line
        assert_eq!(l.lines[0].kind, LineKind::Interlude);
        assert_eq!((l.lines[0].start, l.lines[0].end), (0, 11_750));
        let first = &l.lines[1];
        assert_eq!((first.start, first.end), (12_000, 15_000));
        assert_eq!(first.sung_end(), 15_000);
        assert!(first.active_at(14_999.0) && !first.active_at(15_000.0));
        // An echo is a background line over the same span
        let echo = l.lines.iter().find(|l| l.is_background()).unwrap();
        assert_eq!(echo.text, "at all");
        assert_eq!(echo.start, 21_000);
        // The last line ends somewhere sensible, not at the end of the track
        let last = l.lines.last().unwrap();
        assert!(last.end > last.start && last.end <= last.start + 12_000);
    }

    #[test]
    fn a_marker_line_becomes_an_interlude() {
        let l = line_synced(&[(1000, "First line of the verse"), (4000, "♪"), (14_000, "Back in after the break")]);
        let kinds: Vec<LineKind> = l.lines.iter().map(|l| l.kind).collect();
        assert_eq!(kinds, [LineKind::Lead, LineKind::Interlude, LineKind::Lead]);
        assert_eq!((l.lines[1].start, l.lines[1].end), (4000, 13_750));
        // The first line stops at the gap
        assert_eq!(l.lines[0].end, 4000);
    }

    #[test]
    fn a_long_silence_becomes_an_interlude_only_when_it_is_long() {
        let steady: Vec<(u32, &str)> = (0..6).map(|i| (1000 + i * 3000, "Counting streetlights on the way")).collect();
        let mut with_gap = steady.clone();
        with_gap.push((40_000, "Counting streetlights on the way"));
        let l = line_synced(&with_gap);
        let gaps: Vec<&Line> = l.lines.iter().filter(|l| l.is_interlude()).collect();
        assert_eq!(gaps.len(), 1, "{:?}", l.lines.iter().map(|l| (l.start, l.end, l.kind)).collect::<Vec<_>>());
        assert!(gaps[0].start > 16_000 && gaps[0].start < 24_000, "{}", gaps[0].start);
        assert_eq!(gaps[0].end, 39_750);
        // The line before the gap goes dark when the dots arrive
        let before = l.lines.iter().rev().find(|l| l.start == 16_000).unwrap();
        assert!(before.end <= gaps[0].start);

        // The steady lines alone have no gaps
        assert!(line_synced(&steady).lines.iter().all(|l| !l.is_interlude()));
    }

    #[test]
    fn echo_follows_its_lead() {
        let l = line_synced(&[(1000, "Leave the porch light on (leave it on)"), (5000, "I am almost home")]);
        assert_eq!(l.lines[0].text, "Leave the porch light on");
        assert_eq!(l.lines[1].kind, LineKind::Background);
        assert_eq!(l.lines[1].text, "leave it on");
        // Timed only as a line, the echo shares its lead's span
        assert_eq!((l.lines[1].start, l.lines[1].end), (l.lines[0].start, l.lines[0].end));
        assert_eq!(l.lines[0].end, 5000);
        assert_eq!(l.focus_at(4000.), Some(0));
    }

    #[test]
    fn word_synced_keeps_source_times_and_finds_gaps() {
        let mut raw = Raw::new(SyncKind::Word, "test");
        raw.lines = vec![
            RawLine { start: Some(500), words: vec![Word::new("Low", 500, 900), Word::new("tide", 900, 1600)], ..Default::default() },
            RawLine { start: Some(5200), words: vec![Word::new("High", 5200, 5600), Word::new("noon", 5600, 6200)], ..Default::default() },
        ];
        let l = assemble(raw, None);
        assert_eq!(l.sync, SyncKind::Word);
        let kinds: Vec<LineKind> = l.lines.iter().map(|l| l.kind).collect();
        assert_eq!(kinds, [LineKind::Lead, LineKind::Interlude, LineKind::Lead]);
        assert_eq!(l.lines[0].text, "Low tide");
        assert_eq!(l.lines[0].end, 1600);
        assert_eq!((l.lines[1].start, l.lines[1].end), (1900, 4950));
    }

    #[test]
    fn unsynced_keeps_text_only() {
        let mut raw = Raw::new(SyncKind::Unsynced, "test");
        raw.lines = vec![
            RawLine { text: "One".into(), ..Default::default() },
            RawLine { text: "  ".into(), ..Default::default() },
            RawLine { text: "Two".into(), ..Default::default() },
        ];
        let l = assemble(raw, None);
        // The blank line is a stanza break
        assert_eq!(l.lines.iter().map(|l| l.kind).collect::<Vec<_>>(), [LineKind::Lead, LineKind::Interlude, LineKind::Lead]);
        assert_eq!(l.focus_at(1000.), None);
    }

    #[test]
    fn word_times_that_cannot_be_right_are_dropped() {
        let word = |t: &str, start: u32, end: u32| Word::new(t, start, end);
        // Pinned to the line's start, the rest crammed into its last half second
        let crammed = vec![word("Paper", 14000, 15200), word("boats", 16700, 17100), word("go", 17100, 17180), word("down", 17180, 17390), word("the", 17390, 17510), word("drain", 17510, 17660)];
        // Sung through, with one held word
        let sung = vec![word("Paper", 18000, 18500), word("boats", 18500, 19600), word("go", 19600, 19900), word("down", 19900, 20300), word("the", 20300, 20500), word("drain", 20500, 21200)];
        assert!(!plausible(&crammed, 14000, 17670));
        assert!(plausible(&sung, 18000, 21500));
        // Out of order
        assert!(!plausible(&[word("a", 500, 600), word("b", 300, 400)], 0, 1000));
        // A held first word alone is fine
        assert!(plausible(&[word("Stay", 1000, 3000), word("with", 3000, 3300), word("me", 3300, 4000)], 1000, 4000));

        let mut raw = Raw::new(SyncKind::Word, "t");
        raw.lines.push(RawLine { start: Some(14000), end: Some(17670), text: String::new(), words: crammed.clone(), ..Default::default() });
        raw.lines.push(RawLine { start: Some(18000), end: Some(21500), text: String::new(), words: sung.clone(), ..Default::default() });
        let l = assemble(raw, None);
        assert_eq!(l.sync, SyncKind::Word);
        // The doubtful line lights as a whole, over its own span
        let first = l.lines.iter().find(|l| l.start == 14000).unwrap();
        assert_eq!(first.text, "Paper boats go down the drain");
        assert!(first.words.is_empty(), "{:?}", first.words);
        assert_eq!(first.end, 17670);
        let second = l.lines.iter().find(|l| l.start == 18000).unwrap();
        assert_eq!(second.words, sung);

        // With no line's word times left, the song is line-synced
        let mut raw = Raw::new(SyncKind::Word, "t");
        raw.lines.push(RawLine { start: Some(14000), end: Some(17670), text: String::new(), words: crammed, ..Default::default() });
        assert_eq!(assemble(raw, None).sync, SyncKind::Line);
    }

    #[test]
    fn word_timed_echo_becomes_a_background_line() {
        let w = |t: &str, start: u32| Word::new(t, start, start + 300);
        let words = vec![w("Call", 1000), w("it", 1400), w("out", 1800), w("(call", 2600), w("it", 3000), w("out)", 3400)];
        let mut raw = Raw::new(SyncKind::Word, "t");
        raw.lines.push(RawLine { start: Some(1000), end: Some(4000), text: String::new(), words, ..Default::default() });
        // One group in the middle stays where it is
        raw.lines.push(RawLine { start: Some(5000), end: Some(7000), text: String::new(), words: vec![w("Say", 5000), w("(oh)", 5400), w("so", 5800)], ..Default::default() });
        let l = assemble(raw, None);
        assert_eq!(l.lines.iter().map(|l| (l.text.as_str(), l.kind, l.start)).collect::<Vec<_>>(), [
            ("Call it out", LineKind::Lead, 1000),
            ("call it out", LineKind::Background, 2600),
            ("Say (oh) so", LineKind::Lead, 5000),
        ]);
        assert_eq!(l.lines[0].end, 2100);
        assert_eq!(l.lines[1].end, 4000);
    }

    #[test]
    fn quotes_become_typographic() {
        assert_eq!(typographic("I'll keep singin' 'til it's \"over\""), "I\u{2019}ll keep singin\u{2019} \u{2019}til it\u{2019}s \u{201c}over\u{201d}");
        assert_eq!(typographic("(\"hey\")"), "(\u{201c}hey\u{201d})");
        assert_eq!(typographic("nothing here"), "nothing here");
        let mut raw = Raw::new(SyncKind::Line, "t");
        raw.lines.push(RawLine { start: Some(1000), text: "Don't stop".into(), ..Default::default() });
        raw.lines.push(RawLine { start: Some(3000), text: String::new(), ..Default::default() });
        let l = assemble(raw, None);
        assert_eq!(l.lines[0].text, "Don\u{2019}t stop");
    }

    #[test]
    fn a_song_holds_twenty_thousand_words_and_no_more() {
        let ten = "one two three four five six seven eight nine ten";
        let song = |lines: usize| {
            let mut raw = Raw::new(SyncKind::Line, "t");
            raw.lines = (0..lines as u32).map(|i| raw_line(i * 1000, ten)).collect();
            assemble(raw, None)
        };
        let words = |l: &Lyrics| l.lines.iter().map(|l| if l.words.is_empty() { crate::derive::token_count(&l.text) } else { l.words.len() }).sum::<usize>();
        // Up to the budget nothing is lost
        assert_eq!(words(&song(200)), 2_000);
        let full = song(limits::WORDS / 10);
        assert_eq!((full.lines.len(), words(&full)), (limits::WORDS / 10, limits::WORDS));
        // Past it the song ends at the last line that fits, whole
        let over = song(limits::WORDS / 10 + 50);
        assert_eq!(over.lines, full.lines);

        // Words the source timed count the same, and so does each timed part of one
        let timed = |lines: u32, parts: usize| {
            let mut raw = Raw::new(SyncKind::Word, "t");
            for i in 0..lines {
                let mut words: Vec<Word> = (0..10).map(|w| Word::new("la", i * 3000 + w * 250, i * 3000 + w * 250 + 200)).collect();
                for w in &mut words {
                    w.syllables = (0..parts).map(|_| Syllable { text: "l".into(), start: w.start, end: w.end }).collect();
                }
                raw.lines.push(RawLine { start: Some(i * 3000), words, ..Default::default() });
            }
            assemble(raw, None)
        };
        assert_eq!(words(&timed(1_990, 0)), 19_900);
        assert_eq!(words(&timed(2_100, 0)), limits::WORDS);
        assert_eq!(words(&timed(2_100, 4)), limits::WORDS / 4);
        // Text alone has a budget too: 2,000 lines of one long word don't fit
        let mut raw = Raw::new(SyncKind::Unsynced, "t");
        raw.lines = (0..limits::LINES).map(|_| RawLine { text: "x".repeat(limits::LINE_CHARS), ..Default::default() }).collect();
        let long = assemble(raw, None);
        assert_eq!(long.lines.len(), limits::TEXT_BYTES / limits::LINE_CHARS);
        // And lines: one more than a song may have
        let mut raw = Raw::new(SyncKind::Unsynced, "t");
        raw.lines = (0..limits::LINES + 1).map(|_| RawLine { text: "x".into(), ..Default::default() }).collect();
        assert_eq!(assemble(raw, None).lines.len(), limits::LINES);
    }

    #[test]
    fn a_line_in_a_script_without_spaces_is_cut_where_its_words_run_out() {
        let mut raw = Raw::new(SyncKind::Line, "t");
        raw.lines = vec![raw_line(1000, &"あ".repeat(limits::LINE_CHARS)), raw_line(5000, "さくらの花")];
        let l = assemble(raw, None);
        assert_eq!(l.lines[0].text.chars().count(), limits::WORDS_PER_LINE);
        assert_eq!(l.lines[1].text, "さくらの花");
    }

    #[test]
    fn a_line_ends_at_the_next_later_start() {
        // What looking ahead from every line said, now said in one pass:
        // lead lines look past background lines and past lines that start
        // with them; background lines look at any line
        let line = |start: u32, background: bool| RawLine { start: Some(start), background, ..Default::default() };
        let lines = [line(1000, false), line(1000, false), line(1500, true), line(1500, true), line(2000, true), line(3000, false), line(3000, true), line(4000, false)];
        let looked_ahead: Vec<Option<u32>> = lines
            .iter()
            .enumerate()
            .map(|(i, l)| lines[i + 1..].iter().filter(|n| !n.background || l.background).filter_map(|n| n.start).find(|s| *s > l.start.unwrap()))
            .collect();
        assert_eq!(next_starts(&lines), looked_ahead);
        assert_eq!(looked_ahead, [Some(3000), Some(3000), Some(2000), Some(2000), Some(3000), Some(4000), Some(4000), None]);
        assert!(next_starts(&[]).is_empty());
    }

    #[test]
    fn plain_text_keeps_its_stanzas() {
        let l = assemble(crate::lrc::parse_plain("\n\nOne\nTwo\n\n\nThree\n\n", "t"), None);
        let kinds: Vec<(&str, LineKind)> = l.lines.iter().map(|l| (l.text.as_str(), l.kind)).collect();
        assert_eq!(kinds, [("One", LineKind::Lead), ("Two", LineKind::Lead), ("", LineKind::Interlude), ("Three", LineKind::Lead)]);
    }
}
