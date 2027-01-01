//! The full-window lyrics view (opens with `L` or the lyrics button in the
//! now-playing bar).
//!
//! Entry point: [`MarkifyApp::render_lyrics`], drawn over the whole window
//! while `MarkifyApp::lyrics_open` is set. Everything else lives in
//! [`LyricsView`], an entity of its own, so the page keeps its state
//! (springs, layout, the loaded lyrics) without the app knowing about any of
//! it. The one thing the app does for it is hand the now-playing bar to
//! [`MarkifyApp::immersive_bar`], which floats it over the page and lets it
//! fade away while nobody touches anything.
//!
//! How it is drawn:
//! - The ground is three pools of the cover's colors on a dark field
//!   (`lyrics_backdrop.rs`), drifting slowly, cross-faded when the track
//!   changes, under a vignette and a little grain.
//! - The text is painted by hand on a canvas (`lyrics_paint.rs`), from a
//!   layout measured once (`lyrics_layout.rs`). Each line rides its own
//!   springs: one for where it sits, one for how far it is from the line
//!   being sung (which dims, softens and shrinks it). The lines below the
//!   active one start moving a moment later each, so a line change travels
//!   down the page like a wave.
//! - Time comes from `markify_lyrics::timing::Clock`, which runs between the
//!   player's reports, so words fill at display rate.
//!
//! Frames are only asked for while something moves: every frame while a
//! synced song plays or a spring travels, about fifteen a second while only
//! the ground drifts, none while paused and at rest, and none at all once
//! the view is closed. `MARKIFY_LYRICS_STATS=1` prints what was drawn.
//!
//! Where the words come from is `markify_lyrics`' business. Fixture runs
//! get the fixture songs. A live run hands its session over with
//! [`use_session`] and gets Spotify's own lyrics through it, then LRCLIB for
//! word timing; without a session it asks LRCLIB alone. [`set_source`]
//! replaces all of that with a source of the app's choosing.

#[path = "lyrics_backdrop.rs"]
mod backdrop;
#[path = "lyrics_layout.rs"]
mod layout;
#[path = "lyrics_paint.rs"]
mod paint;

use crate::app::MarkifyApp;
use crate::session::{Mode, Shared};
use crate::views::now_playing::{close_button, close_corner, CLOSE_RIGHT, CLOSE_SIZE};
use backdrop::{Backdrop, Overlays};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::theme::*;
use layout::Page;
use markify_core::api::spclient::Spclient;
use markify_core::local_files::is_local;
use markify_core::player::{Command, Player};
use markify_core::session::Session;
use markify_core::{Art, Track};
use markify_lyrics::fixture::{FixtureLyrics, Variant};
use markify_lyrics::source::{CacheCloser, Cached, Chain, Lrclib, LyricsSource, Spotify, SpotifyApi, TrackQuery, Ureq};
use markify_lyrics::timing::{Clock, Spring};
use markify_lyrics::timing::{ease_in_out, ease_out_cubic};
use markify_lyrics::{LineKind, Lyrics, SyncKind};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The active line's center sits this far down the area
pub const ANCHOR: f32 = 0.36;
/// The page starts moving this long (ms) before a line starts, so the line
/// is nearly in place when its first word is sung
const SCROLL_LEAD_MS: f64 = 180.0;
/// A line lights up (to its unsung tone and full size) this long before its
/// first word, so the eye is already on it
const PRELIGHT_MS: f64 = 250.0;
/// Each line below the active one starts its move this much later (s), and
/// each line above it this much: the page moves as a wave, led from the
/// active line
const STAGGER_BELOW_S: f64 = 0.032;
const STAGGER_ABOVE_S: f64 = 0.012;
const STAGGER_MAX_LINES: f32 = 8.0;
/// After the wheel stops, the page waits this long before following again (s)
const USER_SCROLL_HOLD_S: f64 = 2.5;
/// A new cover fades in over this long (s)
const CROSSFADE_S: f64 = 1.4;
/// An instrumental gap this long rests the whole page: the lines dim and the
/// ground comes up a little, until just before the voice returns
const REST_MIN_MS: u32 = 6000;
const REST_ENDS_EARLY_MS: f64 = 600.0;
/// With nothing touched for this long while a song plays, the now-playing
/// bar fades away (over [`BAR_OUT_S`]) and comes back (over [`BAR_IN_S`]) on
/// the first move of the pointer, key or wheel
const BAR_HOLD_S: f64 = 2.5;
const BAR_OUT_S: f32 = 0.45;
const BAR_IN_S: f32 = 0.18;
/// The view fades in over this long when it opens
const APPEAR_S: f64 = 0.28;
/// A new song's cover and title, and its words once they are there, come up
/// over this long
const ARRIVE_S: f64 = 0.36;
/// A fetch that failed is tried again, quietly, this long after each
/// failure, and then left alone until the song comes round again
const RETRY_AFTER_S: [f64; 2] = [4.0, 12.0];
/// A song that has only just started waits this long before anyone is asked
/// for its lyrics, so skipping through a queue sends no request per song.
/// Lyrics the source has at hand (the cache, a fixture) don't wait.
const SETTLE_S: f64 = 0.6;

/// How long to hold a request back for a song at `position_ms`. A song that
/// is already under way when its lyrics are wanted isn't being skipped past.
fn settle_for(position_ms: f64) -> f64 {
    if position_ms < SETTLE_S * 1000.0 {
        SETTLE_S
    } else {
        0.0
    }
}

/// A song has to have been on this long before the next one's lyrics are
/// fetched ahead, so skipping through a queue asks for nothing extra
const AHEAD_AFTER_S: f64 = 5.0;

/// Whether to fetch the next song's lyrics now: this song's own are settled,
/// it has been on a while, and the next one hasn't been asked for
fn ahead_due(settled: bool, on_for: f64, next: &str, asked: Option<&str>) -> bool {
    settled && on_for >= AHEAD_AFTER_S && asked != Some(next)
}

fn query(track: &Track) -> TrackQuery {
    TrackQuery {
        uri: track.uri.clone(),
        title: track.name.clone(),
        artist: track.artists.first().map(|a| a.name.clone()).unwrap_or_default(),
        album: track.album.name.clone(),
        duration_ms: track.duration_ms as u32,
    }
}
/// The cover on the page shown when a song has no lyrics
const POSTER: f32 = 220.0;
/// The size the page's cover is asked for from the art cache, whatever size
/// it is then drawn at (so resizing the window decodes nothing new)
const COVER_DECODE: f32 = 340.0;
/// While only the ground drifts, a frame every this often is plenty
const DRIFT_FRAME: Duration = Duration::from_millis(66);

/// The lyrics source the app installed (see [`set_source`])
struct SourceSlot(Arc<dyn LyricsSource>);
impl Global for SourceSlot {}

/// The page's state, kept across openings
struct ViewSlot(Entity<LyricsView>);
impl Global for ViewSlot {}

/// What a run without a fixture reads lyrics through
#[derive(Default)]
struct LiveLyrics {
    /// The app's live session, when the run has one (see [`use_session`])
    session: Option<Arc<Shared<Session>>>,
    /// Built once, so its disk cache is tidied once and not for every song
    source: Option<Arc<dyn LyricsSource>>,
    cache: Option<CacheCloser>,
}

static LIVE: Mutex<LiveLyrics> = Mutex::new(LiveLyrics { session: None, source: None, cache: None });

/// Signed out: no more of the account's lyrics, and nothing more written to
/// the cache
pub fn forget_session() {
    let old = std::mem::take(&mut *LIVE.lock().unwrap_or_else(|e| e.into_inner()));
    if let Some(cache) = old.cache {
        cache.close();
    }
}

/// Drop the lyrics view and the song in it (another app takes the window)
pub fn forget_view(cx: &mut App) {
    if cx.has_global::<ViewSlot>() {
        cx.remove_global::<ViewSlot>();
    }
}

/// j / ↓ and k / ↑ while the lyrics are open: jump to the next sung line, or
/// back to the start of this one (and from there to the one before). Text
/// without times scrolls a few lines instead.
pub fn step_line(forward: bool, cx: &mut App) {
    if let Some(view) = cx.try_global::<ViewSlot>().map(|slot| slot.0.clone()) {
        view.update(cx, |view, cx| {
            view.step(forward);
            cx.notify();
        });
    }
}

/// `MARKIFY_OPEN=lyrics-scroll:<points>`: turn the wheel on the open lyrics,
/// this far down (negative: up), as far as the page lets it go
pub fn dev_scroll(down: f32, cx: &mut App) {
    if let Some(view) = cx.try_global::<ViewSlot>().map(|slot| slot.0.clone()) {
        view.update(cx, |view, cx| {
            if let Some(area) = view.area {
                view.scrolled(-down, area.height.into());
                cx.notify();
            }
        });
    }
}

/// Lyrics come through the owner's session from now on: Spotify's own
/// first, then LRCLIB. The live start calls this once (`session.rs`); the
/// session still connects only when something first needs it.
pub fn use_session(session: Arc<Shared<Session>>) {
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = LiveLyrics { session: Some(session), source: None, cache: None };
}

/// librespot's wording for a 404. The core hands spclient errors on as
/// text, and for lyrics a 404 only means the song has none.
const NOT_FOUND: &str = "Requested entity was not found";

/// Spotify's `color-lyrics/v2` body for a track: the same read-only call
/// librespot's `get_lyrics` makes, through the core's spclient
fn session_lyrics(session: &Session, track_id: &str) -> anyhow::Result<Option<Vec<u8>>> {
    match Spclient::new(session.clone()).get(&format!("/color-lyrics/v2/track/{track_id}"), true) {
        Ok(body) => Ok(Some(body)),
        Err(e) if format!("{e:#}").contains(NOT_FOUND) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Use `source` for lyrics from now on, in place of the default chain
#[allow(dead_code)]
pub fn set_source(cx: &mut App, source: Arc<dyn LyricsSource>) {
    cx.set_global(SourceSlot(source));
}

fn lrclib() -> Lrclib<Ureq> {
    // LRCLIB asks clients to name themselves. The name sent is a neutral one
    // unless the owner sets their own.
    let agent = std::env::var("MARKIFY_LRCLIB_UA").unwrap_or_else(|_| "lyrics-client/0.1".into());
    Lrclib::new(Ureq::default(), agent)
}

/// `MARKIFY_LRCLIB=0` keeps LRCLIB out altogether
fn lrclib_allowed() -> bool {
    std::env::var("MARKIFY_LRCLIB").map(|v| v != "0").unwrap_or(true)
}

/// What the chain holds out for. LRCLIB times every word for many well-known
/// songs and Spotify never does, so by default LRCLIB is asked about each
/// track whose lyrics are opened. `MARKIFY_LRCLIB=fallback` asks it only
/// when Spotify has nothing synced.
fn enough() -> SyncKind {
    match std::env::var("MARKIFY_LRCLIB").as_deref() {
        Ok("fallback") => SyncKind::Line,
        _ => SyncKind::Word,
    }
}

/// With its cache on disk, and what stops that cache's writing
fn cached(chain: Chain) -> (Arc<dyn LyricsSource>, Option<CacheCloser>) {
    match markify_lyrics::source::default_cache_dir() {
        Some(dir) => {
            let cached = Cached::new(chain, dir);
            let closer = cached.closer();
            (Arc::new(cached), Some(closer))
        }
        None => (Arc::new(chain), None),
    }
}

/// The live chain: Spotify's own lyrics through the owner's session, then
/// LRCLIB for word timing (used only when its lines start where Spotify's
/// do), results cached on disk under `~/Library/Caches/markify/lyrics`.
fn live_source(spotify: impl SpotifyApi + 'static) -> (Arc<dyn LyricsSource>, Option<CacheCloser>) {
    cached(chain(spotify))
}

fn chain(spotify: impl SpotifyApi + 'static) -> Chain {
    let mut sources: Vec<Box<dyn LyricsSource>> = vec![Box::new(Spotify(spotify))];
    if lrclib_allowed() {
        sources.push(Box::new(lrclib()));
    }
    Chain::new(sources).enough(enough())
}

/// `MARKIFY_LYRICS_FILE=<file.lrc>`: every song shows this file's lyrics.
/// For trying a layout, a script or a timing the fixture songs don't have.
struct FileLyrics(std::path::PathBuf);

impl LyricsSource for FileLyrics {
    fn name(&self) -> &str {
        "File"
    }

    fn fetch(&self, query: &TrackQuery) -> anyhow::Result<Option<Lyrics>> {
        let text = std::fs::read_to_string(&self.0)?;
        let raw = markify_lyrics::lrc::parse(&text, "a local file");
        Ok(Some(markify_lyrics::assemble::assemble(raw, Some(query.duration_ms).filter(|d| *d > 0))))
    }
}

/// `MARKIFY_LYRICS_TRACK=<id>`: the lyrics of this one track, whatever the
/// player says is on. For looking at real lyrics over the silent fixture
/// player. It signs in with the owner's stored session and reads; nothing
/// plays and nothing is kept on disk. With the song's details after the id,
/// `<id>|<title>|<artist>|<album>|<duration ms>`, the whole live chain
/// answers, LRCLIB's word times included.
struct OneTrack(TrackQuery);

impl OneTrack {
    fn parse(spec: &str) -> Self {
        let mut parts = spec.split('|').map(str::trim);
        let mut next = || parts.next().unwrap_or_default().to_string();
        let (id, title, artist, album, duration) = (next(), next(), next(), next(), next());
        // Without a duration no line is dropped for starting after the end:
        // the song on the fixture player is another song
        OneTrack(TrackQuery { uri: format!("spotify:track:{id}"), title, artist, album, duration_ms: duration.parse().unwrap_or(0) })
    }
}

impl LyricsSource for OneTrack {
    fn name(&self) -> &str {
        "Spotify"
    }

    fn fetch(&self, _: &TrackQuery) -> anyhow::Result<Option<Lyrics>> {
        let session = Session::connect_default()?;
        let reader = session.clone();
        let spotify = move |id: &str| session_lyrics(&reader, id);
        let found = if self.0.title.is_empty() { Spotify(spotify).fetch(&self.0) } else { chain(spotify).fetch(&self.0) };
        session.shutdown();
        found
    }
}

fn default_source(fixture: bool) -> Arc<dyn LyricsSource> {
    if let Some(path) = std::env::var_os("MARKIFY_LYRICS_FILE").filter(|p| !p.is_empty()) {
        return Arc::new(FileLyrics(path.into()));
    }
    if let Some(id) = std::env::var("MARKIFY_LYRICS_TRACK").ok().filter(|id| !id.is_empty()) {
        return Arc::new(OneTrack::parse(&id));
    }
    if fixture {
        let force = std::env::var("MARKIFY_LYRICS_FIXTURE").ok().and_then(|v| Variant::parse(&v));
        return Arc::new(FixtureLyrics { force });
    }
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(source) = &live.source {
        return source.clone();
    }
    let (source, cache) = match live.session.clone() {
        Some(session) => {
            // Runs on the fetch's background thread; connecting may block
            live_source(move |id: &str| session_lyrics(&session.get()?, id))
        }
        None => {
            let sources: Vec<Box<dyn LyricsSource>> = if lrclib_allowed() { vec![Box::new(lrclib())] } else { Vec::new() };
            cached(Chain::new(sources))
        }
    };
    live.source = Some(source.clone());
    live.cache = cache;
    source
}


fn white(alpha: f32) -> Hsla {
    hsla(0., 0., 1., alpha.clamp(0.0, 1.0))
}

/// A small texture stretched over `rect`. Stretched this far, the outermost
/// texel of an image blends with whatever lies next to it in the GPU's
/// atlas, which shows as a bright seam along the image's edges. So the
/// image is drawn one texel larger all round and the overhang is clipped.
fn stretched(image: Arc<RenderImage>, rect: Bounds<Pixels>, side: u32) -> Div {
    let (mx, my) = (rect.size.width / side as f32, rect.size.height / side as f32);
    div().absolute().left(rect.origin.x).top(rect.origin.y).w(rect.size.width).h(rect.size.height).overflow_hidden().child(
        img(image).absolute().left(-mx).top(-my).w(rect.size.width + mx * 2.).h(rect.size.height + my * 2.).object_fit(ObjectFit::Fill),
    )
}

fn view(cx: &mut App) -> Entity<LyricsView> {
    match cx.try_global::<ViewSlot>() {
        Some(slot) => slot.0.clone(),
        None => {
            let view = cx.new(LyricsView::new);
            cx.set_global(ViewSlot(view.clone()));
            view
        }
    }
}

impl MarkifyApp {
    pub fn render_lyrics(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let view = view(cx);
        // Another device's song too, at its position; read-only there
        let now = self.now.clone();
        let track = now.track.clone();
        // The bar's own cover (already decoded for it) is plenty to take
        // the ground's colors from
        let cover = track.as_ref().and_then(|t| match self.cover(&t.album.art, BAR_ART, cx).0 {
            hearth::art::Cover::Ready(image, _) => Some(image),
            _ => None,
        });
        // The cover itself stands on the page too: beside the words on a
        // wide window, alone when the song has no lyrics
        let poster = match (&track, view.read(cx).cover_wanted(self.viewport, window)) {
            (Some(t), Some(size)) => {
                let (cover, fallback) = self.cover(&t.album.art, COVER_DECODE, cx);
                Some(hearth::art::artwork(cover, fallback, size).into_any_element())
            }
            _ => None,
        };
        // The song after this one, once its lyrics are worth fetching ahead
        let on = track.as_ref().map(|t| t.uri.as_str());
        let next = now.upcoming.first().filter(|t| view.read(cx).wants_ahead(on, &t.uri)).cloned();
        let state = Synced {
            track,
            next,
            cover,
            poster,
            position_ms: now.position_ms() as f64,
            playing: now.playing && !now.loading,
            fixture: matches!(self.mode, Mode::Fixture),
            // A line clicked seeks, wherever the song plays
            player: Some(self.player.clone()),
            holding: self.sliding.is_some(),
        };
        view.update(cx, |v, cx| v.sync(state, cx));
        view.into_any_element()
    }

    /// The now-playing bar while lyrics are open: floating over the page
    /// (which then has the whole window), and fading away while a song
    /// plays and nothing is touched. The bar itself is the app's; this only
    /// places it and sets how visible it is.
    pub fn immersive_bar(&mut self, bar: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let opacity = cx.try_global::<ViewSlot>().map(|slot| slot.0.read(cx).bar_opacity()).unwrap_or(1.0);
        div().absolute().left_0().right_0().bottom_0().opacity(opacity).child(bar).into_any_element()
    }

    /// The close button, in the corner where Now Playing keeps its own. It
    /// comes and goes with the bar, and while it's away there's nothing
    /// there to click.
    pub fn lyrics_close(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let opacity = cx.try_global::<ViewSlot>().map(|slot| slot.0.read(cx).bar_opacity()).unwrap_or(1.0);
        close_shown(opacity).then(|| {
            close_corner()
                .opacity(opacity)
                .child(
                    close_button("lyrics-close")
                        // A line under the button isn't what the click is for
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| this.close_lyrics(cx))),
                )
                .into_any_element()
        })
    }
}

/// How far the bar and the close button are zoomed in this window (the
/// lyrics have the whole window)
pub(crate) fn chrome_zoom() -> f32 {
    let (w, h) = hearth::zoom::window();
    crate::views::root::frame_layout(w, h, hearth::zoom::chosen(), false).bar_zoom
}

/// How far in from the window's right edge the words keep, clear of the
/// close button, in window points
fn close_reach() -> f32 {
    reach(chrome_zoom())
}

fn reach(chrome_zoom: f32) -> f32 {
    (CLOSE_RIGHT + CLOSE_SIZE + 8.0) * chrome_zoom
}

/// The zoom the page without lyrics (cover, title, why) is drawn at: as
/// chosen, growing more slowly as the block nears 70% of the height, which
/// it reaches at 300%
fn poster_zoom(height: f32) -> f32 {
    hearth::zoom::toward(hearth::zoom::chosen(), height * 0.7 / POSTER_BLOCK)
}

/// That page's block at 100%, cover to status line
const POSTER_BLOCK: f32 = 360.0;

/// Whether the close button is there at all, for how visible the bar is
fn close_shown(bar_opacity: f32) -> bool {
    bar_opacity > 0.01
}

/// What the app knows, handed over on every render
struct Synced {
    track: Option<Track>,
    /// The next song in the queue, when its lyrics should be fetched ahead
    next: Option<Track>,
    cover: Option<Arc<RenderImage>>,
    poster: Option<AnyElement>,
    position_ms: f64,
    playing: bool,
    fixture: bool,
    /// The player a clicked line seeks with (wherever the song plays: on
    /// another device, Spotify Connect seeks there)
    player: Option<Player>,
    /// A slider in the bar is being dragged
    holding: bool,
}

enum Load {
    /// Nothing is playing
    Idle,
    Loading,
    Ready(Arc<Lyrics>),
    Missing,
    Failed,
}

/// One line's motion
pub(crate) struct LineAnim {
    /// How far the page has scrolled, as this line sees it
    pub offset: Spring,
    /// How many lines this one is from the line being sung (negative above
    /// it). It travels with the scroll, so a line sharpens as it arrives.
    pub depth: Spring,
    /// Where the line is headed, taken up a moment later: (when, offset, depth)
    pending: Option<(f64, f32, f32)>,
    /// 0 resting, 1 being sung
    pub emph: Spring,
    /// Interludes: 0 folded away, 1 open
    pub open: Spring,
    /// 1 under the pointer
    pub hover: Spring,
}

impl LineAnim {
    fn new() -> Self {
        LineAnim {
            offset: Spring::new(0.0, 1.5, 0.84),
            depth: Spring::new(0.0, 1.5, 0.84),
            pending: None,
            emph: Spring::new(0.0, 2.3, 0.86),
            open: Spring::new(0.0, 2.2, 0.9),
            hover: Spring::new(0.0, 3.2, 1.0),
        }
    }
}

/// What `MARKIFY_LYRICS_STATS=1` counts between two printed lines
struct Stats {
    since: Instant,
    /// Times the view was rendered, and how many of those asked for another
    /// frame right away or for a slow one later
    renders: u32,
    asked_full: u32,
    asked_slow: u32,
    /// Time from the start of the app's render to the end of the lyrics'
    /// paint, and the paint alone
    frame: Duration,
    paint: Duration,
    worst: Duration,
    painted: u32,
}

impl Stats {
    fn new() -> Stats {
        Stats { since: Instant::now(), renders: 0, asked_full: 0, asked_slow: 0, frame: Duration::ZERO, paint: Duration::ZERO, worst: Duration::ZERO, painted: 0 }
    }
}

pub struct LyricsView {
    epoch: Instant,
    last_frame: f64,
    last_sync: f64,
    clock: Clock,
    track: Option<Track>,
    load: Load,
    load_seq: u64,
    /// Where the last keyboard step sent the song (ms), and when
    stepped: Option<(f64, f64)>,
    /// How many times this song's lyrics have failed to load
    failures: usize,
    /// The song whose lyrics were last fetched ahead
    ahead: Option<String>,
    loading_since: f64,
    player: Option<Player>,
    poster: Option<AnyElement>,

    // The ground
    backdrop: Option<Backdrop>,
    backdrop_art: Art,
    backdrop_since: f64,
    previous_backdrop: Option<Backdrop>,
    backdrop_seq: u64,
    overlays: Option<Overlays>,
    /// The area as last painted (the ground is sized from it)
    pub(crate) area: Option<Size<Pixels>>,

    // The page
    pub(crate) page: Option<Page>,
    page_key: (usize, u32, u32, u32),
    pub(crate) anims: Vec<LineAnim>,
    scroll_target: f32,
    last_focus: Option<usize>,
    seen_jumps: u64,
    /// Snap everything into place on the next frame (new lyrics, a seek)
    snap: bool,
    user_scroll: Spring,
    user_scrolled_at: f64,
    /// 1 while a long instrumental gap rests the page
    rest: Spring,
    pub(crate) hovered: Option<usize>,
    /// Where each visible line was painted, for clicks
    pub(crate) hits: Vec<(Bounds<Pixels>, usize)>,
    /// Something is still moving: keep drawing
    pub(crate) moving: bool,

    // The now-playing bar and the frame loop
    opened_at: f64,
    /// When the track last changed, and when its lyrics landed
    changed_at: f64,
    arrived_at: f64,
    last_input: f64,
    /// The pointer is over where the bar is (or would be)
    pointer_low: bool,
    /// 0 hidden, 1 shown; eased into [`Self::bar_opacity`]
    bar: f32,
    bar_moving: bool,
    /// `MARKIFY_LYRICS_IDLE=1`: draw as if nothing had been touched for a
    /// while (for screenshots of the page with the bar away)
    force_idle: bool,
    /// A slow frame is already on its way
    slow_frame_due: bool,
    frame_started: Instant,
    stats: Option<Stats>,
}

impl LyricsView {
    fn new(cx: &mut Context<Self>) -> Self {
        let stats = std::env::var("MARKIFY_LYRICS_STATS").is_ok_and(|v| v == "1");
        if stats {
            // Report on a timer of its own, so a view that has stopped
            // drawing says so too
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                if this.update(cx, |this, _| this.report()).is_err() {
                    break;
                }
            })
            .detach();
        }
        LyricsView {
            epoch: Instant::now(),
            last_frame: 0.0,
            last_sync: -100.0,
            clock: Clock::default(),
            track: None,
            load: Load::Idle,
            load_seq: 0,
            stepped: None,
            failures: 0,
            ahead: None,
            loading_since: 0.0,
            player: None,
            poster: None,
            backdrop: None,
            backdrop_art: Art::None,
            backdrop_since: -100.0,
            previous_backdrop: None,
            backdrop_seq: 0,
            overlays: None,
            area: None,
            page: None,
            page_key: (0, 0, 0, 0),
            anims: Vec::new(),
            scroll_target: 0.0,
            last_focus: None,
            seen_jumps: 0,
            snap: true,
            user_scroll: Spring::new(0.0, 1.6, 1.0),
            user_scrolled_at: -100.0,
            rest: Spring::new(0.0, 0.55, 1.0),
            hovered: None,
            hits: Vec::new(),
            moving: false,
            opened_at: -100.0,
            changed_at: -100.0,
            arrived_at: -100.0,
            last_input: -100.0,
            pointer_low: false,
            bar: 1.0,
            bar_moving: false,
            force_idle: std::env::var("MARKIFY_LYRICS_IDLE").is_ok_and(|v| v == "1"),
            slow_frame_due: false,
            frame_started: Instant::now(),
            stats: stats.then(Stats::new),
        }
    }

    pub(crate) fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }

    /// A song is on the page, line by line (and not a poster or a message)
    fn has_page(&self) -> bool {
        matches!(&self.load, Load::Ready(lyrics) if !lyrics.lines.is_empty())
    }

    /// The song has no lyrics to show: the page is its cover
    fn wants_poster(&self) -> bool {
        match &self.load {
            Load::Missing | Load::Failed => true,
            Load::Ready(lyrics) => lyrics.lines.is_empty(),
            Load::Idle | Load::Loading => false,
        }
    }

    /// The size of the cover the page wants to show in a window this big,
    /// if any
    /// Whether the next song's lyrics should be fetched now
    fn wants_ahead(&self, on: Option<&str>, next: &str) -> bool {
        // On the frame a song changes the view still holds the last one
        let same = self.track.as_ref().map(|t| t.uri.as_str()) == on;
        let settled = same && !matches!(self.load, Load::Idle | Load::Loading);
        ahead_due(settled, self.now() - self.changed_at, next, self.ahead.as_deref())
    }

    /// Fetch the next song's lyrics while this one plays. The result goes
    /// to the source's cache and nowhere else, so the words are there the
    /// moment the song changes.
    fn fetch_ahead(&mut self, track: &Track, fixture: bool, cx: &mut Context<Self>) {
        self.ahead = Some(track.uri.clone());
        if is_local(&track.uri) {
            return;
        }
        // The one-track switch signs in for every fetch; not worth it here
        if std::env::var_os("MARKIFY_LYRICS_TRACK").is_some_and(|id| !id.is_empty()) {
            return;
        }
        let source = cx.try_global::<SourceSlot>().map(|s| s.0.clone()).unwrap_or_else(|| default_source(fixture));
        let query = query(track);
        cx.background_executor()
            .spawn(async move {
                match source.fetch(&query) {
                    Ok(found) => log::debug!("lyrics: fetched ahead {} ({})", query.uri, if found.is_some() { "found" } else { "none" }),
                    Err(e) => log::debug!("lyrics: fetching ahead {}: {e:#}", query.uri),
                }
            })
            .detach();
    }

    /// The cover's size, as asked of `hearth::art::artwork` (which zooms
    /// it): the cover beside the words is placed in window points
    fn cover_wanted(&self, viewport: Size<Pixels>, window: &Window) -> Option<f32> {
        let zoom = hearth::zoom::chosen();
        if self.wants_poster() {
            return Some(POSTER * poster_zoom(viewport.height.into()) / zoom);
        }
        self.companion_cover(viewport, window).map(|(_, size, _)| size / zoom)
    }

    /// Where the cover beside the words goes and how large it is (smaller
    /// than the stage has it where its title is large), and its title's
    /// second line (see `layout::companion_size`)
    fn companion_cover(&self, area: Size<Pixels>, window: &Window) -> Option<(f32, f32, f32)> {
        let (x, size) = self.stage(area).cover?;
        let zoom = self.type_zoom(area);
        let title = self.track.as_ref().map(|t| t.name.as_str()).unwrap_or("");
        let title_w = text_width(window, title, FontWeight::BOLD, layout::COMPANION_TITLE);
        let extra = layout::companion_extra(title_w, size, zoom);
        let size = layout::companion_size(area.height.into(), size, zoom, extra, BAR_HEIGHT * chrome_zoom())?;
        Some((x, size, extra))
    }

    /// Whether the lyrics have two voices, and whether they're synced (as
    /// far as known)
    fn kind(&self) -> (bool, bool) {
        let duet = matches!(&self.load, Load::Ready(lyrics) if lyrics.has_duet());
        let synced = !matches!(&self.load, Load::Ready(lyrics) if !lyrics.is_synced());
        (duet, synced)
    }

    /// The zoom the words (and the cover's title) are set at here
    fn type_zoom(&self, area: Size<Pixels>) -> f32 {
        let (duet, synced) = self.kind();
        layout::lyric_zoom(hearth::zoom::chosen(), area.width.into(), area.height.into(), duet, synced, close_reach())
    }

    /// How the page is divided in an area this big, in window points
    fn stage(&self, area: Size<Pixels>) -> layout::Stage {
        let (duet, synced) = self.kind();
        let zoom = self.type_zoom(area);
        let mut stage = layout::stage_at(area.width.into(), area.height.into(), duet, synced, zoom, close_reach());
        if matches!(self.load, Load::Idle) {
            stage.cover = None;
        }
        stage
    }

    /// The cover, title and artist beside the words. The cover is placed in
    /// window points, like the words; its title and artist are set at the
    /// words' zoom.
    fn companion(&mut self, area: Size<Pixels>, window: &Window) -> Option<AnyElement> {
        use hearth::px;
        if self.wants_poster() {
            return None;
        }
        let (x, size, extra) = self.companion_cover(area, window)?;
        let zoom = self.type_zoom(area);
        let cover = self.poster.take()?;
        let track = self.track.as_ref()?;
        let artist = track.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
        let top = layout::companion_top(area.height.into(), size, zoom, extra);
        Some(hearth::zoom::scoped(zoom, || {
            let shadow = BoxShadow { color: hsla(0., 0., 0., 0.42), offset: point(px(0.), px(24.)), blur_radius: px(64.), spread_radius: px(0.), inset: false };
            div()
                .absolute()
                .left(gpui_kit::px(x))
                .top(gpui_kit::px(top))
                .w(gpui_kit::px(size))
                .flex()
                .flex_col()
                .child(div().rounded(px(8.)).shadow(vec![shadow]).child(cover))
                .child(
                    div()
                        .mt(px(22.))
                        .text_size(px(layout::COMPANION_TITLE))
                        .font_weight(FontWeight::BOLD)
                        .text_color(white(0.94))
                        // Two lines where it's longer than the cover is wide
                        .when(extra > 0.0, |d| d.line_clamp(2).text_ellipsis())
                        .when(extra <= 0.0, |d| d.truncate())
                        .child(track.name.clone()),
                )
                .child(div().mt(px(3.)).text_size(px(15.)).text_color(white(0.56)).truncate().child(artist))
                .into_any_element()
        }))
    }

    /// How visible the now-playing bar is, 0..=1
    pub(crate) fn bar_opacity(&self) -> f32 {
        ease_in_out(self.bar)
    }

    /// 0 following the song, 1 while the page is held where the owner
    /// scrolled it
    pub(crate) fn browse(&self) -> f32 {
        let d = self.user_scroll.position.abs();
        ease_in_out(((d - 2.0) / 38.0).clamp(0.0, 1.0))
    }

    /// 1 while a long instrumental gap rests the page
    pub(crate) fn rest(&self) -> f32 {
        self.rest.position.clamp(0.0, 1.0)
    }

    /// The light sung words give off: white with a little of the cover in it
    pub(crate) fn glow_color(&self) -> Hsla {
        let Some(backdrop) = &self.backdrop else { return white(1.0) };
        let [r, g, b] = backdrop.palette.glow.map(|c| 0.8 + 0.2 * c);
        Rgba { r, g, b, a: 1.0 }.into()
    }

    /// The pointer moved, a key went down or the wheel turned: the bar
    /// comes back. `at` is where the pointer is, when that is known.
    fn touched(&mut self, at: Option<Point<Pixels>>, area: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.last_input = self.now();
        let mut changed = self.bar < 1.0;
        if let Some(at) = at {
            let low = area.contains(&at) && at.y > area.bottom() - px(BAR_HEIGHT * chrome_zoom() + 12.);
            changed |= low != self.pointer_low;
            self.pointer_low = low;
        }
        if changed {
            cx.notify();
        }
    }

    /// What the app knows, on every render: the track, its cover, where the
    /// player is
    fn sync(&mut self, state: Synced, cx: &mut Context<Self>) {
        let Synced { track, next, cover, poster, position_ms, playing, fixture, player, holding } = state;
        let now = self.now();
        if let Some(next) = &next {
            self.fetch_ahead(next, fixture, cx);
        }
        // The bar doesn't leave from under a held slider
        if holding {
            self.last_input = now;
        }
        self.frame_started = Instant::now();
        let dt = ((now - self.last_sync) as f32).clamp(0.0, 0.1);
        // Opened (again): the bar is there to begin with
        if now - self.last_sync > 0.5 {
            self.opened_at = now;
            self.last_input = now;
            self.bar = 1.0;
        }
        self.last_sync = now;
        self.player = player;
        self.poster = poster;
        let changed = self.track.as_ref().map(|t| &t.uri) != track.as_ref().map(|t| &t.uri);
        if changed {
            self.changed_at = now;
            self.stepped = None;
            self.track = track.clone();
            self.clock.reset(now, position_ms, playing);
            self.page = None;
            self.anims.clear();
            self.hits.clear();
            self.hovered = None;
            self.snap = true;
            self.user_scroll.set(0.0);
            self.rest.set(0.0);
            self.load_seq += 1;
            match &track {
                None => self.load = Load::Idle,
                Some(track) => self.fetch(track, fixture, settle_for(position_ms), cx),
            }
        } else {
            // A seek, or play and pause, is input too, whichever key or
            // device it came from: the bar comes back for it
            let (jumps, was_playing) = (self.clock.jumps(), self.clock.playing());
            self.clock.report(now, position_ms, playing);
            if self.clock.jumps() != jumps || playing != was_playing {
                self.last_input = now;
            }
        }

        // The bar stays while paused, while the page isn't a song's lines,
        // for a moment after any input, and while the pointer is on it
        let show = if self.force_idle { false } else { !playing || !self.has_page() || self.pointer_low || now - self.last_input < BAR_HOLD_S };
        let goal = if show { 1.0 } else { 0.0 };
        self.bar = if show { (self.bar + dt / BAR_IN_S).min(1.0) } else { (self.bar - dt / BAR_OUT_S).max(0.0) };
        if self.force_idle {
            self.bar = 0.0;
        }
        self.bar_moving = self.bar != goal;

        // The ground follows the cover, once the cover is decoded
        let Some(track) = &self.track else { return };
        if track.album.art == self.backdrop_art {
            return;
        }
        let Some(cover) = cover else { return };
        self.backdrop_art = track.album.art.clone();
        self.backdrop_seq += 1;
        let seq = self.backdrop_seq;
        let made = cx.background_executor().spawn(async move { Backdrop::from_render(&cover) });
        cx.spawn(async move |this, cx| {
            let made = made.await;
            this.update(cx, |this, cx| {
                if this.backdrop_seq != seq {
                    return;
                }
                this.previous_backdrop = this.backdrop.take();
                this.backdrop = made;
                // The first ground of a session is simply there
                this.backdrop_since = if this.previous_backdrop.is_some() { this.now() } else { -100.0 };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn fetch(&mut self, track: &Track, fixture: bool, settle: f64, cx: &mut Context<Self>) {
        // A file's name is nobody else's business: no one is asked
        if is_local(&track.uri) {
            self.load = Load::Missing;
            self.page = None;
            return;
        }
        self.load = Load::Loading;
        self.loading_since = self.now();
        self.failures = 0;
        self.request(track.clone(), fixture, settle, cx);
    }

    /// Get this track's lyrics from the source. What the source has at hand
    /// comes at once. A request that has to go out waits `settle` seconds
    /// first, and isn't made if the song has changed by then. Called again,
    /// with the failure message still up, when a try fails.
    fn request(&mut self, track: Track, fixture: bool, settle: f64, cx: &mut Context<Self>) {
        let seq = self.load_seq;
        let source = cx.try_global::<SourceSlot>().map(|s| s.0.clone()).unwrap_or_else(|| default_source(fixture));
        let query = query(&track);
        cx.spawn(async move |this, cx| {
            let (near, wanted) = (source.clone(), query.clone());
            let at_hand = cx.background_executor().spawn(async move { near.at_hand(&wanted) }).await;
            let result = match at_hand {
                Some(found) => Ok(found),
                None => {
                    if settle > 0.0 {
                        cx.background_executor().timer(Duration::from_secs_f64(settle)).await;
                        // Skipped past already: nobody is asked about this song
                        if this.update(cx, |this, _| this.load_seq != seq).unwrap_or(true) {
                            log::debug!("lyrics: {} was skipped, nothing asked", query.uri);
                            return;
                        }
                    }
                    log::debug!("lyrics: asking for {} ({} ms)", query.uri, query.duration_ms);
                    cx.background_executor().spawn(async move { source.fetch(&query) }).await
                }
            };
            let retry = this.update(cx, |this, cx| {
                if this.load_seq != seq {
                    return None;
                }
                let load = match result {
                    Ok(Some(lyrics)) => {
                        let timed = lyrics.lines.iter().filter(|l| !l.words.is_empty()).count();
                        log::debug!("lyrics: {} lines from {}, {:?}, {timed} with word times", lyrics.lines.len(), lyrics.provider, lyrics.sync);
                        Load::Ready(Arc::new(lyrics))
                    }
                    Ok(None) => Load::Missing,
                    Err(e) => {
                        log::warn!("lyrics: {e:#}");
                        Load::Failed
                    }
                };
                let failed = matches!(load, Load::Failed);
                // A retry that fails too changes nothing on the page
                if !(failed && matches!(this.load, Load::Failed)) {
                    this.load = load;
                    this.page = None;
                    this.snap = true;
                    this.arrived_at = this.now();
                }
                let retry = if failed { RETRY_AFTER_S.get(this.failures).copied() } else { None };
                this.failures += failed as usize;
                cx.notify();
                retry
            });
            let Ok(Some(wait)) = retry else { return };
            cx.background_executor().timer(Duration::from_secs_f64(wait)).await;
            this.update(cx, |this, cx| {
                if this.load_seq == seq && matches!(this.load, Load::Failed) {
                    this.request(track, fixture, 0.0, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn seek_to_line(&mut self, index: usize) {
        let Load::Ready(lyrics) = &self.load else { return };
        let (Some(ms), Some(player)) = (lyrics.seek_target(index), &self.player) else { return };
        player.send(Command::Seek(ms));
        // Follow at once; don't wait out the scroll hold
        self.user_scrolled_at = -100.0;
        self.user_scroll.target = 0.0;
    }

    fn step(&mut self, forward: bool) {
        let Load::Ready(lyrics) = &self.load else { return };
        if lyrics.is_synced() {
            // From where the song will be in a moment, so two quick steps
            // move two lines even before the player reports the first seek
            let at = self.stepped.filter(|(_, when)| self.now() - when < 0.6).map(|(ms, _)| ms).unwrap_or_else(|| self.clock.position(self.now()));
            let Some(index) = lyrics.step_from(at, forward) else { return };
            self.stepped = lyrics.seek_target(index).map(|ms| (ms as f64 + 1.0, self.now()));
            self.seek_to_line(index);
        } else if let Some(area) = self.area {
            let height: f32 = area.height.into();
            self.scrolled(if forward { -height * 0.3 } else { height * 0.3 }, height);
        }
    }

    pub(crate) fn scrolled(&mut self, dy: f32, area_height: f32) {
        let Some(page) = &self.page else { return };
        let synced = matches!(&self.load, Load::Ready(lyrics) if lyrics.is_synced());
        // Measured as the page is drawn: a folded interlude takes no room
        let blocks = page.blocks.iter().zip(&self.anims).map(|(b, a)| (b.gap, b.height, a.open.target));
        // Plain text ends with its two credit notes clear of the bar
        let foot = (paint::CREDIT_GAP + 34.0) * page.zoom + BAR_HEIGHT * chrome_zoom() + 24.0;
        let (top, bottom) = layout::scroll_bounds(blocks, self.scroll_target, area_height, synced, area_height * ANCHOR, foot);
        // Text that fits the window doesn't move at all
        let next = (self.user_scroll.position - dy).clamp(top.min(0.0), bottom.max(0.0));
        self.user_scroll.set(next);
        self.user_scrolled_at = self.now();
    }

    /// Advance everything to now. Returns the track position (ms) the frame
    /// is drawn at.
    pub(crate) fn tick(&mut self, area: Size<Pixels>, window: &Window) -> f64 {
        let now = self.now();
        let dt = ((now - self.last_frame) as f32).clamp(0.0, 0.1);
        self.last_frame = now;
        let t = self.clock.position(now);
        self.moving = false;
        let Load::Ready(lyrics) = &self.load else { return t };
        let lyrics = lyrics.clone();
        let (w, h): (f32, f32) = (area.width.into(), area.height.into());

        // Layout, when the lyrics, the area or the zoom change
        let zoom = hearth::zoom::chosen();
        let key = (Arc::as_ptr(&lyrics) as usize, w.to_bits(), h.to_bits(), zoom.to_bits());
        if self.page.is_none() || self.page_key != key {
            self.page = Some(layout::layout(&lyrics, w, h, zoom, close_reach(), window));
            self.page_key = key;
            if self.anims.len() != lyrics.lines.len() {
                self.anims = (0..lyrics.lines.len()).map(|_| LineAnim::new()).collect();
            }
            self.snap = true;
        }
        let page = self.page.as_ref().expect("laid out above");

        let synced = lyrics.is_synced();
        let focus = if synced { lyrics.focus_at(t + SCROLL_LEAD_MS) } else { None };

        // A seek across the song lands at once; a short hop still glides
        if self.clock.jumps() != self.seen_jumps {
            self.seen_jumps = self.clock.jumps();
            let far = match (focus, self.last_focus) {
                (Some(a), Some(b)) => a.abs_diff(b) > 6,
                (None, None) => false,
                _ => true,
            };
            self.snap |= far;
        }

        // Which lines are lit, which interludes are open, whether a long
        // gap rests the page
        let mut resting = false;
        for (i, line) in lyrics.lines.iter().enumerate() {
            let a = &mut self.anims[i];
            let lit = synced && !line.is_interlude() && t >= line.start as f64 - PRELIGHT_MS && t < line.end as f64;
            // A line lights quickly, on the beat, and lets go slowly
            if lit != (a.emph.target > 0.5) {
                if lit {
                    a.emph.tune(2.3, 0.86);
                } else {
                    a.emph.tune(1.3, 1.0);
                }
            }
            a.emph.target = if lit { 1.0 } else { 0.0 };
            a.open.target = if !line.is_interlude() || (synced && line.active_at(t + SCROLL_LEAD_MS)) || !synced { 1.0 } else { 0.0 };
            a.hover.target = if self.hovered == Some(i) && synced { 1.0 } else { 0.0 };
            if synced && line.is_interlude() && line.end.saturating_sub(line.start) >= REST_MIN_MS {
                resting |= t >= line.start as f64 && t < line.end as f64 - REST_ENDS_EARLY_MS;
            }
        }
        self.rest.target = if resting { 1.0 } else { 0.0 };

        // Where the page should rest (the focus line's center on the
        // anchor) and how many lines each line is from the focus, both
        // measured with every interlude at the size it is heading for. A
        // background vocal counts as part of its lead line; a folded
        // interlude doesn't count at all.
        let anchor = h * ANCHOR;
        let mut y = 0.0;
        let mut target = None;
        let mut rank = 0.0f32;
        let mut ranks: Vec<f32> = Vec::with_capacity(page.blocks.len());
        for (i, b) in page.blocks.iter().enumerate() {
            let open = self.anims[i].open.target;
            y += b.gap * open;
            if Some(i) == focus {
                target = Some(y + b.height * 0.5 - anchor);
            }
            y += b.height * open;
            match b.kind {
                LineKind::Background => ranks.push((rank - 1.0).max(0.0)),
                LineKind::Lead => {
                    ranks.push(rank);
                    rank += 1.0;
                }
                LineKind::Interlude => {
                    ranks.push(rank);
                    rank += open;
                }
            }
        }
        let target = match (target, synced) {
            (Some(t), _) => t,
            // Before the first line: the top of the page rests on the anchor
            (None, true) => -anchor + page.blocks.first().map(|b| b.height * 0.5).unwrap_or(0.0),
            // Plain text starts near the top and is scrolled by hand
            (None, false) => -(h * 0.11).max(88.0 * page.zoom),
        };
        // Before the first line everything is still to come
        let focus_rank = focus.map(|f| ranks[f]).unwrap_or(-1.0);
        let depth_of = |i: usize| if synced { ranks[i] - focus_rank } else { 0.0 };

        if self.snap {
            for (i, a) in self.anims.iter_mut().enumerate() {
                a.offset.set(target);
                a.depth.set(depth_of(i));
                a.pending = None;
                let v = a.emph.target;
                a.emph.set(v);
                let v = a.open.target;
                a.open.set(v);
            }
            let v = self.rest.target;
            self.rest.set(v);
            self.snap = false;
        } else if (target - self.scroll_target).abs() > 0.5 || focus != self.last_focus {
            // The wave: the focus line goes now, the lines below follow one
            // after another, and the lines above peel away a little quicker
            for (i, a) in self.anims.iter_mut().enumerate() {
                let depth = depth_of(i);
                let delay = if depth > 0.0 { depth.min(STAGGER_MAX_LINES) as f64 * STAGGER_BELOW_S } else { (-depth).min(STAGGER_MAX_LINES) as f64 * STAGGER_ABOVE_S };
                if delay <= 0.0 {
                    a.offset.target = target;
                    a.depth.target = depth;
                    a.pending = None;
                } else {
                    a.pending = Some((now + delay, target, depth));
                }
            }
        }
        self.scroll_target = target;
        self.last_focus = focus;

        // The wheel: hold, then let go
        if now - self.user_scrolled_at > USER_SCROLL_HOLD_S && synced && self.clock.playing() {
            self.user_scroll.target = 0.0;
        } else {
            let p = self.user_scroll.position;
            self.user_scroll.target = p;
        }
        self.user_scroll.step(dt);
        self.rest.step(dt);
        self.moving |= !self.user_scroll.settled(0.1) || !self.rest.settled(0.002);

        for a in &mut self.anims {
            if let Some((at, target, depth)) = a.pending {
                if now >= at {
                    a.offset.target = target;
                    a.depth.target = depth;
                    a.pending = None;
                } else {
                    self.moving = true;
                }
            }
            a.offset.step(dt);
            a.depth.step(dt);
            a.emph.step(dt);
            a.open.step(dt);
            a.hover.step(dt);
            self.moving |= !a.offset.settled(0.05) || !a.depth.settled(0.004) || !a.emph.settled(0.002) || !a.open.settled(0.002) || !a.hover.settled(0.004);
        }
        t
    }

    pub(crate) fn user_offset(&self) -> f32 {
        self.user_scroll.position
    }

    /// The lyrics' paint is done for this frame
    pub(crate) fn painted(&mut self, paint: Duration) {
        let frame = self.frame_started.elapsed();
        if let Some(stats) = &mut self.stats {
            stats.painted += 1;
            stats.paint += paint;
            stats.frame += frame;
            stats.worst = stats.worst.max(frame);
        }
    }

    fn report(&mut self) {
        let Some(stats) = &mut self.stats else { return };
        let secs = stats.since.elapsed().as_secs_f64().max(0.001);
        let per = |total: Duration, n: u32| if n == 0 { 0.0 } else { total.as_secs_f64() * 1000.0 / n as f64 };
        eprintln!(
            "lyrics stats: {:.1} renders/s, asked for a frame {:.1}/s and a slow frame {:.1}/s; render+paint {:.2} ms a frame (worst {:.2}), text paint {:.2} ms",
            stats.renders as f64 / secs,
            stats.asked_full as f64 / secs,
            stats.asked_slow as f64 / secs,
            per(stats.frame, stats.painted),
            stats.worst.as_secs_f64() * 1000.0,
            per(stats.paint, stats.painted),
        );
        *stats = Stats::new();
    }

    /// A page with no lines to show: the cover, the song, and why
    fn poster(&mut self, status: &str) -> AnyElement {
        let height = hearth::zoom::window().1;
        hearth::zoom::scoped(poster_zoom(height), || self.poster_at(status))
    }

    fn poster_at(&mut self, status: &str) -> AnyElement {
        use hearth::px;
        let (title, artist) = match &self.track {
            Some(t) => (t.name.clone(), t.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")),
            None => Default::default(),
        };
        let shadow = BoxShadow { color: hsla(0., 0., 0., 0.45), offset: point(px(0.), px(20.)), blur_radius: px(60.), spread_radius: px(0.), inset: false };
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .children(self.poster.take().map(|cover| div().rounded(px(8.)).shadow(vec![shadow]).mb(px(28.)).child(cover)))
            .child(div().text_size(px(26.)).font_weight(FontWeight::BOLD).text_color(white(0.95)).child(title))
            .child(div().mt(px(4.)).text_size(px(15.)).text_color(white(0.55)).child(artist))
            .child(div().mt(px(18.)).text_size(px(13.)).text_color(white(0.4)).child(status.to_string()))
            .into_any_element()
    }

    fn message(&self, title: &str, detail: &str) -> AnyElement {
        use hearth::px;
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(div().text_size(px(26.)).font_weight(FontWeight::BOLD).text_color(white(0.92)).child(title.to_string()))
            .when(!detail.is_empty(), |d| d.child(div().text_size(px(14.)).text_color(white(0.45)).child(detail.to_string())))
            .into_any_element()
    }

    /// The ground for an area of this size, bottom layer first: the field,
    /// the pools (the old cover's fading out under the new one's), the
    /// vignette and the grain. The flag says a cross-fade is under way.
    fn ground(&mut self, area: Size<Pixels>, window: &mut Window) -> (Vec<AnyElement>, bool) {
        let now = self.now();
        let fade = ease_in_out((((now - self.backdrop_since) / CROSSFADE_S) as f32).clamp(0.0, 1.0));
        if fade >= 1.0 {
            if let Some(old) = self.previous_backdrop.take() {
                // Its textures can leave the atlas
                for image in old.images() {
                    window.drop_image(image).ok();
                }
            }
        }
        let (w, h): (f32, f32) = (area.width.into(), area.height.into());
        let poses = backdrop::poses(now);
        let rest = self.rest();
        let mut layers: Vec<AnyElement> = Vec::with_capacity(40);
        for (set, amount) in [(&self.previous_backdrop, 1.0 - fade), (&self.backdrop, if self.previous_backdrop.is_some() { fade } else { 1.0 })] {
            let Some(set) = set else { continue };
            // The first of the two is the floor; the second fades in over it
            let field_alpha = if layers.is_empty() { 1.0 } else { amount };
            layers.push(div().absolute().inset_0().bg(set.field()).opacity(field_alpha).into_any_element());
            for (image, pose) in set.pools.iter().zip(poses) {
                let rect = pose.rect(w, h);
                // A long instrumental gap lets the ground come up
                let opacity = (pose.opacity * amount * (1.0 + 0.08 * rest)).min(1.0);
                layers.push(stretched(image.clone(), rect, backdrop::POOL_SIDE).opacity(opacity).into_any_element());
            }
        }
        if rest > 0.004 {
            layers.push(div().absolute().inset_0().bg(white(0.014 * rest)).into_any_element());
        }
        let overlays = self.overlays.get_or_insert_with(Overlays::new);
        let whole = Bounds { origin: point(px(0.), px(0.)), size: area };
        layers.push(stretched(overlays.vignette.clone(), whole, backdrop::VIGNETTE_SIDE).into_any_element());
        // The grain, one texel to a device pixel, tiled from the corner
        let tile = backdrop::GRAIN_SIDE as f32 / window.scale_factor();
        let (cols, rows) = ((w / tile).ceil() as usize, (h / tile).ceil() as usize);
        for row in 0..rows {
            for col in 0..cols {
                layers.push(
                    div()
                        .absolute()
                        .left(px(col as f32 * tile))
                        .top(px(row as f32 * tile))
                        .size(px(tile))
                        .child(img(overlays.grain.clone()).size_full().object_fit(ObjectFit::Fill))
                        .into_any_element(),
                );
            }
        }
        (layers, fade < 1.0 && self.previous_backdrop.is_some())
    }
}

impl Render for LyricsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let now = self.now();
        let playing = self.clock.playing();

        // The area as last painted; before the first paint, the window
        let area = self.area.unwrap_or_else(|| window.viewport_size());
        let (ground, fading) = self.ground(area, window);
        let appear = (((now - self.opened_at) / APPEAR_S) as f32).clamp(0.0, 1.0);

        let mut loading = false;
        let content: AnyElement = match &self.load {
            Load::Ready(lyrics) if lyrics.lines.is_empty() => {
                let status = if lyrics.instrumental { "Instrumental" } else { "No lyrics for this song" };
                self.poster(status)
            }
            Load::Ready(lyrics) => {
                let lyrics = lyrics.clone();
                let painter = view.clone();
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, cx| {
                        painter.update(cx, |this, cx| paint::page(this, &lyrics, bounds, &hitbox, window, cx));
                        paint::listen(painter, bounds, window);
                    },
                )
                .absolute()
                .size_full()
                .into_any_element()
            }
            Load::Idle => self.message("Nothing playing", ""),
            Load::Loading => {
                loading = true;
                // Three dots where the first line will be, unless the
                // lyrics are there before anyone could wonder
                let waited = (now - self.loading_since) as f32;
                let glow = self.glow_color();
                let (zoom, reach) = (hearth::zoom::chosen(), close_reach());
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let (w, h): (f32, f32) = (bounds.size.width.into(), bounds.size.height.into());
                        // Where the page's first line will be
                        let zoom = layout::lyric_zoom(zoom, w, h, false, true, reach);
                        let size = layout::font_size(w, h) * zoom;
                        let (left, _) = layout::column_at(w, h, size, false, true, zoom, reach);
                        let fade = ease_in_out(((waited - 0.2) / 0.24).clamp(0.0, 1.0));
                        let x = f32::from(bounds.origin.x) + left;
                        let cy = f32::from(bounds.origin.y) + h * ANCHOR;
                        // The dots light in turn, round and round
                        paint::dots_at(window, x, cy, size, (waited / 1.8).fract() * 1.3, waited, 1.0, fade, glow);
                    },
                )
                .absolute()
                .size_full()
                .into_any_element()
            }
            Load::Missing => self.poster("No lyrics for this song"),
            // While a retry is still to come, say so
            Load::Failed if self.failures <= RETRY_AFTER_S.len() => self.poster("Couldn't load the lyrics. Trying again in a moment."),
            Load::Failed => self.poster("Couldn't load the lyrics. They'll be tried again next time."),
        };

        // A new song comes up softly: its words when they land, its cover
        // and title when the track changes
        let arrive = (((now - self.arrived_at) / ARRIVE_S) as f32).clamp(0.0, 1.0);
        let change = (((now - self.changed_at) / ARRIVE_S) as f32).clamp(0.0, 1.0);
        let content = if arrive < 1.0 && !loading { div().absolute().size_full().opacity(ease_out_cubic(arrive)).child(content).into_any_element() } else { content };
        let companion = self.companion(area, window);
        let companion = if change < 1.0 { companion.map(|c| div().absolute().size_full().opacity(ease_out_cubic(change)).child(c).into_any_element()) } else { companion };

        // Keep drawing while anything moves, and only then. Every frame:
        // the fill while a synced song plays, springs until they settle, a
        // cross-fade, the bar's fade, the view's own arrival. A slow frame:
        // the drifting ground while a song without a synced page plays, and
        // the moment the bar is due to leave. Otherwise nothing, until the
        // app or the pointer says something changed.
        let synced_page = matches!(&self.load, Load::Ready(lyrics) if lyrics.is_synced() && !lyrics.lines.is_empty());
        let full = (playing && synced_page) || self.moving || fading || self.bar_moving || appear < 1.0 || arrive < 1.0 || change < 1.0 || loading;
        let slow = !full && playing;
        let mut timer = false;
        if full {
            window.request_animation_frame();
        } else if slow && !self.slow_frame_due {
            self.slow_frame_due = true;
            timer = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DRIFT_FRAME).await;
                this.update(cx, |this, cx| {
                    this.slow_frame_due = false;
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        if let Some(stats) = &mut self.stats {
            stats.renders += 1;
            stats.asked_full += full as u32;
            stats.asked_slow += timer as u32;
        }

        // Measures the area for the next frame's ground, and hears every
        // move of the pointer, key and wheel (which bring the bar back)
        let measurer = view.clone();
        let listener = view.clone();
        let measure = canvas(
            move |bounds, _, cx| {
                measurer.update(cx, |this, cx| {
                    if this.area != Some(bounds.size) {
                        this.area = Some(bounds.size);
                        cx.notify();
                    }
                })
            },
            move |bounds, _, window, _| {
                let view = listener.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        view.update(cx, |this, cx| this.touched(Some(ev.position), bounds, cx));
                    }
                });
                let view = listener.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        view.update(cx, |this, cx| this.touched(Some(ev.position), bounds, cx));
                    }
                });
                let view = listener.clone();
                window.on_mouse_event(move |ev: &ScrollEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        view.update(cx, |this, cx| this.touched(Some(ev.position), bounds, cx));
                    }
                });
                let view = listener.clone();
                window.on_key_event(move |_: &KeyDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        view.update(cx, |this, cx| this.touched(None, bounds, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full();

        // With the bar away, a hairline along the bottom still says how far
        // through the song is
        let hairline = self.track.as_ref().filter(|_| self.has_page()).map(|track| {
            let done = (self.clock.position(now) / track.duration_ms.max(1) as f64).clamp(0.0, 1.0) as f32;
            div().absolute().left_0().bottom_0().h(px(2. * chrome_zoom())).w(area.width * done).bg(white(0.35 * (1.0 - self.bar_opacity())))
        });
        // Arriving: the page comes up out of the app's own ground
        let veil = (appear < 1.0).then(|| div().absolute().inset_0().bg(c(BG)).opacity(1.0 - ease_out_cubic(appear)));

        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(c(BG))
            .font_family(FONT)
            .child(measure)
            .children(ground)
            .children(companion)
            .child(content)
            .children(hairline)
            .children(veil)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_close_button_comes_and_goes_with_the_bar() {
        assert!(close_shown(1.0), "shown with the bar");
        assert!(close_shown(0.3), "still there while the bar fades");
        assert!(!close_shown(0.0), "gone (and unclickable) while idle");
    }

    #[::core::prelude::v1::test]
    fn the_close_button_stays_clear_of_the_words() {
        // (Below the drag band is checked where CLOSE_TOP is set.)
        // Right of every line, at every window size the app allows (900×600 up)
        for w in (900..=3200).step_by(20).map(|w| w as f32) {
            for h in (600..=1800).step_by(50).map(|h| h as f32) {
                let size = layout::font_size(w, h);
                for (duet, synced) in [(false, true), (true, true), (false, false)] {
                    let (left, column) = layout::column(w, h, size, duet, synced);
                    let button_left = w - CLOSE_RIGHT - CLOSE_SIZE;
                    assert!(left + column <= button_left, "{w}×{h} duet {duet} synced {synced}: words reach {} under the button at {button_left}", left + column);
                }
            }
        }
    }

    #[::core::prelude::v1::test]
    fn the_page_holds_together_at_every_zoom() {
        use hearth::zoom::STEPS;
        let windows = [(900., 600.), (1280., 800.), (1440., 900.), (1512., 982.), (1920., 1080.), (2560., 1440.), (3200., 900.), (900., 1400.), (1400., 2356.), (2880., 1800.)];
        for (w, h) in windows {
            for (duet, synced) in [(false, true), (true, true), (false, false)] {
                let mut last = 0.0;
                for chosen in STEPS {
                    let at = format!("{w}×{h} at {chosen}, duet {duet} synced {synced}");
                    // The bar and the close button at their own (capped) zoom
                    let chrome = crate::views::root::frame_layout(w, h, chosen, false).bar_zoom;
                    let zoom = layout::lyric_zoom(chosen, w, h, duet, synced, reach(chrome));
                    // Every step in makes the words bigger, never more than the zoom
                    assert!(zoom > last && zoom <= chosen, "{at}: words at {zoom} after {last}");
                    last = zoom;
                    let base = if synced { layout::font_size(w, h) } else { layout::PLAIN_SIZE };
                    let size = base * zoom;
                    let stage = layout::stage_at(w, h, duet, synced, zoom, reach(chrome));
                    let (left, column) = layout::column_at(w, h, size, duet, synced, zoom, reach(chrome));
                    assert!(left + column <= w - (CLOSE_RIGHT + CLOSE_SIZE) * chrome, "{at}: words under the close button");
                    // A line keeps a readable measure and fits the page: ten
                    // ems (nine for a duet in a narrow window, at 100%) and
                    // a tenth of the height, then the words grow as the
                    // square root of the rest, so at 300% no less than that
                    // over √3
                    let share = if duet && synced { 0.62 } else { 1.0 };
                    let past = 3f32.sqrt();
                    assert!(zoom <= 1.0 || column * share >= size * 9.0 / past, "{at}: {size} pt type in a {column} pt column");
                    assert!(zoom <= 1.0 || size <= h * 0.1 * past + 0.01, "{at}: {size} pt type");
                    let Some((x, cover)) = stage.cover else { continue };
                    // No text under the cover
                    assert!(x + cover < left, "{at}: cover reaches {} past the words at {left}", x + cover);
                    // The cover, its title and artist clear of the bar
                    // (with a title on two lines, the cover smaller if it must)
                    let Some(cover) = layout::companion_size(h, cover, zoom, layout::COMPANION_LINE, BAR_HEIGHT * chrome) else { continue };
                    let top = layout::companion_top(h, cover, zoom, layout::COMPANION_LINE);
                    assert!(top + cover + (layout::COMPANION_TEXT + layout::COMPANION_LINE) * zoom <= h - BAR_HEIGHT * chrome, "{at}: the cover's block runs into the bar");
                    // Within its cap: at most 400 points, under a quarter of
                    // the width and under half the height
                    assert!(cover <= 400.0 && cover <= w * 0.25 && cover <= h * 0.5, "{at}: cover {cover}");
                }
            }
        }
        // Every step visibly enlarges the words, by a point at least, up to 300%
        for (w, h) in [(1440., 900.), (900., 1400.)] {
            let at = |z: f32| layout::font_size(w, h) * layout::lyric_zoom(z, w, h, false, true, reach(1.0));
            for pair in STEPS.windows(2).filter(|p| p[0] >= 1.0) {
                assert!(at(pair[1]) >= at(pair[0]) + 1.0, "{w}×{h}: {} → {}: {} → {}", pair[0], pair[1], at(pair[0]), at(pair[1]));
            }
        }
    }

    #[::core::prelude::v1::test]
    fn a_song_that_just_started_waits_before_it_is_asked_about() {
        // Skipping through a queue: every song is at its start
        assert_eq!(settle_for(0.0), SETTLE_S);
        assert_eq!(settle_for(250.0), SETTLE_S);
        // Lyrics opened on a song already under way: no reason to wait
        assert_eq!(settle_for(SETTLE_S * 1000.0), 0.0);
        assert_eq!(settle_for(95_000.0), 0.0);
    }

    #[::core::prelude::v1::test]
    fn the_next_song_is_fetched_once_and_not_while_skipping() {
        // Not while this song's own lyrics are still on their way
        assert!(!ahead_due(false, 30.0, "b", None));
        // Not in a song's first seconds: skipping through a queue asks for nothing
        assert!(!ahead_due(true, 1.0, "b", None));
        assert!(ahead_due(true, AHEAD_AFTER_S, "b", None));
        // Once per song, and again when the queue puts another song next
        assert!(!ahead_due(true, 30.0, "b", Some("b")));
        assert!(ahead_due(true, 30.0, "c", Some("b")));
    }

    /// A live, read-only check of the session path: it signs in with the
    /// owner's stored session, asks Spotify for the lyrics of one well-known
    /// track and a made-up one, and prints counts. It plays nothing and
    /// registers no device. Run by hand:
    /// `cargo test -p markify session_lyrics_live -- --ignored --nocapture`
    #[::core::prelude::v1::test]
    #[ignore = "needs the owner's Spotify session and the network"]
    fn session_lyrics_live() {
        let session = Session::connect_default().expect("a session");
        let source = Spotify(|id: &str| session_lyrics(&session, id));
        let query = |id: &str| TrackQuery { uri: format!("spotify:track:{id}"), duration_ms: 213_000, ..Default::default() };

        let found = source.fetch(&query("4PTG3Z6ehGkBFwjybzWkR8")).expect("the call").expect("lyrics for a well-known track");
        println!("found: {:?}, {} lines, synced {}", found.sync, found.lines.len(), found.is_synced());
        assert!(found.lines.len() > 10 && found.is_synced());

        // A track that doesn't exist has no lyrics; that is not an error
        let missing = source.fetch(&query("0000000000000000000000"));
        println!("missing: {}", match &missing {
            Ok(Some(_)) => "lyrics".to_string(),
            Ok(None) => "none".to_string(),
            Err(e) => format!("error: {e:#}"),
        });
        assert!(matches!(missing, Ok(None)));
        session.shutdown();
    }
}
