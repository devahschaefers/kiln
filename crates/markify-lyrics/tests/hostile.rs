//! Lyrics records are crowd-sourced, so every parser has to take anything:
//! stamps days long, negative or missing numbers, text cut off mid-tag.
//! These tests throw generated and mangled input at each parser and at
//! `assemble`, and at the questions the page asks of the result. Nothing may
//! panic (debug builds panic on integer overflow), and no time may come out
//! absurd.

use markify_lyrics::assemble::{assemble, Raw};
use markify_lyrics::{lrc, lyricsfile, spotify, Lyrics, MAX_MS};

/// A small deterministic generator, so a failure can be replayed by seed
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
    fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
}

/// Numbers a careless or hostile record might hold
const NUMBERS: &[&str] = &[
    "0", "1", "7", "12", "59", "60", "99", "100", "999", "1000", "3599", "14030", "200000", "71582", "86400000", "86400001", "4294967", "4294967295",
    "4294967296", "18446744073709551615", "99999999999999999999999999", "1e30", "-1", "-0", "-4294967296", "0.5", "47.00", "47.999", ".5", "5.", "",
    "abc", "0x10", "1e400", "NaN", "inf", "-inf",
];
const WORDS: &[&str] = &["Hello", "there", "kettle", "(echo)", "(oh", "oh)", "♪", "light,", "さくら", "a", "", " ", "it's", "\"quoted\"", "(instrumental)", "é", "\u{202e}"];

fn durations(rng: &mut Rng) -> Option<u32> {
    [None, Some(0), Some(1), Some(30_000), Some(200_000), Some(MAX_MS), Some(u32::MAX)][rng.below(7)]
}

fn lrc_stamp(rng: &mut Rng) -> String {
    let (a, b, c) = (rng.pick(NUMBERS), rng.pick(NUMBERS), rng.pick(NUMBERS));
    match rng.below(6) {
        0 => format!("{a}:{b}"),
        1 => format!("{a}:{b}.{c}"),
        2 => format!("{a}:{b}:{c}"),
        3 => format!("offset:{}{a}", rng.pick(&["", "+", "-"])),
        4 => format!("{}:{a}", rng.pick(&["bg", "ar", "length", "v1", ""])),
        _ => a.to_string(),
    }
}

fn lrc_doc(rng: &mut Rng) -> String {
    let mut doc = String::new();
    for _ in 0..rng.below(12) {
        for _ in 0..rng.below(4) {
            doc.push('[');
            doc.push_str(&lrc_stamp(rng));
            if !rng.chance(12) {
                doc.push(']');
            }
        }
        doc.push_str(rng.pick(&["", "", "v1: ", "v2:", "F: ", "[bg: ", " "]));
        for _ in 0..rng.below(7) {
            if rng.chance(3) {
                doc.push('<');
                doc.push_str(&lrc_stamp(rng));
                if !rng.chance(12) {
                    doc.push('>');
                }
            }
            doc.push_str(rng.pick(WORDS));
            doc.push_str(rng.pick(&[" ", " ", "", "]"]));
        }
        doc.push_str(rng.pick(&["\n", "\n", "\r\n", "\n\n", ""]));
    }
    doc
}

fn yaml_number(rng: &mut Rng) -> String {
    match rng.below(8) {
        0 => format!("'{}'", rng.pick(NUMBERS)),
        1 => rng.pick(&[".inf", "-.inf", ".nan", "~", "null", "true", "[]", "{}"]).to_string(),
        _ => {
            let n = rng.pick(NUMBERS);
            if n.is_empty() { "0".to_string() } else { n.to_string() }
        }
    }
}

fn yaml_text(rng: &mut Rng) -> String {
    let mut s = String::new();
    for _ in 0..rng.below(5) {
        s.push_str(rng.pick(WORDS));
        s.push(' ');
    }
    format!("'{}'", s.replace('\'', "''"))
}

fn lyricsfile_doc(rng: &mut Rng) -> String {
    let mut doc = String::from("version: '1.0'\nmetadata:\n  instrumental: false\nlines:\n");
    for _ in 0..rng.below(10) {
        doc.push_str(&format!("- text: {}\n", yaml_text(rng)));
        if !rng.chance(5) {
            doc.push_str(&format!("  start_ms: {}\n", yaml_number(rng)));
        }
        if rng.chance(2) {
            doc.push_str(&format!("  end_ms: {}\n", yaml_number(rng)));
        }
        if rng.chance(2) {
            doc.push_str("  words:\n");
            for _ in 0..rng.below(6) {
                doc.push_str(&format!("  - text: {}\n", yaml_text(rng)));
                if !rng.chance(6) {
                    doc.push_str(&format!("    start_ms: {}\n", yaml_number(rng)));
                }
                if rng.chance(2) {
                    doc.push_str(&format!("    end_ms: {}\n", yaml_number(rng)));
                }
            }
        }
    }
    doc
}

fn json_number(rng: &mut Rng) -> String {
    let n = rng.pick(NUMBERS);
    match rng.below(4) {
        0 if n.parse::<f64>().is_ok_and(f64::is_finite) && !n.starts_with('.') && !n.ends_with('.') && !n.starts_with("-0") && n != "inf" => n.to_string(),
        1 => rng.pick(&["null", "true", "[]", "{}"]).to_string(),
        _ => format!("\"{n}\""),
    }
}

fn json_text(rng: &mut Rng) -> String {
    let mut s = String::new();
    for _ in 0..rng.below(5) {
        s.push_str(rng.pick(WORDS));
        s.push(' ');
    }
    serde_json::to_string(&s).unwrap()
}

fn spotify_doc(rng: &mut Rng) -> String {
    let mut lines = Vec::new();
    for _ in 0..rng.below(10) {
        let mut syllables = Vec::new();
        if rng.chance(2) {
            for _ in 0..rng.below(6) {
                syllables.push(format!(
                    "{{\"startTimeMs\":{},\"endTimeMs\":{},\"numChars\":{},\"text\":{}}}",
                    json_number(rng),
                    json_number(rng),
                    json_number(rng),
                    if rng.chance(2) { json_text(rng) } else { "null".into() }
                ));
            }
        }
        lines.push(format!(
            "{{\"startTimeMs\":{},\"endTimeMs\":{},\"words\":{},\"syllables\":[{}]}}",
            json_number(rng),
            json_number(rng),
            json_text(rng),
            syllables.join(",")
        ));
    }
    format!(
        "{{\"lyrics\":{{\"syncType\":\"{}\",\"lines\":[{}],\"provider\":\"x\"}},\"colors\":{{\"background\":{},\"text\":-1,\"highlightText\":0}}}}",
        rng.pick(&["LINE_SYNCED", "SYLLABLE_SYNCED", "UNSYNCED", "nonsense"]),
        lines.join(","),
        json_number(rng)
    )
}

/// Damage a document: drop, double or swap characters
fn mangle(rng: &mut Rng, doc: &str) -> String {
    let mut chars: Vec<char> = doc.chars().collect();
    for _ in 0..rng.below(6) {
        if chars.is_empty() {
            break;
        }
        let at = rng.below(chars.len());
        match rng.below(4) {
            0 => {
                chars.remove(at);
            }
            1 => chars.insert(at, chars[at]),
            2 => chars[at] = ['[', ']', '<', '>', ':', '-', '9', '\n', '"', '\'', '{', '('][rng.below(12)],
            _ => chars.truncate(at),
        }
    }
    chars.into_iter().collect()
}

/// Assemble, then ask everything the page asks; check the times are sane
fn exercise(raw: Raw, duration: Option<u32>, what: &str) {
    let lyrics: Lyrics = assemble(raw, duration);
    // A line with no end of its own gets a few seconds past its start
    let latest = MAX_MS + 60_000;
    for (i, line) in lyrics.lines.iter().enumerate() {
        assert!(line.start <= latest && line.end <= latest, "{what}: line {i} at {}..{}", line.start, line.end);
        if let Some(d) = duration.filter(|d| *d > 0 && lyrics.is_synced()) {
            assert!(line.start <= d.saturating_add(10_000), "{what}: line {i} starts at {} in a {d} ms track", line.start);
        }
        assert!(line.sung_end() <= latest, "{what}: line {i} sung to {}", line.sung_end());
        for t in [0.0, line.start as f64, line.start as f64 + 1.0, line.end as f64, f64::MAX, -1.0, f64::NAN] {
            let p = line.progress(t);
            assert!(p.is_nan() || (0.0..=1.0).contains(&p), "{what}: line progress {p}");
            line.active_at(t);
            for w in &line.words {
                assert!(w.start <= latest && w.end <= latest, "{what}: word at {}..{}", w.start, w.end);
                let p = w.progress(t);
                assert!(p.is_nan() || (0.0..=1.0).contains(&p), "{what}: word progress {p}");
                w.duration();
            }
        }
        lyrics.seek_target(i);
    }
    for t in [-5.0, 0.0, 1.0, 30_000.0, MAX_MS as f64, u32::MAX as f64, 1e18] {
        if let Some(i) = lyrics.focus_at(t) {
            assert!(i < lyrics.lines.len());
        }
    }
    lyrics.has_duet();
    // The cache stores lyrics as JSON; whatever came out has to go back in
    let json = serde_json::to_string(&lyrics).expect("serializes");
    let back: Lyrics = serde_json::from_str(&json).expect("deserializes");
    assert_eq!(back, lyrics);
}

#[test]
fn the_overflowing_stamp_from_the_field() {
    // 71582 minutes is past u32 milliseconds; this line panicked debug builds
    for duration in [None, Some(0), Some(200_000), Some(u32::MAX)] {
        let raw = lrc::parse("[71582:47.00]Hello there\n", "test");
        exercise(raw, duration, "71582 minutes");
        let raw = lrc::parse("[00:10.00]Before\n[71582:47.00]<71582:48.00>Hello <99999:00.00>there\n[00:20.00]After\n", "test");
        exercise(raw, duration, "71582 minutes, among others");
    }
    // With the length known, the stray line is gone and the rest is intact
    let raw = lrc::parse("[00:10.00]Before\n[71582:47.00]Hello there\n[00:20.00]After\n", "test");
    let lyrics = assemble(raw, Some(200_000));
    let texts: Vec<&str> = lyrics.lines.iter().filter(|l| !l.is_interlude()).map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["Before", "After"]);
    assert!(lyrics.lines.iter().all(|l| l.end <= 210_000));
    // Without it, the line is kept, at a time that can be added to
    let lyrics = assemble(lrc::parse("[71582:47.00]Hello there\n", "test"), None);
    assert_eq!(lyrics.lines.last().map(|l| l.start), Some(MAX_MS));
}

#[test]
fn hostile_offsets_and_ends() {
    for doc in [
        "[offset:-99999999999999]\n[00:01.00]One\n[00:02.00]Two\n",
        "[offset:+9223372036854775807]\n[00:01.00]One\n",
        "[offset:-9223372036854775808]\n[00:01.00]One\n[99:99.99]Two\n",
        "[00:01.00]<00:01.00>One <4294967295:00.00>two <00:02.00>three\n",
        "[00:01.00]<00:01.00>One <00:01.50>two<71582:47.00>\n",
    ] {
        for duration in [None, Some(5_000), Some(u32::MAX)] {
            exercise(lrc::parse(doc, "test"), duration, doc);
        }
    }
    let doc = "lines:\n- text: 'One two'\n  start_ms: 4294967295\n  words:\n  - text: 'One '\n    start_ms: 4294967295\n  - text: two\n    start_ms: 1e30\n";
    for duration in [None, Some(5_000)] {
        exercise(lyricsfile::parse(doc, "test").expect("parses"), duration, doc);
    }
}

#[test]
fn generated_lrc_never_panics() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for round in 0..4000 {
        let doc = lrc_doc(&mut rng);
        let doc = if round % 3 == 0 { mangle(&mut rng, &doc) } else { doc };
        let duration = durations(&mut rng);
        exercise(lrc::parse(&doc, "fuzz"), duration, &format!("lrc round {round}: {doc:?}"));
        exercise(lrc::parse_plain(&doc, "fuzz"), duration, &format!("plain round {round}: {doc:?}"));
    }
}

#[test]
fn generated_lyricsfiles_never_panic() {
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    let mut parsed = 0;
    for round in 0..4000 {
        let doc = lyricsfile_doc(&mut rng);
        let doc = if round % 3 == 0 { mangle(&mut rng, &doc) } else { doc };
        let duration = durations(&mut rng);
        if let Ok(raw) = lyricsfile::parse(&doc, "fuzz") {
            parsed += 1;
            exercise(raw, duration, &format!("lyricsfile round {round}: {doc:?}"));
        }
    }
    assert!(parsed > 2000, "most generated documents are valid YAML ({parsed})");
}

#[test]
fn generated_spotify_replies_never_panic() {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let mut parsed = 0;
    for round in 0..4000 {
        let doc = spotify_doc(&mut rng);
        let doc = if round % 3 == 0 { mangle(&mut rng, &doc) } else { doc };
        let duration = durations(&mut rng);
        if let Ok(raw) = spotify::parse(doc.as_bytes()) {
            parsed += 1;
            exercise(raw, duration, &format!("spotify round {round}: {doc:?}"));
        }
    }
    assert!(parsed > 2000, "most generated replies are valid JSON ({parsed})");
}
