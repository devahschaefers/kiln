//! Lyrics for the fixture library (`MARKIFY_FIXTURE=1`): no network, no
//! account. The songs below were written for Markify and belong to it; they
//! are not the words of any released song. Their timing is generated, so a
//! fixture track of any length gets lines that fit it.
//!
//! Each kind of data the page has to handle has a song: word-timed with
//! background vocals, a word-timed duet, line-timed only (word times
//! estimated), plain text, and instrumental.

use crate::assemble::{assemble, Raw, RawLine};
use crate::derive;
use crate::model::*;
use crate::source::{LyricsSource, TrackQuery};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// Word and syllable times, background vocals, interludes
    Karaoke,
    /// Two voices, left and right, word-timed
    Duet,
    /// A start time per line and nothing more
    LineSynced,
    /// Text without times
    Unsynced,
    Instrumental,
    /// No lyrics found
    Missing,
}

impl Variant {
    pub fn parse(name: &str) -> Option<Variant> {
        Some(match name.trim().to_lowercase().as_str() {
            "karaoke" | "word" | "words" => Variant::Karaoke,
            "duet" => Variant::Duet,
            "line" | "lines" | "linesynced" => Variant::LineSynced,
            "unsynced" | "plain" | "static" => Variant::Unsynced,
            "instrumental" => Variant::Instrumental,
            "missing" | "none" => Variant::Missing,
            _ => return None,
        })
    }

    /// Which song a fixture track gets: mostly the rich ones
    pub fn for_uri(uri: &str) -> Variant {
        match hash(uri) % 10 {
            0..=3 => Variant::Karaoke,
            4..=5 => Variant::Duet,
            6..=7 => Variant::LineSynced,
            8 => Variant::Unsynced,
            _ => Variant::Instrumental,
        }
    }
}

fn hash(s: &str) -> u64 {
    // FNV-1a
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    /// Uniform in `lo..hi`
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (self.next() >> 11) as f64 / (1u64 << 53) as f64 * (hi - lo)
    }
}

/// A song as written: sections of lines. Marks at the start of a line:
/// `>` second voice (right side), `=` hold the last word long. A trailing
/// `(…)` is a background vocal. A section named with a trailing `~` is
/// followed by an instrumental break.
struct Song {
    sections: &'static [(&'static str, &'static [&'static str])],
}

const NIGHT_BUS: Song = Song {
    sections: &[
        (
            "verse",
            &[
                "Porch light humming on an empty street",
                "I count the windows going dark in threes",
                "Your coat is still asleep across my chair",
                "= I leave it there, I leave it there",
            ],
        ),
        ("lift", &["And every clock inside this house", "Is running slow to keep you around"]),
        (
            "chorus~",
            &[
                "So take the long way home tonight (the long way home)",
                "Let every signal fall to green",
                "I'll keep the kettle and the hallway bright (keep it bright)",
                "For anything you haven't seen",
                "Oh, take the long way home (take the long way)",
                "= Take the long way home",
            ],
        ),
        (
            "verse",
            &[
                "Station names like beads along a string",
                "The driver hums a song he half remembers",
                "Rain is writing letters on the glass",
                "= I read them back, I read them back",
            ],
        ),
        ("lift", &["And every mile between us now", "Is folding small enough to hold"]),
        (
            "chorus",
            &[
                "So take the long way home tonight (the long way home)",
                "Let every signal fall to green",
                "I'll keep the kettle and the hallway bright (keep it bright)",
                "For anything you haven't seen",
            ],
        ),
        (
            "bridge~",
            &[
                "Hold on, hold on, the morning is a rumor (hold on)",
                "Hold on, hold on, we'll hear it when it's true",
                "= Stay",
            ],
        ),
    ],
};

const TWO_KITCHENS: Song = Song {
    sections: &[
        (
            "verse",
            &[
                "Did you water the fig tree by the door?",
                "> I did, and it's taller than before",
                "Did you keep the letters that I sent?",
                "> Every one, I know them end to end",
            ],
        ),
        (
            "verse",
            &[
                "And the radio, does it still drift at night?",
                "> It finds your station when the weather's right (when the weather's right)",
                "Is the kettle still the one that sings?",
                "> = It sings for two, it sings for two",
            ],
        ),
        (
            "chorus~",
            &[
                "Two kitchens, one long table in between",
                "> I set a place",
                "I set a place",
                "> Two windows, and the same slow evening",
                "= Come home (come home)",
            ],
        ),
        (
            "verse",
            &[
                "> Do you still leave the hallway lamp awake?",
                "Every night, for old time's sake",
                "> Do you hum the part I never learned?",
                "I hum it wrong and wait my turn",
            ],
        ),
        (
            "chorus",
            &[
                "Two kitchens, one long table in between",
                "> I set a place",
                "I set a place",
                "> Two windows, and the same slow evening",
                "= Come home (come home)",
            ],
        ),
    ],
};

const PAPER_BOATS: Song = Song {
    sections: &[
        (
            "verse",
            &[
                "Paper boats along the gutter, racing for the drain",
                "You were laughing in your brother's yellow coat",
                "Every puddle was an ocean with a name",
                "Every sidewalk was a coast",
            ],
        ),
        (
            "chorus~",
            &[
                "We grew up and learned the weather (learned it well)",
                "Learned to fold our maps away",
                "But I still launch one every April",
                "Just to watch it sail",
            ],
        ),
        (
            "verse",
            &[
                "Now the gutter is a river on a screen",
                "And the coat is in a box beneath the stairs",
                "Still the rain comes in on Sundays, soft and green",
                "And I wonder if you're there",
            ],
        ),
        (
            "chorus",
            &[
                "We grew up and learned the weather (learned it well)",
                "Learned to fold our maps away",
                "But I still launch one every April",
                "Just to watch it sail",
            ],
        ),
    ],
};

const PLAIN: &[&str] = &[
    "Low sun on the allotment wall",
    "Tomatoes leaning on their string",
    "A neighbor's ladder, a borrowed trowel",
    "The quiet work of everything",
    "",
    "We never said what we were growing",
    "We only said it needed time",
    "Now look at all this green, still going",
    "Yours and mine, yours and mine",
    "",
    "Low sun on the allotment wall",
    "Somebody whistles down the lane",
    "I think I know that tune, that's all",
    "I think I'll hear it once again",
];

/// A written word cut into rough syllables ("remember" → re·mem·ber)
fn chunks(word: &str) -> Vec<String> {
    let chars: Vec<char> = word.chars().collect();
    let vowel = |c: char| "aeiouyAEIOUY".contains(c);
    // Starts of vowel groups
    let mut groups = Vec::new();
    let mut prev = false;
    for (i, &c) in chars.iter().enumerate() {
        let v = vowel(c);
        if v && !prev {
            groups.push(i);
        }
        prev = v;
    }
    if groups.len() < 2 || derive::syllables(word) < 2 {
        return vec![word.to_string()];
    }
    let mut cuts = Vec::new();
    for &g in &groups[1..] {
        // Cut before the consonant that leads into the group
        let cut = if g >= 2 && !vowel(chars[g - 1]) && chars[g - 1].is_alphabetic() { g - 1 } else { g };
        if cut > cuts.last().copied().unwrap_or(0) && cut < chars.len() {
            cuts.push(cut);
        }
    }
    // A cut that would leave a silent tail ("home" → ho·me) is dropped
    cuts.truncate((derive::syllables(word) as usize).saturating_sub(1));
    let mut out = Vec::new();
    let mut from = 0;
    for cut in cuts {
        out.push(chars[from..cut].iter().collect());
        from = cut;
    }
    out.push(chars[from..].iter().collect());
    out
}

/// Words sung from `start` at `unit` ms per syllable unit; returns them and
/// when the last one ends
fn sing(text: &str, start: f64, unit: f64, hold: f64, rng: &mut Rng) -> (Vec<Word>, f64) {
    let toks = derive::tokens(text);
    let n = toks.len();
    let mut t = start;
    let mut words = Vec::with_capacity(n);
    for (i, tok) in toks.into_iter().enumerate() {
        let syl = derive::syllables(&tok.text) as f64;
        let mut dur = (syl + 0.4) * unit * rng.range(0.85, 1.15);
        if i + 1 == n {
            dur = dur * 1.3 + hold;
        }
        let (s, e) = (t, t + dur);
        let mut word = Word { text: tok.text.clone(), start: s.round() as u32, end: e.round() as u32, syllables: Vec::new(), space_before: tok.space_before };
        let parts = chunks(&tok.text);
        if parts.len() > 1 {
            let total: usize = parts.iter().map(|p| p.chars().count()).sum();
            let mut at = s;
            let count = parts.len();
            for (pi, part) in parts.into_iter().enumerate() {
                let share = part.chars().count() as f64 / total as f64;
                let pe = if pi + 1 == count { e } else { at + dur * share };
                word.syllables.push(Syllable { text: part, start: at.round() as u32, end: pe.round() as u32 });
                at = pe;
            }
        }
        words.push(word);
        t = e;
        if i + 1 < n && tok.text.ends_with([',', ';', ':', '?', '!']) {
            t += unit * rng.range(0.6, 1.1);
        }
    }
    (words, t)
}

fn timed(song: &Song, seed: u64, duration_ms: u32, word_level: bool) -> Raw {
    let mut rng = Rng(seed ^ 0x6c79_7269_6373);
    let duration = duration_ms as f64;
    let unit_base = rng.range(215.0, 265.0);
    let mut raw = Raw::new(if word_level { SyncKind::Word } else { SyncKind::Line }, "Fixture");
    raw.language = Some("en".into());
    let mut t = rng.range(6500.0, 9500.0);
    'song: loop {
        for (name, lines) in song.sections {
            for line in *lines {
                if t > duration - 9000.0 {
                    break 'song;
                }
                let mut text = line.trim();
                let mut side = Side::Left;
                let mut hold = 0.0;
                loop {
                    if let Some(rest) = text.strip_prefix('>') {
                        side = Side::Right;
                        text = rest.trim_start();
                    } else if let Some(rest) = text.strip_prefix('=') {
                        hold = rng.range(1300.0, 2100.0);
                        text = rest.trim_start();
                    } else {
                        break;
                    }
                }
                let (lead, echo) = crate::assemble::split_background(text);
                let unit = unit_base * rng.range(0.92, 1.08);
                let (words, lead_end) = sing(&lead, t, unit, hold, &mut rng);
                let mut next = lead_end + rng.range(320.0, 760.0);
                if word_level {
                    raw.lines.push(RawLine {
                        start: Some(t.round() as u32),
                        end: Some(lead_end.round() as u32),
                        text: lead.clone(),
                        words,
                        side,
                        background: false,
                    });
                    if let Some(echo) = echo {
                        // The echo answers over the lead's last word
                        let echo_start = lead_end - (lead_end - t) * 0.22;
                        let (echo_words, echo_end) = sing(&echo, echo_start, unit * 0.95, 250.0, &mut rng);
                        raw.lines.push(RawLine {
                            start: Some(echo_start.round() as u32),
                            end: Some(echo_end.round() as u32),
                            text: echo,
                            words: echo_words,
                            side,
                            background: true,
                        });
                        next = next.max(echo_end + 150.0);
                    }
                } else {
                    // What a line-synced source gives: the start and the text
                    if echo.is_some() {
                        next += unit * 4.0;
                    }
                    raw.lines.push(RawLine { start: Some(t.round() as u32), text: text.to_string(), side: Side::Left, ..Default::default() });
                }
                t = next;
            }
            if name.ends_with('~') {
                if !word_level {
                    // Some line-synced sources mark the break, some don't
                    raw.lines.push(RawLine { start: Some((t + 600.0).round() as u32), text: "♪".into(), ..Default::default() });
                }
                t += rng.range(8000.0, 11_000.0);
            } else {
                t += rng.range(900.0, 1600.0);
            }
        }
    }
    raw
}

/// The fixture lyrics of one kind, fitted to a track of `duration_ms`
pub fn lyrics(variant: Variant, seed: u64, duration_ms: u32) -> Option<Lyrics> {
    let duration = Some(duration_ms).filter(|d| *d > 0);
    let fit = duration_ms.max(60_000);
    match variant {
        Variant::Karaoke => Some(assemble(timed(&NIGHT_BUS, seed, fit, true), duration)),
        Variant::Duet => Some(assemble(timed(&TWO_KITCHENS, seed, fit, true), duration)),
        Variant::LineSynced => Some(assemble(timed(&PAPER_BOATS, seed, fit, false), duration)),
        Variant::Unsynced => {
            let mut raw = Raw::new(SyncKind::Unsynced, "Fixture");
            raw.lines = PLAIN.iter().map(|l| RawLine { text: l.to_string(), ..Default::default() }).collect();
            Some(assemble(raw, duration))
        }
        Variant::Instrumental => {
            let mut raw = Raw::new(SyncKind::Unsynced, "Fixture");
            raw.instrumental = true;
            Some(assemble(raw, duration))
        }
        Variant::Missing => None,
    }
}

/// The fixture library's lyrics source
#[derive(Clone, Copy, Debug, Default)]
pub struct FixtureLyrics {
    /// Give every track this kind (for screenshots); otherwise by the track
    pub force: Option<Variant>,
}

impl LyricsSource for FixtureLyrics {
    fn name(&self) -> &str {
        "Fixture"
    }

    fn fetch(&self, query: &TrackQuery) -> anyhow::Result<Option<Lyrics>> {
        let variant = self.force.unwrap_or_else(|| Variant::for_uri(&query.uri));
        Ok(lyrics(variant, hash(&query.uri), query.duration_ms))
    }

    fn at_hand(&self, query: &TrackQuery) -> Option<Option<Lyrics>> {
        self.fetch(query).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_order(l: &Lyrics) {
        for pair in l.lines.windows(2) {
            assert!(pair[0].start <= pair[1].start, "{:?} then {:?}", pair[0], pair[1]);
        }
        for line in &l.lines {
            assert!(line.end > line.start, "{line:?}");
            for w in &line.words {
                assert!(w.end > w.start && w.start >= line.start && w.end <= line.end + 1, "{w:?} in {}..{}", line.start, line.end);
                for pair in w.syllables.windows(2) {
                    assert!(pair[0].end <= pair[1].start);
                }
                if !w.syllables.is_empty() {
                    assert_eq!(w.syllables.iter().map(|s| s.text.as_str()).collect::<String>(), w.text);
                }
            }
            for pair in line.words.windows(2) {
                assert!(pair[0].end <= pair[1].start, "{pair:?}");
            }
        }
    }

    #[test]
    fn karaoke_has_everything_the_page_draws() {
        let l = lyrics(Variant::Karaoke, 7, 215_000).unwrap();
        check_order(&l);
        assert_eq!(l.sync, SyncKind::Word);
        assert!(!l.estimated_words);
        assert!(l.lines.iter().any(|l| l.is_background()));
        assert!(l.lines.iter().filter(|l| l.is_interlude()).count() >= 2, "intro and a break");
        assert!(l.lines.iter().any(|l| l.words.iter().any(|w| w.syllables.len() > 1)));
        // A held word, long enough to get the emphasis treatment
        assert!(l.lines.iter().any(|l| l.words.last().is_some_and(|w| w.duration() >= 1000)));
        // Fits the track
        assert!(l.lines.last().unwrap().end <= 215_000);
        assert!(l.lines.last().unwrap().start > 150_000);
    }

    #[test]
    fn duet_uses_both_sides() {
        let l = lyrics(Variant::Duet, 3, 180_000).unwrap();
        check_order(&l);
        assert!(l.has_duet());
        assert!(l.lines.iter().any(|l| l.side == Side::Left && l.kind == LineKind::Lead));
        assert!(l.lines.iter().any(|l| l.side == Side::Right && l.is_background()));
    }

    #[test]
    fn line_synced_gets_estimated_words() {
        let l = lyrics(Variant::LineSynced, 11, 200_000).unwrap();
        check_order(&l);
        assert_eq!(l.sync, SyncKind::Line);
        assert!(l.estimated_words);
        assert!(l.lines.iter().any(|l| l.is_interlude() && l.start > 20_000));
        assert!(l.lines.iter().any(|l| l.is_background()));
        assert!(l.lines.iter().filter(|l| !l.is_interlude()).all(|l| !l.words.is_empty()));
    }

    #[test]
    fn the_other_kinds() {
        let plain = lyrics(Variant::Unsynced, 1, 100_000).unwrap();
        assert_eq!(plain.sync, SyncKind::Unsynced);
        assert_eq!(plain.lines.iter().filter(|l| !l.is_interlude()).count(), 12);
        assert_eq!(plain.lines.iter().filter(|l| l.is_interlude()).count(), 2, "the two stanza breaks");
        assert!(lyrics(Variant::Instrumental, 1, 100_000).unwrap().instrumental);
        assert!(lyrics(Variant::Missing, 1, 100_000).is_none());
    }

    #[test]
    fn deterministic_and_fits_short_tracks() {
        assert_eq!(lyrics(Variant::Karaoke, 5, 90_000), lyrics(Variant::Karaoke, 5, 90_000));
        assert_ne!(lyrics(Variant::Karaoke, 5, 90_000), lyrics(Variant::Karaoke, 6, 90_000));
        let short = lyrics(Variant::Karaoke, 5, 45_000).unwrap();
        assert!(!short.lines.is_empty());
    }

    #[test]
    fn syllable_chunks() {
        assert_eq!(chunks("remember"), ["re", "mem", "ber"]);
        assert_eq!(chunks("window"), ["win", "dow"]);
        assert_eq!(chunks("home"), ["home"]);
        assert_eq!(chunks("street"), ["street"]);
        assert_eq!(chunks("kettle").concat(), "kettle");
        for w in ["humming", "tonight", "anything", "hallway", "station", "it's", "rumor,"] {
            assert_eq!(chunks(w).concat(), w);
        }
    }

    #[test]
    fn every_fixture_track_gets_a_kind() {
        let mut seen = std::collections::HashSet::new();
        for i in 0..200 {
            seen.insert(format!("{:?}", Variant::for_uri(&format!("spotify:track:fixture{i}"))));
        }
        assert_eq!(seen.len(), 5);
        assert_eq!(Variant::parse("Duet"), Some(Variant::Duet));
        assert_eq!(Variant::parse("nope"), None);
    }
}
