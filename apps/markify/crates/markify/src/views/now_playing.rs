//! Now Playing: the whole window given to the song that plays.
//!
//! `F` (or the small expand button on the bar's cover) opens it; `F` or `esc`
//! closes it. The cover sits large in the middle on a ground made from the
//! cover itself (blurred past any shape, toned down into Flint's ink, slowly
//! drifting; see [`backdrop`]). Under it: the title, the artist and album, a
//! seek line with its times, and the transport. Where the music comes from
//! sits quietly top left, the next three songs bottom right.
//!
//! **Ambient.** Leave the mouse and keyboard alone for three seconds and
//! every control fades away. Only the cover and the title stay, and they
//! settle into the middle of the window. Moving the mouse (or any key)
//! brings everything back at once.
//!
//! **Track changes** cross-fade: the cover over the old one, the ground over
//! the old ground (slower), the words fading in. The next song's cover and
//! ground are prepared ahead, so the change never waits on a decode.
//!
//! `L` hands over to the lyrics view.
//!
//! State lives in a GPUI global ([`NpState`]), so the app's own state stays
//! untouched; the hooks elsewhere are one line each (see `root.rs`, `keys.rs`
//! and `dev.rs`).

#[path = "now_playing_backdrop.rs"]
pub mod backdrop;

use crate::app::*;
use crate::interact::MenuEntry;
use crate::links::Linked;
use backdrop::{poses, Backdrop};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::art::{artwork, Cover};
use hearth::music::*;
use hearth::px;
use hearth::theme::*;
use hearth::widgets::{primary_button, tip};
use markify_core::player::Command;
use markify_core::queue::Repeat;
use markify_core::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

gpui_kit::actions!(markify, [ToggleNowPlaying, CloseNowPlaying, NowPlayingLyrics, NowPlayingSwallow, NpMenuDown, NpMenuUp, NpMenuRun]);

/// The key context while the view has the keyboard
pub const NP_CONTEXT: &str = "NowPlaying";

/// `F` opens it from anywhere; inside it `F` and `esc` close it and `L`
/// hands over to the lyrics. Everything else (space, ⌘→, ⇧→ …) still reaches
/// the app's own bindings.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("f", ToggleNowPlaying, Some(KEY_CONTEXT)),
        KeyBinding::new("f", CloseNowPlaying, Some(NP_CONTEXT)),
        KeyBinding::new("escape", CloseNowPlaying, Some(NP_CONTEXT)),
        KeyBinding::new("l", NowPlayingLyrics, Some(NP_CONTEXT)),
    ]);
    // The page's list keys would act on the page hidden under the view:
    // they do nothing here
    cx.bind_keys(SWALLOWED.iter().map(|k| KeyBinding::new(k, NowPlayingSwallow, Some(NP_CONTEXT))));
    // …except in the cover's menu, which they walk and run
    cx.bind_keys([
        KeyBinding::new("j", NpMenuDown, Some(NP_CONTEXT)),
        KeyBinding::new("down", NpMenuDown, Some(NP_CONTEXT)),
        KeyBinding::new("k", NpMenuUp, Some(NP_CONTEXT)),
        KeyBinding::new("up", NpMenuUp, Some(NP_CONTEXT)),
        KeyBinding::new("enter", NpMenuRun, Some(NP_CONTEXT)),
    ]);
}

/// List keys that stand down while the view is open (selection, rows, the
/// queue panel)
const SWALLOWED: [&str; 16] = [
    "shift-j", "shift-k", "shift-down", "shift-up", "alt-enter", "shift-enter", "q",
    "cmd-alt-q", "tab", "backspace", "delete", "cmd-a", "alt-up", "alt-down", "alt-shift-up", "alt-shift-down",
];
/// Pointer movement smaller than this (points) doesn't wake ambient: a desk
/// knock or a trackpad's jitter shouldn't bring the controls back
const WAKE_DISTANCE: f32 = 2.0;

/// True once the pointer has moved far enough from where it last woke the view
fn moved_enough(anchor: Option<Point<Pixels>>, at: Point<Pixels>) -> bool {
    let Some(a) = anchor else { return false };
    let (dx, dy) = (f32::from(at.x - a.x), f32::from(at.y - a.y));
    dx * dx + dy * dy >= WAKE_DISTANCE * WAKE_DISTANCE
}

// Timing, in seconds
/// Quiet time before the controls step back
const IDLE: f32 = 3.0;
const OPEN_FADE: f32 = 0.30;
const CLOSE_FADE: f32 = 0.20;
/// Controls fading out (slow, unhurried) and back (at once)
const AMBIENT_OUT: f32 = 1.4;
const AMBIENT_BACK: f32 = 0.24;
const ART_FADE: f32 = 0.75;
const GROUND_FADE: f32 = 1.8;
const WORDS_FADE: f32 = 0.55;
/// How long a cover may take to load before the view stops waiting for it
const ART_PATIENCE: f32 = 1.5;
/// Redraws while the ground drifts and nothing else moves (24 a second: the
/// drift is slow and shapeless, so more would only cost power)
const DRIFT_FRAME: Duration = Duration::from_millis(42);

// Layout, in points
/// Under the cover: the gaps and rows down to the transport
const GAP_ART: f32 = 30.;
const TITLE_H: f32 = 34.;
const GAP_TITLE: f32 = 4.;
const SUB_H: f32 = 22.;
const GAP_SUB: f32 = 26.;
const SEEK_H: f32 = 14.;
const TIMES_H: f32 = 16.;
const GAP_TIMES: f32 = 14.;
const TRANSPORT_H: f32 = 56.;
const BELOW: f32 = GAP_ART + TITLE_H + GAP_TITLE + SUB_H + GAP_SUB + SEEK_H + TIMES_H + GAP_TIMES + TRANSPORT_H;
/// What stays in ambient: the cover and the title
const AMBIENT_BELOW: f32 = GAP_ART + TITLE_H;
/// Room kept above and below the column
const MARGIN_Y: f32 = 84.;
const EDGE_X: f32 = 40.;

/// Where the immersive views (Now Playing, lyrics) keep their close button:
/// the top-right corner, below the drag band
pub(crate) const CLOSE_RIGHT: f32 = EDGE_X - 8.;
pub(crate) const CLOSE_TOP: f32 = DRAG_BAND + PAGE_TOP - 6.;
pub(crate) const CLOSE_SIZE: f32 = 36.;
// Below the drag band, so the window still drags from the whole top edge
const _: () = assert!(CLOSE_TOP >= DRAG_BAND);

/// The top-right corner of an immersive view, where its close button goes
pub(crate) fn close_corner() -> Div {
    div().absolute().right(px(CLOSE_RIGHT)).top(hearth::zoom::chrome(DRAG_BAND) + px(CLOSE_TOP - DRAG_BAND))
}

/// The immersive views' close button: the same icon, size, hover and
/// tooltip over Now Playing and over lyrics. The caller says what a click does.
pub(crate) fn close_button(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(CLOSE_SIZE))
        .rounded(px(8.))
        .cursor_pointer()
        .hover(|s| s.bg(ca(INK, 0.07)))
        .tooltip(tip("Close  esc"))
        .child(svg().path("icons/minimize.svg").size(px(16.)).text_color(c(BRIGHT)))
}

/// The column keeps at least this margin above and below it
const MARGIN_MIN: f32 = 40.;
/// A cover smaller than this isn't shown at all
const COVER_MIN: f32 = 96.;
/// The column is at least this wide, cover or not (the transport's room;
/// the cover is never narrower at 100%)
const COLUMN_MIN: f32 = 216.;

/// The cover's side in a view `w`×`h` zoomed points at `zoom`. As at
/// 100% (see [`fit_side`]) up to there; zoomed in, it keeps its size at
/// 100% and grows with everything else, for as long as there's room for it
/// (the window's height, or its width clear of the corner's buttons). So
/// in a tall window it grows at each step, then gives way to the words.
/// `extra`: the height a second line of the title takes, when it has one.
pub fn art_side(w: f32, h: f32, zoom: f32, extra: f32) -> f32 {
    if zoom <= 1. {
        return fit_side(w, h, extra, false);
    }
    let side = fit_side(w, h, extra, true).min(fit_side(w * zoom, h * zoom, extra, false));
    if side >= COVER_MIN { side.floor() } else { 0. }
}

/// The cover's side for a view `w`×`h`: where the window is too short for
/// the column with a 160 pt cover, the cover gives way, and goes (0) once
/// it would be a thumbnail. In a narrow view ([`narrow`]) the column takes
/// the width under the corner's buttons, and the cover is as wide as the
/// column, as far as the height allows. Side by side, the cover is at most
/// 40% of the width, or with `room`, as wide as keeps the column clear of
/// the corner's buttons, or, where it starts below them, of the sides.
fn fit_side(w: f32, h: f32, extra: f32, room: bool) -> f32 {
    let below = BELOW + extra;
    if narrow(w) {
        // Under the corner's buttons, as wide as the column; or, where the
        // height is what's short, beside them, from the top
        let under = (h - below - CORNER_CLEAR - NARROW_EDGE).min(w - 2. * NARROW_EDGE);
        let beside = (h - below - CLOSE_TOP - NARROW_EDGE).min(beside_corner(w));
        let side = under.max(beside).min(620.);
        return if side >= COVER_MIN { side.floor() } else { 0. };
    }
    let wide = if room { w - 2. * CORNER_W } else { w * 0.4 };
    let side = (h - below - 2. * MARGIN_Y).min(wide).clamp(160., 620.);
    // A column that starts below the corner's buttons can be wider
    let under = (h - below - 2. * CORNER_CLEAR).min(w - 2. * EDGE_X).min(620.);
    if room && under > side {
        return under.floor();
    }
    if side + below <= h - 2. * MARGIN_MIN {
        return side;
    }
    let side = (h - below - 2. * MARGIN_MIN).min(wide);
    if side >= COVER_MIN {
        side.floor()
    } else {
        0.
    }
}

/// Now Playing needs this much width for its column between the corners:
/// the transport, and the corner's buttons clear of the column
const NP_MIN_W: f32 = 480.;
/// Narrower than [`NP_MIN_W`] (zoomed far into a narrow window), the view
/// is stacked: the column spans the width, this far from each side, under
/// the corner's buttons, and the transport closes up. It needs this much.
const NARROW_EDGE: f32 = 24.;
const NARROW_MIN_W: f32 = 300.;
/// How far down the stacked column starts: under the close button
const CORNER_CLEAR: f32 = CLOSE_TOP + CLOSE_SIZE + 12.;
/// How far from the right edge the corner's buttons (lyrics, close) start
const CORNER_W: f32 = CLOSE_RIGHT + CLOSE_SIZE * 2. + 4.;

/// The widest a stacked view's cover can be and still stand beside the
/// corner's buttons, in a view `w` wide
fn beside_corner(w: f32) -> f32 {
    w - NARROW_EDGE - CORNER_W - 12.
}

/// Whether a view `w` zoomed points wide is stacked (see [`NARROW_MIN_W`])
pub fn narrow(w: f32) -> bool {
    w < NP_MIN_W
}

/// The zoom Now Playing is drawn at, in a window `window_w`×`window_h`
/// points: as chosen, slowing down near the most at which its column
/// without the cover still fits, side by side with the corners or stacked
/// under them (`hearth::zoom::toward`)
pub fn np_zoom(window_w: f32, window_h: f32) -> f32 {
    np_zoom_at(hearth::zoom::chosen(), window_w, window_h)
}

fn np_zoom_at(zoom: f32, window_w: f32, window_h: f32) -> f32 {
    // (with room for a title on two lines)
    let below = BELOW + TITLE_H;
    let beside = (window_h / (below + 2. * MARGIN_MIN)).min(window_w / NP_MIN_W);
    let stacked = (window_h / (CORNER_CLEAR + below + NARROW_EDGE)).min(window_w / NARROW_MIN_W);
    // (a hair under, so rounding never tips the view past what fits)
    hearth::zoom::toward(zoom, beside.max(stacked) - 1e-3)
}

/// The column's width in a view `w` wide, for a cover `side` across
pub fn column_w(w: f32, side: f32) -> f32 {
    if narrow(w) {
        w - 2. * NARROW_EDGE
    } else {
        side.max(COLUMN_MIN)
    }
}

/// The title is set at this size, semibold
const TITLE_SIZE: f32 = 26.;

/// How wide `title` comes out, in points
fn title_width(window: &Window, title: &str) -> f32 {
    text_width(window, title, FontWeight::SEMIBOLD, TITLE_SIZE)
}

/// The height a second line of the title takes in a view `w`×`h`: none
/// where it fits on one line (`title_w` wide) beside a cover of the usual
/// size; else a line, which the cover gives up
pub fn title_extra(w: f32, h: f32, zoom: f32, title_w: f32) -> f32 {
    if title_w > column_w(w, art_side(w, h, zoom, 0.)) {
        TITLE_H
    } else {
        0.
    }
}

/// The gap between the transport's buttons in a column `col_w` wide: it
/// closes up in a stacked view
fn transport_gap(col_w: f32) -> f32 {
    ((col_w - TRANSPORT_W) / 4.).clamp(8., 22.)
}

/// The next songs' list, bottom right, and where its words start: this far
/// from the right edge (the rows' padding is clear)
const PEEK_W: f32 = 260.;
const PEEK_WORDS: f32 = EDGE_X - 8. + PEEK_W - 8.;
/// What the transport keeps clear of the list
const PEEK_CLEAR: f32 = 12.;

/// The transport's gap, and whether the next songs show beside it, in a
/// view `w` wide with a column `col_w` wide. The transport may be wider
/// than the column (22 points between buttons outside a stacked view), but
/// never reaches the list: where it would, it closes up, and where even
/// that or the column would, the list goes.
pub fn transport_and_peek(w: f32, col_w: f32, has_next: bool) -> (f32, bool) {
    if narrow(w) {
        return (transport_gap(col_w), false);
    }
    // The room between the list's words and their mirror on the left
    let room = w - 2. * (PEEK_WORDS + PEEK_CLEAR);
    let peek = has_next && room >= col_w && room >= TRANSPORT_W + 4. * 8.;
    let gap = if peek { ((room - TRANSPORT_W) / 4.).clamp(8., 22.) } else { 22. };
    (gap, peek)
}
/// The transport's buttons, side by side
const TRANSPORT_W: f32 = 36. + 44. + 56. + 44. + 36.;

/// Where the column's top sits: centred with its controls, or (in ambient)
/// centred on just the cover and the title; `amb` eases between them
/// (stacked, never under the corner's buttons)
pub fn column_top(w: f32, h: f32, side: f32, amb: f32, extra: f32) -> f32 {
    let full = (h - (side + BELOW + extra)) / 2.;
    let calm = (h - (side + AMBIENT_BELOW + extra)) / 2.;
    let top = full + (calm - full) * amb;
    if narrow(w) {
        // A cover that fits beside the corner's buttons starts level with them
        top.max(if side > 0. && side <= beside_corner(w) { CLOSE_TOP } else { CORNER_CLEAR })
    } else {
        top
    }
}

/// How much the cover grows in ambient (it settles back when the controls
/// return): a little more room on taller windows, at most 44 pt (not when
/// stacked: the cover already spans the column)
pub fn ambient_grow(w: f32, h: f32, side: f32) -> f32 {
    if side <= 0. || narrow(w) {
        return 0.;
    }
    ((h - side - 160.).max(0.) * 0.14).clamp(0., 44.).floor()
}

/// Cubic ease-in-out: what waking from ambient moves on, so the cover
/// settling, the column rising and the controls coming back land together
fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    if t < 0.5 {
        4. * t * t * t
    } else {
        1. - (2. - 2. * t).powi(3) / 2.
    }
}

/// Smooth start and end
fn ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Fast start, soft landing
fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (1. - t).powi(3)
}

/// Move `value` toward `target` at `1 / seconds` per second
fn approach(value: f32, target: f32, dt: f32, seconds: f32) -> f32 {
    let step = dt / seconds.max(1e-3);
    if value < target {
        (value + step).min(target)
    } else {
        (value - step).max(target)
    }
}

/// Something shown that cross-fades when it changes: what it is now, what
/// it was, and when the change began
struct Slot<T> {
    key: Option<Art>,
    cur: Option<T>,
    prev: Option<T>,
    since: Option<Instant>,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Slot { key: None, cur: None, prev: None, since: None }
    }
}

impl<T> Slot<T> {
    /// Show `value` for `key`; `None` is "nothing (yet)", and a value that
    /// arrives later for the same key fades in over it
    fn show(&mut self, key: &Art, value: Option<T>, now: Instant) {
        if self.key.as_ref() == Some(key) {
            if self.cur.is_none() && value.is_some() {
                self.prev = None;
                self.cur = value;
                self.since = Some(now);
            }
            return;
        }
        // The first thing shown needs no fade: the view's own fade covers it
        let first = self.key.is_none();
        self.prev = if first { None } else { self.cur.take() };
        self.cur = value;
        self.key = Some(key.clone());
        self.since = (!first).then_some(now);
    }

    /// How far the fade has come (1 when settled)
    fn progress(&mut self, now: Instant, seconds: f32) -> f32 {
        match self.since {
            None => 1.,
            Some(at) => {
                let t = now.duration_since(at).as_secs_f32() / seconds;
                if t >= 1. {
                    self.since = None;
                    self.prev = None;
                    1.
                } else {
                    t
                }
            }
        }
    }
}

/// The view's state, kept as a GPUI global
pub struct NpState {
    open: bool,
    /// 0 closed … 1 open, eased when drawn
    shown: f32,
    /// 0 controls … 1 ambient
    amb: f32,
    last_frame: Option<Instant>,
    last_input: Instant,
    /// When the view was first shown
    epoch: Instant,
    /// Drift clock, seconds: it runs only while music plays, so a paused
    /// view holds still (and draws nothing) and picks up where it stopped
    drift: f64,
    /// Dev: hold ambient on (or off), and hold the drift still (stable screenshots)
    pin_ambient: Option<bool>,
    still: bool,
    ticking: bool,
    focus: Option<FocusHandle>,
    art: Slot<Arc<RenderImage>>,
    ground: Slot<Backdrop>,
    /// The song the words belong to, and when it arrived
    words: Option<(String, Instant)>,
    backdrops: HashMap<Art, Backdrop>,
    pending: HashSet<Art>,
    /// Where the pointer was when it last woke the view
    pointer: Option<Point<Pixels>>,
    _keys: Option<Subscription>,
}

impl Global for NpState {}

impl Default for NpState {
    fn default() -> Self {
        let now = Instant::now();
        NpState {
            open: false,
            shown: 0.,
            amb: 0.,
            last_frame: None,
            last_input: now,
            epoch: now,
            drift: 0.,
            pin_ambient: None,
            still: false,
            ticking: false,
            focus: None,
            art: Slot::default(),
            ground: Slot::default(),
            words: None,
            backdrops: HashMap::new(),
            pending: HashSet::new(),
            pointer: None,
            _keys: None,
        }
    }
}

fn state(cx: &mut App) -> &mut NpState {
    cx.default_global::<NpState>()
}

/// Close it for good (another app takes the window)
pub fn forget_view(cx: &mut App) {
    if cx.has_global::<NpState>() {
        cx.remove_global::<NpState>();
    }
}

impl MarkifyApp {
    /// True while the view is open (or still fading out)
    pub fn now_playing_open(&self, cx: &App) -> bool {
        cx.try_global::<NpState>().is_some_and(|s| s.open)
    }

    /// The view is open and opaque: the page under it needn't be drawn
    pub fn now_playing_covers(&self, cx: &App) -> bool {
        cx.try_global::<NpState>().is_some_and(|s| s.open && s.shown >= 1.)
    }

    pub fn open_now_playing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.now.clone().track.is_none() {
            self.show_toast("Nothing is playing".into(), false, cx);
            return;
        }
        self.np_show(window, cx);
    }

    fn np_show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lyrics_open = false;
        self.context_menu = None;
        let focus = cx.focus_handle();
        let st = state(cx);
        st.open = true;
        st.last_input = Instant::now();
        let focus = st.focus.get_or_insert(focus).clone();
        if st._keys.is_none() {
            // Any key counts as being here (whichever handler takes it)
            let sub = cx.observe_keystrokes(|_, _, _, cx| {
                let st = state(cx);
                if st.open {
                    st.last_input = Instant::now();
                }
            });
            state(cx)._keys = Some(sub);
        }
        window.focus(&focus, cx);
        self.np_tick(window, cx);
        cx.notify();
    }

    pub fn close_now_playing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The view's own keys (esc, F, L) beat the app's Back, so a cover
        // menu would be left floating over the page
        self.context_menu = None;
        let st = state(cx);
        st.open = false;
        st.pin_ambient = None;
        st.still = false;
        st._keys = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Close without a window at hand (navigation): the focus goes back to
    /// the root on the view's next frame
    pub fn dismiss_now_playing(&mut self, cx: &mut Context<Self>) {
        if !self.now_playing_open(cx) {
            return;
        }
        self.context_menu = None;
        let st = state(cx);
        st.open = false;
        st.pin_ambient = None;
        st.still = false;
        st._keys = None;
        cx.notify();
    }

    /// The cover's right-click menu: where the song lives, its link, lyrics
    fn np_cover_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(track) = self.now.clone().track else { return };
        let mut entries = Vec::new();
        if !track.album.uri.is_empty() {
            let uri = track.album.uri.clone();
            entries.push(MenuEntry::Item("Go to album".into(), None, Rc::new(move |this, _, cx| this.navigate(Route::Album(uri.clone()), cx))));
        }
        for artist in track.artists.iter().take(3) {
            let uri = artist.uri.clone();
            let label = if track.artists.len() > 1 { format!("Go to {}", artist.name) } else { "Go to artist".into() };
            entries.push(MenuEntry::Item(label, None, Rc::new(move |this, _, cx| this.navigate(Route::Artist(uri.clone()), cx))));
        }
        if !entries.is_empty() {
            entries.push(MenuEntry::Separator);
        }
        let uri = track.uri.clone();
        entries.push(MenuEntry::Item(
            "Copy song link".into(),
            None,
            Rc::new(move |this, _, cx| {
                this.context_menu = None;
                this.copy_link(&uri, cx)
            }),
        ));
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Item(
            "Lyrics".into(),
            Some("L"),
            Rc::new(|this, window, cx| {
                this.close_now_playing(window, cx);
                this.lyrics_open = true;
                cx.notify();
            }),
        ));
        entries.push(MenuEntry::Item("Close".into(), Some("F"), Rc::new(|this, window, cx| this.close_now_playing(window, cx))));
        self.show_context_menu(position, entries, cx);
    }

    /// The action handlers, on the window's root
    pub fn now_playing_actions(&self, el: Div, cx: &mut Context<Self>) -> Div {
        el.on_action(cx.listener(|this, _: &ToggleNowPlaying, window, cx| {
            if this.typing(window, cx) {
                cx.propagate();
            } else if this.now_playing_open(cx) {
                this.close_now_playing(window, cx);
            } else {
                this.open_now_playing(window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &CloseNowPlaying, window, cx| this.close_now_playing(window, cx)))
        .on_action(cx.listener(|_, _: &NowPlayingSwallow, _, _| {}))
        // With no menu open these do nothing, as the rest of SWALLOWED
        .on_action(cx.listener(|this, _: &NpMenuDown, window, cx| {
            this.menu_key(1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &NpMenuUp, window, cx| {
            this.menu_key(-1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &NpMenuRun, window, cx| {
            this.menu_key(0, window, cx);
        }))
        .on_action(cx.listener(|this, _: &NowPlayingLyrics, window, cx| {
            if this.now.clone().track.is_none() {
                return;
            }
            // The lyrics view is the existing entry point; it brings the bar
            this.close_now_playing(window, cx);
            this.lyrics_open = true;
            cx.notify();
        }))
    }

    /// Mouse or keys: bring the controls back
    fn np_wake(&mut self, cx: &mut Context<Self>) {
        let st = state(cx);
        st.last_input = Instant::now();
        if st.amb > 0. && st.pin_ambient.is_none() {
            cx.notify();
        }
    }

    /// Keep frames coming while the view is up (the drift and the fades)
    fn np_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut state(cx).ticking, true) {
            return;
        }
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(DRIFT_FRAME).await;
            let alive = this
                .update(cx, |this, cx| {
                    // Read in place: this runs every drift frame
                    let playing = this.now.playing;
                    let can_calm = this.now.track.is_some() && this.palette.is_none() && this.context_menu.is_none() && this.sliding.is_none();
                    let st = state(cx);
                    let alive = st.open || st.shown > 0.;
                    // Frames only for the drift (while music plays) and for
                    // the moment the view goes quiet; the fades ask for
                    // their own. Paused and settled, it draws nothing.
                    let idle = st.last_input.elapsed().as_secs_f32() >= IDLE;
                    let calming = st.pin_ambient.is_none() && st.open && idle && can_calm && st.amb < 1.;
                    if !alive {
                        st.ticking = false;
                    } else if (playing && !st.still) || st.shown < 1. || calming {
                        cx.notify();
                    }
                    alive
                })
                .unwrap_or(false);
            if !alive {
                break;
            }
        })
        .detach();
    }

    /// Dev hook (`MARKIFY_OPEN=nowplaying[:<album>]`, `nowplaying-ambient`,
    /// `nowplaying-menu`): play a fixture album from its second song if
    /// nothing plays (here or, with `MARKIFY_REMOTE_FIXTURE`, on another device), open the view (held in ambient, or with the cover's
    /// menu up), and hold the drift still so screenshots come out the same
    pub fn dev_now_playing(&mut self, album: usize, variant: &str, window: &mut Window, cx: &mut Context<Self>) {
        let ambient = variant == "nowplaying-ambient";
        // A song already playing (here or, with MARKIFY_REMOTE_FIXTURE, on
        // another device) is what shows: play nothing
        if self.now.track.is_none() {
            // The album asked for, or the next one with songs enough left
            // for the queue to show
            let n = self.library.albums.len();
            let picked = (0..n).filter_map(|k| {
                let a = &self.library.albums[(album + k) % n];
                self.source.album(&a.uri).ok().filter(|a| a.tracks.len() >= 5)
            });
            if let Some(a) = picked.into_iter().next() {
                let duration = a.tracks[1].duration_ms;
                self.play_tracks(Some(a.uri.clone()), a.tracks.clone(), 1, cx);
                self.send(Command::Seek((duration as f64 * 0.37) as u32));
            }
        }
        // The player answers on its own thread: open without waiting for it
        self.np_show(window, cx);
        let st = state(cx);
        st.still = true;
        st.pin_ambient = Some(ambient);
        if variant == "nowplaying-menu" {
            // Once the player has answered: where a right-click on the cover would be
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                this.update_in(cx, |this, window, cx| {
                    let zoom = np_zoom(this.viewport.width.into(), this.viewport.height.into());
                    let (w, h) = (f32::from(this.viewport.width) / zoom, f32::from(this.viewport.height) / zoom);
                    let extra = this.now.track.as_ref().map(|t| title_extra(w, h, zoom, title_width(window, &t.name))).unwrap_or(0.);
                    let side = art_side(w, h, zoom, extra);
                    let at = point(gpui_kit::px((w / 2. + side * 0.12) * zoom), gpui_kit::px((column_top(w, h, side, 0., extra) + side * 0.42) * zoom));
                    this.np_cover_menu(at, cx);
                })
                .ok();
            })
            .detach();
        }
    }

    /// Where the music comes from, as the owner would name it
    fn np_context_name(&self) -> Option<(String, Route)> {
        let now = self.now.clone();
        let uri = now.context_uri.as_deref()?;
        // Nothing plays, or the song's own album is already named under the title
        if now.track.as_ref().is_none_or(|t| t.album.uri == uri) {
            return None;
        }
        if uri == LIKED_SONGS {
            return Some(("Liked Songs".into(), Route::Playlist(uri.into())));
        }
        if let Some(artist) = crate::views::pages::liked_context_artist(uri) {
            return Some((self.context_name(Some(uri)), Route::ArtistLiked(artist)));
        }
        if let Some(p) = self.library.playlists.iter().chain(&self.library.mixes).find(|p| p.uri == uri) {
            return Some((p.name.clone(), Route::Playlist(uri.into())));
        }
        if let Some(a) = self.library.albums.iter().find(|a| a.uri == uri) {
            return Some((a.name.clone(), Route::Album(uri.into())));
        }
        if let Some(a) = self.library.artists.iter().find(|a| a.uri == uri) {
            return Some((a.name.clone(), Route::Artist(uri.into())));
        }
        None
    }

    /// Start making a cover's ground, off the UI thread, once its small
    /// decode is in the art cache
    fn np_prepare_ground(&mut self, art: &Art, cx: &mut Context<Self>) {
        if art.is_none() {
            return;
        }
        {
            let st = state(cx);
            if st.backdrops.contains_key(art) || st.pending.contains(art) {
                return;
            }
        }
        // The bar already decoded this size
        let (small, _) = self.cover(art, BAR_ART, cx);
        let Cover::Ready(small, _) = small else { return };
        state(cx).pending.insert(art.clone());
        let task = cx.background_executor().spawn(async move { Backdrop::from_render(&small) });
        let art = art.clone();
        cx.spawn(async move |this, cx| {
            let made = task.await;
            this.update(cx, |_, cx| {
                let st = state(cx);
                st.pending.remove(&art);
                if let Some(b) = made {
                    // A handful is plenty: the current song, the next, the last few
                    if st.backdrops.len() >= 8 {
                        let keep: HashSet<Art> = st.ground.key.iter().chain(st.art.key.iter()).cloned().collect();
                        st.backdrops.retain(|k, _| keep.contains(k));
                    }
                    st.backdrops.insert(art, b);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The view, drawn over the whole window (None while closed)
    pub fn render_now_playing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        hearth::zoom::scoped(np_zoom(self.viewport.width.into(), self.viewport.height.into()), || self.render_now_playing_at(window, cx))
    }

    fn render_now_playing_at(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let now = Instant::now();
        // Closed by navigation (no window then): hand the keys back to the root
        if let Some(f) = state(cx).focus.clone() {
            if !state(cx).open && f.is_focused(window) {
                window.focus(&self.focus, cx);
            }
        }
        let (open, shown, amb, still, drift, focus, calm) = {
            let menus_up = self.palette.is_some() || self.context_menu.is_some() || self.sliding.is_some();
            let shown = self.now.clone();
            let has_track = shown.track.is_some();
            let playing = shown.playing;
            let st = state(cx);
            let dt = st.last_frame.map(|t| now.duration_since(t).as_secs_f32().min(0.1)).unwrap_or(0.);
            if !st.open && st.shown <= 0. {
                st.last_frame = None;
                st.amb = 0.;
                return None;
            }
            st.last_frame = Some(now);
            if playing && !st.still {
                st.drift += dt as f64;
            }
            st.shown = approach(st.shown, if st.open { 1. } else { 0. }, dt, if st.open { OPEN_FADE } else { CLOSE_FADE });
            let idle = now.duration_since(st.last_input).as_secs_f32() >= IDLE;
            let calm = st.open && has_track && idle && !menus_up;
            st.amb = if let Some(pin) = st.pin_ambient {
                if pin { 1. } else { 0. }
            } else {
                approach(st.amb, if calm { 1. } else { 0. }, dt, if calm { AMBIENT_OUT } else { AMBIENT_BACK })
            };
            (st.open, st.shown, st.amb, st.still, st.drift, st.focus.clone(), calm || st.pin_ambient == Some(true))
        };
        let animating = shown > 0. && shown < 1. || amb > 0. && amb < 1.;

        // Keys come here while open; the palette borrows them and gives them
        // back to the window's root, so take them back from there
        if let Some(f) = &focus {
            if open && self.palette.is_none() && self.focus.is_focused(window) {
                window.focus(f, cx);
            }
        }

        let zoom = hearth::zoom::zoom();
        let w = f32::from(self.viewport.width) / zoom;
        let h = f32::from(self.viewport.height) / zoom;

        // Another device's song shows here too, with where it plays
        let now_state = self.now.clone();
        let elsewhere = self.playing_elsewhere().map(|d| (d.name.clone(), d.kind));
        let track = now_state.track.clone();
        // A title too long for the column takes two lines; the cover gives way
        let title_w = title_width(window, track.as_ref().map(|t| t.name.as_str()).unwrap_or("Nothing playing"));
        let extra = title_extra(w, h, zoom, title_w);
        let side = art_side(w, h, zoom, extra);
        let art = track.as_ref().map(|t| t.album.art.clone()).unwrap_or_default();

        // What the cover and ground show, cross-fading on changes
        // Asked for at its ambient size, so growing never swaps the image
        let (big, color) = self.cover(&art, side + ambient_grow(w, h, side), cx);
        // The cache knows when there's no image to wait for
        let missing = matches!(big, Cover::Missing);
        let big = match big {
            Cover::Ready(image, _) => Some(image),
            _ => None,
        };
        self.np_prepare_ground(&art, cx);
        // Ahead of time: the next song's cover and ground
        if let Some(next) = now_state.upcoming.first() {
            let next_art = next.album.art.clone();
            self.cover(&next_art, side + ambient_grow(w, h, side), cx);
            self.np_prepare_ground(&next_art, cx);
        }
        let uri = track.as_ref().map(|t| t.uri.clone()).unwrap_or_default();
        let (cover_t, ground_t, words_t, prev_cover, cur_cover, prev_ground, cur_ground) = {
            let st = state(cx);
            if st.words.as_ref().map(|(u, _)| u) != Some(&uri) {
                // The first song needs no fade in
                let at = if st.words.is_none() { now - Duration::from_secs(5).min(now.duration_since(st.epoch)) } else { now };
                st.words = Some((uri.clone(), at));
            }
            let words_since = st.words.as_ref().map(|(_, t)| *t).unwrap_or(now);
            let waited = now.duration_since(words_since).as_secs_f32();
            if track.is_some() && (big.is_some() || missing || art.is_none() || waited > ART_PATIENCE) {
                st.art.show(&art, big.clone(), now);
            }
            if track.is_some() {
                match st.backdrops.get(&art).cloned() {
                    Some(b) => st.ground.show(&art, Some(b), now),
                    None if art.is_none() || missing || waited > ART_PATIENCE => st.ground.show(&art, None, now),
                    None => {}
                }
            }
            // Dev: MARKIFY_NP_FADE=<0..1> holds a song change's cross-fade
            // there (screenshots of the fade itself)
            let hold = st.still.then(|| std::env::var("MARKIFY_NP_FADE").ok()?.parse::<f32>().ok()).flatten();
            let (cover_t, ground_t) = match hold {
                Some(t) if st.art.since.is_some() => (t, if st.ground.since.is_some() { t } else { st.ground.progress(now, GROUND_FADE) }),
                _ => (st.art.progress(now, ART_FADE), st.ground.progress(now, GROUND_FADE)),
            };
            let words_t = match hold {
                Some(t) if st.art.since.is_some() => t,
                _ => (now.duration_since(words_since).as_secs_f32() / WORDS_FADE).min(1.),
            };
            (
                cover_t,
                ground_t,
                words_t,
                st.art.prev.clone(),
                st.art.cur.clone(),
                st.ground.prev.clone(),
                st.ground.cur.clone(),
            )
        };
        let fading = cover_t < 1. || ground_t < 1. || words_t < 1.;
        if animating || fading {
            window.request_animation_frame();
        }

        let drift_t = if still { 34.0 } else { drift + 34.0 };
        let ground_layer = |b: &Option<Backdrop>, opacity: f32| -> AnyElement {
            let Some(b) = b else {
                return div().absolute().inset_0().bg(c(BG)).opacity(opacity).into_any_element();
            };
            div()
                .absolute()
                .inset_0()
                .opacity(opacity)
                .children(poses(drift_t).iter().zip(b.layers.iter()).map(|(p, image)| {
                    let (x, y, s) = p.rect(w, h);
                    img(image.clone()).absolute().left(px(x)).top(px(y)).size(px(s)).opacity(p.opacity)
                }))
                .into_any_element()
        };
        let ground = div()
            .absolute()
            .inset_0()
            .bg(c(BG))
            .when(prev_ground.is_some() && ground_t < 1., |d| d.child(ground_layer(&prev_ground, 1.)))
            .child(ground_layer(&cur_ground, if prev_ground.is_some() { ease(ground_t) } else { 1. }))
            // The ink comes back at the edges: the controls' rows below, the
            // drag band above, and a breath of it over everything
            .child(div().absolute().inset_0().bg(ca(BG, 0.12)))
            .child(div().absolute().inset_0().bg(linear_gradient(
                180.,
                linear_color_stop(ca(BG, 0.0), 0.5),
                linear_color_stop(ca(BG, 0.55), 1.0),
            )))
            .child(div().absolute().inset_0().bg(linear_gradient(
                180.,
                linear_color_stop(ca(BG, 0.4), 0.0),
                linear_color_stop(ca(BG, 0.0), 0.22),
            )));

        // Controls fade with ambient; the column glides to the middle and the
        // cover grows a little. Going calm, the controls leave before the
        // glide ends; waking, everything moves on one curve, so the cover
        // settles as the controls come back in around it.
        let waking = !calm && amb > 0.;
        let a = if waking { ease_in_out(amb) } else { ease(amb) };
        let controls = if waking { 1. - a } else { 1. - ease((amb * 1.35).min(1.)) };
        let side = side + ambient_grow(w, h, side) * a;
        let rise = (1. - ease_out(shown)) * 18.;
        let top = column_top(w, h, side, a, extra) + rise;
        let col_w = column_w(w, side);
        // The transport's spacing, and whether the next songs show beside it
        let (button_gap, peek_shown) = transport_and_peek(w, col_w, !now_state.upcoming.is_empty());
        let left = (w - col_w) / 2.;

        let cover = {
            let radius = px(art_radius(side));
            let layer = |image: &Arc<RenderImage>, opacity: f32| -> AnyElement {
                img(image.clone()).absolute().inset_0().size(px(side)).rounded(radius).object_fit(ObjectFit::Cover).opacity(opacity).into_any_element()
            };
            let fade = ease(cover_t);
            // Under everything, the cover's own quiet tile (what shows if
            // the image never comes); the old cover, and the new one over it
            div()
                .id("np-cover")
                .relative()
                .size(px(side))
                .rounded(radius)
                .overflow_hidden()
                .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, _, cx| this.np_cover_menu(ev.position, cx)))
                .child(artwork(if missing && cur_cover.is_none() { Cover::Missing } else { Cover::Pending }, color, side))
                .when_some(prev_cover.as_ref().filter(|_| cover_t < 1.), |d, p| {
                    d.child(layer(p, if cur_cover.is_some() { 1. } else { 1. - fade }))
                })
                .when_some(cur_cover.as_ref(), |d, image| d.child(layer(image, if prev_cover.is_some() || cover_t < 1. { fade } else { 1. })))
        };

        let empty = track.is_none();
        let words = ease_out(words_t);
        let lift = (1. - words) * 6.;
        let title = div()
            .h(px(TITLE_H + extra))
            .mt(px(GAP_ART + lift))
            .flex()
            .items_end()
            .opacity(words)
            .child(
                div()
                    .w_full()
                    .when(extra > 0., |d| d.line_clamp(2).text_ellipsis())
                    .when(extra <= 0., |d| d.truncate())
                    .text_size(px(TITLE_SIZE))
                    .line_height(px(TITLE_H))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(if empty { STRONG } else { INK }))
                    .child(track.as_ref().map(|t| t.name.clone()).unwrap_or_else(|| "Nothing playing".into())),
            );

        // The queue ran out with the view open: the last cover stays, and
        // the bar's Resume comes up here (the bar is covered)
        let resume = self.resumes().filter(|_| empty).map(|t| {
            div().mt(px(GAP_TITLE + 12.)).flex().opacity(words).child(primary_button(
                "np-resume",
                format!("Resume “{}”", t.name),
                true,
                Box::new(cx.listener(|this, _, _, cx| this.resume_recent(cx))),
            ))
        });

        // Each artist and the album open their pages (and close the view)
        let subtitle = track.as_ref().map(|t| {
            div()
                .h(px(SUB_H))
                .mt(px(GAP_TITLE - lift))
                .flex()
                .items_center()
                .gap(px(7.))
                .min_w_0()
                .text_size(px(15.))
                .opacity(words * controls)
                .child(div().flex_none().max_w(relative(0.6)).truncate().text_color(c(BODY)).child(Self::link_line(
                    "np-artist",
                    Linked::artists("", &t.artists),
                    INK,
                    cx,
                )))
                .child(div().flex_none().text_color(c(LABEL)).child("·"))
                .child(div().min_w_0().truncate().text_color(c(DIM)).child(Self::link_line("np-album", Linked::album(&t.album), INK, cx)))
        });

        let duration = track.as_ref().map(|t| t.duration_ms).unwrap_or(0);
        // Dragging the line (the bar's slider, shared): the clock shows where
        // it'll land, and it seeks on release
        let scrub = match self.sliding {
            Some((Slider::Progress, f)) => Some(f),
            _ => None,
        };
        let position = scrub.map(|f| (f * duration as f32) as u64).unwrap_or(now_state.position_ms() as u64);
        let fraction = scrub.unwrap_or(now_state.fraction()).clamp(0., 1.);
        let seek = div()
            .id("np-seek")
            .group("np-seek")
            .relative()
            .mt(px(GAP_SUB))
            .h(px(SEEK_H))
            .w_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .bg(ca(INK, 0.16))
                    .child(div().absolute().left_0().top_0().h_full().w(relative(fraction)).rounded_full().bg(c(ACCENT)))
                    .child(
                        div()
                            .absolute()
                            .top(px(-4.))
                            .left(relative(fraction))
                            .ml(px(-6.))
                            .size(px(12.))
                            .rounded_full()
                            .bg(c(INK))
                            .when(scrub.is_none(), |d| d.invisible().group_hover("np-seek", |s| s.visible())),
                    ),
            )
            // Drawn after the bar's, so while the view is up the bar's
            // slider measures this line
            .child(crate::views::root::bounds_probe(self.progress_bounds.clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.slide_to(Slider::Progress, ev.position.x, cx);
                    this.np_wake(cx);
                }),
            );
        let times = div()
            .h(px(TIMES_H))
            .flex()
            .items_end()
            .justify_between()
            .text_size(px(11.5))
            .font_features(tabular())
            .text_color(c(QUIET))
            .child(fmt_duration(position))
            .child(fmt_duration(duration));

        let button = |id: &'static str, icon: &'static str, size: f32, active: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(size))
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|s| s.bg(ca(INK, 0.07)))
                .child(svg().path(icon).size(px(size * 0.5)).text_color(c(if active { ACCENT } else { BRIGHT })))
        };
        let transport = div()
            .mt(px(GAP_TIMES))
            .h(px(TRANSPORT_H))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(button_gap))
            .child(
                button("np-shuffle", "icons/shuffle.svg", 36., now_state.shuffle)
                    .on_click(cx.listener(|this, _, _, _| this.send(Command::Shuffle(!this.now.shuffle)))),
            )
            .child(button("np-prev", "icons/previous-fill.svg", 44., false).on_click(cx.listener(|this, _, _, _| this.send(Command::Previous))))
            .child(play_button("np-play", now_state.playing, 56.).on_click(cx.listener(|this, _, _, cx| {
                this.play_pause(cx)
            })))
            .child(button("np-next", "icons/next-fill.svg", 44., false).on_click(cx.listener(|this, _, _, _| this.send(Command::Next))))
            .child(
                button(
                    "np-repeat",
                    if now_state.repeat == Repeat::One { "icons/repeat-1.svg" } else { "icons/repeat.svg" },
                    36.,
                    now_state.repeat != Repeat::Off,
                )
                .on_click(cx.listener(|this, _, _, _| this.send(Command::Repeat(this.now.repeat.cycle())))),
            );

        let column = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(col_w))
            .flex()
            .flex_col()
            .when(side > 0., |d| d.child(cover))
            .child(title)
            .children(subtitle)
            .children(resume)
            // Hidden, not just transparent, once gone: nothing to hover or click
            .child(
                div()
                    .flex()
                    .flex_col()
                    .opacity(controls)
                    .when(controls <= 0.01 || empty, |d| d.invisible())
                    .child(seek)
                    .child(times)
                    .child(transport)
                    // The transport controls that device; say which
                    .children(elsewhere.map(|(device, kind)| {
                        div().mt(px(10.)).flex().justify_center().child(crate::views::root::playing_on(&device, kind, 13., false))
                    })),
            );

        // Top left: where the music comes from
        // (Left out where the column leaves it no room)
        let from_w = (w - col_w) / 2. - EDGE_X - 24.;
        let from = self.np_context_name().filter(|_| from_w >= 80.).map(|(name, route)| {
            div()
                .absolute()
                .left(px(EDGE_X))
                .top(hearth::zoom::chrome(DRAG_BAND) + px(PAGE_TOP - 6.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .max_w(px(from_w))
                .child(div().text_size(px(12.)).text_color(c(META)).child("Playing from"))
                .child(
                    div()
                        .id("np-from")
                        .truncate()
                        .text_size(px(13.5))
                        .text_color(c(BODY))
                        .cursor_pointer()
                        .hover(|s| s.text_color(c(INK)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_now_playing(window, cx);
                            this.navigate(route.clone(), cx);
                        }))
                        .child(name),
                )
        });

        // Top right: lyrics and close
        let corner = close_corner()
            .flex()
            .items_center()
            .gap(px(4.))
            // Nothing playing: no words to show, so no Lyrics button
            .when(track.is_some(), |d| {
                d.child(
                    button("np-lyrics", "icons/mic-vocal.svg", 36., false)
                        .tooltip(tip("Lyrics  L"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_now_playing(window, cx);
                            this.lyrics_open = true;
                            cx.notify();
                        })),
                )
            })
            .child(close_button("np-close").on_click(cx.listener(|this, _, window, cx| this.close_now_playing(window, cx))));

        // Bottom right: the next three, quieter as they go
        let next: Vec<Track> = now_state.upcoming.iter().take(3).cloned().collect();
        let peek = peek_shown.then(|| {
            let mut rows: Vec<AnyElement> = Vec::new();
            for (i, t) in next.into_iter().enumerate() {
                let (image, color) = self.cover(&t.album.art, 36., cx);
                rows.push(
                    div()
                        .id(("np-next-row", i))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .h(px(48.))
                        .px(px(8.))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .opacity([0.9, 0.7, 0.5][i])
                        .hover(|s| s.bg(ca(INK, 0.06)).opacity(1.))
                        .on_click(cx.listener(move |this, _, _, cx| this.play_upcoming(i, cx)))
                        .child(artwork(image, color, 36.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .gap(px(2.))
                                .child(div().truncate().text_size(px(13.)).text_color(c(STRONG)).child(t.name.clone()))
                                .child(div().truncate().text_size(px(12.)).text_color(c(META)).child(Self::link_line(
                                    ("np-next-artists", i),
                                    Linked::artists("", &t.artists),
                                    BODY,
                                    cx,
                                ))),
                        )
                        .into_any_element(),
                );
            }
            div()
                .absolute()
                .right(px(EDGE_X - 8.))
                .bottom(px(EDGE_X - 4.))
                .w(px(PEEK_W))
                .flex()
                .flex_col()
                .child(div().px(px(8.)).mb(px(4.)).text_size(px(12.)).text_color(c(META)).child("Next"))
                .children(rows)
        });

        let chrome = div()
            .absolute()
            .inset_0()
            .opacity(controls)
            .when(controls <= 0.01, |d| d.invisible())
            .children(from)
            .child(corner)
            .children(peek);

        let mut root = div()
            .id("now-playing")
            .key_context(NP_CONTEXT)
            .absolute()
            .inset_0()
            .occlude()
            .opacity(ease_out(shown))
            .bg(c(BG))
            .overflow_hidden()
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                // A scrub follows the pointer anywhere (the view hides the
                // root, which follows it elsewhere)
                if matches!(this.sliding, Some((Slider::Progress, _))) {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        this.slide_to(Slider::Progress, ev.position.x, cx);
                    } else {
                        this.end_slide(cx);
                    }
                    this.np_wake(cx);
                    return;
                }
                let st = state(cx);
                if st.pointer.is_none() || moved_enough(st.pointer, ev.position) {
                    let first = st.pointer.is_none();
                    st.pointer = Some(ev.position);
                    if !first {
                        this.np_wake(cx);
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if matches!(this.sliding, Some((Slider::Progress, _))) {
                        this.end_slide(cx);
                    }
                }),
            )
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| this.np_wake(cx)))
            .child(ground)
            .child(column)
            .child(chrome);
        if let Some(f) = &focus {
            root = root.track_focus(f);
        }
        Some(root.into_any_element())
    }
}

/// The small expand button that sits on the bar's cover while it's hovered
/// (the cover's element carries the `bar-art` group)
pub fn now_playing_expand(cx: &mut Context<MarkifyApp>) -> AnyElement {
    div()
        .id("bar-expand")
        .absolute()
        .top(px(4.))
        .right(px(4.))
        .size(px(20.))
        .rounded(px(5.))
        .bg(ca(BG, 0.72))
        .flex()
        .items_center()
        .justify_center()
        .invisible()
        .group_hover("bar-art", |s| s.visible())
        .hover(|s| s.bg(ca(BG, 0.92)))
        .tooltip(tip("Now Playing  F"))
        .on_click(cx.listener(|this, _, window, cx| {
            cx.stop_propagation();
            this.open_now_playing(window, cx);
        }))
        // The opposite of Now Playing's own minimize button
        .child(svg().path("icons/maximize.svg").size(px(12.)).text_color(c(INK)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_column_fits_the_window() {
        for (w, h) in [(1440., 900.), (1200., 800.), (960., 640.), (2560., 1440.), (800., 1200.)] {
            let side = art_side(w, h, 1., 0.);
            assert!((160. ..=620.).contains(&side));
            assert_eq!(column_w(w, side), side);
            assert!(side <= w * 0.4 + 0.5, "{w}x{h}: {side}");
            let top = column_top(w, h, side, 0., 0.);
            if h >= 640. {
                // Clear of the drag band and the corner labels
                assert!(top >= 60., "{w}x{h}: top {top}");
                assert!(top + side + BELOW <= h - 40., "{w}x{h}");
            }
        }
    }

    #[::core::prelude::v1::test]
    fn the_column_fits_at_every_zoom_and_every_step_shows() {
        use hearth::zoom::STEPS;
        for (ww, wh) in [(900., 600.), (1440., 900.), (900., 1400.), (2560., 1600.), (1200., 2000.)] {
            let mut last = 0.;
            for chosen in STEPS {
                let zoom = np_zoom_at(chosen, ww, wh);
                let (w, h) = (ww / zoom, wh / zoom);
                let at = format!("{ww}×{wh} at {chosen} ({zoom})");
                // Every step in makes it bigger
                assert!(zoom > last + 0.01 && zoom <= chosen, "{at}: after {last}");
                last = zoom;
                for extra in [0., TITLE_H] {
                    let at = format!("{at}, title +{extra}");
                    let side = art_side(w, h, zoom, extra);
                    assert!(side == 0. || side >= COVER_MIN, "{at}: a {side} pt cover");
                    let (top, col) = (column_top(w, h, side, 0., extra), column_w(w, side));
                    let foot = h - (top + side + BELOW + extra);
                    assert!(col >= side && col <= w - 2. * NARROW_EDGE + 0.01, "{at}: column {col} in {w}");
                    let (gap, peek) = transport_and_peek(w, col, true);
                    if narrow(w) {
                        // Stacked: under the corner's buttons, or the cover
                        // beside them; the transport closed up across the column
                        let beside = side > 0. && NARROW_EDGE + side <= w - CORNER_W - 12. + 0.01;
                        assert!(top >= CORNER_CLEAR || (beside && top >= CLOSE_TOP), "{at}: the column under the corner");
                        assert!(foot >= NARROW_EDGE - 0.01, "{at}: {top} + {side}");
                        assert!(TRANSPORT_W + 4. * gap <= col + 0.01 && !peek, "{at}: the transport in {col}");
                        // The cover takes what height there is: it's held
                        // only by the width, or the view is filled
                        let held = fit_side(ww, wh, extra, false) - 1.;
                        assert!(side == 0. || side >= w - 2. * NARROW_EDGE - 1. || side >= beside_corner(w) - 1. || side >= held || foot <= NARROW_EDGE + 1., "{at}: {foot} pt left under a {side} pt cover");
                    } else {
                        assert!(top >= MARGIN_MIN - 0.01 && foot >= MARGIN_MIN - 0.01, "{at}: {top} + {side}");
                        // Side by side: the column clears the corner's buttons, or starts below them
                        assert!((w + col) / 2. <= w - CORNER_W || top >= CORNER_CLEAR - 0.01, "{at}: the column under the corner");
                        assert!(col <= w - 2. * EDGE_X + 0.01, "{at}: column {col} in {w}");
                        // The next songs never meet the transport or the column
                        let transport = TRANSPORT_W + 4. * gap;
                        if peek {
                            let words = w - PEEK_WORDS - PEEK_CLEAR + 0.01;
                            assert!((w + transport) / 2. <= words && (w + col) / 2. <= words, "{at}: the list over the transport ({transport}) or column ({col})");
                        }
                    }
                }
            }
        }
        // A title too long for the column gets a second line, from the cover
        // ("Morning in the Neon" is about 240 pt wide)
        assert_eq!(title_extra(1440., 900., 1., 240.), 0.);
        assert_eq!(title_extra(900., 600., 1., 240.), TITLE_H);
        assert!(art_side(900., 600., 1., TITLE_H) < art_side(900., 600., 1., 0.));
        // At 100% the cover is as it always was, the transport spaced as
        // it was, the next songs beside it
        assert_eq!(art_side(900., 600., 1., 0.), 216.);
        assert_eq!(transport_and_peek(900., 216., true), (22., true));
        assert_eq!(transport_and_peek(1440., art_side(1440., 900., 1., 0.), true), (22., true));
        assert!(!narrow(900.));
        // Zoomed into a short window, it gives way, then goes
        assert_eq!(art_side(480., 300., 1., 0.), 0.);
        assert!((COVER_MIN..160.).contains(&art_side(640., 400., 1., 0.)));
        // Zoomed into a narrow one, the view stacks, at the zoom chosen
        assert_eq!(np_zoom_at(2.5, 900., 1400.), 2.5);
        assert!(narrow(900. / 2.5));
    }

    #[::core::prelude::v1::test]
    fn in_a_tall_window_the_cover_changes_at_every_step_without_a_jump() {
        use hearth::zoom::STEPS;
        for (ww, wh) in [(900., 1400.), (1200., 2000.), (1000., 1200.)] {
            let mut last: Option<f32> = None;
            for chosen in STEPS.into_iter().filter(|z| *z >= 1.) {
                let zoom = np_zoom_at(chosen, ww, wh);
                // In window points
                let side = art_side(ww / zoom, wh / zoom, zoom, 0.) * zoom;
                let at = format!("{ww}×{wh} at {chosen}");
                if let Some(last) = last {
                    assert!((side - last).abs() >= 1., "{at}: the cover held at {side}");
                    assert!(side / last <= 1.4 && side / last >= 0.7, "{at}: {last} to {side}");
                }
                last = Some(side);
            }
        }
        // At 100% it's as it was
        assert_eq!(art_side(900., 1400., 1., 0.), 360.);
    }

    #[::core::prelude::v1::test]
    fn ambient_centres_the_cover_and_title() {
        let (h, side) = (900., art_side(1440., 900., 1., 0.));
        let calm = column_top(1440., h, side, 1., 0.);
        let above = calm;
        let below = h - (calm + side + AMBIENT_BELOW);
        assert!((above - below).abs() < 0.5);
        // And it moves down, not up, as the controls go
        assert!(calm > column_top(1440., h, side, 0., 0.));
    }

    #[::core::prelude::v1::test]
    fn jitter_doesnt_wake() {
        let at = |x: f32, y: f32| point(gpui_kit::px(x), gpui_kit::px(y));
        assert!(!moved_enough(None, at(10., 10.)), "the first position only anchors");
        assert!(!moved_enough(Some(at(10., 10.)), at(11., 11.)));
        assert!(moved_enough(Some(at(10., 10.)), at(12., 10.)));
        assert!(moved_enough(Some(at(10., 10.)), at(10., 7.)));
    }

    #[::core::prelude::v1::test]
    fn approach_lands_exactly() {
        let mut v = 0.;
        for _ in 0..100 {
            v = approach(v, 1., 0.016, 0.3);
        }
        assert_eq!(v, 1.);
        assert_eq!(approach(1., 0., 1.0, 0.2), 0.);
        assert!((approach(0.5, 1., 0.0, 0.2) - 0.5).abs() < 1e-6);
    }

    #[::core::prelude::v1::test]
    fn slots_fade_only_between_songs() {
        let now = Instant::now();
        let mut s: Slot<u32> = Slot::default();
        s.show(&Art::Generated(1), Some(1), now);
        assert_eq!(s.progress(now, 1.), 1., "the first needs no fade");
        s.show(&Art::Generated(1), Some(9), now);
        assert_eq!(s.cur, Some(1), "same art: nothing changes");
        s.show(&Art::Generated(2), Some(2), now);
        assert_eq!(s.prev, Some(1));
        assert!(s.progress(now, 1.) < 0.01);
        let later = now + Duration::from_secs(2);
        assert_eq!(s.progress(later, 1.), 1.);
        assert_eq!(s.prev, None, "settled: the old one is let go");
    }
}
