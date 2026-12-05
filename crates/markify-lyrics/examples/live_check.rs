//! Proves the real path: the owner's cached session → Spotify's lyrics →
//! the model, and LRCLIB for the same tracks. Read-only, plays nothing, and
//! prints shapes and counts only, never the lyrics themselves.
//!
//! ```bash
//! MARKIFY_LIVE=1 cargo run -p markify-lyrics --features live --example live_check [track-id ...]
//! ```

use anyhow::{bail, Context, Result};
use librespot_core::{cache::Cache, Session, SessionConfig, SpotifyId};
use markify_lyrics::source::{Http, Lrclib, LyricsSource, SpclientHttp, Spotify, SpotifyApi, TrackQuery, Ureq};
use markify_lyrics::{LineKind, Lyrics};
use std::path::PathBuf;

/// Well-known tracks: id, then title, artist, album and length in seconds
/// for when the Web API is rate limited (it often is during a night run)
const DEFAULT_TRACKS: &[(&str, &str, &str, &str, u32)] = &[
    ("4PTG3Z6ehGkBFwjybzWkR8", "Never Gonna Give You Up", "Rick Astley", "Whenever You Need Somebody", 213),
    ("0VjIjW4GlUZAMYd2vXMi3b", "Blinding Lights", "The Weeknd", "After Hours", 200),
    ("7tFiyTwD0nx5a1eklYtX2J", "Bohemian Rhapsody", "Queen", "A Night at the Opera", 354),
    ("2Fxmhks0bxGSBdJ92vM42m", "bad guy", "Billie Eilish", "WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?", 194),
];

fn credentials_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("no HOME")?;
    Ok(PathBuf::from(home).join("Library/Application Support/markify"))
}

fn describe(l: &Lyrics) -> String {
    let count = |k: LineKind| l.lines.iter().filter(|l| l.kind == k).count();
    let words: usize = l.lines.iter().map(|l| l.words.len()).sum();
    let syllables: usize = l.lines.iter().flat_map(|l| &l.words).map(|w| w.syllables.len()).sum();
    let span = l.lines.iter().find(|l| l.kind == LineKind::Lead).map(|f| f.start).zip(l.lines.last().map(|l| l.end));
    format!(
        "{:?} via {} · {} lead, {} background, {} interludes · {} words ({} timed parts{}) · {} · lang {:?}{}{}",
        l.sync,
        l.provider,
        count(LineKind::Lead),
        count(LineKind::Background),
        count(LineKind::Interlude),
        words,
        syllables,
        if l.estimated_words {
            ", word times estimated".to_string()
        } else {
            let sung = l.lines.iter().filter(|x| !x.is_interlude());
            format!(", {} of {} lines keep the source's word times", sung.clone().filter(|x| !x.estimated).count(), sung.count())
        },
        span.map(|(a, b)| format!("{:.1}s–{:.1}s", a as f64 / 1000.0, b as f64 / 1000.0)).unwrap_or_else(|| "no times".into()),
        l.language,
        if l.colors.is_some() { " · colors" } else { "" },
        if l.instrumental { " · instrumental" } else { "" },
    )
}

/// The raw response's shape: which sync type, and whether any line carries syllables
fn raw_shape(body: &[u8]) -> String {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else { return "not JSON".into() };
    let lyrics = &v["lyrics"];
    let lines = lyrics["lines"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let with_syllables = lines.iter().filter(|l| l["syllables"].as_array().is_some_and(|s| !s.is_empty())).count();
    let with_end = lines.iter().filter(|l| l["endTimeMs"].as_str().is_some_and(|e| e != "0")).count();
    let keys: Vec<&str> = lyrics.as_object().map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
    let line_keys: Vec<&str> = lines.first().and_then(|l| l.as_object()).map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
    format!(
        "syncType {} · {} lines, {} with syllables, {} with an end time · keys {:?} · line keys {:?} · alternatives {}",
        lyrics["syncType"],
        lines.len(),
        with_syllables,
        with_end,
        keys,
        line_keys,
        lyrics["alternatives"].as_array().map(Vec::len).unwrap_or(0)
    )
}

/// A YAML document with every scalar value replaced by its length, so the
/// shape can be read without the words
fn yaml_shape(doc: &str, max_lines: usize) -> String {
    let mut out = String::new();
    for line in doc.lines().take(max_lines) {
        let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '-').collect();
        let rest = &line[indent.len()..];
        match rest.split_once(':') {
            Some((key, value)) if !key.contains(' ') => {
                let value = value.trim();
                let numeric = !value.is_empty() && value.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-');
                let shown = if value.is_empty() {
                    String::new()
                } else if numeric || matches!(value, "true" | "false" | "null") || key == "version" {
                    value.to_string()
                } else {
                    format!("<{} chars>", value.chars().count())
                };
                out.push_str(&format!("    {indent}{key}: {shown}\n"));
            }
            _ => out.push_str(&format!("    {indent}<{} chars>\n", rest.chars().count())),
        }
    }
    out
}

fn main() -> Result<()> {
    if std::env::var("MARKIFY_LIVE").map(|v| v != "1").unwrap_or(true) {
        bail!("set MARKIFY_LIVE=1 to talk to Spotify and LRCLIB");
    }
    let ids: Vec<String> = std::env::args().skip(1).collect();
    let ids: Vec<String> = if ids.is_empty() { DEFAULT_TRACKS.iter().map(|t| t.0.to_string()).collect() } else { ids };

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let dir = credentials_dir()?;
    let session = rt.block_on(async {
        let cache = Cache::new(Some(dir.clone()), None, None, None)?;
        let credentials = cache.credentials().context("no cached credentials")?;
        let session = Session::new(SessionConfig::default(), Some(cache));
        // No Connect device is registered: nothing shows up in the owner's
        // device list and playback elsewhere is untouched
        session.connect(credentials, false).await?;
        anyhow::Ok(session)
    })?;
    println!("session: connected");

    let token = rt.block_on(session.login5().auth_token()).map(|t| t.access_token);
    println!("token: {}", if token.is_ok() { "ok" } else { "unavailable" });
    let http = Ureq::default();
    let user_agent = std::env::var("MARKIFY_LRCLIB_UA").unwrap_or_else(|_| "lyrics-client/0.1".into());

    for id in &ids {
        println!("\ntrack {id}");
        // Title, artist, album and length for the LRCLIB signature
        let mut query = TrackQuery { uri: format!("spotify:track:{id}"), ..Default::default() };
        if let Ok(token) = &token {
            let auth = format!("Bearer {token}");
            match http.get(&format!("https://api.spotify.com/v1/tracks/{id}"), &[("Authorization", &auth)]) {
                Ok(r) if r.status == 200 => {
                    let v: serde_json::Value = serde_json::from_slice(&r.body)?;
                    query.title = v["name"].as_str().unwrap_or("").into();
                    query.artist = v["artists"][0]["name"].as_str().unwrap_or("").into();
                    query.album = v["album"]["name"].as_str().unwrap_or("").into();
                    query.duration_ms = v["duration_ms"].as_u64().unwrap_or(0) as u32;
                    println!("  \"{}\" by {} ({:.0}s)", query.title, query.artist, query.duration_ms as f64 / 1000.0);
                }
                Ok(r) => println!("  web api: HTTP {}", r.status),
                Err(e) => println!("  web api: {e:#}"),
            }
        }

        if query.title.is_empty() {
            if let Some((_, title, artist, album, seconds)) = DEFAULT_TRACKS.iter().find(|t| t.0 == id) {
                query.title = title.to_string();
                query.artist = artist.to_string();
                query.album = album.to_string();
                query.duration_ms = seconds * 1000;
                println!("  using built-in metadata: \"{title}\" by {artist} ({seconds}s)");
            }
        }

        // 1. Through the session's own spclient
        let spotify_id = SpotifyId::from_base62(id).map_err(|e| anyhow::anyhow!("bad id {id}: {e}"))?;
        let via_session = |_: &str| -> Result<Option<Vec<u8>>> {
            match rt.block_on(session.spclient().get_lyrics(&spotify_id)) {
                Ok(bytes) => Ok(Some(bytes.to_vec())),
                Err(e) if e.kind == librespot_core::error::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(anyhow::anyhow!("spclient: {e}")),
            }
        };
        match via_session(id) {
            Ok(Some(body)) => println!("  spotify raw: {}", raw_shape(&body)),
            Ok(None) => println!("  spotify raw: none (404)"),
            Err(e) => println!("  spotify raw: {e:#}"),
        }
        let from_spotify = Spotify(via_session).fetch(&query);
        match &from_spotify {
            Ok(Some(l)) => println!("  spotify (session): {}", describe(l)),
            Ok(None) => println!("  spotify (session): no lyrics"),
            Err(e) => println!("  spotify (session): error: {e:#}"),
        }

        // 2. Over plain HTTPS with the session's token
        if let Ok(token) = &token {
            let api = SpclientHttp::new(Ureq::default(), || Ok(token.clone()));
            match api.color_lyrics(id) {
                Ok(Some(body)) => println!("  spotify (https + token): {} bytes, {}", body.len(), raw_shape(&body)),
                Ok(None) => println!("  spotify (https + token): none (404)"),
                Err(e) => println!("  spotify (https + token): error: {e:#}"),
            }
        }

        // 3. LRCLIB
        if query.title.is_empty() {
            println!("  lrclib: skipped (no title)");
            continue;
        }
        match Lrclib::new(Ureq::default(), user_agent.clone()).fetch(&query) {
            Ok(Some(l)) => {
                println!("  lrclib: {}", describe(&l));
                if let Ok(Some(s)) = &from_spotify {
                    println!("  timed against the same recording as Spotify's: {}", markify_lyrics::source::same_recording(s, &l));
                }
            }
            Ok(None) => println!("  lrclib: no lyrics"),
            Err(e) => println!("  lrclib: error: {e:#}"),
        }
        // The record's own shape: is there word-level timing, and in what form?
        let url = format!(
            "https://lrclib.net/api/get?track_name={}&artist_name={}&album_name={}&duration={}",
            markify_lyrics::source::encode(&query.title),
            markify_lyrics::source::encode(&query.artist),
            markify_lyrics::source::encode(&query.album),
            (query.duration_ms as f64 / 1000.0).round()
        );
        if let Ok(r) = http.get(&url, &[("User-Agent", &user_agent)]) {
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&r.body) {
                let keys: Vec<&str> = v.as_object().map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
                println!("  lrclib record: HTTP {} · keys {:?} · hasWordSync {}", r.status, keys, v["hasWordSync"]);
                // Every key the file uses, so a field the reader doesn't know shows up
                if let Some(Ok(doc)) = v["lyricsfile"].as_str().map(serde_yaml::from_str::<serde_yaml::Value>) {
                    let mut keys: [std::collections::BTreeSet<String>; 3] = Default::default();
                    let names = |v: &serde_yaml::Value, into: &mut std::collections::BTreeSet<String>| {
                        if let Some(m) = v.as_mapping() {
                            into.extend(m.keys().filter_map(|k| k.as_str().map(str::to_string)));
                        }
                    };
                    names(&doc, &mut keys[0]);
                    for line in doc.get("lines").and_then(|l| l.as_sequence()).into_iter().flatten() {
                        names(line, &mut keys[1]);
                        for word in line.get("words").and_then(|w| w.as_sequence()).into_iter().flatten() {
                            names(word, &mut keys[2]);
                        }
                    }
                    println!("  lyricsfile keys: top {:?} · line {:?} · word {:?}", keys[0], keys[1], keys[2]);
                }
                if std::env::var("MARKIFY_LIVE_SHAPES").is_ok() {
                    if let Some(doc) = v["lyricsfile"].as_str() {
                        println!("  lyricsfile shape:\n{}", yaml_shape(doc, 40));
                    }
                }
            }
        }
        // The candidates: how many are synced, how many carry word timing
        let url = format!(
            "https://lrclib.net/api/search?track_name={}&artist_name={}",
            markify_lyrics::source::encode(&query.title),
            markify_lyrics::source::encode(&query.artist)
        );
        if let Ok(r) = http.get(&url, &[("User-Agent", &user_agent)]) {
            if let Ok(serde_json::Value::Array(records)) = serde_json::from_slice::<serde_json::Value>(&r.body) {
                let synced = records.iter().filter(|v| v["syncedLyrics"].as_str().is_some_and(|s| !s.is_empty())).count();
                let enhanced = records.iter().filter(|v| v["syncedLyrics"].as_str().is_some_and(|s| s.contains("> ") || s.contains("]<"))).count();
                let word = records.iter().filter(|v| v["hasWordSync"].as_bool() == Some(true)).count();
                let files = records.iter().filter(|v| v["lyricsfile"].as_str().is_some_and(|s| !s.is_empty())).count();
                println!("  lrclib search: {} records · {synced} synced · {enhanced} with inline word stamps · {word} hasWordSync · {files} with a lyricsfile", records.len());
                if std::env::var("MARKIFY_LIVE_SHAPES").is_ok() {
                    if let Some(doc) = records.iter().filter(|v| v["hasWordSync"].as_bool() == Some(true)).find_map(|v| v["lyricsfile"].as_str()) {
                        println!("  word-synced lyricsfile shape:\n{}", yaml_shape(doc, 60));
                    }
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
    Ok(())
}
