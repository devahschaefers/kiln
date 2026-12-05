//! The one shape every source is parsed into: lines, their words and
//! syllables with start and end times, who sings them, and the instrumental
//! gaps between them. Times are milliseconds from the start of the track.

use serde::{Deserialize, Serialize};

/// How precise the source's own timing was
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SyncKind {
    /// Text only: no times at all
    Unsynced,
    /// A start time per line
    Line,
    /// A time per word or syllable
    Word,
}

/// Which side of the page a voice sits on (duets put the second voice right)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    #[default]
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineKind {
    #[default]
    Lead,
    /// Background vocals: smaller and dimmer, under the lead line they follow
    Background,
    /// An instrumental gap: no text, drawn as breathing dots
    Interlude,
}

/// No time in a song's lyrics is later than this (24 hours). Lyrics come
/// from crowd-sourced records, so every time a parser reads is brought under
/// it before anything is added to it.
pub const MAX_MS: u32 = 24 * 60 * 60 * 1000;

/// What a source may hand over. Real lyrics sit far inside every one of
/// these. They are here so that a mangled or hostile record costs a bounded
/// amount of work and memory: lyrics records are crowd-sourced.
pub mod limits {
    /// A whole document: LRC text or a lyricsfile. A long, word-timed song
    /// is about 70 KB.
    pub const DOC_BYTES: usize = 256 * 1024;
    /// Lines in a song: several times the longest there are
    pub const LINES: usize = 2000;
    /// Words in a whole song, counting each timed part of a word. A long
    /// rap is about 2,000. The per-line limits alone let a small record
    /// grow: a line may be stamped 32 times, and 2,000 lines of 300 words
    /// are 600,000 words.
    pub const WORDS: usize = 20_000;
    /// The text of a whole song, in bytes; 20,000 words are about 120 KB
    pub const TEXT_BYTES: usize = 160 * 1024;
    /// One line of LRC as written, stamps and all
    pub const LRC_LINE_BYTES: usize = 16 * 1024;
    /// Stamps in front of one LRC line (a chorus written once, timed often)
    pub const STAMPS_PER_LINE: usize = 32;
    /// The text of one line, in characters
    pub const LINE_CHARS: usize = 600;
    /// Half the characters: text cut to [`LINE_CHARS`] can't hold more,
    /// unless its script writes no spaces (such a line is cut to this many
    /// characters)
    pub const WORDS_PER_LINE: usize = 300;
    pub const SYLLABLES_PER_WORD: usize = 32;
    /// How deep the brackets of a lyricsfile may nest. Its own shape needs
    /// none; the YAML reader's time grows with the square of the depth.
    pub const NESTING: usize = 32;
    /// Characters of a lyricsfile that can start or end a piece of YAML
    /// (see `lyricsfile::marks`). The YAML reader's time goes with these,
    /// not with the document's size: a word-timed song of 2,000 words has
    /// about 16,000 of them, a document made of nothing else 256,000.
    pub const LYRICSFILE_MARKS: usize = 40_000;
}

/// What is left of a song's [`limits`] while its lines are taken one by
/// one. The parsers ask before they keep a line, so a record that grows as
/// it is read (one line under 32 stamps) is never built at its full size,
/// and `assemble` asks again for whatever a parser handed over.
#[derive(Clone, Debug)]
pub struct Budget {
    lines: usize,
    words: usize,
    bytes: usize,
    spent: bool,
}

impl Default for Budget {
    fn default() -> Self {
        Budget { lines: limits::LINES, words: limits::WORDS, bytes: limits::TEXT_BYTES, spent: false }
    }
}

impl Budget {
    pub fn new() -> Self {
        Self::default()
    }

    /// Take a line with this text and these source-timed words. `false`
    /// when it doesn't fit: the song ends before that line, and nothing
    /// after it fits either.
    pub fn take(&mut self, text: &str, words: &[Word]) -> bool {
        // A line without words of its own gets them from its text later
        let (count, bytes) = if words.is_empty() {
            (crate::derive::token_count(text), text.len())
        } else {
            words.iter().fold((0, text.len()), |(count, bytes), w| {
                let parts: usize = w.syllables.iter().map(|s| s.text.len()).sum();
                (count + crate::derive::token_count(&w.text).max(w.syllables.len()).max(1), bytes + w.text.len() + parts)
            })
        };
        if self.spent || self.lines == 0 || count > self.words || bytes > self.bytes {
            self.spent = true;
            return false;
        }
        self.lines -= 1;
        self.words -= count;
        self.bytes -= bytes;
        true
    }

    /// True once a line didn't fit
    pub fn spent(&self) -> bool {
        self.spent
    }
}

/// The start of `text`, at most `bytes` long, cut at a character boundary
pub fn head(text: &str, bytes: usize) -> &str {
    if text.len() <= bytes {
        return text;
    }
    let mut end = bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Cut `text` to at most `chars` characters
pub fn clip(text: &mut String, chars: usize) {
    if text.len() <= chars {
        return;
    }
    if let Some((at, _)) = text.char_indices().nth(chars) {
        text.truncate(at);
    }
}

/// Stepping back from further into a line than this restarts the line; from
/// nearer its start it goes to the line before
pub const RESTART_AFTER_MS: f64 = 1500.0;

/// A time a source gave, in milliseconds: nothing negative or past
/// [`MAX_MS`], and 0 for something that is not a number at all
pub fn clamp_ms(ms: f64) -> u32 {
    if ms.is_nan() {
        return 0;
    }
    ms.round().clamp(0.0, MAX_MS as f64) as u32
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Syllable {
    pub text: String,
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    pub start: u32,
    pub end: u32,
    /// The word's parts when the source timed them; empty means one part
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub syllables: Vec<Syllable>,
    /// False when this word is written against the one before it (scripts
    /// without spaces)
    #[serde(default = "yes")]
    pub space_before: bool,
}

fn yes() -> bool {
    true
}

impl Word {
    pub fn new(text: impl Into<String>, start: u32, end: u32) -> Self {
        Word { text: text.into(), start, end, syllables: Vec::new(), space_before: true }
    }

    /// How much of the word has been sung at `t`, 0..=1, measured in
    /// characters so the fill moves at the pace of the letters
    pub fn progress(&self, t: f64) -> f32 {
        if self.syllables.len() < 2 {
            return span_progress(self.start, self.end, t);
        }
        let total: usize = self.syllables.iter().map(|s| s.text.chars().count().max(1)).sum();
        let mut done = 0usize;
        for s in &self.syllables {
            let n = s.text.chars().count().max(1);
            if t < s.start as f64 {
                break;
            }
            if t < s.end as f64 {
                return (done as f32 + n as f32 * span_progress(s.start, s.end, t)) / total as f32;
            }
            done += n;
        }
        (done as f32 / total as f32).min(1.0)
    }

    pub fn duration(&self) -> u32 {
        self.end.saturating_sub(self.start)
    }
}

pub(crate) fn span_progress(start: u32, end: u32, t: f64) -> f32 {
    let (s, e) = (start as f64, end as f64);
    if t <= s {
        0.0
    } else if t >= e || e <= s {
        1.0
    } else {
        ((t - s) / (e - s)) as f32
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub start: u32,
    pub end: u32,
    pub text: String,
    pub words: Vec<Word>,
    #[serde(default)]
    pub side: Side,
    #[serde(default)]
    pub kind: LineKind,
    /// The word times were worked out from the line's span, not given by
    /// the source
    #[serde(default)]
    pub estimated: bool,
}

impl Line {
    pub fn is_interlude(&self) -> bool {
        self.kind == LineKind::Interlude
    }

    pub fn is_background(&self) -> bool {
        self.kind == LineKind::Background
    }

    /// Being sung (or, for an interlude, running) at `t`
    pub fn active_at(&self, t: f64) -> bool {
        t >= self.start as f64 && t < self.end as f64
    }

    /// 0 before the line, 1 after it
    pub fn progress(&self, t: f64) -> f32 {
        span_progress(self.start, self.end, t)
    }

    /// When its last word ends: the line can stay lit a little longer than
    /// it is sung
    pub fn sung_end(&self) -> u32 {
        self.words.last().map(|w| w.end).unwrap_or(self.end)
    }
}

/// The colors Spotify suggests for a track's lyrics page (0xRRGGBB)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Colors {
    pub background: u32,
    pub text: u32,
    pub highlight: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lyrics {
    /// The precision the source gave
    pub sync: SyncKind,
    /// In time order. Background lines follow their lead line; interludes sit
    /// between the lines they separate. Empty for an instrumental track.
    pub lines: Vec<Line>,
    /// Who to credit, e.g. "Spotify · Musixmatch" or "LRCLIB"
    pub provider: String,
    #[serde(default)]
    pub language: Option<String>,
    /// Right-to-left script: sides swap
    #[serde(default)]
    pub rtl: bool,
    /// True when the word times were worked out from line times, not given
    #[serde(default)]
    pub estimated_words: bool,
    /// The source says there is nothing to sing
    #[serde(default)]
    pub instrumental: bool,
    #[serde(default)]
    pub colors: Option<Colors>,
}

impl Lyrics {
    pub fn is_synced(&self) -> bool {
        self.sync != SyncKind::Unsynced
    }

    /// True when any line sits on the right: the page then leaves room on
    /// both sides
    pub fn has_duet(&self) -> bool {
        self.lines.iter().any(|l| l.side == Side::Right)
    }

    /// The line the page should rest on at `t`: the latest lead line or
    /// interlude that has started. `None` before the first one.
    pub fn focus_at(&self, t: f64) -> Option<usize> {
        if !self.is_synced() {
            return None;
        }
        // Lines are in start order, so the first line that starts after `t`
        // ends the search
        let upto = self.lines.partition_point(|l| (l.start as f64) <= t);
        self.lines[..upto].iter().rposition(|l| !l.is_background())
    }

    /// The line to jump to from `t`, one sung line on (`forward`) or back.
    /// Back lands on the start of the line being sung once it is more than
    /// [`RESTART_AFTER_MS`] in, and on the line before it otherwise, the way
    /// a previous-track button treats a song. Interludes and background
    /// lines are stepped over. `None` when there is nowhere to go.
    pub fn step_from(&self, t: f64, forward: bool) -> Option<usize> {
        if !self.is_synced() {
            return None;
        }
        let sung = |l: &Line| !l.is_background() && !l.is_interlude();
        if forward {
            return self.lines.iter().position(|l| sung(l) && l.start as f64 > t);
        }
        let upto = self.lines.partition_point(|l| (l.start as f64) <= t);
        let current = self.lines[..upto].iter().rposition(sung)?;
        if t - self.lines[current].start as f64 > RESTART_AFTER_MS {
            return Some(current);
        }
        self.lines[..current].iter().rposition(sung).or(Some(current))
    }

    /// The line a click at time `t` would land in; used for seeking
    pub fn seek_target(&self, index: usize) -> Option<u32> {
        if !self.is_synced() {
            return None;
        }
        self.lines.get(index).map(|l| l.start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(start: u32, end: u32, kind: LineKind) -> Line {
        Line { start, end, text: "x".into(), words: vec![], side: Side::Left, kind, estimated: false }
    }

    #[test]
    fn word_progress_follows_syllables_by_length() {
        let mut w = Word::new("evening", 1000, 2000);
        w.syllables = vec![
            Syllable { text: "eve".into(), start: 1000, end: 1200 },
            Syllable { text: "ning".into(), start: 1600, end: 2000 },
        ];
        assert_eq!(w.progress(900.), 0.0);
        // The first syllable is 3 of 7 letters
        assert!((w.progress(1200.) - 3.0 / 7.0).abs() < 1e-6);
        // Held between the syllables
        assert!((w.progress(1400.) - 3.0 / 7.0).abs() < 1e-6);
        assert!((w.progress(1800.) - 5.0 / 7.0).abs() < 1e-6);
        assert_eq!(w.progress(2500.), 1.0);
    }

    #[test]
    fn word_progress_never_runs_backwards() {
        let mut w = Word::new("lantern", 0, 900);
        w.syllables =
            vec![Syllable { text: "lan".into(), start: 0, end: 300 }, Syllable { text: "tern".into(), start: 350, end: 900 }];
        let mut last = 0.0;
        for t in 0..1000 {
            let p = w.progress(t as f64);
            assert!(p >= last, "at {t}: {p} < {last}");
            last = p;
        }
    }

    #[test]
    fn stepping_moves_between_sung_lines() {
        let lyrics = Lyrics {
            sync: SyncKind::Line,
            lines: vec![
                line(1000, 3000, LineKind::Lead),
                line(1500, 3000, LineKind::Background),
                line(3000, 9000, LineKind::Interlude),
                line(9000, 12000, LineKind::Lead),
                line(12000, 15000, LineKind::Lead),
            ],
            provider: "test".into(),
            language: None,
            rtl: false,
            estimated_words: false,
            instrumental: false,
            colors: None,
        };
        // Forward: the next sung line, over echoes and interludes
        assert_eq!(lyrics.step_from(0.0, true), Some(0));
        assert_eq!(lyrics.step_from(1200.0, true), Some(3));
        assert_eq!(lyrics.step_from(5000.0, true), Some(3));
        assert_eq!(lyrics.step_from(9100.0, true), Some(4));
        assert_eq!(lyrics.step_from(13000.0, true), None);
        // Back: this line's start once it is well under way, else the one before
        assert_eq!(lyrics.step_from(500.0, false), None);
        assert_eq!(lyrics.step_from(1200.0, false), Some(0));
        assert_eq!(lyrics.step_from(9500.0, false), Some(0));
        assert_eq!(lyrics.step_from(11000.0, false), Some(3));
        assert_eq!(lyrics.step_from(12400.0, false), Some(3));
        // In an interlude, back is the line that led into it
        assert_eq!(lyrics.step_from(6000.0, false), Some(0));
        // Unsynced text has no lines to step between
        assert_eq!(Lyrics { sync: SyncKind::Unsynced, ..lyrics }.step_from(1200.0, true), None);
    }

    #[test]
    fn focus_skips_background_lines() {
        let lyrics = Lyrics {
            sync: SyncKind::Line,
            lines: vec![
                line(1000, 2000, LineKind::Lead),
                line(1500, 2000, LineKind::Background),
                line(2000, 6000, LineKind::Interlude),
                line(6000, 8000, LineKind::Lead),
            ],
            provider: "test".into(),
            language: None,
            rtl: false,
            estimated_words: false,
            instrumental: false,
            colors: None,
        };
        assert_eq!(lyrics.focus_at(0.), None);
        assert_eq!(lyrics.focus_at(1000.), Some(0));
        assert_eq!(lyrics.focus_at(1700.), Some(0));
        assert_eq!(lyrics.focus_at(2500.), Some(2));
        assert_eq!(lyrics.focus_at(99_000.), Some(3));
    }
}
