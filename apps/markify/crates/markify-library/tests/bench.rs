//! Benchmark: a synthetic library of 20k+ tracks, synced into file-backed
//! (WAL) stores through both paths (the Web API fake and the core-shaped
//! typed client), then search and the UI's queries timed on the typed one.
//!
//! The 5 ms search target is asserted in optimized builds:
//!
//! ```sh
//! cargo test -p markify-library --release --test bench -- --nocapture
//! ```
//!
//! Debug builds run the same thing with a looser bound (SQLite itself is
//! optimized either way; our ranking code isn't in debug).

mod common;

use common::*;
use markify_library::fake::{synthetic, FakeSpotify, SyntheticSpec};
use markify_library::*;
use std::time::{Duration, Instant};

fn pct(sorted: &[Duration], p: f64) -> Duration {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn ms(d: Duration) -> String {
    format!("{:.2} ms", d.as_secs_f64() * 1000.0)
}

fn time<T>(runs: usize, mut f: impl FnMut() -> T) -> Vec<Duration> {
    f();
    let mut v: Vec<Duration> = (0..runs)
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box(f());
            t.elapsed()
        })
        .collect();
    v.sort();
    v
}

#[test]
fn twenty_thousand_tracks() {
    let optimized = !cfg!(debug_assertions);
    let spec = SyntheticSpec {
        tracks: 24_000,
        liked_fraction: 0.7,
        now: NOW,
        ..Default::default()
    };
    let t = Instant::now();
    let api = FakeSpotify::new(synthetic(&spec));
    let generated = t.elapsed();

    // Under target/ (not $TMPDIR, which may be a slow disk): the store's real home is an SSD
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = dir.path().join("library.sqlite3");
    let mut lib = Library::open(&path).unwrap();
    let t = Instant::now();
    let report = sync(&mut lib, &api, NOW);
    let first_sync = t.elapsed();
    let stats = lib.stats().unwrap();
    assert!(stats.tracks >= 20_000, "{stats:?}");
    let t = Instant::now();
    let resync = sync(&mut lib, &api, NOW + 60_000);
    let second_sync = t.elapsed();
    let size = std::fs::metadata(&path).unwrap().len()
        + std::fs::metadata(dir.path().join("library.sqlite3-wal"))
            .map(|m| m.len())
            .unwrap_or(0);

    println!("\nlibrary: {stats:?}");
    println!("generate fake: {}", ms(generated));
    println!("Web API path:   first sync {} ({} requests, JSON included)   no-change resync {} ({} requests)   db {:.1} MB",
        ms(first_sync), report.requests, ms(second_sync), resync.requests, size as f64 / 1e6);
    drop(lib);

    // The same library through the typed path, the way core's client reads it
    // (collection pages of 300, metadata lookups of 200, whole playlists).
    // Everything below is timed on this store.
    let path = dir.path().join("typed.sqlite3");
    let mut lib = Library::open(&path).unwrap();
    let t = Instant::now();
    let report = sync_client(&mut lib, &api, NOW);
    let first_sync = t.elapsed();
    let t = Instant::now();
    let resync = sync_client(&mut lib, &api, NOW + 60_000);
    let second_sync = t.elapsed();
    let typed = lib.stats().unwrap();
    assert_eq!(
        (
            typed.liked,
            typed.saved_albums,
            typed.playlists,
            typed.followed_artists
        ),
        (
            stats.liked,
            stats.saved_albums,
            stats.playlists,
            stats.followed_artists
        ),
        "both paths mirror the same library"
    );
    assert_eq!((resync.playlists_fetched, resync.looked_up), (0, 0));
    println!("typed path:     first sync {} ({} requests, {} looked up)   no-change resync {} ({} requests)",
        ms(first_sync), report.requests, report.looked_up, ms(second_sync), resync.requests);

    // Queries a palette sees while typing: single letters, words, multi-word,
    // typos, accents, punctuation, real titles from the library, nothing
    let some_title = lib
        .liked_songs(LikedSort::Title, SortDir::Asc, 5000, 1)
        .unwrap()[0]
        .name
        .clone();
    let some_artist = lib.followed_artists().unwrap()[3].name.clone();
    let queries: Vec<(&str, String)> = vec![
        ("1 letter", "a".into()),
        ("1 letter", "s".into()),
        ("1 letter", "m".into()),
        ("2 letters", "lo".into()),
        ("2 letters", "mi".into()),
        ("2 letters", "th".into()),
        ("3 letters", "lov".into()),
        ("3 letters", "mid".into()),
        ("word", "love".into()),
        ("word", "midnight".into()),
        ("word", "golden".into()),
        ("word", "the".into()),
        ("2 words", "love night".into()),
        ("2 words", "electric dr".into()),
        ("3 words", "the wild summer".into()),
        ("typo", "midnigt".into()),
        ("typo", "electirc".into()),
        ("typo", "goldne".into()),
        ("typo", "lvoe".into()),
        ("typo 2 words", "silvr moon".into()),
        ("accents", "cafe".into()),
        ("accents", "manana".into()),
        ("punctuation", "dont".into()),
        ("punctuation", "hip hop".into()),
        ("title", some_title.to_lowercase()),
        (
            "title prefix",
            some_title
                .chars()
                .take(6)
                .collect::<String>()
                .to_lowercase(),
        ),
        ("artist", some_artist.to_lowercase()),
        ("liked", "liked".into()),
        ("nothing", "qqqzzzxx".into()),
    ];
    let opts = SearchOptions::default();
    let mut all = Vec::new();
    println!(
        "\n{:<14} {:<22} {:>9} {:>9} {:>9}  results",
        "kind", "query", "p50", "p95", "max"
    );
    for (kind, q) in &queries {
        let r = lib.search(q, &opts).unwrap();
        let times = time(15, || lib.search(q, &opts).unwrap());
        println!(
            "{kind:<14} {:<22} {:>9} {:>9} {:>9}  {} ({}{})",
            format!("{q:?}"),
            ms(pct(&times, 0.5)),
            ms(pct(&times, 0.95)),
            ms(*times.last().unwrap()),
            r.len(),
            r.order
                .iter()
                .map(|k| format!("{k:?}"))
                .collect::<Vec<_>>()
                .join(","),
            if r.corrected.is_some() {
                ", corrected"
            } else {
                ""
            },
        );
        if *kind != "nothing" {
            assert!(!r.is_empty(), "{q:?} found nothing");
        }
        all.extend(times);
    }
    all.sort();
    let (p50, p95, max) = (pct(&all, 0.5), pct(&all, 0.95), *all.last().unwrap());
    println!(
        "\nsearch overall: p50 {}  p95 {}  max {}  ({} runs)",
        ms(p50),
        ms(p95),
        ms(max),
        all.len()
    );

    // The UI's other queries
    let mut ui: Vec<(&str, Vec<Duration>)> = Vec::new();
    for (name, sort, dir) in [
        (
            "liked: date desc, page 1",
            LikedSort::DateAdded,
            SortDir::Desc,
        ),
        ("liked: title asc, page 1", LikedSort::Title, SortDir::Asc),
        (
            "liked: artist desc, page 1",
            LikedSort::Artist,
            SortDir::Desc,
        ),
        ("liked: album asc, page 1", LikedSort::Album, SortDir::Asc),
    ] {
        ui.push((
            name,
            time(15, || lib.liked_songs(sort, dir, 0, 100).unwrap()),
        ));
    }
    ui.push((
        "liked: date, page at 10k",
        time(15, || {
            lib.liked_songs(LikedSort::DateAdded, SortDir::Desc, 10_000, 100)
                .unwrap()
        }),
    ));
    ui.push(("home (12 per section)", time(15, || lib.home(12).unwrap())));
    let album = lib.saved_albums(AlbumSort::DateAdded, 0, 1).unwrap()[0]
        .uri
        .clone();
    ui.push(("album page", time(15, || lib.album(&album).unwrap())));
    let playlist = lib
        .library_playlists()
        .unwrap()
        .into_iter()
        .max_by_key(|p| p.total_tracks)
        .unwrap();
    ui.push((
        "playlist page (100)",
        time(15, || lib.playlist_page(&playlist.uri, 100).unwrap()),
    ));
    let artist = lib.followed_artists().unwrap()[0].uri.clone();
    ui.push(("artist page", time(15, || lib.artist(&artist).unwrap())));
    ui.push((
        "sidebar playlists",
        time(15, || lib.library_playlists().unwrap()),
    ));
    ui.push(("liked_uris (100)", {
        let page = lib.playlist_tracks(&playlist.uri, 0, 100).unwrap();
        let uris: Vec<&str> = page.iter().map(|t| t.uri.as_str()).collect();
        time(15, || lib.liked_uris(&uris).unwrap())
    }));
    println!();
    for (name, times) in &ui {
        println!(
            "{name:<28} p50 {:>9}  max {:>9}",
            ms(pct(times, 0.5)),
            ms(*times.last().unwrap())
        );
    }
    let t = Instant::now();
    lib.record_play(
        &lib.liked_songs(LikedSort::Title, SortDir::Asc, 0, 1)
            .unwrap()[0]
            .uri,
        NOW + 1,
        None,
    )
    .unwrap();
    println!(
        "{:<28} {:>13}",
        "record_play (with boosts)",
        ms(t.elapsed())
    );

    if optimized {
        assert!(
            p95 < Duration::from_millis(5),
            "search p95 {} over the 5 ms target",
            ms(p95)
        );
        for (name, times) in &ui {
            assert!(
                pct(times, 0.5) < Duration::from_millis(20),
                "{name}: {}",
                ms(pct(times, 0.5))
            );
        }
    } else {
        assert!(
            p95 < Duration::from_millis(60),
            "debug search p95 {}",
            ms(p95)
        );
    }
}
