//! Where lyrics come from. Every source sits behind [`LyricsSource`], and
//! the ones that talk to the network do it through a small trait
//! ([`SpotifyApi`], [`Http`]), so all of it can be tested with canned bytes.
//!
//! Calls block; the app makes them off the UI thread. All of them are
//! read-only.

use crate::assemble::assemble;
use crate::model::{LineKind, Lyrics, SyncKind};
use crate::{lrc, spotify};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The track lyrics are wanted for
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackQuery {
    /// `spotify:track:<id>`
    pub uri: String,
    pub title: String,
    /// The first (main) artist
    pub artist: String,
    pub album: String,
    pub duration_ms: u32,
}

impl TrackQuery {
    /// The base62 id of a Spotify track URI
    pub fn track_id(&self) -> Option<&str> {
        let mut parts = self.uri.split(':');
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some("spotify"), Some("track"), Some(id), None) if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()) => Some(id),
            _ => None,
        }
    }
}

pub trait LyricsSource: Send + Sync {
    fn name(&self) -> &str;
    /// `Ok(None)` when the source has nothing for this track
    fn fetch(&self, query: &TrackQuery) -> Result<Option<Lyrics>>;
}

impl<T: LyricsSource + ?Sized> LyricsSource for Box<T> {
    fn name(&self) -> &str {
        (**self).name()
    }
    fn fetch(&self, query: &TrackQuery) -> Result<Option<Lyrics>> {
        (**self).fetch(query)
    }
}

impl<T: LyricsSource + ?Sized> LyricsSource for std::sync::Arc<T> {
    fn name(&self) -> &str {
        (**self).name()
    }
    fn fetch(&self, query: &TrackQuery) -> Result<Option<Lyrics>> {
        (**self).fetch(query)
    }
}

// Spotify

/// The one call Spotify's lyrics need: the `color-lyrics/v2` body for a
/// track id, or `None` when Spotify has no lyrics for it (404). Implemented
/// over the owner's session (librespot's spclient), or over HTTPS with the
/// session's token ([`SpclientHttp`]).
pub trait SpotifyApi: Send + Sync {
    fn color_lyrics(&self, track_id: &str) -> Result<Option<Vec<u8>>>;
}

impl<F> SpotifyApi for F
where
    F: Fn(&str) -> Result<Option<Vec<u8>>> + Send + Sync,
{
    fn color_lyrics(&self, track_id: &str) -> Result<Option<Vec<u8>>> {
        self(track_id)
    }
}

/// Spotify's own lyrics: line-synced at best, with suggested colors
pub struct Spotify<A>(pub A);

impl<A: SpotifyApi> LyricsSource for Spotify<A> {
    fn name(&self) -> &str {
        "Spotify"
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<Lyrics>> {
        let Some(id) = query.track_id() else { return Ok(None) };
        let Some(body) = self.0.color_lyrics(id)? else { return Ok(None) };
        let raw = spotify::parse(&body)?;
        let lyrics = assemble(raw, Some(query.duration_ms).filter(|d| *d > 0));
        Ok(Some(lyrics).filter(|l| !l.lines.is_empty() || l.instrumental))
    }
}

// HTTP

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    /// Seconds, from a `Retry-After` header
    pub retry_after: Option<u64>,
}

pub trait Http: Send + Sync {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response>;
}

/// A blocking HTTPS client with short timeouts
#[cfg(feature = "http")]
pub struct Ureq(ureq::Agent);

#[cfg(feature = "http")]
impl Default for Ureq {
    fn default() -> Self {
        Ureq(ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(5)).timeout(Duration::from_secs(12)).build())
    }
}

#[cfg(feature = "http")]
impl Http for Ureq {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response> {
        use std::io::Read;
        let mut req = self.0.get(url);
        for (k, v) in headers {
            req = req.set(k, v);
        }
        let resp = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => bail!("GET failed: {e}"),
        };
        let status = resp.status();
        let retry_after = resp.header("retry-after").and_then(|v| v.trim().parse().ok());
        let mut body = Vec::new();
        resp.into_reader().take(4 << 20).read_to_end(&mut body)?;
        Ok(Response { status, body, retry_after })
    }
}

/// Query-string encoding
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Spotify's lyrics over HTTPS, with an access token from the owner's
/// session. For when the session's own spclient isn't at hand.
pub struct SpclientHttp<H, T> {
    pub http: H,
    /// A current access token for the owner's account
    pub token: T,
    pub base: String,
}

impl<H: Http, T: Fn() -> Result<String> + Send + Sync> SpclientHttp<H, T> {
    pub fn new(http: H, token: T) -> Self {
        SpclientHttp { http, token, base: "https://spclient.wg.spotify.com".into() }
    }
}

impl<H: Http, T: Fn() -> Result<String> + Send + Sync> SpotifyApi for SpclientHttp<H, T> {
    fn color_lyrics(&self, track_id: &str) -> Result<Option<Vec<u8>>> {
        let token = (self.token)()?;
        let url = format!("{}/color-lyrics/v2/track/{}?format=json&vocalRemoval=false&market=from_token", self.base, encode(track_id));
        let auth = format!("Bearer {token}");
        let resp = self.http.get(&url, &[("Authorization", &auth), ("App-Platform", "WebPlayer"), ("Accept", "application/json")])?;
        match resp.status {
            200 => Ok(Some(resp.body)),
            404 => Ok(None),
            s => bail!("color-lyrics: HTTP {s}"),
        }
    }
}

// LRCLIB

/// LRCLIB (lrclib.net): an open, keyless lyrics database. Mostly
/// line-synced LRC; some records have plain text only.
pub struct Lrclib<H> {
    http: H,
    base: String,
    user_agent: String,
    /// Set by a 429: no requests before this
    wait_until: Mutex<Option<Instant>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrclibRecord {
    #[serde(default)]
    duration: f64,
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    synced_lyrics: Option<String>,
    /// Some records time every word; those say so here and carry the times
    /// in `lyricsfile` (see [`crate::lyricsfile`])
    #[serde(default)]
    has_word_sync: Option<bool>,
    #[serde(default)]
    lyricsfile: Option<String>,
}

impl LrclibRecord {
    fn has_synced(&self) -> bool {
        self.synced_lyrics.as_deref().is_some_and(|s| !s.trim().is_empty())
    }

    fn has_words(&self) -> bool {
        self.has_word_sync == Some(true) && self.lyricsfile.as_deref().is_some_and(|s| !s.trim().is_empty())
    }
}

impl<H: Http> Lrclib<H> {
    /// `user_agent` names the client, as LRCLIB asks ("name version (link)")
    pub fn new(http: H, user_agent: impl Into<String>) -> Self {
        Lrclib { http, base: "https://lrclib.net".into(), user_agent: user_agent.into(), wait_until: Mutex::new(None) }
    }

    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }

    fn get(&self, path_and_query: &str) -> Result<Option<Vec<u8>>> {
        if let Some(until) = *self.wait_until.lock().unwrap() {
            if Instant::now() < until {
                bail!("LRCLIB asked us to wait");
            }
        }
        let url = format!("{}{}", self.base, path_and_query);
        let resp = self.http.get(&url, &[("User-Agent", &self.user_agent), ("Accept", "application/json")])?;
        match resp.status {
            200 => Ok(Some(resp.body)),
            404 => Ok(None),
            429 => {
                let secs = resp.retry_after.unwrap_or(60).clamp(1, 3600);
                *self.wait_until.lock().unwrap() = Some(Instant::now() + Duration::from_secs(secs));
                bail!("LRCLIB: rate limited, retry after {secs}s")
            }
            s => bail!("LRCLIB: HTTP {s}"),
        }
    }

    fn lyrics_of(&self, record: LrclibRecord, query: &TrackQuery) -> Option<Lyrics> {
        let duration = Some(query.duration_ms).filter(|d| *d > 0);
        let synced = record.synced_lyrics.as_deref().filter(|s| !s.trim().is_empty());
        let plain = record.plain_lyrics.as_deref().filter(|s| !s.trim().is_empty());
        // Word timing, when the record has it and it reads
        let word_timed = record.lyricsfile.as_deref().filter(|_| record.has_words()).and_then(|doc| match crate::lyricsfile::parse(doc, "LRCLIB") {
            Ok(raw) if raw.sync == SyncKind::Word => Some(raw),
            Ok(_) => None,
            Err(e) => {
                log::debug!("lyrics: LRCLIB lyricsfile: {e:#}");
                None
            }
        });
        if let Some(raw) = word_timed {
            let lyrics = assemble(raw, duration);
            if !lyrics.lines.is_empty() {
                return Some(lyrics);
            }
        }
        let raw = match (synced, plain) {
            (Some(s), _) => lrc::parse(s, "LRCLIB"),
            (None, Some(p)) => lrc::parse_plain(p, "LRCLIB"),
            (None, None) if record.instrumental => {
                let mut raw = crate::assemble::Raw::new(SyncKind::Unsynced, "LRCLIB");
                raw.instrumental = true;
                raw
            }
            (None, None) => return None,
        };
        let lyrics = assemble(raw, duration);
        Some(lyrics).filter(|l| !l.lines.is_empty() || l.instrumental)
    }
}

impl<H: Http> LyricsSource for Lrclib<H> {
    fn name(&self) -> &str {
        "LRCLIB"
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<Lyrics>> {
        if query.title.trim().is_empty() || query.artist.trim().is_empty() {
            return Ok(None);
        }
        // The exact signature first: LRCLIB matches the duration within 2 s
        let mut path = format!("/api/get?track_name={}&artist_name={}", encode(&query.title), encode(&query.artist));
        if !query.album.is_empty() {
            path.push_str(&format!("&album_name={}", encode(&query.album)));
        }
        let secs = (query.duration_ms as f64 / 1000.0).round() as u32;
        if (1..=3600).contains(&secs) {
            path.push_str(&format!("&duration={secs}"));
        }
        if let Some(body) = self.get(&path)? {
            let record: LrclibRecord = serde_json::from_slice(&body).context("LRCLIB: unexpected reply")?;
            return Ok(self.lyrics_of(record, query));
        }
        // Then a search (other pressings carry other album names), keeping
        // only a record of the same length
        let path = format!("/api/search?track_name={}&artist_name={}", encode(&query.title), encode(&query.artist));
        let Some(body) = self.get(&path)? else { return Ok(None) };
        let records: Vec<LrclibRecord> = serde_json::from_slice(&body).context("LRCLIB: unexpected search reply")?;
        let want = query.duration_ms as f64 / 1000.0;
        let best = records
            .into_iter()
            .filter(|r| query.duration_ms == 0 || (r.duration - want).abs() <= 2.5)
            .max_by_key(|r| (r.has_words(), r.has_synced(), r.plain_lyrics.is_some()));
        Ok(best.and_then(|r| self.lyrics_of(r, query)))
    }
}

// Several sources

fn rank(l: &Lyrics) -> u8 {
    match l.sync {
        SyncKind::Word => 3,
        SyncKind::Line => 2,
        SyncKind::Unsynced => 1,
    }
}

/// Line starts of two sources within this of each other are the same line
const SAME_LINE_MS: u32 = 700;

/// Whether `other` is timed against the same recording as `reference`: most
/// of its lines start where one of the reference's does. A radio edit or a
/// remaster with a longer intro fails this, and its finer timing would be
/// finely wrong.
pub fn same_recording(reference: &Lyrics, other: &Lyrics) -> bool {
    if !reference.is_synced() || !other.is_synced() {
        return true;
    }
    let starts: Vec<u32> = reference.lines.iter().filter(|l| !l.is_interlude()).map(|l| l.start).collect();
    let mut total = 0;
    let mut near = 0;
    for l in other.lines.iter().filter(|l| l.kind == LineKind::Lead) {
        total += 1;
        near += starts.iter().any(|s| s.abs_diff(l.start) <= SAME_LINE_MS) as usize;
    }
    total == 0 || starts.is_empty() || near * 10 >= total * 6
}

/// Sources in order of preference. The first one that gives lyrics at least
/// as precise as `enough` wins; otherwise the most precise found.
pub struct Chain {
    sources: Vec<Box<dyn LyricsSource>>,
    enough: SyncKind,
}

impl Chain {
    pub fn new(sources: Vec<Box<dyn LyricsSource>>) -> Self {
        Chain { sources, enough: SyncKind::Line }
    }

    /// Keep asking later sources until one has this precision. The default
    /// is [`SyncKind::Line`]: a second service only hears about a track when the
    /// first has nothing synced for it.
    pub fn enough(mut self, enough: SyncKind) -> Self {
        self.enough = enough;
        self
    }
}

impl LyricsSource for Chain {
    fn name(&self) -> &str {
        "Lyrics"
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<Lyrics>> {
        let mut best: Option<Lyrics> = None;
        let mut error = None;
        for source in &self.sources {
            match source.fetch(query) {
                Ok(Some(l)) => {
                    // Finer timing only replaces what an earlier source
                    // gave when the two are timed against the same recording
                    let better = best.as_ref().is_none_or(|b| rank(&l) > rank(b) && same_recording(b, &l));
                    if better {
                        best = Some(l);
                    }
                    if best.as_ref().is_some_and(|b| b.sync >= self.enough) {
                        break;
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    log::warn!("lyrics: {}: {e:#}", source.name());
                    error = Some(e);
                }
            }
        }
        match (best, error) {
            (Some(l), _) => Ok(Some(l)),
            // Nothing found, and at least one source couldn't be asked
            (None, Some(e)) => Err(e),
            (None, None) => Ok(None),
        }
    }
}

// Disk cache

/// Bump when [`Lyrics`] or the way it is assembled changes, so old files
/// are fetched again
const CACHE_VERSION: u32 = 2;
/// A track without lyrics is asked about again after a day
const MISS_TTL: Duration = Duration::from_secs(24 * 3600);
/// Found lyrics are refreshed after a month (sources add timing over time)
const HIT_TTL: Duration = Duration::from_secs(30 * 24 * 3600);

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    /// Unix seconds
    fetched: u64,
    lyrics: Option<Lyrics>,
}

/// Remembers what a source said, in one small JSON file per track. Lives in
/// the user's cache directory, never in the repository.
pub struct Cached<S> {
    inner: S,
    dir: PathBuf,
}

/// `~/Library/Caches/markify/lyrics` (or the platform's cache directory)
pub fn default_cache_dir() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    if cfg!(target_os = "macos") {
        Some(home.join("Library/Caches/markify/lyrics"))
    } else {
        let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".cache"));
        Some(base.join("markify/lyrics"))
    }
}

impl<S: LyricsSource> Cached<S> {
    pub fn new(inner: S, dir: impl Into<PathBuf>) -> Self {
        Cached { inner, dir: dir.into() }
    }

    fn path(&self, query: &TrackQuery) -> Option<PathBuf> {
        Some(self.dir.join(format!("{}.json", query.track_id()?)))
    }

    fn read(&self, query: &TrackQuery) -> Option<Option<Lyrics>> {
        let bytes = std::fs::read(self.path(query)?).ok()?;
        let file: CacheFile = serde_json::from_slice(&bytes).ok()?;
        if file.version != CACHE_VERSION {
            return None;
        }
        let age = now_secs().saturating_sub(file.fetched);
        let ttl = if file.lyrics.is_some() { HIT_TTL } else { MISS_TTL };
        (age < ttl.as_secs()).then_some(file.lyrics)
    }

    fn write(&self, query: &TrackQuery, lyrics: &Option<Lyrics>) {
        let Some(path) = self.path(query) else { return };
        let file = CacheFile { version: CACHE_VERSION, fetched: now_secs(), lyrics: lyrics.clone() };
        let result = std::fs::create_dir_all(&self.dir).and_then(|_| {
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec(&file).unwrap_or_default())?;
            std::fs::rename(&tmp, &path)
        });
        if let Err(e) = result {
            log::warn!("lyrics cache: {e}");
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl<S: LyricsSource> LyricsSource for Cached<S> {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<Lyrics>> {
        if let Some(hit) = self.read(query) {
            return Ok(hit);
        }
        // Errors aren't remembered: the next open tries again
        let lyrics = self.inner.fetch(query)?;
        self.write(query, &lyrics);
        Ok(lyrics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn query() -> TrackQuery {
        TrackQuery {
            uri: "spotify:track:0abcDEF123".into(),
            title: "Harbor & Lights".into(),
            artist: "The Tidewaters".into(),
            album: "Low Tide".into(),
            duration_ms: 181_400,
        }
    }

    /// A request as the fake saw it: the URL and its headers
    type Asked = (String, Vec<(String, String)>);

    /// Answers by URL prefix and records what was asked
    #[derive(Default)]
    struct FakeHttp {
        routes: Vec<(&'static str, u16, &'static str)>,
        asked: Mutex<Vec<Asked>>,
    }

    impl Http for &FakeHttp {
        fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response> {
            self.asked.lock().unwrap().push((url.to_string(), headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()));
            let path = url.splitn(4, '/').nth(3).unwrap_or("");
            for (prefix, status, body) in &self.routes {
                if path.starts_with(prefix) {
                    return Ok(Response { status: *status, body: body.as_bytes().to_vec(), retry_after: (*status == 429).then_some(30) });
                }
            }
            Ok(Response { status: 404, body: b"{}".to_vec(), retry_after: None })
        }
    }

    #[test]
    fn track_ids() {
        assert_eq!(query().track_id(), Some("0abcDEF123"));
        for uri in ["spotify:album:abc", "spotify:track:", "spotify:track:a/b", "spotify:track:abc:extra", "nonsense"] {
            assert_eq!(TrackQuery { uri: uri.into(), ..Default::default() }.track_id(), None, "{uri}");
        }
    }

    #[test]
    fn encodes_queries() {
        assert_eq!(encode("Harbor & Lights"), "Harbor%20%26%20Lights");
        assert_eq!(encode("Beyoncé?"), "Beyonc%C3%A9%3F");
        assert_eq!(encode("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn spotify_source_parses_and_handles_missing() {
        let api = |id: &str| -> Result<Option<Vec<u8>>> {
            assert_eq!(id, "0abcDEF123");
            Ok(Some(
                br#"{"lyrics":{"syncType":"LINE_SYNCED","lines":[
                    {"startTimeMs":"1000","words":"Tide out, boots on","syllables":[],"endTimeMs":"0"},
                    {"startTimeMs":"4000","words":"Tide in, lights on","syllables":[],"endTimeMs":"0"}],
                    "provider":"MusixMatch","providerDisplayName":"Musixmatch","language":"en"}}"#
                    .to_vec(),
            ))
        };
        let l = Spotify(api).fetch(&query()).unwrap().unwrap();
        assert_eq!(l.sync, SyncKind::Line);
        assert_eq!(l.lines.len(), 2);
        assert_eq!(l.provider, "Spotify · Musixmatch");

        let none = |_: &str| -> Result<Option<Vec<u8>>> { Ok(None) };
        assert!(Spotify(none).fetch(&query()).unwrap().is_none());
        // Not a track: the API isn't asked at all
        let never = |_: &str| -> Result<Option<Vec<u8>>> { panic!("asked") };
        assert!(Spotify(never).fetch(&TrackQuery { uri: "spotify:episode:x".into(), ..query() }).unwrap().is_none());
    }

    #[test]
    fn spclient_over_http_sends_the_token() {
        let http = FakeHttp { routes: vec![("color-lyrics/v2/track/0abcDEF123", 200, r#"{"lyrics":{"syncType":"UNSYNCED","lines":[]}}"#)], ..Default::default() };
        let api = SpclientHttp::new(&http, || Ok("tok".to_string()));
        assert!(api.color_lyrics("0abcDEF123").unwrap().is_some());
        assert!(api.color_lyrics("missing").unwrap().is_none());
        let asked = http.asked.lock().unwrap();
        assert!(asked[0].0.starts_with("https://spclient.wg.spotify.com/color-lyrics/v2/track/0abcDEF123?format=json"));
        assert!(asked[0].1.contains(&("Authorization".into(), "Bearer tok".into())));
    }

    #[test]
    fn lrclib_exact_match() {
        let http = FakeHttp {
            routes: vec![(
                "api/get",
                200,
                r#"{"id":1,"trackName":"Harbor & Lights","artistName":"The Tidewaters","albumName":"Low Tide","duration":181,
                   "instrumental":false,"plainLyrics":"Tide out, boots on\nTide in, lights on",
                   "syncedLyrics":"[00:01.00] Tide out, boots on\n[00:04.00] Tide in, lights on\n[00:07.50] "}"#,
            )],
            ..Default::default()
        };
        let l = Lrclib::new(&http, "test/0").fetch(&query()).unwrap().unwrap();
        assert_eq!(l.sync, SyncKind::Line);
        assert_eq!(l.provider, "LRCLIB");
        assert_eq!(l.lines.len(), 2);
        assert_eq!(l.lines[1].end, 7_500);
        let asked = http.asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(
            asked[0].0,
            "https://lrclib.net/api/get?track_name=Harbor%20%26%20Lights&artist_name=The%20Tidewaters&album_name=Low%20Tide&duration=181"
        );
        assert!(asked[0].1.contains(&("User-Agent".into(), "test/0".into())));
    }

    #[test]
    fn lrclib_word_timed_record() {
        // serde_json escapes the YAML for the record
        let file = "version: '1.0'\nlines:\n- text: Tide out, boots on\n  start_ms: 1000\n  end_ms: 4000\n  words:\n  - text: 'Tide '\n    start_ms: 1000\n  - text: 'out, '\n    start_ms: 1500\n  - text: 'boots '\n    start_ms: 2400\n  - text: on\n    start_ms: 2900\n";
        let record = |word_sync: bool, file: &str| {
            serde_json::json!({
                "id": 1, "duration": 181, "instrumental": false, "hasWordSync": word_sync, "lyricsfile": file,
                "plainLyrics": "Tide out, boots on", "syncedLyrics": "[00:01.00] Tide out, boots on\n[00:04.00] "
            })
            .to_string()
        };
        let fetch = |body: String| {
            let body: &'static str = Box::leak(body.into_boxed_str());
            let http = FakeHttp { routes: vec![("api/get", 200, body)], ..Default::default() };
            Lrclib::new(&http, "test/0").fetch(&query()).unwrap().unwrap()
        };
        let l = fetch(record(true, file));
        assert_eq!(l.sync, SyncKind::Word);
        assert!(!l.estimated_words);
        let words = &l.lines[0].words;
        assert_eq!(words.iter().map(|w| (w.text.as_str(), w.start)).collect::<Vec<_>>(), [("Tide", 1000), ("out,", 1500), ("boots", 2400), ("on", 2900)]);

        // Not marked word-synced, or a file that doesn't read: the LRC text
        assert_eq!(fetch(record(false, file)).sync, SyncKind::Line);
        assert_eq!(fetch(record(true, ": : [")).sync, SyncKind::Line);
    }

    #[test]
    fn finer_timing_must_fit_the_same_recording() {
        let lines = |offset: u32, sync: SyncKind| {
            let mut raw = crate::assemble::Raw::new(sync, "x");
            for i in 0..8u32 {
                let start = offset + i * 4000;
                let words = if sync == SyncKind::Word { vec![crate::Word::new("la", start, start + 900), crate::Word::new("la", start + 1000, start + 1900)] } else { Vec::new() };
                raw.lines.push(crate::assemble::RawLine { start: Some(start), end: Some(start + 3500), text: "la la".into(), words, ..Default::default() });
            }
            assemble(raw, None)
        };
        let reference = lines(10_000, SyncKind::Line);
        assert!(same_recording(&reference, &lines(10_300, SyncKind::Word)), "a third of a second apart is the same take");
        assert!(!same_recording(&reference, &lines(12_000, SyncKind::Word)), "two seconds apart is another edit");

        struct Has(Lyrics);
        impl LyricsSource for Has {
            fn name(&self) -> &str {
                "has"
            }
            fn fetch(&self, _: &TrackQuery) -> Result<Option<Lyrics>> {
                Ok(Some(self.0.clone()))
            }
        }
        let chain = |other: Lyrics| Chain::new(vec![Box::new(Has(reference.clone())), Box::new(Has(other))]).enough(SyncKind::Word).fetch(&query()).unwrap().unwrap();
        assert_eq!(chain(lines(10_300, SyncKind::Word)).sync, SyncKind::Word);
        assert_eq!(chain(lines(12_000, SyncKind::Word)).sync, SyncKind::Line);
    }

    #[test]
    fn lrclib_falls_back_to_search_and_checks_the_length() {
        let http = FakeHttp {
            routes: vec![
                ("api/get", 404, r#"{"message":"Failed to find specified track","name":"TrackNotFound","statusCode":404}"#),
                (
                    "api/search",
                    200,
                    r#"[{"id":1,"duration":240,"instrumental":false,"plainLyrics":"A live take, much longer","syncedLyrics":"[00:09.00] A live take, much longer"},
                        {"id":2,"duration":182.9,"instrumental":false,"plainLyrics":"Only words here","syncedLyrics":null},
                        {"id":3,"duration":180,"instrumental":false,"plainLyrics":"Tide out","syncedLyrics":"[00:01.00] Tide out"}]"#,
                ),
            ],
            ..Default::default()
        };
        let l = Lrclib::new(&http, "test/0").fetch(&query()).unwrap().unwrap();
        assert_eq!(l.sync, SyncKind::Line);
        assert_eq!(l.lines[0].text, "Tide out");
        assert_eq!(http.asked.lock().unwrap().len(), 2);
    }

    #[test]
    fn lrclib_plain_instrumental_and_nothing() {
        let plain = FakeHttp { routes: vec![("api/get", 200, r#"{"duration":181,"instrumental":false,"plainLyrics":"One\nTwo","syncedLyrics":null}"#)], ..Default::default() };
        assert_eq!(Lrclib::new(&plain, "t").fetch(&query()).unwrap().unwrap().sync, SyncKind::Unsynced);

        let inst = FakeHttp { routes: vec![("api/get", 200, r#"{"duration":181,"instrumental":true,"plainLyrics":null,"syncedLyrics":null}"#)], ..Default::default() };
        assert!(Lrclib::new(&inst, "t").fetch(&query()).unwrap().unwrap().instrumental);

        let nothing = FakeHttp { routes: vec![("api/search", 200, "[]")], ..Default::default() };
        assert!(Lrclib::new(&nothing, "t").fetch(&query()).unwrap().is_none());
        // Without a title there is nothing to ask
        assert!(Lrclib::new(&nothing, "t").fetch(&TrackQuery { title: String::new(), ..query() }).unwrap().is_none());
    }

    #[test]
    fn lrclib_honors_retry_after() {
        let http = FakeHttp { routes: vec![("api/", 429, r#"{"name":"RateLimitExceeded"}"#)], ..Default::default() };
        let source = Lrclib::new(&http, "t");
        assert!(source.fetch(&query()).is_err());
        assert!(source.fetch(&query()).is_err());
        // The second call never left the building
        assert_eq!(http.asked.lock().unwrap().len(), 1);
    }

    struct Fixed(&'static str, Option<SyncKind>, Arc<AtomicUsize>);

    impl LyricsSource for Fixed {
        fn name(&self) -> &str {
            self.0
        }
        fn fetch(&self, _: &TrackQuery) -> Result<Option<Lyrics>> {
            self.2.fetch_add(1, Ordering::SeqCst);
            if self.0 == "broken" {
                bail!("offline");
            }
            Ok(self.1.map(|sync| Lyrics {
                sync,
                lines: vec![Default::default()],
                provider: self.0.into(),
                language: None,
                rtl: false,
                estimated_words: false,
                instrumental: false,
                colors: None,
            }))
        }
    }

    fn fixed(name: &'static str, sync: Option<SyncKind>) -> (Box<dyn LyricsSource>, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        (Box::new(Fixed(name, sync, calls.clone())), calls)
    }

    #[test]
    fn chain_stops_at_the_first_synced_answer() {
        let (a, _) = fixed("a", Some(SyncKind::Line));
        let (b, b_calls) = fixed("b", Some(SyncKind::Word));
        let l = Chain::new(vec![a, b]).fetch(&query()).unwrap().unwrap();
        assert_eq!(l.provider, "a");
        assert_eq!(b_calls.load(Ordering::SeqCst), 0, "the second service never heard about the track");

        // Asked to hold out for word timing, it goes on
        let (a, _) = fixed("a", Some(SyncKind::Line));
        let (b, _) = fixed("b", Some(SyncKind::Word));
        assert_eq!(Chain::new(vec![a, b]).enough(SyncKind::Word).fetch(&query()).unwrap().unwrap().provider, "b");
    }

    #[test]
    fn chain_upgrades_unsynced_and_survives_errors() {
        let (a, _) = fixed("a", Some(SyncKind::Unsynced));
        let (b, _) = fixed("b", Some(SyncKind::Line));
        assert_eq!(Chain::new(vec![a, b]).fetch(&query()).unwrap().unwrap().provider, "b");

        let (a, _) = fixed("a", Some(SyncKind::Unsynced));
        let (b, _) = fixed("b", None);
        assert_eq!(Chain::new(vec![a, b]).fetch(&query()).unwrap().unwrap().provider, "a");

        let (a, _) = fixed("broken", None);
        let (b, _) = fixed("b", Some(SyncKind::Line));
        assert_eq!(Chain::new(vec![a, b]).fetch(&query()).unwrap().unwrap().provider, "b");

        // Nothing anywhere is a clean "no lyrics"; nothing plus an error is an error
        let (a, _) = fixed("a", None);
        assert!(Chain::new(vec![a]).fetch(&query()).unwrap().is_none());
        let (a, _) = fixed("broken", None);
        let (b, _) = fixed("b", None);
        assert!(Chain::new(vec![a, b]).fetch(&query()).is_err());
    }

    #[test]
    fn cache_remembers_hits_and_misses_but_not_errors() {
        let dir = std::env::temp_dir().join(format!("markify-lyrics-test-{}-{}", std::process::id(), now_secs()));
        let _ = std::fs::remove_dir_all(&dir);

        let (hit, hit_calls) = fixed("a", Some(SyncKind::Line));
        let cached = Cached::new(hit, &dir);
        let first = cached.fetch(&query()).unwrap().unwrap();
        let second = cached.fetch(&query()).unwrap().unwrap();
        assert_eq!(first, second);
        assert_eq!(hit_calls.load(Ordering::SeqCst), 1);

        let other = TrackQuery { uri: "spotify:track:other1".into(), ..query() };
        let (miss, miss_calls) = fixed("m", None);
        let cached = Cached::new(miss, &dir);
        assert!(cached.fetch(&other).unwrap().is_none());
        assert!(cached.fetch(&other).unwrap().is_none());
        assert_eq!(miss_calls.load(Ordering::SeqCst), 1);

        let third = TrackQuery { uri: "spotify:track:third1".into(), ..query() };
        let (broken, broken_calls) = fixed("broken", None);
        let cached = Cached::new(broken, &dir);
        assert!(cached.fetch(&third).is_err());
        assert!(cached.fetch(&third).is_err());
        assert_eq!(broken_calls.load(Ordering::SeqCst), 2);

        // An old-format file is ignored
        std::fs::write(dir.join("0abcDEF123.json"), br#"{"version":0,"fetched":0,"lyrics":null}"#).unwrap();
        let (again, again_calls) = fixed("a", Some(SyncKind::Line));
        assert!(Cached::new(again, &dir).fetch(&query()).unwrap().is_some());
        assert_eq!(again_calls.load(Ordering::SeqCst), 1);

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
