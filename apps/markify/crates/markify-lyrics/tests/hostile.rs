//! Lyrics records are crowd-sourced, so every parser has to take anything:
//! stamps days long, negative or missing numbers, text cut off mid-tag.
//! These tests throw generated and mangled input at each parser and at
//! `assemble`, and at the questions the page asks of the result. Nothing may
//! panic (debug builds panic on integer overflow), and no time may come out
//! absurd.

use markify_lyrics::assemble::{assemble, Raw};
use markify_lyrics::{limits, lrc, lyricsfile, spotify, Lyrics, MAX_MS};
use std::time::{Duration, Instant};

mod shapes;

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

/// The bound: whatever a source hands over is parsed and assembled within
/// this. 50 ms in a release build; a debug build, which is what `cargo test`
/// runs, gets ten times that. The work happens on a background thread, but
/// a thread pinned for a second is a thread lost, and what it made is then
/// laid out and painted.
const BOUND: Duration = Duration::from_millis(if cfg!(debug_assertions) { 500 } else { 50 });

/// Run `run` and hold it to [`BOUND`]. Tests share the machine with each
/// other, so a run that comes out over the bound gets two more chances: the
/// quickest of the three is the nearest to what the work costs.
fn timed<T>(what: &str, run: impl Fn() -> T) -> T {
    let mut quickest = Duration::MAX;
    for _ in 0..3 {
        let started = Instant::now();
        let out = run();
        quickest = quickest.min(started.elapsed());
        if quickest <= BOUND {
            return out;
        }
    }
    panic!("{what}: took {quickest:?}, over the bound of {BOUND:?}");
}

fn word_count(line: &markify_lyrics::Line) -> usize {
    if line.words.is_empty() {
        markify_lyrics::derive::token_count(&line.text)
    } else {
        line.words.len()
    }
}

/// Whatever the parser made of it, the song handed on is of a bounded size
fn bounded(lyrics: &Lyrics, what: &str) {
    // A line may be split in two (its echo), with a gap before it
    assert!(lyrics.lines.len() <= limits::LINES * 3 + 1, "{what}: {} lines", lyrics.lines.len());
    // A line timed only as a whole has no words of its own: its text's count
    let words: usize = lyrics.lines.iter().map(word_count).sum();
    assert!(words <= limits::WORDS, "{what}: {words} words");
    let text: usize = lyrics.lines.iter().map(|l| l.text.len()).sum();
    assert!(text <= limits::TEXT_BYTES + limits::WORDS * 8, "{what}: {} KB of text", text / 1024);
    for line in &lyrics.lines {
        assert!(line.text.chars().count() <= limits::LINE_CHARS, "{what}: a line of {} characters", line.text.chars().count());
        assert!(word_count(line) <= limits::WORDS_PER_LINE, "{what}: a line of {} words", word_count(line));
        for w in &line.words {
            assert!(w.syllables.len() <= limits::SYLLABLES_PER_WORD, "{what}: a word of {} syllables", w.syllables.len());
        }
    }
}

#[test]
fn the_worst_records_stay_within_the_time_bound() {
    for shape in shapes::worst() {
        let what = format!("{} ({}, {} KB)", shape.what, shape.doc.kind(), shape.doc.len() / 1024);
        assert!(shape.doc.len() <= shape.doc.limit() + 64 * 1024, "{what}: far over what a source reads");
        // Parsed and assembled, start to finish, the way a source does it
        if let Some(lyrics) = timed(&what, || shape.doc.read()) {
            bounded(&lyrics, &what);
            // What goes into the cache, and comes back out on every hit
            let json = timed(&what, || serde_json::to_vec(&lyrics).expect("serializes"));
            assert!(json.len() <= 2 * 1024 * 1024, "{what}: {} KB to cache", json.len() / 1024);
            let back: Lyrics = timed(&what, || serde_json::from_slice(&json).expect("deserializes"));
            assert_eq!(back.lines.len(), lyrics.lines.len());
        }
    }
}

#[test]
fn the_records_that_took_seconds_are_cut_to_a_song() {
    // 255 KB of one line of 300 words under 32 stamps: 4,000 lines and
    // 1.2 million words before a song had a budget, 365 ms in a release
    // build and 3.3 s in a debug one, then 68 MB in the cache
    let line = format!("{}{}\n", "[1:1]".repeat(limits::STAMPS_PER_LINE), "a ".repeat(limits::WORDS_PER_LINE));
    let doc = line.repeat((limits::DOC_BYTES - 1024) / line.len());
    assert!(doc.len() > 250 * 1024 && doc.len() <= limits::DOC_BYTES);
    let raw = timed("32 stamps × 300 words", || lrc::parse(&doc, "t"));
    // Never built at its full size: the parser stops where the song does
    assert_eq!(raw.lines.len(), limits::WORDS / limits::WORDS_PER_LINE);
    let lyrics = timed("32 stamps × 300 words", || assemble(raw.clone(), None));
    bounded(&lyrics, "32 stamps × 300 words");
    assert_eq!(lyrics.lines.iter().map(word_count).sum::<usize>(), limits::WORDS / limits::WORDS_PER_LINE * limits::WORDS_PER_LINE);

    // The same handed straight to `assemble`, as a parser without a budget
    // of its own would: 4,000 lines of 300 words
    let mut big = Raw::new(markify_lyrics::SyncKind::Line, "t");
    big.lines = (0..4_000).map(|i| markify_lyrics::assemble::RawLine { start: Some(i * 1000), text: "a ".repeat(300), ..Default::default() }).collect();
    let lyrics = timed("4,000 lines of 300 words", || assemble(big.clone(), None));
    bounded(&lyrics, "4,000 lines of 300 words");
}

#[test]
fn deeply_nested_lyricsfiles_are_refused_at_once() {
    // The YAML reader's time grows with the square of the depth: 40,000
    // levels took 2 s in a release build
    let nested = [
        ("brackets", "[".repeat(200_000)),
        ("brackets under lines", format!("lines: {}", "[".repeat(40_000))),
        ("braces", "{a: ".repeat(60_000)),
        ("brackets across lines", "[\n".repeat(100_000)),
        ("mixed", "[{".repeat(100_000)),
    ];
    for (what, doc) in &nested {
        let read = timed(what, || lyricsfile::parse(doc, "t"));
        assert!(read.is_err(), "{what}: read a document nested that deep");
    }
    // As deep as the limit, and closed again: read like any other
    let shallow = format!("lines: {}{}", "[".repeat(limits::NESTING), "]".repeat(limits::NESTING));
    assert!(timed("at the limit", || lyricsfile::parse(&shallow, "t")).is_ok());
    // A song's own brackets don't add up to depth
    let labels: String = (0..200).map(|i| format!("- text: '[Verse {i}] (oh) {{sic}}'\n  start_ms: {}\n", i * 1000)).collect();
    let raw = lyricsfile::parse(&format!("lines:\n{labels}"), "t").expect("a song with section labels");
    assert_eq!(raw.lines.len(), 200);
}

#[test]
fn other_costly_yaml_is_quick_too() {
    let mut laughs = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x]\n");
    for i in 1..30 {
        let p = i - 1;
        laughs.push_str(&format!("a{i}: &a{i} [*a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}]\n"));
    }
    laughs.push_str("lines: *a29\n");
    let docs = [
        ("dashes", "- ".repeat(100_000)),
        ("dashes on lines", "-\n".repeat(120_000)),
        ("an indent ladder", (0..700).map(|i| format!("{}a:\n", " ".repeat(i))).collect()),
        ("question marks", "? ".repeat(100_000)),
        ("keys on one line", "a: ".repeat(60_000)),
        ("quotes", format!("lines:\n- text: '{}'", "x' '".repeat(60_000))),
        ("escapes", format!("lines:\n- text: \"{}\"", "\\u00e9".repeat(40_000))),
        ("aliases of aliases", laughs),
    ];
    for (what, doc) in &docs {
        assert!(doc.len() <= limits::DOC_BYTES, "{what}: the test document is over the size limit");
        if let Ok(raw) = timed(what, || lyricsfile::parse(doc, "t")) {
            let lyrics = timed(what, || assemble(raw.clone(), Some(200_000)));
            bounded(&lyrics, what);
        }
    }
}

#[test]
fn an_oversized_lyricsfile_is_refused_and_a_long_song_is_not() {
    let song = |lines: usize| {
        let mut doc = String::from("version: '1.0'\nlines:\n");
        for l in 0..lines {
            doc.push_str(&format!("- text: one two three four five six seven eight nine ten eleven twelve\n  start_ms: {}\n  words:\n", l * 3000));
            for w in 0..12 {
                doc.push_str(&format!("  - text: 'word{w} '\n    start_ms: {}\n", l * 3000 + w * 200));
            }
        }
        doc
    };
    // 400 lines of twelve timed words: several times a real long song
    let long = song(400);
    assert!(long.len() > 200_000 && long.len() <= limits::DOC_BYTES);
    let raw = timed("a long song", || lyricsfile::parse(&long, "t")).expect("a long song reads");
    assert_eq!(raw.lines.len(), 400);
    assert!(raw.lines.iter().all(|l| l.words.len() == 12));
    exercise(raw, Some(1_300_000), "a long song");

    let huge = song(600);
    assert!(huge.len() > limits::DOC_BYTES);
    assert!(timed("an oversized file", || lyricsfile::parse(&huge, "t")).is_err());
}

#[test]
fn a_line_of_twenty_thousand_words_costs_nothing() {
    // 2.2 s in a debug build before: each word's end was searched for from
    // the front of the line
    let words: String = (0..20_000).map(|i| format!("<00:{:02}.{:02}>w{i} ", i / 100 % 60, i % 100)).collect();
    let doc = format!("[00:01.00]{words}");
    let raw = timed("20,000 words", || lrc::parse(&doc, "t"));
    assert_eq!(raw.lines.len(), 1);
    assert_eq!(raw.lines[0].words.len(), limits::WORDS_PER_LINE);
    let lyrics = timed("20,000 words", || assemble(raw.clone(), Some(200_000)));
    bounded(&lyrics, "20,000 words");

    // In a lyricsfile too
    let mut file = String::from("lines:\n- text: x\n  start_ms: 1000\n  words:\n");
    for i in 0..5_000 {
        file.push_str(&format!("  - text: 'w '\n    start_ms: {}\n", 1000 + i));
    }
    let raw = timed("5,000 words", || lyricsfile::parse(&file, "t")).expect("reads");
    assert!(raw.lines[0].words.len() <= limits::WORDS_PER_LINE);
    bounded(&timed("5,000 words", || assemble(raw.clone(), Some(200_000))), "5,000 words");
}

#[test]
fn a_word_ends_at_the_next_later_stamp() {
    // What the search for each word's end has to keep saying, now that it
    // runs once from the right
    let raw = lrc::parse("[00:10.00]<00:10.00>one <00:11.00>two <00:11.00>three <00:09.00>four <00:13.00>five<00:14.00>", "t");
    let ends: Vec<(u32, u32)> = raw.lines[0].words.iter().map(|w| (w.start, w.end)).collect();
    assert_eq!(ends, [(10_000, 11_000), (11_000, 13_000), (11_000, 13_000), (9_000, 13_000), (13_000, 14_000)]);
}

#[test]
fn stray_brackets_and_stacked_stamps_stay_small() {
    let docs = [
        // Every `<` used to search for its `>` to the end of the line
        ("angle brackets", format!("[00:01.00]{}>", "<".repeat(200_000))),
        ("unclosed stamps", format!("[00:01.00]{}", "<00:01.00".repeat(28_000))),
        ("square brackets", "[".repeat(250_000)),
        // One body, stamped thousands of times, used to be copied for each stamp
        ("stamps on a long line", format!("{}{}", "[00:01.00]".repeat(1_000), "word ".repeat(48_000))),
        ("stamps and word stamps", (0..16).map(|_| format!("{}{}\n", "[00:01.00]".repeat(800), (0..700).map(|i| format!("<00:{:02}.00>w ", i % 60)).collect::<String>())).collect()),
        ("short lines", (0..60_000).map(|i| format!("[{}:00]x\n", i % 99)).collect()),
        ("one long plain line", "word ".repeat(50_000)),
        ("long lines", (0..4_000).map(|i| format!("[{:02}:{:02}.00]{}\n", i / 60 % 99, i % 60, "ab ".repeat(400))).collect()),
        ("syllables", format!("[00:01.00]{}", (0..5_000).map(|i| format!("<00:{:02}.00>a", i % 60)).collect::<String>())),
    ];
    for (what, doc) in &docs {
        let raw = timed(what, || lrc::parse(doc, "t"));
        assert!(raw.lines.len() <= limits::LINES, "{what}: {} lines", raw.lines.len());
        let held: usize = raw.lines.iter().map(|l| l.text.len() + l.words.iter().map(|w| w.text.len()).sum::<usize>()).sum();
        assert!(held <= 4 * doc.len().max(1024), "{what}: {} KB held for a {} KB document", held / 1024, doc.len() / 1024);
        let lyrics = timed(what, || assemble(raw.clone(), Some(200_000)));
        bounded(&lyrics, what);
        let plain = timed(what, || assemble(lrc::parse_plain(doc, "t"), None));
        bounded(&plain, what);
    }
}
