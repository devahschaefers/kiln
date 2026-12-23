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
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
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
    /// The answer, when the source has it without asking anyone over the
    /// network: a cache that remembers, a source that is local. `None` means
    /// [`fetch`](Self::fetch) would have to go out for it. A caller can show
    /// such an answer at once and hold a real request back until the
    /// listener has stopped skipping.
    fn at_hand(&self, _query: &TrackQuery) -> Option<Option<Lyrics>> {
        None
    }
}

impl<T: LyricsSource + ?Sized> LyricsSource for Box<T> {
    fn name(&self) -> &str {
        (**self).name()
    }
    fn fetch(&self, query: &TrackQuery) -> Result<Option<Lyrics>> {
        (**self).fetch(query)
    }
    fn at_hand(&self, query: &TrackQuery) -> Option<Option<Lyrics>> {
        (**self).at_hand(query)
    }
}

impl<T: LyricsSource + ?Sized> LyricsSource for std::sync::Arc<T> {
    fn name(&self) -> &str {
        (**self).name()
    }
    fn fetch(&self, query: &TrackQuery) -> Result<Option<Lyrics>> {
        (**self).fetch(query)
    }
    fn at_hand(&self, query: &TrackQuery) -> Option<Option<Lyrics>> {
        (**self).at_hand(query)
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
        // Spotify's reply is one document, and is held to a document's size
        if too_large(&body, crate::limits::DOC_BYTES as u64, "Spotify") {
            return Ok(None);
        }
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

/// The longest reply that is read as an answer. A record with plain, synced
/// and word-timed lyrics for a long song is well under 200 KB; each of the
/// three has its own, smaller limit when it is parsed. A longer reply is
/// not lyrics, and counts as the source having none (see [`too_large`]).
pub const MAX_BODY: u64 = 1024 * 1024;

/// Whether a reply is past `limit` bytes. Such a reply is an answer, "no
/// lyrics here", and is remembered like any other: read as far as the limit
/// it was JSON cut off mid-way, which failed to parse, was remembered by
/// nobody, and was downloaded again in full by every retry.
fn too_large(body: &[u8], limit: u64, source: &str) -> bool {
    let over = body.len() as u64 > limit;
    if over {
        log::warn!("lyrics: {source}: a reply over {} KB is not read", limit / 1024);
    }
    over
}

/// A blocking HTTPS client with short timeouts ([`kiln_net::Client`])
#[cfg(feature = "http")]
pub struct Ureq(kiln_net::Client);

#[cfg(feature = "http")]
impl Default for Ureq {
    fn default() -> Self {
        Ureq(kiln_net::Client::new(kiln_net::Config {
            timeout: Some(Duration::from_secs(12)),
            connect_timeout: Some(Duration::from_secs(5)),
            // One byte past the limit says the reply was longer, without reading the rest
            max_body: MAX_BODY + 1,
            user_agent: None,
            web_only: false,
            // Statuses come back as replies: the sources decide what a 404 or a 429 means
            status_as_error: false,
        }))
    }
}

#[cfg(feature = "http")]
impl Http for Ureq {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response> {
        let resp = match self.0.get(url, headers) {
            Ok(r) => r,
            // Reading the reply failed: the I/O error as it is
            Err(e) if e.kind == kiln_net::ErrorKind::Body => return Err(e.into()),
            Err(e) => bail!("GET failed: {e}"),
        };
        let retry_after = resp.retry_after_secs();
        Ok(Response { status: resp.status, body: resp.body, retry_after })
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

/// A search is answered with at most this many records (LRCLIB sends 20)
const SEARCH_RECORDS: usize = 50;

/// The records of a search reply: the first [`SEARCH_RECORDS`] are read and
/// the rest passed over, so a megabyte of `{}` is not 350,000 records
struct Records(Vec<LrclibRecord>);

impl<'de> Deserialize<'de> for Records {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Records;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a list of records")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Records, A::Error> {
                let mut records = Vec::new();
                while records.len() < SEARCH_RECORDS {
                    match seq.next_element()? {
                        Some(record) => records.push(record),
                        None => return Ok(Records(records)),
                    }
                }
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(Records(records))
            }
        }
        deserializer.deserialize_seq(Visitor)
    }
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
            if too_large(&body, MAX_BODY, "LRCLIB") {
                return Ok(None);
            }
            let record: LrclibRecord = serde_json::from_slice(&body).context("LRCLIB: unexpected reply")?;
            return Ok(self.lyrics_of(record, query));
        }
        // Then a search (other pressings carry other album names), keeping
        // only a record of the same length
        let path = format!("/api/search?track_name={}&artist_name={}", encode(&query.title), encode(&query.artist));
        let Some(body) = self.get(&path)? else { return Ok(None) };
        if too_large(&body, MAX_BODY, "LRCLIB") {
            return Ok(None);
        }
        let Records(records) = serde_json::from_slice(&body).context("LRCLIB: unexpected search reply")?;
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
    let mut starts: Vec<u32> = reference.lines.iter().filter(|l| !l.is_interlude()).map(|l| l.start).collect();
    starts.sort_unstable();
    let mut total = 0;
    let mut near = 0;
    for l in other.lines.iter().filter(|l| l.kind == LineKind::Lead) {
        total += 1;
        // The first start not too early is the one to look at: two songs
        // of 2,000 lines are not compared line against line
        let from = starts.partition_point(|s| *s < l.start.saturating_sub(SAME_LINE_MS));
        near += starts.get(from).is_some_and(|s| *s <= l.start.saturating_add(SAME_LINE_MS)) as usize;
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
const CACHE_VERSION: u32 = 6;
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

/// The cache keeps at most this many tracks and this many bytes; past
/// either, the oldest files go first. A word-timed song is about 20 KB, so
/// the byte budget is the one that binds: roughly three thousand songs.
pub const CACHE_LIMITS: Limits = Limits { files: 5000, bytes: 64 * 1024 * 1024 };
/// One track's file is at most this large. A long word-timed song is about
/// 200 KB; lyrics that come out larger are not written (they are asked for
/// again next time), and a larger file found in the cache is neither read
/// nor kept.
pub const CACHE_ENTRY_BYTES: u64 = 512 * 1024;
/// A miss is a file this small (`{"version":…,"fetched":…,"lyrics":null}`)
const MISS_BYTES: u64 = 200;
/// The cache is tidied when a process first uses it and then every this
/// many writes
const PRUNE_EVERY: usize = 64;
/// A half-written file left by a crash is removed once it is this old
const STALE_TMP: Duration = Duration::from_secs(3600);

/// How much a cache directory may hold
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub files: usize,
    pub bytes: u64,
}

/// What [`prune`] did
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pruned {
    /// Files past their time (a day for a miss, a month for lyrics)
    pub expired: usize,
    /// Files removed, oldest first, to get under the limits, and files
    /// over [`CACHE_ENTRY_BYTES`]
    pub evicted: usize,
    pub kept: usize,
    pub kept_bytes: u64,
}

/// Tidy a cache directory: remove files past their time, then the oldest
/// until the directory is within `limits`. Ages are read from the files'
/// modification times (a file is written once, when it is fetched), so
/// nothing is opened. Only `*.json` and leftover `*.json.tmp` files are
/// touched. Slow on a big directory: call it off the UI thread.
pub fn prune(dir: &Path, now: SystemTime, limits: Limits) -> Pruned {
    let mut out = Pruned::default();
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    let mut kept: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        // A clock set back makes a file look new; that only delays its turn
        let age = now.duration_since(modified).unwrap_or_default();
        if name.ends_with(".json.tmp") {
            if age > STALE_TMP {
                std::fs::remove_file(&path).ok();
            }
            continue;
        }
        if !name.ends_with(".json") {
            continue;
        }
        // Too large to be one song: nothing reads it
        if meta.len() > CACHE_ENTRY_BYTES {
            if std::fs::remove_file(&path).is_ok() {
                out.evicted += 1;
            }
            continue;
        }
        let ttl = if meta.len() <= MISS_BYTES { MISS_TTL } else { HIT_TTL };
        if age >= ttl {
            if std::fs::remove_file(&path).is_ok() {
                out.expired += 1;
            }
            continue;
        }
        kept.push((modified, meta.len(), path));
    }
    // Oldest first out, until both limits hold
    kept.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
    let mut bytes: u64 = kept.iter().map(|k| k.1).sum();
    let mut files = kept.len();
    for (_, size, path) in &kept {
        if files <= limits.files && bytes <= limits.bytes {
            break;
        }
        // A file that can't be removed is still there: it stays in the count
        if std::fs::remove_file(path).is_ok() {
            out.evicted += 1;
            files -= 1;
            bytes = bytes.saturating_sub(*size);
        }
    }
    out.kept = files;
    out.kept_bytes = bytes;
    out
}

/// Remembers what a source said, in one small JSON file per track. Lives in
/// the user's cache directory, never in the repository. The directory is
/// tidied on a thread of its own (see [`prune`]) when the cache is first
/// used and every [`PRUNE_EVERY`] writes after that.
pub struct Cached<S> {
    inner: S,
    dir: PathBuf,
    limits: Limits,
    /// Writes since the cache was made; `usize::MAX` until its first use
    writes: AtomicUsize,
    pruning: Arc<AtomicBool>,
    /// True once nothing may be written any more; held while writing
    closed: Arc<Mutex<bool>>,
}

/// Stops a [`Cached`] source from writing (see [`Cached::closer`])
#[derive(Clone)]
pub struct CacheCloser(Arc<Mutex<bool>>);

impl CacheCloser {
    /// Nothing is written from now on. A write on its way finishes first,
    /// so the directory can be deleted after this.
    pub fn close(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    }
}

/// `~/Library/Caches/markify/lyrics` (or the platform's cache directory)
pub fn default_cache_dir() -> Option<PathBuf> {
    // markify_core::session::DIRS (this crate doesn't depend on markify-core);
    // none when HOME is unset
    let home = kiln_core::dirs::home()?;
    Some(kiln_core::dirs::AppDirs::new("markify").cache_dir_in(&home).join("lyrics"))
}

impl<S: LyricsSource> Cached<S> {
    pub fn new(inner: S, dir: impl Into<PathBuf>) -> Self {
        Cached { inner, dir: dir.into(), limits: CACHE_LIMITS, writes: AtomicUsize::new(usize::MAX), pruning: Arc::new(AtomicBool::new(false)), closed: Arc::default() }
    }

    /// What ends this cache's writing (sign-out)
    pub fn closer(&self) -> CacheCloser {
        CacheCloser(self.closed.clone())
    }

    /// Keep the directory within `limits` instead of [`CACHE_LIMITS`]
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Tidy the directory in the background, unless that is already running
    fn tidy(&self) {
        if self.pruning.swap(true, Ordering::SeqCst) {
            return;
        }
        let (dir, limits, pruning) = (self.dir.clone(), self.limits, self.pruning.clone());
        let spawned = std::thread::Builder::new().name("lyrics-cache-prune".into()).spawn(move || {
            let done = prune(&dir, SystemTime::now(), limits);
            if done.expired + done.evicted > 0 {
                log::debug!("lyrics cache: {} expired, {} evicted, {} kept ({} KB)", done.expired, done.evicted, done.kept, done.kept_bytes / 1024);
            }
            pruning.store(false, Ordering::SeqCst);
        });
        if spawned.is_err() {
            self.pruning.store(false, Ordering::SeqCst);
        }
    }

    fn path(&self, query: &TrackQuery) -> Option<PathBuf> {
        Some(self.dir.join(format!("{}.json", query.track_id()?)))
    }

    fn read(&self, query: &TrackQuery) -> Option<Option<Lyrics>> {
        let path = self.path(query)?;
        // Looked at before it is read: a file this large is not one song
        if std::fs::metadata(&path).ok()?.len() > CACHE_ENTRY_BYTES {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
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
        let bytes = serde_json::to_vec(&file).unwrap_or_default();
        if bytes.len() as u64 > CACHE_ENTRY_BYTES {
            log::warn!("lyrics cache: {} KB for one track is not kept ({})", bytes.len() / 1024, query.uri);
            return;
        }
        let closed = self.closed.lock().unwrap_or_else(|e| e.into_inner());
        if *closed {
            return;
        }
        let result = std::fs::create_dir_all(&self.dir).and_then(|_| {
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, bytes)?;
            std::fs::rename(&tmp, &path)
        });
        if let Err(e) = result {
            log::warn!("lyrics cache: {e}");
        }
    }
}

use kiln_core::time::now_secs;

impl<S: LyricsSource> LyricsSource for Cached<S> {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn fetch(&self, query: &TrackQuery) -> Result<Option<Lyrics>> {
        // The first use in a process tidies what earlier runs left behind
        if self.writes.compare_exchange(usize::MAX, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            self.tidy();
        }
        if let Some(hit) = self.read(query) {
            return Ok(hit);
        }
        // Errors aren't remembered: the next open tries again
        let lyrics = self.inner.fetch(query)?;
        self.write(query, &lyrics);
        if (self.writes.fetch_add(1, Ordering::SeqCst) + 1).is_multiple_of(PRUNE_EVERY) {
            self.tidy();
        }
        Ok(lyrics)
    }

    fn at_hand(&self, query: &TrackQuery) -> Option<Option<Lyrics>> {
        self.read(query).or_else(|| self.inner.at_hand(query))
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
    fn a_search_reads_its_first_records_only() {
        let record = |id: usize| format!(r#"{{"id":{id},"duration":181,"plainLyrics":"Record {id}","syncedLyrics":null}}"#);
        let reply = |n: usize| -> &'static str { Box::leak(format!("[{}]", (0..n).map(record).collect::<Vec<_>>().join(",")).into_boxed_str()) };
        let first = |body: &'static str| {
            let http = FakeHttp { routes: vec![("api/search", 200, body)], ..Default::default() };
            Lrclib::new(&http, "t").fetch(&query()).unwrap().map(|l| l.lines[0].text.clone())
        };
        // Equal records: the last of them wins, so which were read shows
        assert_eq!(first(reply(3)).as_deref(), Some("Record 2"));
        assert_eq!(first(reply(SEARCH_RECORDS + 30)).as_deref(), Some(format!("Record {}", SEARCH_RECORDS - 1).as_str()));
        assert_eq!(first("[]"), None);
        // What follows the records that are read still has to be JSON
        let http = FakeHttp { routes: vec![("api/search", 200, "[{},")], ..Default::default() };
        assert!(Lrclib::new(&http, "t").fetch(&query()).is_err());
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

    fn scratch_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("markify-lyrics-{tag}-{}-{}", std::process::id(), now_secs()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A cache file of `bytes` bytes last written `age` ago
    fn aged(dir: &Path, name: &str, bytes: usize, age: Duration) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, vec![b' '; bytes]).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
        path
    }

    const HOUR: Duration = Duration::from_secs(3600);
    const DAY: Duration = Duration::from_secs(24 * 3600);

    #[test]
    fn a_closed_cache_still_answers_but_writes_nothing() {
        let dir = scratch_dir("closed");
        let calls = Arc::new(AtomicUsize::new(0));
        let cached = Cached::new(Fixed("a", Some(SyncKind::Line), calls), &dir);
        let closer = cached.closer();
        assert!(cached.fetch(&query()).unwrap().is_some());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        // Signed out: the folder is deleted, and a late answer doesn't bring it back
        closer.close();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(cached.fetch(&query()).unwrap().is_some());
        assert!(!dir.exists());
    }

    #[test]
    fn prune_removes_what_has_expired() {
        let dir = scratch_dir("expiry");
        let roomy = Limits { files: 100, bytes: 1 << 30 };
        let fresh_miss = aged(&dir, "a.json", 40, HOUR);
        let old_miss = aged(&dir, "b.json", 40, DAY + HOUR);
        let fresh_hit = aged(&dir, "c.json", 9000, DAY * 29);
        let old_hit = aged(&dir, "d.json", 9000, DAY * 31);
        let new_tmp = aged(&dir, "e.json.tmp", 10, Duration::from_secs(60));
        let old_tmp = aged(&dir, "f.json.tmp", 10, HOUR * 2);
        // Not the cache's: left alone however old
        let stranger = aged(&dir, "notes.txt", 10, DAY * 400);
        std::fs::create_dir(dir.join("sub.json")).unwrap();

        let done = prune(&dir, SystemTime::now(), roomy);
        assert_eq!(done, Pruned { expired: 2, evicted: 0, kept: 2, kept_bytes: 9040 });
        for kept in [&fresh_miss, &fresh_hit, &new_tmp, &stranger] {
            assert!(kept.exists(), "{kept:?} stays");
        }
        for gone in [&old_miss, &old_hit, &old_tmp] {
            assert!(!gone.exists(), "{gone:?} goes");
        }
        assert!(dir.join("sub.json").is_dir());
        // Nothing left to do the second time
        assert_eq!(prune(&dir, SystemTime::now(), roomy), Pruned { expired: 0, evicted: 0, kept: 2, kept_bytes: 9040 });
        // A directory that isn't there is not an error
        assert_eq!(prune(&dir.join("missing"), SystemTime::now(), roomy), Pruned::default());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn prune_keeps_the_cache_within_its_limits_oldest_out_first() {
        let dir = scratch_dir("limits");
        let files: Vec<PathBuf> = (0..10).map(|i| aged(&dir, &format!("t{i}.json"), 1000, HOUR * (10 - i))).collect();
        // By count: the four oldest go
        let done = prune(&dir, SystemTime::now(), Limits { files: 6, bytes: 1 << 30 });
        assert_eq!(done, Pruned { expired: 0, evicted: 4, kept: 6, kept_bytes: 6000 });
        assert!(files[..4].iter().all(|f| !f.exists()) && files[4..].iter().all(|f| f.exists()));
        // By bytes: room for three and a half files keeps three
        let done = prune(&dir, SystemTime::now(), Limits { files: 100, bytes: 3500 });
        assert_eq!(done, Pruned { expired: 0, evicted: 3, kept: 3, kept_bytes: 3000 });
        assert!(files[..7].iter().all(|f| !f.exists()) && files[7..].iter().all(|f| f.exists()));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn prune_counts_only_what_it_removed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch_dir("stuck");
        let files: Vec<PathBuf> = (0..5).map(|i| aged(&dir, &format!("t{i}.json"), 1000, HOUR * (5 - i))).collect();
        // Nothing can be removed from a directory that can't be written to
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let done = prune(&dir, SystemTime::now(), Limits { files: 2, bytes: 1 << 30 });
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        if files.iter().all(|f| f.exists()) {
            // The files are all still there, and the count says so
            assert_eq!(done, Pruned { expired: 0, evicted: 0, kept: 5, kept_bytes: 5000 });
        } else {
            // Run as a user the permissions don't bind: the removals were real
            assert_eq!(done, Pruned { expired: 0, evicted: 3, kept: 2, kept_bytes: 2000 });
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_cache_has_at_hand_what_it_remembers() {
        let dir = scratch_dir("at-hand");
        let (source, calls) = fixed("a", Some(SyncKind::Line));
        let cached = Cached::new(source, &dir);
        // Not yet fetched: nothing at hand, and looking asks nobody
        assert!(cached.at_hand(&query()).is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let fetched = cached.fetch(&query()).unwrap();
        assert_eq!(cached.at_hand(&query()), Some(fetched));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // A miss is remembered too
        let other = TrackQuery { uri: "spotify:track:other1".into(), ..query() };
        let (miss, _) = fixed("m", None);
        let cached = Cached::new(miss, &dir);
        cached.fetch(&other).unwrap();
        assert_eq!(cached.at_hand(&other), Some(None));
        // A chain of network sources has nothing at hand
        assert!(Chain::new(Vec::new()).at_hand(&query()).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_reply_over_the_limit_is_no_lyrics_and_is_remembered() {
        // Valid JSON, and too long to be a song's record
        let long: &'static str = Box::leak(format!(r#"{{"duration":181,"plainLyrics":"{}"}}"#, "la ".repeat(MAX_BODY as usize / 3 + 1)).into_boxed_str());
        assert!(long.len() as u64 > MAX_BODY);
        let dir = scratch_dir("too-large");
        for route in ["api/get", "api/search"] {
            let http = FakeHttp { routes: vec![(route, 200, long)], ..Default::default() };
            let track = TrackQuery { uri: format!("spotify:track:{}", route.replace('/', "")), ..query() };
            let cached = Cached::new(Lrclib::new(&http, "t"), &dir);
            assert!(cached.fetch(&track).unwrap().is_none(), "{route}: an answer, not an error");
            let asked = http.asked.lock().unwrap().len();
            // The second time nobody is asked: the miss was written down
            assert!(cached.fetch(&track).unwrap().is_none());
            assert_eq!(cached.at_hand(&track), Some(None));
            assert_eq!(http.asked.lock().unwrap().len(), asked, "{route}: downloaded again");
        }
        // The same from Spotify, whichever way the body came
        let calls = AtomicUsize::new(0);
        let api = |_: &str| -> Result<Option<Vec<u8>>> {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Some(vec![b' '; MAX_BODY as usize + 1]))
        };
        let cached = Cached::new(Spotify(api), &dir);
        let track = TrackQuery { uri: "spotify:track:fromspotify".into(), ..query() };
        assert!(cached.fetch(&track).unwrap().is_none());
        assert!(cached.fetch(&track).unwrap().is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // For Spotify the limit is a document's; a reply of exactly that
        // is still read (and here, is not JSON)
        let api = |_: &str| -> Result<Option<Vec<u8>>> { Ok(Some(vec![b' '; crate::limits::DOC_BYTES + 1])) };
        assert!(Spotify(api).fetch(&query()).unwrap().is_none());
        let api = |_: &str| -> Result<Option<Vec<u8>>> { Ok(Some(vec![b' '; crate::limits::DOC_BYTES])) };
        assert!(Spotify(api).fetch(&query()).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_worst_record_is_answered_within_the_bound() {
        // Everything one reply can hold at once: a word-timed lyricsfile
        // with as much structure as is read, every line of it past the end
        // of the track, so the synced text is read as well, and that is one
        // line of 300 words under 32 stamps for as long as it may go on
        let file = format!("lines:\n- text: a\n  start_ms: 900000\n  words:\n{}", "  - {text: a, start_ms: 900000}\n".repeat(crate::limits::LYRICSFILE_MARKS / 7 - 8));
        let stamped = format!("{}{}\n", "[1:1]".repeat(crate::limits::STAMPS_PER_LINE), "a ".repeat(crate::limits::WORDS_PER_LINE));
        let synced = stamped.repeat((crate::limits::DOC_BYTES - 1024) / stamped.len());
        let plain = "la ".repeat(130_000);
        let record = serde_json::json!({"duration": 181, "hasWordSync": true, "lyricsfile": file, "syncedLyrics": synced, "plainLyrics": plain}).to_string();
        assert!(record.len() as u64 > MAX_BODY * 3 / 4 && record.len() as u64 <= MAX_BODY, "{} KB", record.len() / 1024);
        assert_eq!(crate::lyricsfile::parse(&file, "t").unwrap().sync, SyncKind::Word, "the lyricsfile is read");
        let http = FakeHttp { routes: vec![("api/get", 200, Box::leak(record.into_boxed_str()))], ..Default::default() };
        let source = Lrclib::new(&http, "t");

        // 50 ms in a release build, ten times that in a debug one; the
        // quickest of three runs, since tests share the machine
        let bound = Duration::from_millis(if cfg!(debug_assertions) { 500 } else { 50 });
        let mut quickest = Duration::MAX;
        for _ in 0..3 {
            let started = Instant::now();
            let lyrics = source.fetch(&query()).unwrap().expect("the synced text");
            quickest = quickest.min(started.elapsed());
            // Timed only as lines: the words are the text's
            let words: usize = lyrics.lines.iter().map(|l| crate::derive::token_count(&l.text)).sum();
            assert!(lyrics.lines.len() <= crate::limits::LINES && words <= crate::limits::WORDS, "{} lines, {words} words", lyrics.lines.len());
            assert_eq!(words, crate::limits::WORDS / crate::limits::WORDS_PER_LINE * crate::limits::WORDS_PER_LINE);
        }
        println!("the worst record: {quickest:?}");
        assert!(quickest <= bound, "took {quickest:?}");
    }

    /// Lyrics of `lines` lines of ten words
    /// A word-timed song of `lines` lines of ten words
    fn song(lines: usize) -> Lyrics {
        let mut raw = crate::assemble::Raw::new(SyncKind::Word, "x");
        let words = "one two three four five six seven eight nine ten".split(' ');
        raw.lines = (0..lines as u32).map(|i| crate::assemble::RawLine { start: Some(i * 3000), words: words.clone().zip(0..).map(|(w, k)| crate::Word::new(w, i * 3000 + k * 250, i * 3000 + k * 250 + 200)).collect(), ..Default::default() }).collect();
        assemble(raw, None)
    }

    struct Has(Lyrics, Arc<AtomicUsize>);

    impl LyricsSource for Has {
        fn name(&self) -> &str {
            "has"
        }
        fn fetch(&self, _: &TrackQuery) -> Result<Option<Lyrics>> {
            self.1.fetch_add(1, Ordering::SeqCst);
            Ok(Some(self.0.clone()))
        }
    }

    #[test]
    fn lyrics_too_large_for_one_file_are_not_cached() {
        let dir = scratch_dir("entry-size");
        let calls = Arc::new(AtomicUsize::new(0));
        // A long song is kept: 300 lines of ten words
        let long = song(300);
        let cached = Cached::new(Has(long.clone(), calls.clone()), &dir);
        assert_eq!(cached.fetch(&query()).unwrap().as_ref(), Some(&long));
        let size = std::fs::metadata(dir.join("0abcDEF123.json")).unwrap().len();
        assert!(size > 100 * 1024 && size <= CACHE_ENTRY_BYTES, "{size}");
        assert_eq!(cached.at_hand(&query()), Some(Some(long)));

        // As much as a song may hold is past what one file may: handed on, not written
        let huge = song(crate::limits::LINES);
        assert!(serde_json::to_vec(&huge).unwrap().len() as u64 > CACHE_ENTRY_BYTES);
        let other = TrackQuery { uri: "spotify:track:huge1".into(), ..query() };
        let cached = Cached::new(Has(huge.clone(), calls.clone()), &dir);
        assert_eq!(cached.fetch(&other).unwrap().as_ref(), Some(&huge));
        assert!(!dir.join("huge1.json").exists() && !dir.join("huge1.json.tmp").exists());
        assert!(cached.at_hand(&other).is_none());

        // A file that large left by an earlier version is not read, and the
        // next tidy removes it whatever its age
        let left = dir.join("huge1.json");
        std::fs::write(&left, serde_json::to_vec(&CacheFile { version: CACHE_VERSION, fetched: now_secs(), lyrics: Some(huge) }).unwrap()).unwrap();
        assert!(cached.at_hand(&other).is_none());
        let before = calls.load(Ordering::SeqCst);
        cached.fetch(&other).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), before + 1, "asked again, not read back");
        std::fs::write(&left, vec![b' '; CACHE_ENTRY_BYTES as usize + 1]).unwrap();
        let done = prune(&dir, SystemTime::now(), CACHE_LIMITS);
        assert_eq!((done.evicted, done.kept), (1, 1));
        assert!(!left.exists() && dir.join("0abcDEF123.json").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// One real request to LRCLIB about a well-known song, through the real
    /// HTTPS client. Prints counts, never text. Run by hand:
    /// `cargo test -p markify-lyrics lrclib_live -- --ignored --nocapture`
    #[cfg(feature = "http")]
    #[test]
    #[ignore = "needs the network"]
    fn lrclib_live() {
        let source = Lrclib::new(Ureq::default(), "lyrics-client/0.1");
        let known = TrackQuery {
            uri: "spotify:track:4PTG3Z6ehGkBFwjybzWkR8".into(),
            title: "Never Gonna Give You Up".into(),
            artist: "Rick Astley".into(),
            album: "Whenever You Need Somebody".into(),
            duration_ms: 213_573,
        };
        let found = source.fetch(&known).expect("the request").expect("a record for a well-known song");
        println!("found: {:?}, {} lines", found.sync, found.lines.len());
        assert!(found.lines.len() > 10 && found.is_synced());
        // A 404 is an answer, not an error
        let unknown = TrackQuery { title: "Zzqx Vrrt Nonesuch 7781".into(), artist: "Qqpl Wxyz 4410".into(), album: String::new(), ..known };
        let missing = source.fetch(&unknown).expect("a 404 is not a failure");
        println!("missing: {}", if missing.is_some() { "found" } else { "none" });
        assert!(missing.is_none());
    }

    #[test]
    fn the_cache_tidies_itself_on_first_use() {
        let dir = scratch_dir("tidy");
        let stale = aged(&dir, "stale000.json", 9000, DAY * 40);
        let (source, _) = fixed("a", Some(SyncKind::Line));
        let cached = Cached::new(source, &dir).limits(Limits { files: 50, bytes: 1 << 20 });
        cached.fetch(&query()).unwrap();
        // The prune runs on its own thread
        for _ in 0..200 {
            if !stale.exists() && !cached.pruning.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!stale.exists(), "the expired file is gone");
        assert!(dir.join("0abcDEF123.json").exists(), "the new one is kept");
        std::fs::remove_dir_all(&dir).ok();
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
