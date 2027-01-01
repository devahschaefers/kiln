//! Which library and which player this run gets: the fixture library with a
//! silent simulated player (`MARKIFY_FIXTURE=1`), or the owner's account.
//!
//! A live run never waits for Spotify before the window opens. The source
//! and the Connect controller connect on first use, on their own threads
//! ([`LiveSource`], `connect::link::LiveLink`), and share one connection
//! ([`Shared`]). Until then the window shows its loading state; if
//! connecting fails, each caller gets the error and the next call tries
//! again.
//!
//! What goes wrong is told in the owner's terms ([`Problem`]): offline,
//! signed out, rate limited. Whether Markify itself can make sound is
//! [`Playback`]: browsing, search, the queue and controlling the owner's
//! other devices work without it.
//!
//! Fixture runs can stage the live states for screenshots and tests:
//!
//! * `MARKIFY_FIXTURE_DELAY=<ms>`: loading the library takes this long
//! * `MARKIFY_FIXTURE_PAGE_DELAY=<ms>`: so does every page and search
//! * `MARKIFY_FIXTURE_FAIL=offline|signedout|ratelimited|<text>`: every
//!   library call fails this way; `firstrun` starts as if this Mac had
//!   never signed in
//! * `MARKIFY_FIXTURE_ACCOUNT=<throwaway folder>`: the run is signed in while
//!   `<folder>/support/credentials.json` is there (any contents), and signing
//!   out clears that folder for real
//! * `MARKIFY_FIXTURE_SIGN_IN=yes|no|none`: what the pretend browser comes
//!   back with when "Sign in" is pressed (none, as if it were left open)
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
//! * `MARKIFY_REMOTE_FIXTURE=playing|paused|none|here`: the player runs
//!   over Spotify Connect against a pretend Spotify: a phone called "Pixel
//!   9" plays a fixture song (playing or paused, 37% in), Markify itself
//!   plays it with a song queued and autoplay after the album, or nothing
//!   plays anywhere. No network.
//! * `MARKIFY_FIXTURE_LOCAL=<folder>`: Local Files holds the music in that
//!   folder (made up by `cargo run -p markify-core --example
//!   local_files_demo -- <folder>`), and the first playlist has some of it.
//!   Played into silence, over the pretend Spotify.
//! * `MARKIFY_FIXTURE_MIRROR=1` (screenshot builds): the UI reads a
//!   throwaway library mirror that syncs from the library's fake Spotify
//!
//! A live run reads the owner's library from the local mirror and syncs it
//! in the background; `MARKIFY_NO_SYNC=1` skips the sync (agents' live
//! runs: a first sync is about 420 requests).
//!
//! A live run's player is Spotify Connect ([`markify_core::connect`]):
//! Markify controls the account's playback like Spotify's own apps, on its
//! own speaker (Soloist, once set up) or any of the owner's devices. With
//! `MARKIFY_NO_SYNC=1` (agents' live runs) it stays off the account and
//! nothing plays.

use crate::account::{Account, Dirs};
use crate::sign_in::{open_in_browser, SignInMeans};
use markify_core::api::Live;
use markify_core::artwork::Artwork;
use markify_core::engine;
use markify_core::connect::player::MakeSpeaker;
use markify_core::live_player::Output;
use markify_core::local_files::mixed_player::LocalPlayback;
use markify_core::local_files::output::{self, Volume};
use markify_core::local_files::{LocalSongs, WithLocalFiles, LOCAL_FILES};
use markify_core::player::{Backend, BackendEvent, EventSink, SimBackend};
use markify_core::session::{Session, SessionConfig};
use markify_core::soloist::{KeptSpeakerName, SpeakerName};
use markify_core::source::{PlaylistEdit, PlaylistRow};
use markify_core::{fixture::Fixture, Source, Track};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
    /// The owner's own music files (`source` has them in it, and `player`
    /// plays them)
    pub local_songs: Option<LocalSongs>,
    pub player: PlayerKind,
    pub playback: Playback,
    /// Where real covers come from (live runs)
    pub art: Option<crate::art::Fetch>,
    /// The local mirror of the library, when there is one: the UI reads it,
    /// a background sync keeps it current
    pub mirror: Option<crate::mirror::Mirror>,
    /// Signed in, and able to sign out
    pub account: Option<Account>,
    /// How this run signs in
    pub sign_in_means: SignInMeans,
}

/// What drives the player
pub enum PlayerKind {
    /// Markify's own queue on a local backend: fixture runs (a silent
    /// simulated player), signed out, and agents' live runs
    Local(MakeBackend),
    /// Spotify Connect: the account's playback, on Markify's own speaker
    /// (Soloist, when it's set up) or any of the owner's devices. Spotify
    /// owns the queue. Live runs, and fixture runs with
    /// `MARKIFY_REMOTE_FIXTURE` (a pretend Spotify).
    Connect {
        connect: markify_core::connect::Connect,
        speaker: Option<MakeSpeaker>,
        /// What plays the owner's files in turn with Spotify's songs
        local: Option<LocalPlayback>,
    },
}

impl PlayerKind {
    fn simulated() -> PlayerKind {
        PlayerKind::Local(Box::new(|sink| Box::new(SimBackend::new(sink))))
    }
}

fn env_set(name: &str) -> Option<String> {
    kiln_core::env::value(name)
}

pub fn fixture_requested() -> bool {
    env_set("MARKIFY_FIXTURE").is_some()
}

/// The folders a sign-out clears and a sign-in fills: the owner's in a live
/// run; `MARKIFY_FIXTURE_ACCOUNT` in a fixture run, and without it none
/// (signing out then only shows)
pub fn account_dirs() -> Option<Dirs> {
    if fixture_requested() {
        return kiln_core::env::path("MARKIFY_FIXTURE_ACCOUNT").map(|dir| Dirs::within(&dir));
    }
    // Tests never look at the owner's
    (!cfg!(test)).then(Dirs::real)
}

/// Where this run keeps the name this Mac has in Spotify. Fixture runs and
/// tests start with a made-up default and never touch the owner's.
pub fn kept_speaker_name() -> KeptSpeakerName {
    if !fixture_requested() && !cfg!(test) {
        return KeptSpeakerName::of_this_computer();
    }
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    let run = RUNS.fetch_add(1, Ordering::Relaxed);
    let throwaway = || std::env::temp_dir().join(format!("markify-fixture-name-{}-{run}", std::process::id()));
    let support = account_dirs().map_or_else(throwaway, |dirs| dirs.support);
    let default = SpeakerName::new(markify_core::connect::fake::SPEAKER_NAME).unwrap_or_default();
    KeptSpeakerName::within(&support, default)
}

/// Real in the owner's runs alone. Fixture runs and tests pretend
/// (`MARKIFY_FIXTURE_SIGN_IN`), and an agent's live run can't sign in.
fn sign_in_means() -> SignInMeans {
    use markify_core::sign_in::{pretend, Spotify};
    let (dirs, start) = (account_dirs(), Arc::new(start));
    if fixture_requested() || cfg!(test) {
        let answer = pretend::BrowserAnswer::named(env_set("MARKIFY_FIXTURE_SIGN_IN").as_deref().unwrap_or("none"));
        let dirs = dirs.or_else(|| Some(Dirs::within(&std::env::temp_dir().join(format!("markify-fixture-account-{}", std::process::id())))));
        return SignInMeans { accounts: Arc::new(pretend::Accounts), open_page: Arc::new(move |page| pretend::visit(page, answer)), dirs, start };
    }
    let dirs = dirs.filter(|_| env_set("MARKIFY_NO_SYNC").is_none());
    SignInMeans { accounts: Arc::new(Spotify), open_page: Arc::new(open_in_browser), dirs, start }
}

/// What this run starts as: also after signing in again
pub fn start() -> Start {
    if let Some(dirs) = account_dirs() {
        // (An agent's run only reads the owner's files)
        if fixture_requested() || env_set("MARKIFY_NO_SYNC").is_none() {
            crate::account::finish_interrupted(&dirs);
        }
        // Only whether the file is there: its contents are librespot's alone
        if !dirs.credentials().exists() {
            return signed_out();
        }
    }
    if fixture_requested() && env_set("MARKIFY_FIXTURE_FAIL").as_deref() == Some("firstrun") {
        return signed_out();
    }
    if fixture_requested() {
        let fixture: Arc<dyn Source> = Arc::new(Fixture::generate(1));
        let local_songs = kiln_core::env::path("MARKIFY_FIXTURE_LOCAL").map(|folder| LocalSongs::new(folder, None));
        let staged = Staged {
            inner: fixture,
            delay: env_set("MARKIFY_FIXTURE_DELAY").and_then(|v| v.parse().ok()).map(Duration::from_millis),
            page_delay: env_set("MARKIFY_FIXTURE_PAGE_DELAY").and_then(|v| v.parse().ok()).map(Duration::from_millis),
            fail: env_set("MARKIFY_FIXTURE_FAIL"),
            fail_part: env_set("MARKIFY_FIXTURE_FAIL_PART"),
            empty: env_set("MARKIFY_FIXTURE_EMPTY").is_some(),
            long: env_set("MARKIFY_FIXTURE_LONG").is_some(),
            big: env_set("MARKIFY_FIXTURE_BIG").and_then(|v| v.parse().ok()),
            local_rows: local_songs.as_ref().map(fixture_local_rows).unwrap_or_default(),
        };
        let source: Arc<dyn Source> = if staged.is_plain() { staged.inner } else { Arc::new(staged) };
        let (source, mirror) = fixture_mirror(source);
        let playback = match env_set("MARKIFY_FIXTURE_PLAYBACK").as_deref() {
            Some("setup") => example_setup(),
            _ => Playback::Ready,
        };
        // Files are played beside the pretend Spotify, never the simulated player
        let remote = env_set("MARKIFY_REMOTE_FIXTURE").or(local_songs.is_some().then(|| "none".to_string()));
        let player = remote.and_then(|mode| fixture_connect_player(&mode, source.clone(), local_songs.as_ref())).unwrap_or_else(PlayerKind::simulated);
        // Nothing real to close; the folder is a throwaway one, or nowhere
        let dirs = account_dirs().unwrap_or_else(|| Dirs::within(&std::env::temp_dir().join(format!("markify-fixture-account-{}", std::process::id()))));
        let account = Some(Account { dirs, close: Box::new(|| {}) });
        let source = with_local_files(source, local_songs.as_ref());
        return Start { mode: Mode::Fixture, source, local_songs, player, playback, art: None, mirror, account, sign_in_means: sign_in_means() };
    }
    live()
}

/// A fixture run over `source`, for the tests that drive the whole app
#[cfg(all(test, feature = "screenshots"))]
pub fn fixture_over(source: Arc<dyn Source>) -> Start {
    Start { mode: Mode::Fixture, source, local_songs: None, player: PlayerKind::simulated(), playback: Playback::Ready, art: None, mirror: None, account: None, sign_in_means: sign_in_means() }
}

/// The same with the owner's files: the first playlist has some of them in
/// it, and they play in turn with the songs of `connect`'s pretend Spotify
#[cfg(all(test, feature = "screenshots"))]
pub fn fixture_with_files(source: Arc<dyn Source>, songs: &LocalSongs, connect: markify_core::connect::Connect, speaker: Option<MakeSpeaker>) -> Start {
    let local_rows = fixture_local_rows(songs);
    let source: Arc<dyn Source> = Arc::new(Staged { inner: source, delay: None, page_delay: None, fail: None, fail_part: None, empty: false, long: false, big: None, local_rows });
    let stored = source.clone();
    let local = Some(local_playback(songs, move |uri| stored.playlist(uri).ok().map(|p| p.tracks)));
    Start { player: PlayerKind::Connect { connect, speaker, local }, local_songs: Some(songs.clone()), ..fixture_over(with_local_files(source, Some(songs))) }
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

/// Spotify Connect over a pretend Spotify, as `mode` says
/// (`crate::elsewhere::fixture_player`), and `songs` in turn with its songs
pub fn fixture_connect_player(mode: &str, source: Arc<dyn Source>, songs: Option<&LocalSongs>) -> Option<PlayerKind> {
    let album = fixture_remote_album(source.as_ref())?;
    let others = fixture_others(source.as_ref(), &album);
    let (connect, speaker) = crate::elsewhere::fixture_player(mode, &album, &others, fixture_resolve(source.clone()))?;
    let local = songs.map(|songs| local_playback(songs, move |uri| source.playlist(uri).ok().map(|p| p.tracks)));
    Some(PlayerKind::Connect { connect, speaker: Some(speaker), local })
}

/// No sign-in on this Mac (yet, or any more)
pub fn signed_out() -> Start {
    Start {
        mode: Mode::SignedOut("Sign in to Spotify".into()),
        source: Arc::new(Empty),
        local_songs: None,
        player: PlayerKind::simulated(),
        playback: Playback::Ready,
        art: None,
        mirror: None,
        account: None,
        sign_in_means: sign_in_means(),
    }
}

/// `source` with the owner's files in it
fn with_local_files(source: Arc<dyn Source>, songs: Option<&LocalSongs>) -> Arc<dyn Source> {
    match songs {
        Some(songs) => Arc::new(WithLocalFiles::new(source, songs.clone())),
        None => source,
    }
}

/// How the owner's files are played in this run. `stored`: a playlist's
/// songs, if they're at hand (it must not ask Spotify).
pub fn local_playback(songs: &LocalSongs, stored: impl Fn(&str) -> Option<Vec<Track>> + Send + Sync + 'static) -> LocalPlayback {
    // As `soloist_speaker`: one volume for all that plays on this Mac
    let saved = (Output::from_env() == Output::Device).then(|| saved_volume(&volume_file())).flatten();
    let volume = Volume::new(saved.unwrap_or(0.7));
    let folder = songs.clone();
    LocalPlayback {
        songs: songs.clone(),
        output: output::of_this_run(&volume),
        volume,
        songs_of: Arc::new(move |uri| if uri == LOCAL_FILES { Some(folder.contents().tracks.as_ref().clone()) } else { stored(uri) }),
    }
}

/// Rows a playlist may have of local songs, as Spotify lists them: three in
/// the folder, one of them twice, one that's nowhere, and one that could be
/// either of two files (see `examples/local_files_demo.rs`)
fn fixture_local_rows(songs: &LocalSongs) -> Vec<(usize, Track)> {
    songs.read();
    let tracks = songs.contents().tracks;
    let uri = |i: usize| tracks.get(i).map(|t| t.uri.clone());
    let missing = "spotify:local:Nora+Vale:Kitchen+Tapes:The+One+That+Got+Away:201".to_string();
    let either = "spotify:local:Harbour+Lights::Winter+Song:198".to_string();
    let rows = [(1, uri(0)), (2, uri(1)), (4, Some(missing)), (6, Some(either)), (7, uri(2)), (9, uri(0))];
    rows.into_iter().filter_map(|(at, uri)| Some((at, markify_core::api::metadata::local_track(&uri?)?))).collect()
}

/// The owner's account: library, search and covers live; playback once an
/// engine is set up
fn live() -> Start {
    let config = SessionConfig::default();
    // Ends the session even while its first login is on its way
    let closer = config.closer.clone();
    let session: Arc<Shared<Session>> = Arc::new(Shared::new(move || Session::connect(config.clone())));
    // Lyrics read through the same session (views/lyrics.rs)
    crate::views::lyrics::use_session(session.clone());
    let live = {
        let session = session.clone();
        Arc::new(Shared::new(move || Ok(Live::new(session.get()?))))
    };
    // An agent's run stays read-only: it can't sign the owner out
    let ended = closer.clone();
    let account = env_set("MARKIFY_NO_SYNC").is_none().then(|| {
        let (session, live) = (session.clone(), live.clone());
        let close = move || {
            closer.close();
            crate::views::lyrics::forget_session();
            if let Some(live) = live.close() {
                live.close();
            }
            if let Some(session) = session.close() {
                session.shutdown();
            }
            Artwork::global().forget();
        };
        Account { dirs: Dirs::real(), close: Box::new(close) }
    });
    // The mirror: one handle for the UI, opened here on the main path
    // before any sync thread opens its own. Without it, everything is live.
    let live_source: Arc<dyn Source> = Arc::new(LiveSource { live: live.clone() });
    let (source, mirror) = match crate::mirror::MirrorSource::open(&crate::mirror::library_path(), live_source.clone()) {
        Ok(m) => {
            let m = Arc::new(m);
            let live = live.clone();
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
    // The owner's own music files. Not in an agent's run: it reads nothing
    // of the owner's that it can do without.
    let local_songs = env_set("MARKIFY_NO_SYNC").is_none().then(|| LocalSongs::new(LocalSongs::standard_folder(), Some(Dirs::real().local_files_folder())));
    // The player: Spotify Connect, through Markify's hidden controller.
    // Not on an agent's run: MARKIFY_NO_SYNC keeps those off the account
    // (registering the controller is a write), and nothing plays.
    let player = if env_set("MARKIFY_NO_SYNC").is_some() {
        PlayerKind::Local(Box::new(|sink| {
            Box::new(NoPlayback { sink, reason: "Playback is off in this run (MARKIFY_NO_SYNC)".into() })
        }))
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
        // This install's own controller id (the CLI keeps another)
        let device_id = link::install_observer_id(&markify_core::session::support_dir(), link::Role::App);
        let connect = Connect::start(Arc::new(link), Options { device_id, resolve: Some(resolve) });
        // Spotify's own name for Liked Songs, learned once and kept
        connect.keep_liked_alias(markify_core::session::support_dir().join("liked-songs-alias"));
        let stored = mirror.as_ref().map(|m| m.source.clone());
        let local = local_songs.as_ref().map(|songs| local_playback(songs, move |uri| stored.as_ref()?.stored_playlist(uri).map(|p| p.tracks)));
        PlayerKind::Connect { connect, speaker: soloist_speaker(), local }
    };
    // Covers through the core's disk cache; it calls back on its fetcher
    // threads, or at once (from memory, or with None for no art)
    let art: crate::art::Fetch = Arc::new(move |art, px, done| {
        // Signing out: the covers on disk are being deleted
        if ended.is_closed() {
            done(None);
            return None;
        }
        Artwork::global().get(art, px, done)
    });
    Start {
        mode: Mode::Live,
        source: with_local_files(source, local_songs.as_ref()),
        local_songs,
        player,
        playback: live_setup(),
        art: Some(art),
        mirror,
        account,
        sign_in_means: sign_in_means(),
    }
}

/// The album `MARKIFY_REMOTE_FIXTURE` plays "on a phone" (its third song:
/// one that isn't the bar's resume suggestion)
fn fixture_remote_album(source: &dyn Source) -> Option<markify_core::model::Album> {
    let albums = source.saved_albums().ok()?;
    albums.iter().skip(2).chain(albums.iter()).find_map(|a| source.album(&a.uri).ok().filter(|a| a.tracks.len() > 2))
}

/// Songs from other albums, for the fixture's queue and autoplay
fn fixture_others(source: &dyn Source, album: &markify_core::model::Album) -> Vec<Track> {
    let liked = source.playlist(markify_core::model::LIKED_SONGS).map(|p| p.tracks).unwrap_or_default();
    liked.into_iter().filter(|t| t.album.uri != album.uri).take(4).collect()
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
pub fn live_setup() -> Playback {
    playback_for(&engine::decide(engine::SoloistSetup::read()))
}

/// Markify's own speaker: Spotify Soloist, once it's set up. It starts
/// with the player (a silent, idle Connect device, as Spotify's desktop
/// app is one) and plays only what Connect commands ask for.
fn soloist_speaker() -> Option<MakeSpeaker> {
    use markify_core::soloist::{self, backend::SoloistOptions, process::ProcessConfig, speaker::Speaker};
    if engine::decide(engine::SoloistSetup::read()).engine != Some(engine::Engine::Soloist) {
        return None;
    }
    let bin = soloist::find_binary()?;
    Some(Box::new(move |changed| {
        let mut options = SoloistOptions::supervised(ProcessConfig::markify(bin));
        // The owner's last volume (0.7 the first time); silent runs hold 0
        options.volume = if Output::from_env() == Output::Device { saved_volume(&volume_file()).unwrap_or(0.7) } else { 0.0 };
        markify_core::soloist::speaker::remove_learned_file();
        let speaker = Speaker::start(options, changed);
        Box::new(speaker) as Box<dyn markify_core::connect::player::Speaker>
    }))
}

/// Where the owner's volume for Markify's own speaker is kept
pub fn volume_file() -> std::path::PathBuf {
    markify_core::session::support_dir().join("volume")
}

/// The volume saved in `file` (0..=1)
pub fn saved_volume(file: &std::path::Path) -> Option<f32> {
    std::fs::read_to_string(file).ok()?.trim().parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(0., 1.))
}

/// Keep `volume` in `file` for the next launch
pub fn save_volume(file: &std::path::Path, volume: f32) {
    let saved = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(file, format!("{:.3}\n", volume.clamp(0., 1.))));
    if let Err(e) = saved {
        log::warn!("can't save the volume in {}: {e}", file.display());
    }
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
    fn recently_played_from(&self) -> anyhow::Result<Vec<(Track, Option<String>)>> {
        self.live.get()?.recently_played_from()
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
    fn related_artists(&self, uri: &str) -> anyhow::Result<Vec<markify_core::Artist>> {
        self.live.get()?.related_artists(uri)
    }
    fn search(&self, query: &str) -> anyhow::Result<markify_core::SearchResults> {
        self.live.get()?.search(query)
    }
    fn made_for_you(&self) -> anyhow::Result<Vec<markify_core::Playlist>> {
        self.live.get()?.made_for_you()
    }
    fn liked_preview(&self, limit: usize) -> anyhow::Result<(usize, Vec<Track>)> {
        self.live.get()?.liked_preview(limit)
    }
    fn liked_uris(&self) -> anyhow::Result<std::collections::HashSet<String>> {
        self.live.get()?.liked_uris()
    }
    fn save_tracks(&self, tracks: &[Track]) -> anyhow::Result<()> {
        self.live.get()?.save_tracks(tracks)
    }
    fn remove_saved_tracks(&self, uris: &[String]) -> anyhow::Result<()> {
        self.live.get()?.remove_saved_tracks(uris)
    }
    fn add_to_playlist(&self, playlist: &str, tracks: &[Track]) -> anyhow::Result<()> {
        self.live.get()?.add_to_playlist(playlist, tracks)
    }
    fn remove_from_playlist(&self, playlist: &str, rows: &[PlaylistRow]) -> anyhow::Result<()> {
        self.live.get()?.remove_from_playlist(playlist, rows)
    }
    fn move_in_playlist(&self, playlist: &str, rows: &[PlaylistRow], before: Option<&PlaylistRow>) -> anyhow::Result<()> {
        self.live.get()?.move_in_playlist(playlist, rows, before)
    }
    fn create_playlist(&self, name: &str, description: &str) -> anyhow::Result<markify_core::Playlist> {
        self.live.get()?.create_playlist(name, description)
    }
    fn edit_playlist(&self, playlist: &str, edit: &PlaylistEdit) -> anyhow::Result<()> {
        self.live.get()?.edit_playlist(playlist, edit)
    }
    fn set_playlist_cover(&self, playlist: &str, jpeg: &[u8]) -> anyhow::Result<markify_core::Art> {
        self.live.get()?.set_playlist_cover(playlist, jpeg)
    }
    fn delete_playlist(&self, playlist: &str) -> anyhow::Result<()> {
        self.live.get()?.delete_playlist(playlist)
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
                "Markify can't reach Spotify.".into()
            }
            Problem::SignedOut => "The sign-in saved on this Mac doesn't work any more.".into(),
            Problem::RateLimited(_) => String::new(),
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
    closed: AtomicBool,
}

#[allow(dead_code)]
impl<T: Clone> Shared<T> {
    pub fn new(make: impl Fn() -> anyhow::Result<T> + Send + Sync + 'static) -> Shared<T> {
        Shared { make: Box::new(make), value: Mutex::new(None), closed: AtomicBool::new(false) }
    }

    /// The value, made now if needed (blocks; never call on the UI thread)
    pub fn get(&self) -> anyhow::Result<T> {
        // Held while making, so two callers don't both log in
        let mut value = self.value.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = value.as_ref() {
            return Ok(v.clone());
        }
        if self.closed.load(Ordering::SeqCst) {
            anyhow::bail!("signed out");
        }
        let v = (self.make)()?;
        *value = Some(v.clone());
        Ok(v)
    }

    /// Never make it again, and hand over the one there is. Waits for one
    /// being made (end what it waits on first).
    pub fn close(&self) -> Option<T> {
        self.closed.store(true, Ordering::SeqCst);
        self.value.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// No playback in this run: every play says why
struct NoPlayback {
    sink: EventSink,
    reason: String,
}

impl Backend for NoPlayback {
    fn load(&mut self, track: &Track, _play: bool, position_ms: u32) {
        // Paused first: a Paused clears the player's error
        (self.sink)(BackendEvent::Paused { uri: track.uri.clone(), position_ms });
        (self.sink)(BackendEvent::Error(self.reason.clone()));
    }
    fn play(&mut self) {
        (self.sink)(BackendEvent::Error(self.reason.clone()));
    }
    fn pause(&mut self) {}
    fn seek(&mut self, _position_ms: u32) {}
    fn stop(&mut self) {}
    fn set_volume(&mut self, _volume: f32) {}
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
    /// Songs put into the first playlist, each at its place
    local_rows: Vec<(usize, Track)>,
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
        self.delay.is_none() && self.page_delay.is_none() && self.fail.is_none() && self.fail_part.is_none() && !self.empty && !self.long && self.big.is_none() && self.local_rows.is_empty()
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
    fn recently_played_from(&self) -> anyhow::Result<Vec<(Track, Option<String>)>> {
        self.list(|| self.inner.recently_played_from())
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
        if !self.local_rows.is_empty() && self.inner.playlists().is_ok_and(|all| all.first().is_some_and(|first| first.uri == uri)) {
            for (at, row) in &self.local_rows {
                p.tracks.insert((*at).min(p.tracks.len()), row.clone());
            }
            p.track_count = p.tracks.len() as u32;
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
    fn related_artists(&self, uri: &str) -> anyhow::Result<Vec<markify_core::Artist>> {
        self.inner.related_artists(uri)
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
    fn liked_uris(&self) -> anyhow::Result<std::collections::HashSet<String>> {
        self.stage()?;
        if self.empty {
            return Ok(Default::default());
        }
        self.inner.liked_uris()
    }
    fn save_tracks(&self, tracks: &[Track]) -> anyhow::Result<()> {
        self.inner.save_tracks(tracks)
    }
    fn remove_saved_tracks(&self, uris: &[String]) -> anyhow::Result<()> {
        self.inner.remove_saved_tracks(uris)
    }
    fn add_to_playlist(&self, playlist: &str, tracks: &[Track]) -> anyhow::Result<()> {
        self.inner.add_to_playlist(playlist, tracks)
    }
    fn remove_from_playlist(&self, playlist: &str, rows: &[PlaylistRow]) -> anyhow::Result<()> {
        self.inner.remove_from_playlist(playlist, rows)
    }
    fn move_in_playlist(&self, playlist: &str, rows: &[PlaylistRow], before: Option<&PlaylistRow>) -> anyhow::Result<()> {
        self.inner.move_in_playlist(playlist, rows, before)
    }
    fn create_playlist(&self, name: &str, description: &str) -> anyhow::Result<markify_core::Playlist> {
        self.inner.create_playlist(name, description)
    }
    fn edit_playlist(&self, playlist: &str, edit: &PlaylistEdit) -> anyhow::Result<()> {
        self.inner.edit_playlist(playlist, edit)
    }
    fn set_playlist_cover(&self, playlist: &str, jpeg: &[u8]) -> anyhow::Result<markify_core::Art> {
        self.inner.set_playlist_cover(playlist, jpeg)
    }
    fn delete_playlist(&self, playlist: &str) -> anyhow::Result<()> {
        self.inner.delete_playlist(playlist)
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
    fn every_write_reaches_the_live_session() {
        let live = LiveSource { live: Arc::new(Shared::new(|| anyhow::bail!("offline"))) };
        let row = PlaylistRow { uri: "x".into(), nth: 0 };
        let writes = [
            live.save_tracks(&[]),
            live.remove_saved_tracks(&[]),
            live.add_to_playlist("p", &[]),
            live.remove_from_playlist("p", std::slice::from_ref(&row)),
            live.move_in_playlist("p", std::slice::from_ref(&row), None),
            live.create_playlist("p", "").map(|_| ()),
            live.edit_playlist("p", &PlaylistEdit::default()),
            live.set_playlist_cover("p", &[]).map(|_| ()),
            live.delete_playlist("p"),
        ];
        // A write left out here falls back to the trait's "read-only"
        for (i, w) in writes.into_iter().enumerate() {
            assert_eq!(w.unwrap_err().to_string(), "offline", "write {i}");
        }
    }

    #[::core::prelude::v1::test]
    fn a_closed_shared_value_is_handed_over_and_never_made_again() {
        let made = Arc::new(AtomicUsize::new(0));
        let m = made.clone();
        let shared = Arc::new(Shared::new(move || {
            std::thread::sleep(Duration::from_millis(50));
            Ok(m.fetch_add(1, Ordering::SeqCst))
        }));
        // Closed while the first caller is still making it: that one is
        // handed over too, not left running
        let first = shared.clone();
        let t = std::thread::spawn(move || first.get().unwrap());
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(shared.close(), Some(0));
        t.join().unwrap();
        assert!(shared.get().is_err());
        assert_eq!(made.load(Ordering::SeqCst), 1);
        assert_eq!(shared.close(), None);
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
}
