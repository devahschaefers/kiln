//! Prints the timeline of a fixture song, to pick moments for screenshots:
//! `cargo run -p markify-lyrics --example fixture_dump -- <track uri> <variant> <duration ms>`

use markify_lyrics::fixture::{FixtureLyrics, Variant};
use markify_lyrics::{LyricsSource, TrackQuery};

fn main() {
    let mut args = std::env::args().skip(1);
    let uri = args.next().unwrap_or_else(|| "spotify:track:fixture0".into());
    let force = args.next().and_then(|v| Variant::parse(&v));
    let duration_ms = args.next().and_then(|v| v.parse().ok()).unwrap_or(200_000);
    let query = TrackQuery { uri, duration_ms, ..Default::default() };
    let Ok(Some(lyrics)) = (FixtureLyrics { force }).fetch(&query) else {
        println!("no lyrics");
        return;
    };
    let timed = lyrics.lines.iter().filter(|l| !l.words.is_empty()).count();
    println!("{:?}, {} lines, {timed} with word times", lyrics.sync, lyrics.lines.len());
    for l in &lyrics.lines {
        let held = l.words.iter().filter(|w| w.duration() >= 1000).map(|w| format!("{}@{}-{}", w.text, w.start, w.end)).collect::<Vec<_>>().join(" ");
        println!("{:>7} {:>7}  {:<10} {:?} {}  {}", l.start, l.end, format!("{:?}", l.kind), l.side, l.text, held);
    }
}
