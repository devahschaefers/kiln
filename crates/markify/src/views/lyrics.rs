//! The full-window lyrics view (opens with `L` or the lyrics button in the
//! now-playing bar).
//!
//! Entry point: [`MarkifyApp::render_lyrics`], drawn over the page area while
//! `MarkifyApp::lyrics_open` is set. Everything else lives in [`LyricsView`],
//! an entity of its own, so the page keeps its state (springs, layout, the
//! loaded lyrics) without the app knowing about any of it.
//!
//! How it is drawn:
//! - The ground is the cover, blurred and darkened (`lyrics_backdrop.rs`),
//!   in three slowly drifting layers, cross-faded when the track changes.
//! - The text is painted by hand on a canvas (`lyrics_paint.rs`), from a
//!   layout measured once (`lyrics_layout.rs`). Each line rides its own
//!   spring, and the lines below the active one start moving a moment later
//!   each, so a scroll travels down the page like a wave.
//! - Time comes from `markify_lyrics::timing::Clock`, which runs between the
//!   player's reports, so words fill at display rate.
//!
//! Where the words come from is `markify_lyrics`' business. The app hands a
//! source over with [`set_source`]; without one, fixture runs get the
//! fixture songs and live runs ask LRCLIB.

#[path = "lyrics_backdrop.rs"]
mod backdrop;
#[path = "lyrics_layout.rs"]
mod layout;
#[path = "lyrics_paint.rs"]
mod paint;

use crate::app::MarkifyApp;
use crate::session::Mode;
use backdrop::Backdrop;
use gpui_kit::*;
use hearth::theme::*;
use layout::Page;
use markify_core::player::{Command, Player};
use markify_core::{Art, Track};
use markify_lyrics::fixture::{FixtureLyrics, Variant};
use markify_lyrics::source::{Cached, Chain, Lrclib, LyricsSource, Spotify, SpotifyApi, TrackQuery, Ureq};
use markify_lyrics::timing::{Clock, Spring};
use markify_lyrics::{Lyrics, SyncKind};
use std::sync::Arc;
use std::time::Instant;

/// The active line's center sits this far down the area
pub const ANCHOR: f32 = 0.36;
/// The page starts moving this long (ms) before a line starts, so the line
/// is nearly in place when its first word is sung
const SCROLL_LEAD_MS: f64 = 180.0;
/// Each line below the active one starts its move this much later (s)
const STAGGER_S: f64 = 0.032;
const STAGGER_MAX_LINES: usize = 9;
/// After the wheel stops, the page waits this long before following again (s)
const USER_SCROLL_HOLD_S: f64 = 2.5;
/// A new cover fades in over this long (s)
const CROSSFADE_S: f64 = 1.4;

/// The lyrics source the app installed (see [`set_source`])
struct SourceSlot(Arc<dyn LyricsSource>);
impl Global for SourceSlot {}

/// The page's state, kept across openings
struct ViewSlot(Entity<LyricsView>);
impl Global for ViewSlot {}

/// Use `source` for lyrics from now on. Call it once the session is up,
/// with [`live_source`] around the session's spclient.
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

fn cached(chain: Chain) -> Arc<dyn LyricsSource> {
    match markify_lyrics::source::default_cache_dir() {
        Some(dir) => Arc::new(Cached::new(chain, dir)),
        None => Arc::new(chain),
    }
}

/// The live chain: Spotify's own lyrics through the owner's session, then
/// LRCLIB for word timing (used only when its lines start where Spotify's
/// do), results cached on disk under `~/Library/Caches/markify/lyrics`.
#[allow(dead_code)]
pub fn live_source(spotify: impl SpotifyApi + 'static) -> Arc<dyn LyricsSource> {
    let mut sources: Vec<Box<dyn LyricsSource>> = vec![Box::new(Spotify(spotify))];
    if lrclib_allowed() {
        sources.push(Box::new(lrclib()));
    }
    cached(Chain::new(sources).enough(enough()))
}

fn default_source(fixture: bool) -> Arc<dyn LyricsSource> {
    if fixture {
        let force = std::env::var("MARKIFY_LYRICS_FIXTURE").ok().and_then(|v| Variant::parse(&v));
        return Arc::new(FixtureLyrics { force });
    }
    let sources: Vec<Box<dyn LyricsSource>> = if lrclib_allowed() { vec![Box::new(lrclib())] } else { Vec::new() };
    cached(Chain::new(sources))
}

impl MarkifyApp {
    pub fn render_lyrics(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let view = match cx.try_global::<ViewSlot>() {
            Some(slot) => slot.0.clone(),
            None => {
                let view = cx.new(LyricsView::new);
                cx.set_global(ViewSlot(view.clone()));
                view
            }
        };
        let track = self.now.track.clone();
        // The bar's own cover (already decoded for it) is plenty for a blur
        let cover = track.as_ref().and_then(|t| match self.cover(&t.album.art, BAR_ART, cx).0 {
            hearth::art::Cover::Ready(image, _) => Some(image),
            _ => None,
        });
        let position = self.now.position_ms() as f64;
        let playing = self.now.playing && !self.now.loading;
        let fixture = matches!(self.mode, Mode::Fixture);
        let player = self.player.clone();
        view.update(cx, |v, cx| v.sync(track, cover, position, playing, fixture, player, cx));
        view.into_any_element()
    }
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
    /// A scroll target this line takes up at a later moment
    pending: Option<(f64, f32)>,
    /// 0 resting, 1 being sung
    pub emph: Spring,
    /// Interludes: 0 folded away, 1 open
    pub open: Spring,
}

impl LineAnim {
    fn new() -> Self {
        LineAnim { offset: Spring::new(0.0, 1.35, 0.86), pending: None, emph: Spring::new(0.0, 2.6, 1.0), open: Spring::new(0.0, 2.2, 0.9) }
    }
}

pub struct LyricsView {
    epoch: Instant,
    last_frame: f64,
    clock: Clock,
    track: Option<Track>,
    load: Load,
    load_seq: u64,
    player: Option<Player>,

    // The ground
    backdrop: Option<Backdrop>,
    backdrop_art: Art,
    backdrop_since: f64,
    previous_backdrop: Option<Backdrop>,
    backdrop_seq: u64,
    /// The area as last painted (the ground's layers are sized from it)
    pub(crate) area: Option<Size<Pixels>>,

    // The page
    pub(crate) page: Option<Page>,
    page_key: (usize, u32, u32),
    pub(crate) anims: Vec<LineAnim>,
    scroll_target: f32,
    last_focus: Option<usize>,
    seen_jumps: u64,
    /// Snap everything into place on the next frame (new lyrics, a seek)
    snap: bool,
    user_scroll: Spring,
    user_scrolled_at: f64,
    pub(crate) hovered: Option<usize>,
    /// Where each visible line was painted, for clicks
    pub(crate) hits: Vec<(Bounds<Pixels>, usize)>,
    /// Something is still moving: keep drawing
    pub(crate) moving: bool,
}

impl LyricsView {
    fn new(_cx: &mut Context<Self>) -> Self {
        LyricsView {
            epoch: Instant::now(),
            last_frame: 0.0,
            clock: Clock::default(),
            track: None,
            load: Load::Idle,
            load_seq: 0,
            player: None,
            backdrop: None,
            backdrop_art: Art::None,
            backdrop_since: -100.0,
            previous_backdrop: None,
            backdrop_seq: 0,
            area: None,
            page: None,
            page_key: (0, 0, 0),
            anims: Vec::new(),
            scroll_target: 0.0,
            last_focus: None,
            seen_jumps: 0,
            snap: true,
            user_scroll: Spring::new(0.0, 1.6, 1.0),
            user_scrolled_at: -100.0,
            hovered: None,
            hits: Vec::new(),
            moving: false,
        }
    }

    pub(crate) fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }

    /// What the app knows, on every render: the track, its cover, where the
    /// player is
    #[allow(clippy::too_many_arguments)]
    fn sync(&mut self, track: Option<Track>, cover: Option<Arc<RenderImage>>, position_ms: f64, playing: bool, fixture: bool, player: Player, cx: &mut Context<Self>) {
        let now = self.now();
        self.player = Some(player);
        let changed = self.track.as_ref().map(|t| &t.uri) != track.as_ref().map(|t| &t.uri);
        if changed {
            self.track = track.clone();
            self.clock.reset(now, position_ms, playing);
            self.page = None;
            self.anims.clear();
            self.hits.clear();
            self.hovered = None;
            self.snap = true;
            self.user_scroll.set(0.0);
            self.load_seq += 1;
            match &track {
                None => self.load = Load::Idle,
                Some(track) => self.fetch(track, fixture, cx),
            }
        } else {
            self.clock.report(now, position_ms, playing);
        }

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

    fn fetch(&mut self, track: &Track, fixture: bool, cx: &mut Context<Self>) {
        self.load = Load::Loading;
        let seq = self.load_seq;
        let source = cx.try_global::<SourceSlot>().map(|s| s.0.clone()).unwrap_or_else(|| default_source(fixture));
        let query = TrackQuery {
            uri: track.uri.clone(),
            title: track.name.clone(),
            artist: track.artists.first().map(|a| a.name.clone()).unwrap_or_default(),
            album: track.album.name.clone(),
            duration_ms: track.duration_ms as u32,
        };
        log::debug!("lyrics: {} ({} ms)", query.uri, query.duration_ms);
        let fetched = cx.background_executor().spawn(async move { source.fetch(&query) });
        cx.spawn(async move |this, cx| {
            let result = fetched.await;
            this.update(cx, |this, cx| {
                if this.load_seq != seq {
                    return;
                }
                this.load = match result {
                    Ok(Some(lyrics)) => Load::Ready(Arc::new(lyrics)),
                    Ok(None) => Load::Missing,
                    Err(e) => {
                        log::warn!("lyrics: {e:#}");
                        Load::Failed
                    }
                };
                this.page = None;
                this.snap = true;
                cx.notify();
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

    pub(crate) fn scrolled(&mut self, dy: f32, area_height: f32) {
        let Some(page) = &self.page else { return };
        let total: f32 = page.blocks.iter().map(|b| b.height + b.gap).sum();
        // Keep some of the page in view whichever way the wheel goes
        let top = -self.scroll_target - area_height * 0.5;
        let bottom = total - self.scroll_target - area_height * 0.2;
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

        // Layout, when the lyrics or the width change
        let (_, column) = layout::column(w);
        let size = layout::font_size(column, h);
        let key = (Arc::as_ptr(&lyrics) as usize, column.to_bits(), size.to_bits());
        if self.page.is_none() || self.page_key != key {
            self.page = Some(layout::layout(&lyrics, column, size, window));
            self.page_key = key;
            self.anims = (0..lyrics.lines.len()).map(|_| LineAnim::new()).collect();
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

        // Which lines are lit, which interludes are open
        for (i, line) in lyrics.lines.iter().enumerate() {
            let a = &mut self.anims[i];
            a.emph.target = if synced && line.active_at(t) { 1.0 } else { 0.0 };
            a.open.target = if !line.is_interlude() || line.active_at(t + SCROLL_LEAD_MS) { 1.0 } else { 0.0 };
        }

        // Where the page should rest: the focus line's center on the anchor,
        // measured with every interlude at the size it is heading for
        let anchor = h * ANCHOR;
        let mut y = 0.0;
        let mut target = None;
        for (i, b) in page.blocks.iter().enumerate() {
            let open = self.anims[i].open.target;
            y += b.gap * open;
            if Some(i) == focus {
                target = Some(y + b.height * 0.5 - anchor);
            }
            y += b.height * open;
        }
        let target = match (target, synced) {
            (Some(t), _) => t,
            // Before the first line: the top of the page rests on the anchor
            (None, true) => -anchor + page.blocks.first().map(|b| b.height * 0.5).unwrap_or(0.0),
            // Plain text starts near the top and is scrolled by hand
            (None, false) => -h * 0.2,
        };

        if self.snap {
            for a in &mut self.anims {
                a.offset.set(target);
                a.pending = None;
                let v = a.emph.target;
                a.emph.set(v);
                let v = a.open.target;
                a.open.set(v);
            }
            self.snap = false;
        } else if (target - self.scroll_target).abs() > 0.5 || focus != self.last_focus {
            // The wave: lines at and above the focus go now, the ones below
            // follow one after another
            let from = focus.unwrap_or(0);
            let mut rank = 0;
            for (i, a) in self.anims.iter_mut().enumerate() {
                // A background vocal travels with the line it belongs to
                let own = page.blocks.get(i).is_none_or(|b| b.kind != markify_lyrics::LineKind::Background);
                if i > from && own {
                    rank += 1;
                }
                let behind = rank.min(STAGGER_MAX_LINES);
                if behind == 0 {
                    a.offset.target = target;
                    a.pending = None;
                } else {
                    a.pending = Some((now + behind as f64 * STAGGER_S, target));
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
        self.moving |= !self.user_scroll.settled(0.1);

        for a in &mut self.anims {
            if let Some((at, target)) = a.pending {
                if now >= at {
                    a.offset.target = target;
                    a.pending = None;
                } else {
                    self.moving = true;
                }
            }
            a.offset.step(dt);
            a.emph.step(dt);
            a.open.step(dt);
            self.moving |= !a.offset.settled(0.05) || !a.emph.settled(0.002) || !a.open.settled(0.002);
        }
        t
    }

    pub(crate) fn user_offset(&self) -> f32 {
        self.user_scroll.position
    }

    /// True while the page is held where the owner scrolled it
    pub(crate) fn browsing(&self) -> bool {
        self.user_scroll.position.abs() > 2.0
    }

    fn message(&self, title: &str, detail: &str) -> Div {
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(hearth::px(10.))
            .child(div().text_size(hearth::px(30.)).font_weight(FontWeight::BOLD).text_color(ca(INK, 0.92)).child(title.to_string()))
            .child(div().text_size(hearth::px(15.)).text_color(ca(INK, 0.5)).child(detail.to_string()))
    }

    /// The ground's layers for an area of this size: the old cover
    /// underneath while the new one fades in
    fn ground(&mut self, area: Size<Pixels>, window: &mut Window) -> (Vec<Div>, bool) {
        let now = self.now();
        let fade = (((now - self.backdrop_since) / CROSSFADE_S) as f32).clamp(0.0, 1.0);
        let fade = fade * fade * (3.0 - 2.0 * fade);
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
        let mut layers = Vec::with_capacity(6);
        for (set, amount) in [(&self.previous_backdrop, 1.0), (&self.backdrop, fade)] {
            let Some(set) = set else { continue };
            for (image, pose) in set.layers.iter().zip(poses) {
                let rect = pose.rect(point(px(0.), px(0.)), w, h);
                layers.push(
                    div()
                        .absolute()
                        .left(rect.origin.x)
                        .top(rect.origin.y)
                        .w(rect.size.width)
                        .h(rect.size.height)
                        .opacity(pose.opacity * amount)
                        .child(img(image.clone()).size_full().object_fit(ObjectFit::Fill)),
                );
            }
        }
        (layers, fade < 1.0)
    }
}

impl Render for LyricsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let playing = self.clock.playing();

        // The area as last painted; before the first paint, the window less
        // the now-playing bar
        let area = self.area.unwrap_or_else(|| {
            let v = window.viewport_size();
            size(v.width, (v.height - px(BAR_HEIGHT)).max(px(100.)))
        });
        let (ground, fading) = self.ground(area, window);

        let content: AnyElement = match &self.load {
            Load::Ready(lyrics) if lyrics.lines.is_empty() => {
                self.message(if lyrics.instrumental { "Instrumental" } else { "No lyrics" }, "Nothing to sing along to here.").into_any_element()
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
            Load::Idle => self.message("Nothing playing", "Play a song and its lyrics show up here.").into_any_element(),
            Load::Loading => div().into_any_element(),
            Load::Missing => {
                let title = self.track.as_ref().map(|t| t.name.clone()).unwrap_or_default();
                self.message(&title, "No lyrics for this one.").into_any_element()
            }
            Load::Failed => {
                let title = self.track.as_ref().map(|t| t.name.clone()).unwrap_or_default();
                self.message(&title, "Couldn't load the lyrics. They'll be tried again next time.").into_any_element()
            }
        };

        let credit = match &self.load {
            Load::Ready(lyrics) if !lyrics.lines.is_empty() => {
                let mut text = format!("Lyrics: {}", lyrics.provider);
                if lyrics.estimated_words {
                    text.push_str(" · word timing estimated");
                }
                Some(div().absolute().left(hearth::px(24.)).bottom(hearth::px(14.)).text_size(hearth::px(11.)).text_color(ca(INK, 0.26)).child(text))
            }
            _ => None,
        };

        // Keep drawing while anything moves: the fill and the drifting
        // ground while playing, springs until they settle, a cross-fade
        if playing || self.moving || fading {
            window.request_animation_frame();
        }

        // Measures the area for the next frame's ground
        let measurer = view.clone();
        let measure = canvas(
            move |bounds, _, cx| {
                measurer.update(cx, |this, cx| {
                    if this.area != Some(bounds.size) {
                        this.area = Some(bounds.size);
                        cx.notify();
                    }
                })
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(c(BG))
            .font_family(FONT)
            .child(measure)
            .children(ground)
            // Into the ink at the bottom, where the now-playing bar begins,
            // and a little at the top under the window's drag band
            .child(div().absolute().left_0().right_0().bottom_0().h(hearth::px(120.)).bg(linear_gradient(
                180.,
                linear_color_stop(ca(BG, 0.0), 0.),
                linear_color_stop(ca(BG, 0.92), 1.),
            )))
            .child(div().absolute().left_0().right_0().top_0().h(hearth::px(90.)).bg(linear_gradient(
                180.,
                linear_color_stop(ca(BG, 0.55), 0.),
                linear_color_stop(ca(BG, 0.0), 1.),
            )))
            .child(content)
            .children(credit)
    }
}
