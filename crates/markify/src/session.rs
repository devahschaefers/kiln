//! Which library and which player this run gets: the fixture library with a
//! silent simulated player (`MARKIFY_FIXTURE=1`), or the owner's account.
//!
//! A live run never waits for Spotify before the window opens. The source
//! and the player backend connect on first use, on their own threads
//! ([`LiveSource`], [`LazyBackend`]), and share one connection
//! ([`Shared`]). Until then the window shows its loading state; if
//! connecting fails, each caller gets the error and the next call tries
//! again.
//!
//! What goes wrong is told in the owner's terms ([`Problem`]): offline,
//! signed out, rate limited. Whether anything can make sound is
//! [`Playback`]: browsing, search and the queue work without it.
//!
//! Fixture runs can stage the live states for screenshots and tests:
//!
//! * `MARKIFY_FIXTURE_DELAY=<ms>`: loading the library takes this long
//! * `MARKIFY_FIXTURE_PAGE_DELAY=<ms>`: so does every page and search
//! * `MARKIFY_FIXTURE_FAIL=offline|signedout|ratelimited|<text>`: every
//!   library call fails this way; `firstrun` starts as if this Mac had
//!   never signed in
//! * `MARKIFY_FIXTURE_FAIL_PART=albums|artists`: only that part of the
//!   library fails (offline), for the partial-failure line
//! * `MARKIFY_FIXTURE_EMPTY=1`: a new account with nothing saved
//! * `MARKIFY_FIXTURE_LONG=1`: the worst cases for layout: the second
//!   playlist's name runs 200 characters, the first saved album runs four
//!   hours with long titles and four artists per song
//! * `MARKIFY_FIXTURE_BIG=<n>`: Liked Songs and the first playlist hold `n`
//!   songs each, and there are `n / 4` saved albums and `n / 20` playlists
//!   (copies), for measuring long lists (see docs/performance.md)
//! * `MARKIFY_FIXTURE_PLAYBACK=setup`: no playback engine is set up
//! * `MARKIFY_REMOTE_FIXTURE=playing|paused|none`: the account plays a
//!   fixture song on a phone called "Pixel 9" (playing or paused, 37% in),
//!   or nothing anywhere: the bar's "Playing on" state, with no network
//! * `MARKIFY_FIXTURE_MIRROR=1` (screenshot builds): the UI reads a
//!   throwaway library mirror that syncs from the library's fake Spotify
//!
//! A live run reads the owner's library from the local mirror and syncs it
//! in the background; `MARKIFY_NO_SYNC=1` skips the sync (agents' live
//! runs: a first sync is about 420 requests).
//!
//! Live runs play nothing until an engine is set up: Spotify refuses
//! librespot's audio keys for this account, and the Soloist engine is still
//! coming. `MARKIFY_ENGINE=librespot` tries librespot anyway (null sink
//! unless `MARKIFY_AUDIO=1`).

use markify_core::api::Live;
use markify_core::artwork::Artwork;
use markify_core::engine;
use markify_core::player::{Backend, BackendEvent, EventSink, SimBackend};
use markify_core::session::Session;
use markify_core::{fixture::Fixture, Source, Track};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub type MakeBackend = Box<dyn FnOnce(EventSink) -> Box<dyn Backend> + Send>;

pub enum Mode {
    Fixture,
    Live,
    /// No account: the reason, shown on the empty pages
    SignedOut(String),
}

/// Whether Markify can make sound right now
#[derive(Clone, Debug, PartialEq)]
pub enum Playback {
    Ready,
    /// No playback engine is set up yet. Browsing, search and queueing
    /// still work; pressing play says what's needed. `steps` are shown on
    /// the "Set up playback" page, in order.
    NeedsSetup { reason: String, steps: Vec<SetupStep> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetupStep {
    pub title: String,
    pub detail: String,
    pub done: bool,
}

pub struct Start {
    pub mode: Mode,
    pub source: Arc<dyn Source>,
    pub make_backend: MakeBackend,
    pub playback: Playback,
    /// Where real covers come from (live runs)
    pub art: Option<crate::art::Fetch>,
    /// The local mirror of the library, when there is one: the UI reads it,
    /// a background sync keeps it current
    pub mirror: Option<crate::mirror::Mirror>,
    /// Live runs: the full engine check (it asks Spotify for an audio key,
    /// about a second), run off the UI thread once the window is up; its
    /// answer replaces `playback`
    pub engine_check: Option<EngineCheck>,
    /// Spotify Connect's controller, for "Playing on Kitchen" in the bar.
    /// Live runs without `MARKIFY_NO_SYNC`, and fixture runs with
    /// `MARKIFY_REMOTE_FIXTURE=playing|paused|none` (a pretend Spotify).
    pub elsewhere: Option<markify_core::connect::Connect>,
}

pub type EngineCheck = Box<dyn FnOnce() -> Playback + Send>;

fn env_set(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty() && v != "0")
}

pub fn fixture_requested() -> bool {
    env_set("MARKIFY_FIXTURE").is_some()
}

pub fn start() -> Start {
    if fixture_requested() && env_set("MARKIFY_FIXTURE_FAIL").as_deref() == Some("firstrun") {
        return signed_out();
    }
    if fixture_requested() {
        let fixture: Arc<dyn Source> = Arc::new(Fixture::generate(1));
        let staged = Staged {
            inner: fixture,
            delay: env_set("MARKIFY_FIXTURE_DELAY").and_then(|v| v.parse().ok()).map(Duration::from_millis),
            page_delay: env_set("MARKIFY_FIXTURE_PAGE_DELAY").and_then(|v| v.parse().ok()).map(Duration::from_millis),
            fail: env_set("MARKIFY_FIXTURE_FAIL"),
            fail_part: env_set("MARKIFY_FIXTURE_FAIL_PART"),
            empty: env_set("MARKIFY_FIXTURE_EMPTY").is_some(),
            long: env_set("MARKIFY_FIXTURE_LONG").is_some(),
            big: env_set("MARKIFY_FIXTURE_BIG").and_then(|v| v.parse().ok()),
        };
        let source: Arc<dyn Source> = if staged.is_plain() { staged.inner } else { Arc::new(staged) };
        let (source, mirror) = fixture_mirror(source);
        let playback = match env_set("MARKIFY_FIXTURE_PLAYBACK").as_deref() {
            Some("setup") => example_setup(),
            _ => Playback::Ready,
        };
        let elsewhere = env_set("MARKIFY_REMOTE_FIXTURE").and_then(|mode| {
            let album = fixture_remote_album(source.as_ref())?;
            crate::elsewhere::fixture_connect(&mode, &album, fixture_resolve(source.clone()))
        });
        return Start {
            mode: Mode::Fixture,
            source,
            make_backend: Box::new(|sink| Box::new(SimBackend::new(sink))),
            playback,
            art: None,
            mirror,
            engine_check: None,
            elsewhere,
        };
    }
    // Only whether the file is there: its contents are librespot's alone
    if !markify_core::session::support_dir().join("credentials.json").exists() {
        return signed_out();
    }
    live()
}

/// `MARKIFY_FIXTURE_MIRROR=1` (screenshot builds): the UI reads a throwaway
/// mirror that syncs from the library's fake Spotify, to see the sync and
/// the reload without touching the owner's account
#[cfg(feature = "screenshots")]
fn fixture_mirror(source: Arc<dyn Source>) -> (Arc<dyn Source>, Option<crate::mirror::Mirror>) {
    use markify_library::fake::{synthetic, FakeClient, FakeSpotify, SyntheticSpec};
    if env_set("MARKIFY_FIXTURE_MIRROR").is_none() {
        return (source, None);
    }
    let dir = std::env::temp_dir();
    // Earlier runs' mirrors (each run has its own)
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().starts_with("markify-fixture-mirror-") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let path = dir.join(format!("markify-fixture-mirror-{}.sqlite3", std::process::id()));
    let Ok(m) = crate::mirror::MirrorSource::open(&path, source.clone()) else { return (source, None) };
    let m = Arc::new(m);
    // MARKIFY_FIXTURE_SYNC_DELAY=<ms> holds the sync back, to see it under way
    let delay = env_set("MARKIFY_FIXTURE_SYNC_DELAY").and_then(|v| v.parse().ok()).map(Duration::from_millis);
    let start: Arc<dyn Fn() -> crate::mirror::SyncHandle + Send + Sync> = Arc::new(move || {
        let path = path.clone();
        crate::mirror::app_side::start_sync_from(path, move || {
            if let Some(d) = delay {
                std::thread::sleep(d);
            }
            let spec = SyntheticSpec { tracks: 600, playlists: 24, saved_albums: 12, followed_artists: 12, plays: 30, ..Default::default() };
            // Lives as long as the run: the fake client borrows it
            let api: &'static FakeSpotify = Box::leak(Box::new(FakeSpotify::new(synthetic(&spec))));
            Ok(Box::new(FakeClient(api)) as Box<dyn markify_library::TypedLibrarySource>)
        })
    });
    (m.clone() as Arc<dyn Source>, Some(crate::mirror::Mirror { source: m, start }))
}

#[cfg(not(feature = "screenshots"))]
fn fixture_mirror(source: Arc<dyn Source>) -> (Arc<dyn Source>, Option<crate::mirror::Mirror>) {
    (source, None)
}

/// No sign-in on this Mac yet
fn signed_out() -> Start {
    Start {
        mode: Mode::SignedOut("Sign in to Spotify once, then reopen Markify.".into()),
        source: Arc::new(Empty),
        make_backend: Box::new(|sink| Box::new(SimBackend::new(sink))),
        playback: Playback::Ready,
        art: None,
        mirror: None,
        engine_check: None,
        elsewhere: None,
    }
}

/// The owner's account: library, search and covers live; playback once an
/// engine is set up
fn live() -> Start {
    let session: Arc<Shared<Session>> = Arc::new(Shared::new(Session::connect_default));
    // Lyrics read through the same session (views/lyrics.rs)
    crate::views::lyrics::use_session(session.clone());
    let live = {
        let session = session.clone();
        Arc::new(Shared::new(move || Ok(Live::new(session.get()?))))
    };
    // Which engine plays (librespot if Spotify grants it keys, else Soloist
    // once it's set up), decided once: by the UI's check at launch or the
    // first play, whichever comes first. Neither starts Soloist; the first
    // play through it does.
    let status: Arc<std::sync::OnceLock<engine::Status>> = Arc::default();
    let check_engine = {
        let (session, status) = (session.clone(), status.clone());
        move || -> anyhow::Result<(Session, engine::Status)> {
            let s = session.get()?;
            let st = status.get_or_init(|| engine::check(&s)).clone();
            log::info!("[engine] {}", st.engine.map_or("none", engine::Engine::name));
            Ok((s, st))
        }
    };
    let engine_check: EngineCheck = {
        let check_engine = check_engine.clone();
        Box::new(move || match check_engine() {
            Ok((_, st)) => playback_for(&st),
            // Not signed in or offline: the local answer stands
            Err(e) => {
                log::warn!("[engine] couldn't check: {e:#}");
                live_setup()
            }
        })
    };
    let make_backend: MakeBackend = Box::new(move |sink| {
        Box::new(LazyBackend::new(
            sink,
            Box::new(move |sink| {
                let (s, st) = check_engine()?;
                Ok(engine::backend(&s, &st, None)(sink))
            }),
        ))
    });
    // What plays on the owner's other devices, through Spotify Connect's
    // hidden controller. Not on an agent's run (MARKIFY_NO_SYNC keeps those
    // off the account: registering is a write).
    let elsewhere = if env_set("MARKIFY_NO_SYNC").is_some() {
        None
    } else {
        use markify_core::connect::{link, Connect, Options};
        let get = session.clone();
        let link = link::LiveLink::lazy(Box::new(move || get.get()));
        let resolve: markify_core::connect::Resolve = {
            let live = live.clone();
            Arc::new(move |uris: &[String]| match live.get().and_then(|l| l.metadata().tracks(uris)) {
                Ok(tracks) => tracks,
                Err(e) => {
                    log::warn!("[connect] looking up {} songs: {e:#}", uris.len());
                    Vec::new()
                }
            })
        };
        Some(Connect::start(Arc::new(link), Options { device_id: link::observer_id(), resolve: Some(resolve) }))
    };
    // Covers through the core's disk cache; it calls back on its fetcher
    // threads, or at once (from memory, or with None for no art)
    let art: crate::art::Fetch = Arc::new(|art, px, done| Artwork::global().get(art, px, done));
    // The mirror: one handle for the UI, opened here on the main path
    // before any sync thread opens its own. Without it, everything is live.
    let live_source: Arc<dyn Source> = Arc::new(LiveSource { live: live.clone() });
    let (source, mirror) = match crate::mirror::MirrorSource::open(&crate::mirror::library_path(), live_source.clone()) {
        Ok(m) => {
            let m = Arc::new(m);
            let start: Arc<dyn Fn() -> crate::mirror::SyncHandle + Send + Sync> = Arc::new(move || {
                let live = live.clone();
                crate::mirror::start_sync(crate::mirror::library_path(), move || live.get())
            });
            (m.clone() as Arc<dyn Source>, Some(crate::mirror::Mirror { source: m, start }))
        }
        Err(e) => {
            log::warn!("library mirror unavailable, reading Spotify directly: {e}");
            (live_source, None)
        }
    };
    Start {
        mode: Mode::Live,
        source,
        make_backend,
        playback: live_setup(),
        art: Some(art),
        mirror,
        engine_check: Some(engine_check),
        elsewhere,
    }
}

/// The album `MARKIFY_REMOTE_FIXTURE` plays "on a phone" (its third song:
/// one that isn't the bar's resume suggestion)
fn fixture_remote_album(source: &dyn Source) -> Option<markify_core::model::Album> {
    let albums = source.saved_albums().ok()?;
    albums.iter().skip(2).chain(albums.iter()).find_map(|a| source.album(&a.uri).ok().filter(|a| a.tracks.len() > 2))
}

/// Looks fixture songs up by URI (every saved album's and liked song)
fn fixture_resolve(source: Arc<dyn Source>) -> markify_core::connect::Resolve {
    Arc::new(move |uris: &[String]| {
        let mut all: Vec<markify_core::model::Track> = source.playlist(markify_core::model::LIKED_SONGS).map(|p| p.tracks).unwrap_or_default();
        for a in source.saved_albums().unwrap_or_default() {
            all.extend(source.album(&a.uri).map(|a| a.tracks).unwrap_or_default());
        }
        uris.iter().filter_map(|u| all.iter().find(|t| &t.uri == u).cloned()).collect()
    })
}

/// What playback needs at launch, from this Mac alone (Soloist's binary,
/// the Keychain, the pairing note): no network. The engine check refines it.
fn live_setup() -> Playback {
    if env_set("MARKIFY_ENGINE").as_deref() == Some("librespot") {
        return Playback::Ready;
    }
    playback_for(&engine::decide(engine::SoloistSetup::read()))
}

/// The engine's verdict as the UI's playback state
fn playback_for(status: &engine::Status) -> Playback {
    if status.ready() {
        return Playback::Ready;
    }
    Playback::NeedsSetup {
        reason: status.reason.clone(),
        steps: status
            .steps
            .iter()
            .map(|s| SetupStep {
                title: s.title.clone(),
                // The core writes commands in backticks (for the CLI); the page shows plain text
                detail: s.detail.replace('`', ""),
                done: s.done,
            })
            .collect(),
    }
}

/// The owner's Spotify through the core's live layer, connecting on first
/// use. Liked Songs' preview reads only the collection's URIs and the
/// metadata of the few it shows, not all of them.
pub struct LiveSource {
    live: Arc<Shared<Live>>,
}

impl Source for LiveSource {
    fn me(&self) -> anyhow::Result<markify_core::User> {
        self.live.get()?.me()
    }
    fn playlists(&self) -> anyhow::Result<Vec<markify_core::Playlist>> {
        self.live.get()?.playlists()
    }
    fn saved_albums(&self) -> anyhow::Result<Vec<markify_core::Album>> {
        self.live.get()?.saved_albums()
    }
    fn followed_artists(&self) -> anyhow::Result<Vec<markify_core::Artist>> {
        self.live.get()?.followed_artists()
    }
    fn recently_played(&self) -> anyhow::Result<Vec<Track>> {
        self.live.get()?.recently_played()
    }
    fn playlist(&self, uri: &str) -> anyhow::Result<markify_core::Playlist> {
        self.live.get()?.playlist(uri)
    }
    fn album(&self, uri: &str) -> anyhow::Result<markify_core::Album> {
        self.live.get()?.album(uri)
    }
    fn artist(&self, uri: &str) -> anyhow::Result<markify_core::ArtistPage> {
        self.live.get()?.artist(uri)
    }
    fn search(&self, query: &str) -> anyhow::Result<markify_core::SearchResults> {
        self.live.get()?.search(query)
    }
    fn made_for_you(&self) -> anyhow::Result<Vec<markify_core::Playlist>> {
        self.live.get()?.made_for_you()
    }
    fn liked_preview(&self, limit: usize) -> anyhow::Result<(usize, Vec<Track>)> {
        let live = self.live.get()?;
        let mut items: Vec<_> = live
            .spclient()
            .collection(markify_core::api::collection::SET_COLLECTION)?
            .into_iter()
            .filter(|i| i.uri.starts_with("spotify:track:") || i.uri.starts_with("spotify:local:"))
            .collect();
        items.sort_by_key(|i| std::cmp::Reverse(i.added_at));
        let count = items.len();
        let uris: Vec<String> = items.into_iter().take(limit).map(|i| i.uri).collect();
        Ok((count, live.metadata().tracks(&uris)?))
    }
}

/// What a fixture run shows for `MARKIFY_FIXTURE_PLAYBACK=setup` (a live
/// run gets its steps from the engine)
pub fn example_setup() -> Playback {
    Playback::NeedsSetup {
        reason: "Playback needs a one-time setup.".into(),
        steps: vec![
            SetupStep {
                title: "Add your Spotify API key".into(),
                detail: "Markify plays through Spotify's own player, which needs a key from developer.spotify.com.".into(),
                done: false,
            },
            SetupStep {
                title: "Pair this Mac".into(),
                detail: "Confirm the pairing once in Spotify. It moves what's playing to Markify once, at volume 0.".into(),
                done: false,
            },
        ],
    }
}

// What went wrong, in the owner's terms

/// Why something couldn't load
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// Spotify can't be reached
    Offline,
    /// The saved sign-in stopped working
    SignedOut,
    /// Spotify asked us to slow down; seconds to wait, if it said
    RateLimited(Option<u64>),
    Other(String),
}

/// How long to wait before trying again by ourselves
const OFFLINE_RETRY: Duration = Duration::from_secs(15);
const RATE_LIMIT_RETRY: Duration = Duration::from_secs(30);

impl Problem {
    pub fn classify(e: &anyhow::Error) -> Problem {
        Problem::from_message(&format!("{e:#}"))
    }

    /// Read a failure's message. The live layer's errors are anyhow chains;
    /// its typed `RateLimited` prints "rate limited … try again in Ns".
    pub fn from_message(message: &str) -> Problem {
        let m = message.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| m.contains(w));
        if has(&["rate limited", "rate-limited", "429", "too many requests"]) {
            let secs = m
                .split("try again in ")
                .nth(1)
                .or_else(|| m.split("retry-after: ").nth(1))
                .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
                .and_then(|n| n.parse().ok());
            return Problem::RateLimited(secs);
        }
        if has(&[
            "no cached spotify credentials",
            "bad credentials",
            "401",
            "unauthorized",
            "token expired",
            "invalid_grant",
            "authentication failed",
            "not signed in",
        ]) {
            return Problem::SignedOut;
        }
        if has(&[
            "offline",
            "network",
            "dns",
            "lookup",
            "connection refused",
            "connection reset",
            "timed out",
            "timeout",
            "unreachable",
            "no route",
            "error trying to connect",
            "logging in to spotify",
        ]) {
            return Problem::Offline;
        }
        Problem::Other(message.lines().next().unwrap_or(message).to_string())
    }

    pub fn title(&self) -> &'static str {
        match self {
            Problem::Offline => "You're offline",
            Problem::SignedOut => "Spotify signed Markify out",
            Problem::RateLimited(_) => "Spotify asked Markify to slow down",
            Problem::Other(_) => "Something went wrong",
        }
    }

    /// One or two quiet sentences under the title
    pub fn detail(&self) -> String {
        match self {
            Problem::Offline => {
                "Markify can't reach Spotify. It keeps trying, and your library comes back with the connection.".into()
            }
            Problem::SignedOut => "The sign-in saved on this Mac doesn't work any more. Sign in once more to carry on.".into(),
            Problem::RateLimited(_) => "Nothing's wrong with your account. Markify tries again on its own.".into(),
            Problem::Other(why) => why.clone(),
        }
    }

    /// Try again by ourselves after this long (signing in needs the owner)
    pub fn retry_in(&self) -> Option<Duration> {
        match self {
            Problem::Offline => Some(OFFLINE_RETRY),
            Problem::RateLimited(secs) => Some(secs.map(Duration::from_secs).unwrap_or(RATE_LIMIT_RETRY)),
            Problem::SignedOut | Problem::Other(_) => None,
        }
    }

    /// The problem inside a sentence: "you're offline", but proper
    /// nouns kept ("Spotify signed Markify out")
    pub fn in_sentence(&self) -> String {
        match self {
            Problem::Offline => "you're offline".into(),
            p => p.short(),
        }
    }

    /// Short, for a toast or a line: "You're offline"
    pub fn short(&self) -> String {
        match self {
            Problem::Other(why) => why.clone(),
            p => p.title().to_string(),
        }
    }
}

// Connecting on first use

/// A value made once, on first use, and shared (the live session). A failed
/// attempt isn't kept: the next caller tries again.
// Used by the live wiring (the core branch's session and player)
#[allow(dead_code)]
pub struct Shared<T: Clone> {
    make: Box<dyn Fn() -> anyhow::Result<T> + Send + Sync>,
    value: Mutex<Option<T>>,
}

#[allow(dead_code)]
impl<T: Clone> Shared<T> {
    pub fn new(make: impl Fn() -> anyhow::Result<T> + Send + Sync + 'static) -> Shared<T> {
        Shared { make: Box::new(make), value: Mutex::new(None) }
    }

    /// The value, made now if needed (blocks; never call on the UI thread)
    pub fn get(&self) -> anyhow::Result<T> {
        // Held while making, so two callers don't both log in
        let mut value = self.value.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = value.as_ref() {
            return Ok(v.clone());
        }
        let v = (self.make)()?;
        *value = Some(v.clone());
        Ok(v)
    }
}

// Used by the live wiring (the core branch's session and player)
#[allow(dead_code)]
pub type ConnectBackend = Box<dyn FnMut(EventSink) -> anyhow::Result<Box<dyn Backend>> + Send>;

/// A player [`Backend`] that connects when it's first asked to play. Until
/// then, and while connecting fails, a load reports the error (so the
/// player shows it, paused) and the next load tries again.
// Used by the live wiring (the core branch's session and player)
#[allow(dead_code)]
pub struct LazyBackend {
    connect: ConnectBackend,
    sink: Arc<EventSink>,
    inner: Option<Box<dyn Backend>>,
    volume: Option<f32>,
}

#[allow(dead_code)]
impl LazyBackend {
    pub fn new(sink: EventSink, connect: ConnectBackend) -> LazyBackend {
        LazyBackend { connect, sink: Arc::new(sink), inner: None, volume: None }
    }

    fn ensure(&mut self, track: &Track) -> Option<&mut Box<dyn Backend>> {
        if self.inner.is_none() {
            let sink = self.sink.clone();
            match (self.connect)(Box::new(move |e| sink(e))) {
                Ok(mut backend) => {
                    if let Some(v) = self.volume {
                        backend.set_volume(v);
                    }
                    self.inner = Some(backend);
                }
                Err(e) => {
                    log::warn!("[player] connecting: {e:#}");
                    (self.sink)(BackendEvent::Paused { uri: track.uri.clone(), position_ms: 0 });
                    (self.sink)(BackendEvent::Error(Problem::classify(&e).short()));
                }
            }
        }
        self.inner.as_mut()
    }
}

impl Backend for LazyBackend {
    fn load(&mut self, track: &Track, play: bool, position_ms: u32) {
        if let Some(b) = self.ensure(track) {
            b.load(track, play, position_ms);
        }
    }
    fn preload(&mut self, track: &Track) {
        if let Some(b) = self.inner.as_mut() {
            b.preload(track);
        }
    }
    fn play(&mut self) {
        if let Some(b) = self.inner.as_mut() {
            b.play();
        }
    }
    fn pause(&mut self) {
        if let Some(b) = self.inner.as_mut() {
            b.pause();
        }
    }
    fn seek(&mut self, position_ms: u32) {
        if let Some(b) = self.inner.as_mut() {
            b.seek(position_ms);
        }
    }
    fn stop(&mut self) {
        if let Some(b) = self.inner.as_mut() {
            b.stop();
        }
    }
    fn set_volume(&mut self, volume: f32) {
        self.volume = Some(volume);
        if let Some(b) = self.inner.as_mut() {
            b.set_volume(volume);
        }
    }
    fn tick(&mut self) {
        if let Some(b) = self.inner.as_mut() {
            b.tick();
        }
    }
}

// Staging live states in fixture runs

struct Staged {
    inner: Arc<dyn Source>,
    delay: Option<Duration>,
    page_delay: Option<Duration>,
    fail: Option<String>,
    /// Only this part of the library fails (offline): `albums` or `artists`
    fail_part: Option<String>,
    empty: bool,
    long: bool,
    /// Liked Songs and the first playlist hold this many songs
    big: Option<usize>,
}

/// Stretch `s` with more words until it's `n` characters
fn stretched(s: &str, n: usize) -> String {
    const MORE: &[&str] = &["and", "the", "long", "way", "home", "through", "every", "quiet", "city", "at", "night"];
    let mut out = s.to_string();
    let mut i = 0;
    while out.chars().count() < n {
        out.push(' ');
        out.push_str(MORE[i % MORE.len()]);
        i += 1;
    }
    out.chars().take(n).collect()
}

impl Staged {
    fn is_plain(&self) -> bool {
        self.delay.is_none() && self.page_delay.is_none() && self.fail.is_none() && self.fail_part.is_none() && !self.empty && !self.long && self.big.is_none()
    }

    /// `MARKIFY_FIXTURE_BIG`: is this the first playlist (or Liked Songs)?
    fn is_big(&self, uri: &str) -> bool {
        self.big.is_some()
            && (uri == markify_core::model::LIKED_SONGS
                || self.inner.playlists().ok().and_then(|p| p.first().map(|p| p.uri == uri)).unwrap_or(false))
    }

    /// At least `n` items: `list` and then copies of it, `rename`d apart
    fn big_copies<T: Clone>(list: Vec<T>, n: usize, rename: impl Fn(&mut T, usize)) -> Vec<T> {
        let mut out = list.clone();
        let mut k = 0;
        while out.len() < n && !list.is_empty() {
            let mut item = list[k % list.len()].clone();
            rename(&mut item, k);
            out.push(item);
            k += 1;
        }
        out
    }

    /// `n` songs made from `base` over and over, each with its own uri
    fn big_tracks(base: &[Track], n: usize) -> Vec<Track> {
        if base.is_empty() {
            return Vec::new();
        }
        (0..n)
            .map(|k| {
                let mut t = base[k % base.len()].clone();
                t.uri = format!("{}:big{k}", t.uri);
                t
            })
            .collect()
    }

    /// The playlist and album `MARKIFY_FIXTURE_LONG` stretches
    fn long_uris(&self) -> (Option<String>, Option<String>) {
        if !self.long {
            return (None, None);
        }
        let playlist = self.inner.playlists().ok().and_then(|p| p.get(1).map(|p| p.uri.clone()));
        let album = self.inner.saved_albums().ok().and_then(|a| a.first().map(|a| a.uri.clone()));
        (playlist, album)
    }

    fn stretch_playlist(&self, p: &mut markify_core::Playlist) {
        if self.long_uris().0.as_deref() == Some(p.uri.as_str()) {
            p.name = stretched(&p.name, 200);
            p.owner = stretched(&p.owner, 60);
        }
    }

    fn stretch_album(&self, a: &mut markify_core::Album) {
        if self.long_uris().1.as_deref() != Some(a.uri.as_str()) {
            return;
        }
        a.name = stretched(&a.name, 120);
        let extra = ["Hollow Comets", "Felix Tamsin and the Late Arrivals", "Orchestra of the Quiet Hours"];
        for (k, name) in extra.iter().enumerate() {
            a.artists.push(markify_core::ArtistRef { uri: format!("{}:extra{k}", a.uri), name: name.to_string() });
        }
        if a.tracks.is_empty() {
            return;
        }
        // About four hours: 60 songs of about four minutes
        let base = a.tracks.clone();
        a.tracks = (0..60)
            .map(|k| {
                let mut t = base[k % base.len()].clone();
                t.uri = format!("{}:long{k}", t.uri);
                t.name = stretched(&t.name, if k % 3 == 0 { 90 } else { 24 });
                t.artists = a.artists.clone();
                t.album.name = a.name.clone();
                t.duration_ms = 240_000 + (k as u64 * 7_919) % 60_000;
                t.track_number = k as u32 + 1;
                t
            })
            .collect();
        a.total_tracks = 60;
    }

    /// Wait, then fail if asked to
    fn stage(&self) -> anyhow::Result<()> {
        self.stage_after(self.delay)
    }

    /// For a page or a search
    fn stage_page(&self) -> anyhow::Result<()> {
        self.stage_after(self.page_delay)
    }

    /// The one part `MARKIFY_FIXTURE_FAIL_PART` names fails as if offline
    fn part(&self, name: &str) -> anyhow::Result<()> {
        if self.fail_part.as_deref() == Some(name) {
            anyhow::bail!("logging in to Spotify: error trying to connect: dns error");
        }
        Ok(())
    }

    fn stage_after(&self, delay: Option<Duration>) -> anyhow::Result<()> {
        if let Some(d) = delay {
            std::thread::sleep(d);
        }
        match self.fail.as_deref() {
            None => Ok(()),
            Some("offline") => anyhow::bail!("logging in to Spotify: error trying to connect: dns error"),
            Some("signedout") => anyhow::bail!("HTTP 401 Unauthorized"),
            Some("ratelimited") => anyhow::bail!("rate limited by Spotify; try again in 42s"),
            Some(other) => anyhow::bail!("{other}"),
        }
    }

    fn list<T>(&self, f: impl FnOnce() -> anyhow::Result<Vec<T>>) -> anyhow::Result<Vec<T>> {
        self.stage()?;
        if self.empty {
            Ok(Vec::new())
        } else {
            f()
        }
    }
}

impl Source for Staged {
    fn me(&self) -> anyhow::Result<markify_core::User> {
        self.stage()?;
        self.inner.me()
    }
    fn playlists(&self) -> anyhow::Result<Vec<markify_core::Playlist>> {
        let mut list = self.list(|| self.inner.playlists())?;
        list.iter_mut().for_each(|p| self.stretch_playlist(p));
        if let (Some(n), Some(first)) = (self.big, list.first_mut()) {
            first.track_count = n as u32;
        }
        if let Some(n) = self.big {
            list = Self::big_copies(list, n / 20, |p, k| p.uri = format!("{}:big{k}", p.uri));
        }
        Ok(list)
    }
    fn saved_albums(&self) -> anyhow::Result<Vec<markify_core::Album>> {
        self.part("albums")?;
        let mut list = self.list(|| self.inner.saved_albums())?;
        list.iter_mut().for_each(|a| self.stretch_album(a));
        if let Some(n) = self.big {
            list = Self::big_copies(list, n / 4, |a, k| a.uri = format!("{}:big{k}", a.uri));
        }
        Ok(list)
    }
    fn followed_artists(&self) -> anyhow::Result<Vec<markify_core::Artist>> {
        self.part("artists")?;
        self.list(|| self.inner.followed_artists())
    }
    fn recently_played(&self) -> anyhow::Result<Vec<Track>> {
        self.list(|| self.inner.recently_played())
    }
    fn playlist(&self, uri: &str) -> anyhow::Result<markify_core::Playlist> {
        self.stage_page()?;
        // A copy of a playlist (`MARKIFY_FIXTURE_BIG`) opens as the playlist
        let base = uri.split_once(":big").map_or(uri, |(base, _)| base);
        let mut p = self.inner.playlist(base)?;
        p.uri = uri.to_string();
        self.stretch_playlist(&mut p);
        if let Some(n) = self.big.filter(|_| self.is_big(uri)) {
            p.tracks = Self::big_tracks(&p.tracks, n);
            p.track_count = n as u32;
        }
        if self.empty {
            p.tracks.clear();
            p.track_count = 0;
        }
        Ok(p)
    }
    fn album(&self, uri: &str) -> anyhow::Result<markify_core::Album> {
        self.stage_page()?;
        let base = uri.split_once(":big").map_or(uri, |(base, _)| base);
        let mut a = self.inner.album(base)?;
        a.uri = uri.to_string();
        self.stretch_album(&mut a);
        Ok(a)
    }
    fn artist(&self, uri: &str) -> anyhow::Result<markify_core::ArtistPage> {
        self.stage_page()?;
        self.inner.artist(uri)
    }
    fn search(&self, query: &str) -> anyhow::Result<markify_core::SearchResults> {
        self.stage_page()?;
        self.inner.search(query)
    }
    fn made_for_you(&self) -> anyhow::Result<Vec<markify_core::Playlist>> {
        self.list(|| self.inner.made_for_you())
    }
    fn liked_preview(&self, limit: usize) -> anyhow::Result<(usize, Vec<Track>)> {
        self.stage()?;
        if self.empty {
            return Ok((0, Vec::new()));
        }
        if let Some(n) = self.big {
            let all = Self::big_tracks(&self.inner.playlist(markify_core::model::LIKED_SONGS)?.tracks, n);
            return Ok((n, all.into_iter().take(limit).collect()));
        }
        self.inner.liked_preview(limit)
    }
}

/// The library of a signed-out run
struct Empty;

impl Source for Empty {
    fn me(&self) -> anyhow::Result<markify_core::User> {
        anyhow::bail!("not signed in")
    }
    fn playlists(&self) -> anyhow::Result<Vec<markify_core::Playlist>> {
        Ok(Vec::new())
    }
    fn saved_albums(&self) -> anyhow::Result<Vec<markify_core::Album>> {
        Ok(Vec::new())
    }
    fn followed_artists(&self) -> anyhow::Result<Vec<markify_core::Artist>> {
        Ok(Vec::new())
    }
    fn recently_played(&self) -> anyhow::Result<Vec<Track>> {
        Ok(Vec::new())
    }
    fn playlist(&self, _: &str) -> anyhow::Result<markify_core::Playlist> {
        anyhow::bail!("not signed in")
    }
    fn album(&self, _: &str) -> anyhow::Result<markify_core::Album> {
        anyhow::bail!("not signed in")
    }
    fn artist(&self, _: &str) -> anyhow::Result<markify_core::ArtistPage> {
        anyhow::bail!("not signed in")
    }
    fn search(&self, query: &str) -> anyhow::Result<markify_core::SearchResults> {
        Ok(markify_core::SearchResults { query: query.into(), ..Default::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use markify_core::player::{Command, Player, PlayerState};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[::core::prelude::v1::test]
    fn a_problem_in_a_sentence_keeps_its_proper_nouns() {
        assert_eq!(Problem::Offline.in_sentence(), "you're offline");
        assert_eq!(Problem::SignedOut.in_sentence(), "Spotify signed Markify out");
        assert_eq!(Problem::RateLimited(None).in_sentence(), "Spotify asked Markify to slow down");
    }

    #[::core::prelude::v1::test]
    fn problems_read_from_messages() {
        assert_eq!(Problem::from_message("rate limited by Spotify; try again in 42s"), Problem::RateLimited(Some(42)));
        assert_eq!(Problem::from_message("HTTP 429 Too Many Requests"), Problem::RateLimited(None));
        assert_eq!(Problem::from_message("HTTP 401 Unauthorized"), Problem::SignedOut);
        assert_eq!(Problem::from_message("no cached Spotify credentials in /x (log in once)"), Problem::SignedOut);
        assert_eq!(Problem::from_message("logging in to Spotify: error trying to connect: dns error"), Problem::Offline);
        assert_eq!(Problem::from_message("operation timed out"), Problem::Offline);
        assert_eq!(
            Problem::from_message("not found: spotify:album:x\nmore"),
            Problem::Other("not found: spotify:album:x".into())
        );
        assert_eq!(Problem::RateLimited(Some(5)).retry_in(), Some(Duration::from_secs(5)));
        assert_eq!(Problem::SignedOut.retry_in(), None);
    }

    #[::core::prelude::v1::test]
    fn shared_retries_after_a_failure_then_keeps_the_value() {
        let tries = Arc::new(AtomicUsize::new(0));
        let t = tries.clone();
        let shared = Shared::new(move || {
            if t.fetch_add(1, Ordering::SeqCst) == 0 {
                anyhow::bail!("offline")
            }
            Ok(7)
        });
        assert!(shared.get().is_err());
        assert_eq!(shared.get().unwrap(), 7);
        assert_eq!(shared.get().unwrap(), 7);
        assert_eq!(tries.load(Ordering::SeqCst), 2);
    }

    #[::core::prelude::v1::test]
    fn lazy_backend_reports_then_connects() {
        let tries = Arc::new(AtomicUsize::new(0));
        let t = tries.clone();
        let player = Player::start(
            move |sink| {
                Box::new(LazyBackend::new(
                    sink,
                    Box::new(move |sink| {
                        if t.fetch_add(1, Ordering::SeqCst) == 0 {
                            anyhow::bail!("error trying to connect")
                        }
                        Ok(Box::new(SimBackend::new(sink)) as Box<dyn Backend>)
                    }),
                ))
            },
            || {},
        );
        let tracks = Fixture::generate(1).recently_played().unwrap();
        let first = tracks[0].uri.clone();
        let wait = |f: &dyn Fn(&PlayerState) -> bool| {
            let until = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                let s = player.state();
                if f(&s) {
                    return s;
                }
                assert!(std::time::Instant::now() < until, "timed out: {s:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        player.send(Command::PlayContext { context_uri: None, tracks: tracks.clone(), index: 0 });
        let s = wait(&|s| s.error.is_some());
        assert_eq!(s.error.as_deref(), Some("You're offline"));
        assert!(!s.playing);
        player.send(Command::PlayContext { context_uri: None, tracks, index: 0 });
        wait(&|s| s.playing && s.is_current(&first) && s.error.is_none());
        player.send(Command::Shutdown);
    }
}
