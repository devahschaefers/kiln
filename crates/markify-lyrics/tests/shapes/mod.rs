//! Records built to cost as much as their size allows: every one is as
//! large as a source may hand over, and shaped so that a little text turns
//! into a lot of work. `tests/hostile.rs` holds each to the time bound, and
//! `examples/hostile_timing.rs` prints what each costs.

#![allow(dead_code)]

use markify_lyrics::assemble::assemble;
use markify_lyrics::source::{Http, Lrclib, Response, MAX_BODY};
use markify_lyrics::{limits, lrc, lyricsfile, spotify, Lyrics, LyricsSource, TrackQuery};

pub enum Doc {
    Lrc(String),
    Plain(String),
    Lyricsfile(String),
    Spotify(String),
    /// LRCLIB's whole reply to a lookup, read the way the source reads it:
    /// the JSON, then the lyricsfile, the synced text or the plain text
    LrclibRecord(String),
    /// Its reply to a search, after a lookup that found nothing
    LrclibSearch(String),
}

/// Answers a lookup and a search with what it was given
struct Canned<'a> {
    record: Option<&'a str>,
    search: Option<&'a str>,
}

impl Http for Canned<'_> {
    fn get(&self, url: &str, _: &[(&str, &str)]) -> anyhow::Result<Response> {
        let body = if url.contains("/api/get") { self.record } else { self.search };
        Ok(Response { status: if body.is_some() { 200 } else { 404 }, body: body.unwrap_or("{}").as_bytes().to_vec(), retry_after: None })
    }
}

fn lrclib(record: Option<&str>, search: Option<&str>) -> Option<Lyrics> {
    let query = TrackQuery { uri: "spotify:track:shape".into(), title: "t".into(), artist: "a".into(), album: String::new(), duration_ms: 181_000 };
    Lrclib::new(Canned { record, search }, "t").fetch(&query).ok().flatten()
}

impl Doc {
    pub fn len(&self) -> usize {
        match self {
            Doc::Lrc(d) | Doc::Plain(d) | Doc::Lyricsfile(d) | Doc::Spotify(d) | Doc::LrclibRecord(d) | Doc::LrclibSearch(d) => d.len(),
        }
    }

    /// The most a source hands a parser of this kind
    pub fn limit(&self) -> usize {
        match self {
            Doc::LrclibRecord(_) | Doc::LrclibSearch(_) => MAX_BODY as usize,
            _ => limits::DOC_BYTES,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Doc::Lrc(_) => "LRC",
            Doc::Plain(_) => "plain",
            Doc::Lyricsfile(_) => "lyricsfile",
            Doc::Spotify(_) => "Spotify JSON",
            Doc::LrclibRecord(_) => "LRCLIB record",
            Doc::LrclibSearch(_) => "LRCLIB search",
        }
    }

    /// Parse and assemble, the way a source does. `None` when the parser
    /// refuses the document.
    pub fn read(&self) -> Option<Lyrics> {
        let raw = match self {
            Doc::LrclibRecord(d) => return lrclib(Some(d), None),
            Doc::LrclibSearch(d) => return lrclib(None, Some(d)),
            Doc::Lrc(d) => lrc::parse(d, "t"),
            Doc::Plain(d) => lrc::parse_plain(d, "t"),
            Doc::Lyricsfile(d) => lyricsfile::parse(d, "t").ok()?,
            Doc::Spotify(d) => spotify::parse(d.as_bytes()).ok()?,
        };
        Some(assemble(raw, None))
    }
}

pub struct Shape {
    pub what: &'static str,
    pub doc: Doc,
}

/// `line` again and again, as many whole copies as fit in `bytes`
fn fill(line: &str, bytes: usize) -> String {
    line.repeat(bytes / line.len().max(1))
}

/// `head`, then as many copies of `line` as still fit in `bytes`, then `tail`
fn wrap(head: &str, line: &str, tail: &str, bytes: usize) -> String {
    format!("{head}{}{tail}", fill(line, bytes.saturating_sub(head.len() + tail.len())))
}

const DOC: usize = limits::DOC_BYTES - 1024;
const BODY: usize = MAX_BODY as usize - 1024;

fn json_string(text: &str) -> String {
    serde_json::to_string(text).expect("a string")
}

pub fn worst() -> Vec<Shape> {
    let same_stamps = "[1:1]".repeat(limits::STAMPS_PER_LINE);
    let distinct_stamps: String = (0..limits::STAMPS_PER_LINE).map(|i| format!("[{}:1]", i + 1)).collect();
    let words = "a ".repeat(limits::WORDS_PER_LINE);
    let timed_words = "<0:1>a ".repeat(limits::WORDS_PER_LINE);
    let kana = "あ".repeat(limits::LINE_CHARS);
    // A word in as many timed parts as one may have
    let syllables = format!("{} ", "<0:1>a".repeat(limits::SYLLABLES_PER_WORD));
    let spread: String = (0..DOC / 9).map(|i| format!("[{}:{:02}]x\n", i / 6, i % 6 * 10)).collect();

    let json_lines = |line: &str| wrap("{\"lyrics\":{\"syncType\":\"LINE_SYNCED\",\"lines\":[", line, "{}]}}", DOC);
    let json_words = format!("{{\"startTimeMs\":\"1\",\"words\":\"{}\"}},", "a ".repeat(120));
    let json_syllables = format!(
        "{{\"startTimeMs\":\"1\",\"words\":\"x\",\"syllables\":[{}{{\"startTimeMs\":2,\"endTimeMs\":3,\"text\":\"a\"}}]}},",
        "{\"startTimeMs\":1,\"endTimeMs\":2,\"text\":\"a \"},".repeat(1199)
    );

    let nested = |depth: usize| wrap(&format!("lines: {}", "[".repeat(depth - 2)), "[[]],", &"]".repeat(depth - 2), DOC);
    let yaml_words = wrap("lines:\n- text: x\n  start_ms: 1\n  words:\n", "  - {text: a, start_ms: 1}\n", "", DOC);
    let yaml_lines = wrap("lines:\n- {text: x, start_ms: 1, words: [{text: x, start_ms: 1}]}\n", &format!("- {{text: {}, start_ms: 1}}\n", "a ".repeat(300).trim_end()), "", DOC);
    let alias_words = wrap(
        &format!("w: &w [{}]\nlines:\n", "{text: a, start_ms: 1},".repeat(limits::WORDS_PER_LINE)),
        "- {start_ms: 1, words: *w}\n",
        "",
        DOC,
    );
    let alias_text = wrap(&format!("t: &t {}\nlines:\n- {{text: x, start_ms: 1, words: [{{text: x, start_ms: 1}}]}}\n", "a ".repeat(300).trim_end()), "- {start_ms: 1, text: *t}\n", "", DOC);
    let mut alias_tree = String::from("a0: &a0 [{text: a, start_ms: 1}]\n");
    for i in 1..14 {
        alias_tree.push_str(&format!("a{i}: &a{i} [*a{p}, *a{p}]\n", p = i - 1));
    }
    alias_tree.push_str("lines:\n- {text: x, start_ms: 1, words: *a13}\n");

    // Lyricsfiles with as much structure as one may have, each kind of it
    let marks = limits::LYRICSFILE_MARKS - 64;
    let pad = |doc: String| format!("pad: {}\n{doc}", "a".repeat(DOC.saturating_sub(doc.len() + 8)));
    let deep_to_the_limit = format!("lines: {}{}{}", "[".repeat(limits::NESTING - 2), "[[]],".repeat(marks / 5 - 16), "]".repeat(limits::NESTING - 2));
    let block_words = format!("lines:\n- text: x\n  start_ms: 1\n  words:\n{}", "  - text: a\n    start_ms: 1\n".repeat(marks / 5));
    let flow_words = format!("lines:\n- text: x\n  start_ms: 1\n  words:\n{}", "  - {text: a, start_ms: 1}\n".repeat(marks / 7));
    let block_lines = format!("lines:\n{}", "- text: a\n  start_ms: 1\n".repeat(marks / 5));
    let mut laughs = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x]\n");
    for i in 1..30 {
        let p = i - 1;
        laughs.push_str(&format!("a{i}: &a{i} [*a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}, *a{p}]\n"));
    }
    laughs.push_str("lines: *a29\n");

    // One reply holding a lyricsfile with as much structure as is read, all
    // of it past the end of the track, so the synced text is read as well
    let late_words = format!("lines:\n- text: a\n  start_ms: 900000\n  words:\n{}", "  - {text: a, start_ms: 900000}\n".repeat(marks / 7 - 8));
    let worst_record = format!(
        "{{\"duration\":181,\"hasWordSync\":true,\"lyricsfile\":{},\"syncedLyrics\":{},\"plainLyrics\":{}}}",
        json_string(&late_words),
        json_string(&fill(&format!("{same_stamps}{words}\n"), DOC)),
        json_string(&"la ".repeat(130_000))
    );

    vec![
        Shape { what: "brackets to the limit, 32 deep", doc: Doc::Lyricsfile(pad(deep_to_the_limit)) },
        Shape { what: "timed words to the limit, block style", doc: Doc::Lyricsfile(block_words) },
        Shape { what: "timed words to the limit, flow style", doc: Doc::Lyricsfile(pad(flow_words)) },
        Shape { what: "lines to the limit", doc: Doc::Lyricsfile(block_lines) },
        Shape { what: "dashes to the limit", doc: Doc::Lyricsfile(pad("- ".repeat(marks))) },
        Shape { what: "dashes on lines to the limit", doc: Doc::Lyricsfile(pad("-\n".repeat(marks / 2))) },
        Shape { what: "question marks to the limit", doc: Doc::Lyricsfile(pad("? ".repeat(marks))) },
        Shape { what: "keys on one line to the limit", doc: Doc::Lyricsfile(pad("a: ".repeat(marks))) },
        Shape { what: "quotes to the limit", doc: Doc::Lyricsfile(pad(format!("lines:\n- text: '{}'", "x' '".repeat(marks / 2 - 8)))) },
        Shape { what: "an indent ladder", doc: Doc::Lyricsfile((0..700).map(|i| format!("{}a:\n", " ".repeat(i))).collect()) },
        Shape { what: "escapes", doc: Doc::Lyricsfile(format!("lines:\n- text: \"{}\"", "\\u00e9".repeat(40_000))) },
        Shape { what: "aliases of aliases", doc: Doc::Lyricsfile(laughs) },
        Shape { what: "dashes", doc: Doc::Lyricsfile("- ".repeat(100_000)) },
        Shape { what: "brackets", doc: Doc::Lyricsfile("[".repeat(200_000)) },
        Shape { what: "braces", doc: Doc::Lyricsfile("{a: ".repeat(60_000)) },
        // The five the review of 89406cc timed
        Shape { what: "32 stamps × 300 words a line", doc: Doc::Lrc(fill(&format!("{same_stamps}{words}\n"), DOC)) },
        Shape { what: "32 stamps × 300 timed words a line", doc: Doc::Lrc(fill(&format!("{same_stamps}{timed_words}\n"), DOC)) },
        Shape { what: "32 distinct stamps × 300 words a line", doc: Doc::Lrc(fill(&format!("{distinct_stamps}{words}\n"), DOC)) },
        Shape { what: "lines of 120 words", doc: Doc::Spotify(json_lines(&json_words)) },
        Shape { what: "brackets nested 30 to 32 deep", doc: Doc::Lyricsfile(nested(limits::NESTING)) },
        // More of the same kind
        Shape { what: "32 stamps × 600 kana a line", doc: Doc::Lrc(fill(&format!("{same_stamps}{kana}\n"), DOC)) },
        Shape { what: "32 stamps × words of 32 timed parts", doc: Doc::Lrc(fill(&format!("{same_stamps}{}\n", syllables.repeat(80)), DOC)) },
        Shape { what: "every line at the same time", doc: Doc::Lrc(fill("[1:1]x\n", DOC)) },
        Shape { what: "one line and its echoes", doc: Doc::Lrc(wrap("[1:1]x\n", "[bg:x]\n", "", DOC)) },
        Shape { what: "a gap after every line", doc: Doc::Lrc(spread) },
        Shape { what: "a line with an echo, 32 times each", doc: Doc::Lrc(fill(&format!("{distinct_stamps}{}(b)\n", "a ".repeat(290)), DOC)) },
        Shape { what: "one word a line", doc: Doc::Plain(fill("a\n", DOC)) },
        Shape { what: "words of one letter", doc: Doc::Plain(fill(&format!("{words}\n"), DOC)) },
        Shape { what: "empty lines", doc: Doc::Spotify(json_lines("{},")) },
        Shape { what: "lines of 1,200 syllables", doc: Doc::Spotify(json_lines(&json_syllables)) },
        Shape { what: "one-letter lines", doc: Doc::Spotify(json_lines("{\"startTimeMs\":\"1\",\"words\":\"a\"},")) },
        Shape { what: "numbers for lines", doc: Doc::Spotify(json_lines("1,")) },
        Shape { what: "one object of 23,000 keys", doc: Doc::Spotify(format!("{{\"lyrics\":{{{}\"lines\":[]}}}}", (0..23_000).map(|i| format!("\"k{i:05}\":1,")).collect::<String>())) },
        Shape { what: "arrays 100 deep", doc: Doc::Spotify(json_lines(&format!("{}{},", "[".repeat(100), "]".repeat(100)))) },
        Shape { what: "brackets nested 8 deep", doc: Doc::Lyricsfile(nested(8)) },
        Shape { what: "brackets nested 4 deep", doc: Doc::Lyricsfile(nested(4)) },
        Shape { what: "as many timed words as fit", doc: Doc::Lyricsfile(yaml_words) },
        Shape { what: "lines of 300 words to estimate", doc: Doc::Lyricsfile(yaml_lines) },
        Shape { what: "300 words, aliased by every line", doc: Doc::Lyricsfile(alias_words) },
        Shape { what: "a long text, aliased by every line", doc: Doc::Lyricsfile(alias_text) },
        Shape { what: "aliases of aliases, 8,192 words", doc: Doc::Lyricsfile(alias_tree) },
        // LRCLIB's replies, a megabyte each
        Shape { what: "every part at its worst", doc: Doc::LrclibRecord(worst_record) },
        Shape { what: "a megabyte of plain text", doc: Doc::LrclibRecord(format!("{{\"duration\":181,\"plainLyrics\":\"{}\"}}", "a\\n".repeat(BODY / 3))) },
        Shape { what: "a megabyte of something else", doc: Doc::LrclibRecord(format!("{{\"duration\":181,\"plainLyrics\":\"a\",\"x\":[{}1]}}", "[[],{}],".repeat(BODY / 8))) },
        Shape { what: "empty records", doc: Doc::LrclibSearch(wrap("[", "{},", "{}]", BODY)) },
        Shape { what: "small records", doc: Doc::LrclibSearch(wrap("[", "{\"duration\":181,\"syncedLyrics\":\"[1:1]a\",\"plainLyrics\":\"a\"},", "{}]", BODY)) },
        Shape { what: "50 records of 20 KB", doc: Doc::LrclibSearch(wrap("[", &format!("{{\"duration\":181,\"syncedLyrics\":\"{}\"}},", "[1:1]a a a a a\\n".repeat(1200)), "{}]", BODY)) },
    ]
}
