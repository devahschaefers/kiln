//! The window: sidebar, the current page, the queue panel when open, and the
//! now-playing bar across the bottom. A transparent band along the top drags
//! the window (there's no title bar), as in Flint.

use crate::app::*;
use crate::folders::ListRow;
use crate::interact::*;
use crate::links::Linked;
use crate::views::overlays::DragPreview;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::art::{artwork, Tint};
use hearth::music::*;
use hearth::px;
use hearth::theme::*;
use hearth::widgets::*;
use kiln_ui::windowing::{rows_height, Reveal, Run, RowRuns};
use markify_core::player::Command;
use markify_core::queue::Repeat;
use markify_core::*;

/// A queue row's title, and the room its duration (or the × in its place)
/// and the gap before it take
const QUEUE_TITLE: f32 = 13.5;
const QUEUE_TRAIL: f32 = 12. + 32.;
/// What a "with" credit keeps beside a title before it goes
const QUEUE_CREDIT_MIN: f32 = 60.;

/// How a queue row's words fit `room` points: whether the "with" credit
/// (`with_w` wide) stays beside the title (`title_w` wide), and whether the
/// title takes two lines. The title comes first.
pub fn queue_words(room: f32, title_w: f32, with_w: Option<f32>) -> (bool, bool) {
    let credit = with_w.is_some_and(|w| title_w + 6. + w.min(QUEUE_CREDIT_MIN) <= room);
    (credit, title_w > room)
}

/// The queue's × button: its ground as tall as a one-line queue row, and
/// its glyph (a × reads larger than the list glyphs, so a step smaller)
const QUEUE_ICON: f32 = 36.;
const QUEUE_GLYPH: f32 = 16.;

/// Side padding of every page
pub const PAGE_X: f32 = 40.;

/// How much of the window the frame's fixed pieces may take before they
/// stop growing with zoom (see `hearth::zoom`): the sidebar and the queue
/// panel a share of its width, the bar a share of its height, a page's side
/// padding a share of its width
const SIDEBAR_SHARE: f32 = 0.2;
const QUEUE_SHARE: f32 = 0.35;
const BAR_SHARE: f32 = 0.12;
const PAGE_X_SHARE: f32 = 0.04;
/// The queue lying over the page as a drawer may take this share
const DRAWER_SHARE: f32 = 0.85;
/// A page narrower than this many zoomed points with the queue beside it
/// gets the queue over it instead (at 100% the narrowest window, 900 pt,
/// still has 248 beside it)
const PAGE_MIN: f32 = 240.;

/// Where the frame's fixed pieces stand at a zoom, in a window `w`×`h`
/// window points. Each piece draws at its own zoom (`hearth::zoom::scoped`)
/// and takes the window points given here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameLayout {
    pub sidebar_zoom: f32,
    pub queue_zoom: f32,
    pub bar_zoom: f32,
    /// Widths and the bar's height, in window points
    pub sidebar: f32,
    pub queue: f32,
    pub bar: f32,
    /// A page's padding on each side, in window points
    pub page_x: f32,
    /// The queue panel lies over the page instead of beside it
    pub queue_over: bool,
    /// The page's content width, in zoomed points
    pub content: f32,
}

pub fn frame_layout(w: f32, h: f32, zoom: f32, queue_open: bool) -> FrameLayout {
    use hearth::zoom::{cap, MIN_WINDOW};
    let sidebar_zoom = cap(zoom, SIDEBAR, w * SIDEBAR_SHARE);
    let queue_zoom = cap(zoom, QUEUE_PANEL, w * QUEUE_SHARE);
    // The bar's row needs the smallest window's width at 100%
    let bar_zoom = cap(zoom, BAR_HEIGHT, h * BAR_SHARE).min(cap(zoom, MIN_WINDOW.0, w));
    let page_x = PAGE_X * cap(zoom, PAGE_X, w * PAGE_X_SHARE);
    let (sidebar, queue) = (SIDEBAR * sidebar_zoom, QUEUE_PANEL * queue_zoom);
    let page = |beside: f32| (w - sidebar - beside - 2. * page_x) / zoom;
    let queue_over = queue_open && page(queue) < PAGE_MIN;
    // Over the page, as a drawer, it's the view: it may take most of the
    // window's width, and what's in it keeps growing at every step past
    // that (its rows give way, see `queue_row`)
    let (queue_zoom, queue) = if queue_over { (zoom, (QUEUE_PANEL * zoom).min(w * DRAWER_SHARE)) } else { (queue_zoom, queue) };
    let content = page(if queue_open && !queue_over { queue } else { 0. });
    FrameLayout { sidebar_zoom, queue_zoom, bar_zoom, sidebar, queue, bar: BAR_HEIGHT * bar_zoom, page_x, queue_over, content }
}

/// The bar's song (cover, title and artist) and its buttons each keep this
/// much; the seek line between them gives way first, down to [`BAR_CENTER_MIN`]
const BAR_SIDE_MIN: f32 = BAR_ART + 14. + 150.;
const BAR_CENTER: f32 = 520.;
const BAR_CENTER_MIN: f32 = 280.;
/// The greyed volume slider's tooltip
const FIXED_VOLUME: &str = "Volume can't be changed here";

/// How wide the bar's middle (the transport over the seek line) is, in a
/// bar `bar_w` points wide at its zoom (its padding and gaps taken off)
pub fn bar_center(bar_w: f32) -> f32 {
    (bar_w - 2. * 20. - 2. * 24. - 2. * BAR_SIDE_MIN).clamp(BAR_CENTER_MIN, BAR_CENTER)
}

impl Render for MarkifyApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::frame_stats::render_started();
        self.viewport = window.viewport_size();
        // Before anything is laid out: what the capped pieces of the frame
        // measure their share against
        hearth::zoom::set_window(self.viewport.width.into(), self.viewport.height.into(), window.scale_factor());
        let frame = self.frame();
        self.drop_hidden_focus(window, cx);
        // A queue lying over the page as a drawer has the keyboard, however
        // it was opened: the page under it is out of reach
        if self.queue_open && frame.queue_over && self.area != Area::Queue && !self.lyrics_open {
            self.area = Area::Queue;
            if self.queue_sel.cursor.is_none() && !self.now.upcoming.is_empty() {
                self.queue_sel.single(0);
            }
        }
        if self.dev.pending() {
            self.dev_open_pending(window, cx);
        }
        #[cfg(feature = "screenshots")]
        self.dev_schedule_shot(window, cx);

        self.page_tint = None;
        // A drag that ended anywhere (or was given up) unlights the queue button
        if self.queue_spring.is_some() && !cx.has_active_drag() {
            self.queue_spring = None;
        }
        // Where the page's toast sits above the bar (higher while the
        // selection bar is up); drawn over the whole window, centred on it
        let mut page_toast_bottom = None;
        let main = if self.now_playing_covers(cx) {
            div().flex_1().into_any_element()
        } else if self.lyrics_open {
            div().flex_1().min_h_0().child(self.render_lyrics(window, cx)).into_any_element()
        } else {
            let sidebar = hearth::zoom::scoped(frame.sidebar_zoom, || self.render_sidebar(cx));
            let page = self.render_page(window, cx);
            let mini_t = self.mini_header_t();
            let queue = self.queue_open.then(|| hearth::zoom::scoped(frame.queue_zoom, || self.render_queue(frame.queue / frame.queue_zoom, window, cx)));
            // Where the page would be too narrow beside it, the queue lies
            // over it as a drawer: the page and sidebar dim under it, a click
            // on them closes it, and nothing under it takes the pointer
            let drawer = frame.queue_over;
            let queue = queue.map(|q| if drawer { {
                    let shadow = BoxShadow { color: hsla(0., 0., 0., 0.6), offset: point(px(-12.), px(0.)), blur_radius: px(48.), spread_radius: px(4.), inset: false };
                    div().id("queue-drawer").absolute().top_0().bottom_0().right_0().occlude().bg(c(BG)).border_l_1().border_color(c(EDGE)).shadow(vec![shadow]).child(q).into_any_element()
                } } else { q });
            let dim = (self.queue_open && drawer).then(|| {
                div()
                    .id("queue-drawer-dim")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(hsla(0., 0., 0., 0.45))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.queue_open = false;
                        this.area = Area::Page;
                        cx.notify();
                    }))
            });
            let selection = self.render_selection_bar(cx);
            page_toast_bottom = Some(if selection.is_some() { 16. + 46. + 10. } else { 16. });
            div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .child(sidebar)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(page)
                        // Scrolled, the page dissolves under the band at the top,
                        // so back and forward sit on calm ground
                        .when(self.scroll.offset().y < px(-4.) && !self.lyrics_open, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .top_0()
                                    // Deeper and more solid under the mini header
                                    .h(hearth::zoom::chrome(DRAG_BAND) + px(PAGE_TOP + 24. * mini_t))
                                    .bg(linear_gradient(180., linear_color_stop(c(BG), 0.45 + 0.25 * mini_t), linear_color_stop(ca(BG, 0.), 1.))),
                            )
                        })
                        // The page dissolves into the bar instead of being cut
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(28.))
                                .bg(linear_gradient(180., linear_color_stop(ca(BG, 0.), 0.), linear_color_stop(c(BG), 1.))),
                        )
                        .children(selection)
                        .children(self.dev_drag.clone().map(|d| div().absolute().top(px(260.)).left(px(420.)).child(d))),
                )
                .children(dim)
                .children(queue)
                .into_any_element()
        };
        let bar = hearth::zoom::scoped(frame.bar_zoom, || self.render_bar(cx));
        // Over lyrics the bar floats on the page and fades while idle (views/lyrics.rs)
        let bar = if self.lyrics_open { self.immersive_bar(bar, cx) } else { bar };
        // And their close button, fading with it
        let lyrics_close = if self.lyrics_open { hearth::zoom::scoped(frame.bar_zoom, || self.lyrics_close(cx)) } else { None };
        // The wash follows the page, crossfading; a loading page keeps the
        // last one until the new page knows its color
        if !matches!(self.page, Page::Loading) || self.lyrics_open {
            let target = self.page_tint.filter(|_| !self.lyrics_open);
            if self.wash.set(target) {
                self.pump_fades(cx);
            }
        }
        let wash = self.wash.layers();

        // The toast floats over the window, centred on it: above the bar
        // (and the selection bar) over pages and lyrics; over Now Playing,
        // near the window's foot
        let np_open = self.now_playing_open(cx);
        let zoom = hearth::zoom::chosen();
        let toast = if np_open {
            self.render_toast(24., cx)
        } else if self.lyrics_open {
            self.render_toast(frame.bar / zoom + 16., cx)
        } else {
            page_toast_bottom.and_then(|b| self.render_toast(frame.bar / zoom + b, cx))
        };
        let menu = self.render_context_menu(cx);
        let palette = self.render_palette(cx);
        let playlist_dialog = self.render_playlist_dialog(window, cx);
        // (Not over a dimmed page, under the queue's drawer)
        let (nav, update) = if self.lyrics_open || np_open || (self.queue_open && frame.queue_over) {
            (None, None)
        } else {
            (self.render_page_nav(cx), self.render_update_pill(cx))
        };
        let now_playing = self.render_now_playing(window, cx);
        let sign_out = self.render_sign_out(cx);
        let root = if sign_out.is_some() {
            // The dialog has the keyboard: none of the app's keys work under it
            div().track_focus(&self.focus).on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.sign_out_key(ev, cx)))
        } else {
            let root = div().key_context(KEY_CONTEXT).track_focus(&self.focus);
            self.now_playing_actions(self.register_actions(root, cx), cx)
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    this.playlist_dialog_key(ev, window, cx);
                    this.settings_key(ev, window, cx);
                }))
        };
        root
            .on_key_up(cx.listener(|this, ev: &KeyUpEvent, _, cx| this.key_let_go(ev, cx)))
            // A slider being dragged follows the pointer anywhere in the window
            .when(self.sliding.is_some(), |d| {
                d.on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                    let Some((slider, _)) = this.sliding else { return };
                    if ev.pressed_button == Some(MouseButton::Left) {
                        this.slide_to(slider, ev.position.x, cx);
                    } else {
                        this.end_slide(cx);
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_slide(cx)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_slide(cx)))
            })
            // Songs dragged anywhere in the window (song_drag.rs)
            .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<DraggedTracks>, _, cx| {
                let from = ev.drag(cx).1.clone();
                this.songs_dragged(ev.event.position, from.as_ref(), cx)
            }))
            .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<DraggedQueueItem>, _, cx| this.songs_dragged(ev.event.position, None, cx)))
            // The window's ground and text (RootLook in hearth's theme.rs)
            .map(|d| kiln_ui::shell::root_frame(d, cx))
            // The cover's wash: a light across the top of the whole window,
            // behind the sidebar too, scrolling away with the page
            .children({
                let y = self.scroll.offset().y.min(px(0.));
                wash.into_iter().map(move |(t, o)| div().absolute().left_0().right_0().top(y).h(px(WASH_H)).opacity(o).bg(t.header_fade()))
            })
            .child(main)
            .child(bar)
            .children(lyrics_close)
            .children(now_playing)
            // No title bar: this band along the top drags the window
            .child(kiln_ui::shell::drag_band().absolute().top_0().left_0().right_0().h(hearth::zoom::chrome(DRAG_BAND)))
            // Back and forward sit over the band, pinned while the page scrolls
            .children(nav)
            .children(update)
            .children(toast)
            .when(self.context_menu.is_some(), |d| {
                d.child(
                    div()
                        .id("menu-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                            this.context_menu = None;
                            cx.notify();
                        }))
                        .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
                            this.context_menu = None;
                            cx.notify();
                        })),
                )
            })
            .children(menu)
            .children(palette)
            .children(playlist_dialog)
            .children(sign_out)
            .children(crate::frame_stats::probe())
    }
}

/// A long page builds only the track rows on screen and about a screen
/// around them; the others are empty spacers of the same height, so the
/// page is as tall as before and scrolls the same, but a frame doesn't
/// build, lay out and paint thousands of rows (docs/performance.md).
/// The windowing is kiln-ui's (`kiln_ui::windowing`).
pub use kiln_ui::windowing::RowWindow;

/// A revealed row sits two rows down from the top, clear of the pinned
/// chevrons; rows near the start show with the header (the page at its top)
fn reveal(row: usize) -> Reveal {
    Reveal { row, lead: 2, home_below: 5 }
}

/// A sidebar row and the gap after it (`sidebar_playlist`, `liked_row`)
pub const SIDEBAR_PITCH: f32 = 38.;
pub const SIDEBAR_GAP: f32 = 2.;
/// A sidebar row's own padding, and how much further in each folder's
/// inside sits (down to a depth where names still have room)
const SIDEBAR_PAD: f32 = 6.;
const SIDEBAR_INDENT: f32 = 14.;
const SIDEBAR_DEEPEST: usize = 4;

/// How far past the view rows are still built, in points. Every frame
/// builds its rows afresh, so this only has to cover small slips (a new
/// row's first frame is no costlier than any other)
const ROW_OVERSCAN: f32 = 200.;

/// How long songs dragged onto the bar's queue button wait before the
/// panel opens for them
const SPRING: std::time::Duration = std::time::Duration::from_millis(350);

/// How far down the cover's wash reaches (it fades into BG by then)
const WASH_H: f32 = 440.;

impl MarkifyApp {
    /// Back and forward, pinned at the top left of the page, over the
    /// window's drag band (so a click on them navigates instead of moving
    /// the window). Forward shows only when there's somewhere to go; once
    /// the page has scrolled, it fades out under them (see render).
    pub fn render_page_nav(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (back, forward) = (!self.history.is_empty(), !self.forward.is_empty());
        let mini = self.render_mini_header(cx);
        if !back && !forward && mini.is_none() {
            return None;
        }
        let arrow = |id: &'static str, icon: &'static str, on: bool, tooltip: &'static str| {
            div()
                .id(id)
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(svg().path(icon).size(px(16.)).text_color(ca(INK, if on { 0.6 } else { 0.18 })))
                .when(on, |d| d.cursor_pointer().hover(|s| s.bg(ca(INK, 0.07))).tooltip(tip(tooltip)))
        };
        Some(
            div()
                .absolute()
                .top(px(12.))
                .left(gpui_kit::px(self.frame().sidebar + self.frame().page_x) - px(6.))
                .flex()
                .gap(px(2.))
                .child(arrow("nav-back", "icons/chevron-left.svg", back, "Back  ⌘[").on_click(cx.listener(|this, _, _, cx| this.go_back(cx))))
                .when(forward, |d| {
                    d.child(
                        arrow("nav-forward", "icons/chevron-right.svg", true, "Forward  ⌘]")
                            .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
                    )
                })
                .children(mini)
                .into_any_element(),
        )
    }

    /// How far the mini header has faded in (0 to 1): from 240 pt of
    /// scroll over the next 60, on collection pages only
    fn mini_header_t(&self) -> f32 {
        if !matches!(self.page, Page::Album(_) | Page::Playlist(_) | Page::Artist(_) | Page::ArtistLiked(_)) {
            return 0.;
        }
        let scrolled = -f32::from(self.scroll.offset().y);
        ((scrolled - 240.) / 60.).clamp(0., 1.)
    }

    /// Scrolled past a collection's header: a small play disc, the cover
    /// and the title fade in beside the chevrons, so 90 songs down you still
    /// know where you are and can play it
    fn render_mini_header(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.mini_header_t();
        if t <= 0. {
            return None;
        }
        let (title, art, uri, round) = match &self.page {
            Page::Album(a) => (a.name.clone(), Some(a.art.clone()), a.uri.clone(), false),
            Page::Playlist(p) if p.uri == LIKED_SONGS => (p.name.clone(), None, p.uri.clone(), false),
            Page::Playlist(p) => (p.name.clone(), Some(p.art.clone()), p.uri.clone(), false),
            Page::Artist(a) => (a.artist.name.clone(), Some(a.artist.art.clone()), a.artist.uri.clone(), true),
            Page::ArtistLiked(a) => (format!("Liked songs by {}", a.name), Some(a.art.clone()), crate::views::pages::liked_context(&a.uri), true),
            _ => return None,
        };
        let cover = match art {
            Some(art) => {
                let (image, color) = self.cover(&art, 24., cx);
                if round {
                    hearth::art::artist_picture(image, color, 24.).into_any_element()
                } else {
                    artwork(image, color, 24.).into_any_element()
                }
            }
            None => self.liked_cover(24., cx).0,
        };
        let here = self.now.context_uri.as_deref() == Some(uri.as_str());
        let playing = here && self.now.playing;
        Some(
            div()
                .ml(px(10.))
                .flex()
                .items_center()
                .gap(px(10.))
                .opacity(t)
                .child(
                    play_button("mini-play", playing, 26.)
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if here {
                                this.play_pause(cx);
                            } else {
                                this.play_row(0, cx);
                            }
                        })),
                )
                .child(cover)
                .child(div().max_w(px(360.)).truncate().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(c(INK)).child(title))
                .into_any_element(),
        )
    }

    /// The scroll container every page sits in. Its direct children are the
    /// header pieces, then one per track row (so the keyboard can scroll a
    /// row into view), then the rest. The header's first piece carries the
    /// cover's wash.
    pub fn page_frame(
        &mut self,
        id: &'static str,
        header: Vec<AnyElement>,
        rows: Vec<AnyElement>,
        footer: Vec<AnyElement>,
        tint: Option<Tint>,
    ) -> AnyElement {
        // The band above the page is the first child, then the header
        self.rows_start = 1 + header.len();
        // A long list built only near the view (see RowWindow)
        let window = self.row_window.take();
        self.rows_laid_out = window.as_ref().map(|_| (self.route.clone(), rows.len()));
        let rows_start = self.rows_start;
        // The wash is drawn behind the whole window (sidebar too), see render
        self.page_tint = tint;
        let page_x = gpui_kit::px(self.frame().page_x);
        let pad = |el: AnyElement| div().px(page_x).child(el).into_any_element();
        let mut children: Vec<AnyElement> = Vec::new();
        // The band above the page (back and forward float over it, see render)
        children.push(div().h(hearth::zoom::chrome(DRAG_BAND) + px(PAGE_TOP)).into_any_element());
        for (i, el) in header.into_iter().enumerate() {
            if i == 0 {
                children.push(div().px(page_x).child(el).into_any_element());
            } else {
                children.push(pad(el));
            }
        }
        // Each row is a child, but a run of rows that weren't built is one
        // spacer as tall as they are; `row_child` says where each row went
        let mut row_child = Vec::new();
        match &window {
            None => {
                row_child.extend((0..rows.len()).map(|i| rows_start + i));
                children.extend(rows.into_iter().map(pad));
            }
            Some(w) => {
                let cursor = self.sel.cursor;
                let runs = RowRuns::new(rows.len(), |i| w.keeps(i, cursor));
                let first = children.len();
                row_child.extend((0..rows.len()).filter_map(|i| runs.piece_of(i)).map(|piece| first + piece));
                let mut rows: Vec<Option<AnyElement>> = rows.into_iter().map(Some).collect();
                for run in runs.runs() {
                    match *run {
                        Run::Row(i) => children.push(pad(rows[i].take().expect("each row once"))),
                        Run::Gap { len, .. } => children.push(div().h(w.gap(len)).into_any_element()),
                    }
                }
            }
        }
        // A revealed row sits two rows down from the top, clear of the
        // pinned chevrons (rows near the start show with the header)
        if let Some(r) = self.reveal_row.take().map(reveal) {
            match r.top_row() {
                None => self.scroll.set_offset(point(px(0.), px(0.))),
                Some(top) => {
                    if let Some(child) = row_child.get(top) {
                        self.scroll.scroll_to_top_of_item(*child);
                    }
                }
            }
        }
        // The keyboard's row comes into view
        if let Some(child) = self.scroll_row.take().and_then(|i| row_child.get(i)) {
            self.scroll.scroll_to_item(*child);
        }
        children.extend(footer.into_iter().map(pad));
        children.push(div().h(px(48.)).into_any_element());
        let page = div()
            .id(id)
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .children(children);
        let Some(window) = window else { return page.into_any_element() };
        // Draw again if layout moved the view past the rows built (a reveal
        // or the keyboard's jump, above)
        div().size_full().child(page).child(window.redraw_probe(self.scroll.clone(), rows_start)).into_any_element()
    }

    /// Before building a long page's track rows (`n` of them, each `row_h`
    /// points tall): build only those near the view (see [`RowWindow`])
    pub fn plan_rows(&mut self, n: usize, row_h: f32) {
        // Where the first row sat in the last frame tells where the rows
        // start, if that frame laid out this page's rows
        let same = self.rows_laid_out.as_ref().is_some_and(|(route, k)| *route == self.route && *k == n);
        let first = same.then_some(self.rows_start);
        let window = RowWindow::plan(&self.scroll, self.viewport.height, n, row_h, ROW_OVERSCAN, first, self.reveal_row.map(reveal), self.scroll_row);
        self.row_window = Some(window);
    }

    /// Where the frame's fixed pieces stand in this window
    pub fn frame(&self) -> FrameLayout {
        frame_layout(self.viewport.width.into(), self.viewport.height.into(), hearth::zoom::chosen(), self.queue_open)
    }

    /// The queue is open over the page as a drawer (the page under it gets
    /// no keys)
    pub fn queue_drawer(&self) -> bool {
        self.queue_open && !self.lyrics_open && self.frame().queue_over
    }

    /// Something lies over the page and has the keyboard
    pub fn page_covered(&self, cx: &App) -> bool {
        self.lyrics_open || self.now_playing_open(cx) || self.queue_drawer()
    }

    /// The width a page's content gets, in zoomed points
    pub fn content_width(&self) -> f32 {
        self.frame().content.max(120.)
    }

    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let route = self.route.clone();
        let playing_ctx = self.now.context_uri.clone();
        let nav = |id: &'static str, icon: &'static str, label: &'static str, active: bool| nav_item(id, icon, label, active);
        let is_lib = matches!(route, Route::Library(_) | Route::LibrarySearch);
        let mut playlists: Vec<AnyElement> = Vec::new();
        {
            let active = route == Route::Playlist(LIKED_SONGS.into());
            let playing = playing_ctx.as_deref() == Some(LIKED_SONGS);
            let cover = self.liked_cover(26., cx).0;
            let liked_art = self.library.liked.first().map(|t| t.album.art.clone()).unwrap_or_default();
            let dragged = DraggedCollection::new(self, Route::Playlist(LIKED_SONGS.into()), "Liked Songs".into(), &liked_art);
            playlists.push(
                liked_row(active, playing, cover)
                    .when(self.song_drag.is_some() && cx.has_active_drag(), |d| d.opacity(0.35))
                    .on_drag(dragged, |d: &DraggedCollection, _, _, cx| cx.new(|_| d.preview()))
                    .on_click(cx.listener(|this, _, _, cx| this.navigate(Route::Playlist(LIKED_SONGS.into()), cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| this.sidebar_menu(Route::Playlist(LIKED_SONGS.into()), ev.position, cx)),
                    )
                    .into_any_element(),
            );
        }
        // A long list builds only the rows near the view, as a page's songs
        // do (RowWindow); a run of the others is one spacer as tall as they
        // are. Liked Songs is row 0 of the list.
        let rows = self.sidebar_rows();
        let jump = self.sidebar_scroll_row.take();
        // `run` rows and the gaps between them, each rounded on its own
        let (zoom, scale) = (hearth::zoom::zoom(), hearth::zoom::scale());
        let spacer = |run: usize| {
            let h = rows_height(SIDEBAR_PITCH - SIDEBAR_GAP, run, zoom, scale) + rows_height(SIDEBAR_GAP, run - 1, zoom, scale);
            div().flex_none().h(gpui_kit::px(h)).into_any_element()
        };
        let list = self.sidebar_list();
        let total = list.len();
        // While songs are dragged, the playlists that can't take them recede
        let recede = self.song_drag.is_some() && cx.has_active_drag();
        // Row `i` of the playlists is the list's `i + 1`, after Liked Songs (child 0)
        let runs = RowRuns::new(total, |i| rows.contains(&(i + 1)));
        let row_child: Vec<usize> = std::iter::once(0).chain((0..total).filter_map(|i| runs.piece_of(i)).map(|piece| 1 + piece)).collect();
        for run in runs.runs() {
            let i = match *run {
                Run::Gap { len, .. } => {
                    playlists.push(spacer(len));
                    continue;
                }
                Run::Row(i) => i,
            };
            let (index, depth) = match &list[i] {
                ListRow::Playlist { index, depth } => (*index, *depth),
                ListRow::Folder { path, open, holds } => {
                    // Shut, it stands for the playing playlist inside it
                    let playing = !open && self.library.playlists[holds.clone()].iter().any(|p| Some(&p.uri) == playing_ctx.as_ref());
                    let name = path.last().cloned().unwrap_or_default();
                    let path = path.clone();
                    playlists.push(
                        sidebar_folder(("sidebar-folder", i), name, *open, playing)
                            .pl(px(SIDEBAR_PAD + SIDEBAR_INDENT * list[i].depth().min(SIDEBAR_DEEPEST) as f32))
                            .drag_over::<DraggedTracks>(|s, _, _, _| s.bg(veil(HOVER)))
                            .drag_over::<DraggedQueueItem>(|s, _, _, _| s.bg(veil(HOVER)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.folders.toggle(&path);
                                cx.notify();
                            }))
                            .into_any_element(),
                    );
                    continue;
                }
            };
            let p = &self.library.playlists[index];
            let (uri, name, art, takes_songs) = (p.uri.clone(), p.name.clone(), p.art.clone(), p.editable);
            let (image, color) = self.cover(&art, 26., cx);
            let active = route == Route::Playlist(uri.clone());
            let playing = playing_ctx.as_deref() == Some(uri.as_str());
            let dragged = DraggedCollection::new(self, Route::Playlist(uri.clone()), name.clone(), &art);
            playlists.push(
                sidebar_playlist(("sidebar-playlist", index), image, color, name, active, playing)
                    .pl(px(SIDEBAR_PAD + SIDEBAR_INDENT * depth.min(SIDEBAR_DEEPEST) as f32))
                    .when(recede && !takes_songs, |d| d.opacity(0.35))
                    .when(takes_songs, |d| self.takes_songs(d, uri.clone(), cx))
                    .on_drag(dragged, |d: &DraggedCollection, _, _, cx| cx.new(|_| d.preview()))
                    .on_mouse_down(MouseButton::Right, {
                        let route = Route::Playlist(uri.clone());
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.sidebar_menu(route.clone(), ev.position, cx))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(Route::Playlist(uri.clone()), cx)))
                    .into_any_element(),
            );
        }
        // The keyboard's playlist comes into view
        if let Some(child) = jump.and_then(|k| row_child.get(k)) {
            self.sidebar_scroll.scroll_to_item(*child);
        }

        div()
            .flex_none()
            .w(px(SIDEBAR))
            .h_full()
            .flex()
            .flex_col()
            .pt(hearth::zoom::chrome(DRAG_BAND) + px(PAGE_TOP))
            .px(px(14.))
            .gap(px(2.))
            .child(
                nav("nav-home", "icons/house.svg", "Home", route == Route::Home)
                    .on_click(cx.listener(|this, _, _, cx| this.navigate(Route::Home, cx))),
            )
            .child(
                nav("nav-search", "icons/search.svg", "Search", route == Route::Search)
                    .on_click(cx.listener(|this, _, window, cx| this.focus_search(window, cx))),
            )
            .child(nav("nav-library", "icons/library.svg", "Library", is_lib).on_click(cx.listener(|this, _, _, cx| {
                let tab = match this.route {
                    Route::Library(t) => t,
                    _ => LibraryTab::Playlists,
                };
                this.navigate(Route::Library(tab), cx)
            })))
            .child(
                div().px(px(6.)).child(
                    section_label("Playlists").justify_between().when(self.signed_out().is_none(), |d| {
                        d.child(
                            glyph_button("new-playlist", "icons/plus.svg", 26., 15.)
                                .tooltip(tip("New playlist  ⌘N"))
                                .on_click(cx.listener(|this, _, window, cx| this.new_playlist_dialog(Vec::new(), window, cx))),
                        )
                    }),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("sidebar-playlists")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.sidebar_scroll)
                            .pb(px(16.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(playlists)
                            // The rest of the list, before it has loaded
                            .when(!self.library.loaded && self.signed_out().is_none(), |d| d.child(self.ghost_sidebar_rows())),
                    )
                    // A long list fades out at the foot instead of being
                    // cut flat (the wash ends well above, so BG it is)
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(24.))
                            .bg(linear_gradient(180., linear_color_stop(ca(BG, 0.), 0.), linear_color_stop(c(BG), 1.))),
                    ),
            )
            // A sync under way: one quiet line at the foot
            .when_some(self.sync_status.clone(), |d, status| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .pt(px(4.))
                        .pb(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .font_features(tabular())
                        .text_color(c(META))
                        .child(svg().path("icons/refresh-cw.svg").size(px(12.)).flex_none().text_color(c(HINT)))
                        .child(div().min_w_0().truncate().child(status)),
                )
            })
            // Showing the mirror while Spotify is out of reach (Home says it in full)
            .when_some(self.cached_foot(), |d, (icon, line)| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .pt(px(4.))
                        .pb(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(c(META))
                        .child(svg().path(icon).size(px(12.)).flex_none().text_color(c(HINT)))
                        .child(div().min_w_0().truncate().child(line)),
                )
            })
            .into_any_element()
    }

    /// The sidebar's rows after Liked Songs: the playlists, in their folders
    pub fn sidebar_list(&self) -> Vec<ListRow> {
        crate::folders::rows(&self.library.playlists, |f| self.folders.is_open(f))
    }

    /// A sidebar playlist the owner can edit: songs dropped on it are added
    /// (not onto the playlist they were dragged from)
    fn takes_songs(&self, row: Stateful<Div>, uri: String, cx: &mut Context<Self>) -> Stateful<Div> {
        let lit = |s: StyleRefinement| s.bg(ca(ACCENT, 0.32)).shadow(vec![BoxShadow {
            color: c(ACCENT).into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.5),
            inset: true,
        }]);
        let from = uri.clone();
        let queued = uri.clone();
        row.can_drop(move |dragged, _, _| match dragged.downcast_ref::<DraggedTracks>() {
            Some(d) => d.1.as_ref().is_none_or(|f| f.on.uri != from),
            None => dragged.is::<DraggedQueueItem>(),
        })
        .drag_over::<DraggedTracks>(move |s, _, _, _| lit(s))
        .drag_over::<DraggedQueueItem>(move |s, _, _, _| lit(s))
        .on_drop(cx.listener(move |this, d: &DraggedTracks, _, cx| this.drop_on_playlist(&uri, d.to_add(), cx)))
        .on_drop(cx.listener(move |this, d: &DraggedQueueItem, _, cx| this.drop_on_playlist(&queued, vec![d.1.clone()], cx)))
    }

    /// Which of the sidebar's rows (Liked Songs, then the playlists) to
    /// build: those near its view, and the keyboard's next one
    fn sidebar_rows(&self) -> std::ops::Range<usize> {
        let n = 1 + self.sidebar_list().len();
        let (y, view_h) = kiln_ui::windowing::scroll_view(&self.sidebar_scroll, self.viewport.height);
        let (zoom, scale) = (hearth::zoom::zoom(), hearth::zoom::scale());
        let pitch = rows_height(SIDEBAR_PITCH - SIDEBAR_GAP, 1, zoom, scale) + rows_height(SIDEBAR_GAP, 1, zoom, scale);
        let over = f32::from(hearth::px(ROW_OVERSCAN));
        let mut rows = kiln_ui::windowing::row_range(n, pitch, over, y, view_h, Some(0.), None, self.sidebar_scroll_row);
        rows.start = rows.start.max(1).min(rows.end.max(1));
        rows
    }

    /// The sidebar's foot while the library comes from the mirror because
    /// Spotify can't be reached: "Offline · synced 2 hr ago"
    fn cached_foot(&self) -> Option<(&'static str, String)> {
        let at = self.library.cached_since?;
        let problem = self.library.problem.as_ref()?;
        if self.sync_status.is_some() || matches!(self.route, Route::Home) {
            return None;
        }
        let what = match problem {
            crate::session::Problem::RateLimited(_) => "Spotify asked to wait",
            crate::session::Problem::SignedOut => "Signed out",
            _ => "Offline",
        };
        let ago = super::states::since(super::states::now_ms().unwrap_or(at) - at);
        Some((super::states::problem_icon(problem), format!("{what} · synced {ago}")))
    }

    fn render_bar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // Another device's song: drawn the same, with where it plays; the
        // transport controls that device
        let now = self.now.clone();
        let elsewhere = self.playing_elsewhere().map(|d| (d.name.clone(), d.kind));
        // The bar's song column is narrow below this: the device's name alone
        let short = f32::from(self.viewport.width) / hearth::zoom::zoom() < 1100.;
        let track = now.track.clone();
        let (image, color) = match &track {
            Some(t) => self.cover(&t.album.art, BAR_ART, cx),
            None => (hearth::art::Cover::Missing, None),
        };
        let tint = color.map(hearth::art::art_tint);
        // The bar's ground crossfades with the song (while a new cover's
        // color is still on its way, the old ground stays)
        if !(track.is_some() && tint.is_none()) && self.bar_wash.set(tint) {
            self.pump_fades(cx);
        }
        let bar_layers = self.bar_wash.layers();
        let duration = track.as_ref().map(|t| t.duration_ms).unwrap_or(0);
        // While the seek line is dragged the clock shows where it'll land
        let scrub = match self.sliding {
            Some((Slider::Progress, f)) => Some(f),
            _ => None,
        };
        let position = match scrub {
            Some(f) => (f * duration as f32) as u64,
            None => now.position_ms() as u64,
        };
        let has_track = track.is_some();
        // Something is loaded, here or elsewhere, even before its details
        // are known: the transport acts on it and nothing offers a resume
        let loaded = now.loaded();
        // Under the song: Spotify Connect can't be reached (what shows may be
        // old), else where it plays
        let (offline, where_) = (now.offline, elsewhere.clone());
        let status = move || {
            if offline {
                Some(offline_line(12., short))
            } else {
                where_.clone().map(|(device, kind)| playing_on(&device, kind, 12., short))
            }
        };

        // The heart beside the song: a Spotify song only (not an episode or
        // a local file)
        let liked = track.as_ref().filter(|t| t.uri.starts_with("spotify:track:")).and_then(|t| self.liked_state(&t.uri));
        let left = div()
            .flex()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .items_center()
            .gap(px(14.))
            .when_some(track.clone(), |d, t| {
                let album_uri = t.album.uri.clone();
                d.child(
                    div()
                        .id("bar-art")
                        .relative()
                        .group("bar-art")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.navigate(Route::Album(album_uri.clone()), cx)))
                        .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, _, cx| this.now_menu(ev.position, cx)))
                        .child(artwork(image.clone(), color, BAR_ART))
                        .child(crate::views::now_playing::now_playing_expand(cx)),
                )
                .child(
                    div()
                        .id("bar-song")
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .gap(px(3.))
                        .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, _, cx| this.now_menu(ev.position, cx)))
                        // The title opens what it's playing from, with its row in view
                        .child(
                            div()
                                .id("bar-title")
                                .truncate()
                                .text_size(px(14.))
                                .text_color(c(INK))
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .on_click(cx.listener(|this, _, _, cx| this.reveal_playing(cx)))
                                .child(t.name.clone()),
                        )
                        // Each artist opens their own page
                        .child(div().truncate().text_size(px(12.5)).text_color(c(META)).child(Self::link_line(
                            "bar-artist",
                            Linked::artists("", &t.artists),
                            BODY,
                            cx,
                        )))
                        .children(status()),
                )
                .when_some(liked, |d, liked| {
                    d.child(
                        icon_button("bar-like", if liked { "icons/heart-fill.svg" } else { "icons/heart.svg" }, 28.)
                            .flex_none()
                            .ml(px(-6.))
                            .when(liked, |b| b.icon_color(c(ACCENT)))
                            .tooltip(tip(if liked { "Remove from Liked Songs  ⌘S" } else { "Save to Liked Songs  ⌘S" }))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_like_playing(cx))),
                    )
                })
            })
            // Loaded, its details on their way: where it plays still shows
            .when(!has_track && loaded, |d| d.children(status()));

        // Nothing loaded: offer the last song played instead of dead controls
        // (songs queued come first: they're what plays)
        let queued = !loaded && self.now.manual > 0;
        let resume = match () {
            _ if loaded => None,
            _ if queued => self.now.upcoming.first().cloned(),
            _ => self.resumes().cloned(),
        };
        let left = match resume.clone() {
            Some(t) => {
                let (image, color) = self.cover(&t.album.art, BAR_ART, cx);
                left.child(
                    div()
                        .id("bar-resume")
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .min_w_0()
                        .pr(px(12.))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(ROW)))
                        .on_click(cx.listener(move |this, _, _, cx| if queued { this.resume(cx) } else { this.resume_recent(cx) }))
                        .child(div().opacity(0.7).child(artwork(image, color, BAR_ART)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .gap(px(3.))
                                .child(div().truncate().text_size(px(14.)).text_color(c(STRONG)).child(if queued { format!("Play “{}”", t.name) } else { format!("Resume “{}”", t.name) }))
                                .child(div().truncate().text_size(px(12.5)).text_color(c(META)).child(format!(
                                    "{} · {}",
                                    t.artist_names(),
                                    if queued { "next in queue" } else { "last played" }
                                ))),
                        ),
                )
            }
            None => left,
        };
        let idle = !loaded;
        // Nothing playing and nothing to resume: the transport has nothing to act on
        // (an empty playlist has nothing to play either)
        let dead = idle && resume.is_none() && self.page_track_count() == 0;

        let center = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .w(px(bar_center(f32::from(self.viewport.width) / self.frame().bar_zoom)))
            .flex_none()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(
                        (if dead { inert_button("bar-shuffle", "icons/shuffle.svg", 32.) } else { toggle_button("bar-shuffle", "icons/shuffle.svg", 32., now.shuffle) })
                            .when(idle && !dead, |d| d.opacity(0.35))
                            .on_click(cx.listener(|this, _, _, _| {
                                if this.now.track.is_some() || !this.library.recent.is_empty() {
                                    this.send(Command::Shuffle(!this.now.shuffle))
                                }
                            })),
                    )
                    .child(
                        (if dead { inert_button("bar-prev", "icons/previous-fill.svg", 32.) } else { transport_button("bar-prev", "icons/previous-fill.svg", 32., false) })
                            .when(idle && !dead, |d| d.opacity(0.35))
                            .on_click(cx.listener(|this, _, _, _| this.send(Command::Previous))),
                    )
                    .child(
                        (if dead {
                            inert_play_button("bar-play", 36.)
                        } else {
                            play_button("bar-play", now.playing, 36.)
                        })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.play_pause(cx)
                            })),
                    )
                    .child(
                        (if dead { inert_button("bar-next", "icons/next-fill.svg", 32.) } else { transport_button("bar-next", "icons/next-fill.svg", 32., false) })
                            .when(idle && !dead, |d| d.opacity(0.35))
                            .on_click(cx.listener(|this, _, _, _| this.send(Command::Next))),
                    )
                    .child(
                        (if dead {
                            inert_button("bar-repeat", "icons/repeat.svg", 32.)
                        } else {
                            toggle_button(
                                "bar-repeat",
                                if now.repeat == Repeat::One { "icons/repeat-1.svg" } else { "icons/repeat.svg" },
                                32.,
                                now.repeat != Repeat::Off,
                            )
                        })
                        .when(idle && !dead, |d| d.opacity(0.35))
                        .on_click(cx.listener(|this, _, _, _| {
                                if this.now.track.is_some() || !this.library.recent.is_empty() {
                                    this.send(Command::Repeat(this.now.repeat.cycle()))
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(11.5))
                    .font_features(tabular())
                    .text_color(c(QUIET))
                    // Nothing loaded: no empty track, and out of the flow so
                    // the buttons sit on the bar's centre line
                    .when(!has_track, |d| d.invisible().absolute())
                    // Resting over the line, the clock reads where a click lands
                    .child({
                        let hover = self.seek_hover.filter(|_| scrub.is_none() && has_track);
                        let shown = hover.map(|f| (f * duration as f32) as u64).unwrap_or(position);
                        div()
                            .w(px(40.))
                            .flex()
                            .justify_end()
                            .when(hover.is_some(), |d| d.text_color(c(INK)))
                            .child(if has_track { fmt_duration(shown) } else { String::new() })
                    })
                    .child(
                        div()
                            .id("bar-progress")
                            .relative()
                            .flex_1()
                            .h(px(14.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .group("bar-progress")
                            // Empty while the clock reads 0:00: a fill thinner than the
                            // line's rounded ends draws as a stray sliver
                            .child(slider_line(
                                match scrub {
                                    Some(f) => f,
                                    None if now.position_ms() < 1000 => 0.,
                                    None => now.fraction(),
                                },
                                4.,
                                "bar-progress",
                                false,
                                scrub.is_some(),
                            ))
                            .children(self.seek_ghost(scrub, now.fraction()))
                            .child(bounds_probe(self.progress_bounds.clone()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, ev: &MouseDownEvent, _, cx| this.slide_to(Slider::Progress, ev.position.x, cx)),
                            )
                            // Resting over the line: where a click would land
                            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                                let b = this.progress_bounds.get();
                                if b.size.width <= px(0.) || this.now.track.is_none() {
                                    return;
                                }
                                let f = ((ev.position.x - b.origin.x) / b.size.width).clamp(0., 1.);
                                if this.seek_hover.is_none_or(|h| (h - f).abs() > 0.001) {
                                    this.seek_hover = Some(f);
                                    cx.notify();
                                }
                            }))
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                if !hovered && this.seek_hover.take().is_some() {
                                    cx.notify();
                                }
                            })),
                    )
                    .child(div().w(px(40.)).child(if has_track { fmt_duration(duration) } else { String::new() })),
            );

        let right = div()
            .flex()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(
                // No song, no lyrics
                (if !has_track && !self.lyrics_open {
                    inert_button("bar-lyrics", "icons/mic-vocal.svg", 32.)
                } else {
                    transport_button("bar-lyrics", "icons/mic-vocal.svg", 32., self.lyrics_open)
                })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_lyrics(cx))),
            )
            .child(
                // Songs queued while the panel is shut: "+3" rises off the
                // button and fades, so they visibly land somewhere
                div().relative().flex_none().child(
                transport_button("bar-queue", "icons/list-music.svg", 32., self.queue_open || self.queue_spring.is_some())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.queue_open = !this.queue_open;
                        if !this.queue_open {
                            this.area = Area::Page;
                        }
                        cx.notify();
                    }))
                    // Songs dragged here: the button lights, the panel springs
                    // open after a moment, and a drop on the button queues them
                    .drag_over::<DraggedTracks>(|s, _, _, _| s.bg(ca(ACCENT, 0.14)))
                    .drag_over::<DraggedCollection>(|s, _, _, _| s.bg(ca(ACCENT, 0.14)))
                    .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<DraggedCollection>, _, cx| {
                        this.spring_queue(ev.bounds.contains(&ev.event.position), cx)
                    }))
                    .on_drop(cx.listener(|this, d: &DraggedCollection, _, cx| this.drop_collection_on_queue(d.route.clone(), None, cx)))
                    .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<DraggedTracks>, _, cx| {
                        this.spring_queue(ev.bounds.contains(&ev.event.position), cx)
                    }))
                    .on_drop(cx.listener(|this, d: &DraggedTracks, _, cx| {
                        this.queue_spring = None;
                        this.place_tracks(d.0.to_vec(), Placement::Last, None, cx);
                    })),
                )
                .children(self.queued_bubble()),
            )
            // Spotify Connect's devices: where the account plays. Lit while
            // another device plays, as Spotify's own picker is.
            .when(self.spotify_connect && !now.devices.is_empty(), |d| {
                d.child(
                    transport_button("bar-devices", "icons/monitor-speaker.svg", 32., elsewhere.is_some())
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _, cx| this.devices_menu(ev.position, cx))),
                )
            })
            // The playing device's volume; shown, not moved, when that
            // device doesn't take it
            .child({
                let icon = if now.volume <= 0.001 {
                    "icons/volume-x.svg"
                } else if now.volume < 0.5 {
                    "icons/volume-1.svg"
                } else {
                    "icons/volume-2.svg"
                };
                if now.volume_fixed {
                    inert_button("bar-mute", icon, 32.).opacity(0.35).tooltip(tip(FIXED_VOLUME))
                } else {
                    transport_button("bar-mute", icon, 32., false).on_click(cx.listener(|this, _, _, _| this.toggle_mute()))
                }
            })
            .child(
                div()
                    .id("bar-volume")
                    .group("bar-volume")
                    .relative()
                    .w(px(96.))
                    .h(px(14.))
                    .flex()
                    .items_center()
                    .when(!now.volume_fixed, |d| d.cursor_pointer())
                    .when(now.volume_fixed, |d| d.opacity(0.35))
                    .when(now.volume_fixed, |d| d.tooltip(tip(FIXED_VOLUME)))
                    .child(match self.sliding {
                        Some((Slider::Volume, f)) => slider_line(f, 4., "bar-volume", true, true),
                        _ => quiet_seek_line(now.volume, 4., "bar-volume"),
                    })
                    .child(bounds_probe(self.volume_bounds.clone()))
                    .when(!now.volume_fixed, |d| {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, ev: &MouseDownEvent, _, cx| this.slide_to(Slider::Volume, ev.position.x, cx)),
                        )
                    }),
            );

        div()
            .id("now-playing")
            .flex_none()
            .h(px(BAR_HEIGHT))
            // 20: the cover lines up with the sidebar's art above it
            .px(px(20.))
            .flex()
            .items_center()
            .gap(px(24.))
            .relative()
            // Over lyrics the bar has no ground of its own: the page shows through
            .when(!self.lyrics_open, |d| {
                d.bg(c(BG))
                    .children(bar_layers.into_iter().map(|(t, o)| div().absolute().inset_0().opacity(o).bg(t.bar_fade())))
                    // The tint rises from the art corner: the bar's top edge is BG,
                    // where the page's bottom fade ends, so no line is drawn
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(24.))
                            .bg(linear_gradient(180., linear_color_stop(c(BG), 0.), linear_color_stop(ca(BG, 0.), 1.))),
                    )
            })
            .child(left)
            .child(center)
            .child(right)
            .into_any_element()
    }

    /// The queue, `width` zoomed points wide
    fn render_queue(&mut self, width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // What a row's words have, beside its duration (and cover)
        let room = width - 2. * 20. - QUEUE_TRAIL;
        let now = self.now.clone();
        let mut children: Vec<AnyElement> = Vec::new();
        children.push(
            div()
                .flex()
                .items_center()
                .h(px(TOP_ROW))
                .child(page_title("Queue").flex_1())
                .child(
                    transport_button("queue-close", "icons/x.svg", 28., false).on_click(cx.listener(|this, _, _, cx| {
                        this.queue_open = false;
                        this.area = Area::Page;
                        cx.notify();
                    })),
                )
                .into_any_element(),
        );
        match &now.track {
            // Songs queued with nothing playing wait for play; they show below
            None if now.manual > 0 => children.push(section_label("Nothing playing").into_any_element()),
            None => children.push(
                div()
                    .pt(px(24.))
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(c(LABEL))
                    .child("Nothing playing")
                    .into_any_element(),
            ),
            Some(t) => {
                children.push(section_label("Now playing").into_any_element());
                children.push(self.queue_row(None, t.clone(), None, room, window, cx));
                // Another device's queue: it's that device's, edited here
                if let Some(d) = self.playing_elsewhere() {
                    let (name, kind) = (d.name.clone(), d.kind);
                    children.push(div().pt(px(8.)).child(playing_on(&name, kind, 12.5, false)).into_any_element());
                }
            }
        }
        if now.manual > 0 {
            // "Clear" lives with what it clears, away from the panel's ×
            children.push(
                section_row()
                    .child(div().flex_1().child("Next in queue"))
                    .child(trailing_actions().child(text_action(
                        "queue-clear",
                        "Clear",
                        false,
                        Box::new(cx.listener(|this, _, _, cx| this.clear_queue(cx))),
                    )))
                    .into_any_element(),
            );
            for (i, t) in now.upcoming.iter().take(now.manual).enumerate() {
                children.push(self.queue_row(Some(i), t.clone(), None, room, window, cx));
            }
        }
        if now.track.is_some() {
            // The album's or playlist's own songs; autoplay comes after
            let context_end = now.upcoming.len().saturating_sub(now.autoplay);
            let rest: Vec<Track> = now.upcoming.iter().take(context_end).skip(now.manual).cloned().collect();
            if !rest.is_empty() {
                let from = self.context_name(now.context_uri.as_deref());
                children.push(section_row().child(div().min_w_0().truncate().child(format!("Next from {from}"))).into_any_element());
                // From one album, the label already names it: rows drop the
                // repeated cover and artist, and keep only featured artists
                let album = now.context_uri.as_deref().filter(|u| u.starts_with("spotify:album:"));
                let main = rest[0].artists.first().map(|a| a.uri.clone());
                let compact = album.is_some() && rest.iter().all(|t| Some(&t.album.uri) == rest.first().map(|r| &r.album.uri));
                for (k, t) in rest.into_iter().enumerate() {
                    let with = compact.then(|| {
                        let others: Vec<&ArtistRef> = t.artists.iter().filter(|a| Some(&a.uri) != main.as_ref()).collect();
                        if others.is_empty() { Linked::default() } else { Linked::artists("with ", others) }
                    });
                    children.push(self.queue_row(Some(now.manual + k), t, with, room, window, cx));
                }
            }
            // What Spotify plays when the album or playlist ends: it can be
            // played from here, not edited
            if now.autoplay > 0 {
                children.push(section_row().child(div().flex_1().child("Autoplay")).into_any_element());
                for (k, t) in now.upcoming.iter().skip(context_end).cloned().enumerate() {
                    children.push(self.queue_row(Some(context_end + k), t, None, room, window, cx));
                }
            }
        }
        let list = div()
            .id("queue-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pt(hearth::zoom::chrome(DRAG_BAND) + px(PAGE_TOP))
            .px(px(20.))
            .pb(px(24.))
            .flex()
            .flex_col()
            .children(children);
        div()
            .id("queue-panel")
            .flex_none()
            .w(px(width))
            .h_full()
            // A veil, so the cover's wash runs on under the panel instead of
            // stopping at a hard edge (the bottom, over plain BG, is PANEL)
            .bg(veil(PANEL))
            .flex()
            .flex_col()
            .on_click(cx.listener(|this, _, _, cx| {
                this.area = Area::Queue;
                cx.notify();
            }))
            // Songs, albums and playlists dragged from a page land at the end
            .drag_over::<DraggedTracks>(|s, _, _, _| s.bg(c(hearth::art::mix(PANEL, ACCENT, 0.06))))
            .on_drop(cx.listener(|this, d: &DraggedTracks, _, cx| this.drop_tracks_on_queue(d.0.to_vec(), None, cx)))
            .drag_over::<DraggedCollection>(|s, _, _, _| s.bg(c(hearth::art::mix(PANEL, ACCENT, 0.06))))
            .on_drop(cx.listener(|this, d: &DraggedCollection, _, cx| this.drop_collection_on_queue(d.route.clone(), None, cx)))
            // The list fades out at its foot instead of being cut
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(list)
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(24.))
                            .bg(linear_gradient(180., linear_color_stop(ca(PANEL, 0.), 0.), linear_color_stop(c(PANEL), 1.))),
                    ),
            )
            .into_any_element()
    }

    /// What the queue calls the context it's playing from
    /// Over the seek line: a faint ghost from the fill to the pointer (the
    /// clock on the left reads the pointer's time meanwhile)
    fn seek_ghost(&self, scrub: Option<f32>, played: f32) -> Option<AnyElement> {
        let f = self.seek_hover.filter(|_| scrub.is_none())?;
        let width = f32::from(self.progress_bounds.get().size.width);
        // Only ahead of the fill: behind it the line is already lit
        (width > 0. && f > played).then(|| {
            div()
                .absolute()
                .left(px(played * width))
                .w(px((f - played) * width))
                .top(px(5.))
                .h(px(4.))
                .rounded_full()
                .bg(ca(INK, 0.22))
                .into_any_element()
        })
    }

    /// "+N" over the queue button for a moment after songs are queued with
    /// the panel shut: it rises 14 pt and fades out
    fn queued_bubble(&self) -> Option<AnyElement> {
        if self.queue_open {
            return None;
        }
        let (at, uris) = self.flash.as_ref()?;
        let t = (at.elapsed().as_secs_f32() * 1000. / crate::interact::FLASH_MS as f32).clamp(0., 1.);
        if t >= 1. {
            return None;
        }
        // Ease out: quick off the button, slow at the top
        let rise = 1. - (1. - t) * (1. - t);
        let fade = if t < 0.5 { 1. } else { 1. - (t - 0.5) * 2. };
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(30. + 14. * rise))
                .flex()
                .justify_center()
                .opacity(fade)
                .child(
                    div()
                        .px(px(6.))
                        .h(px(18.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(c(ACCENT))
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_features(tabular())
                        .text_color(c(ON_ACCENT))
                        .child(format!("+{}", uris.len())),
                )
                .into_any_element(),
        )
    }

    /// An artist's name from what's at hand: the library, the page on
    /// screen, the playing song, the liked songs
    pub(crate) fn artist_name(&self, uri: &str) -> Option<String> {
        if let Some(a) = self.library.artists.iter().find(|a| a.uri == uri) {
            return Some(a.name.clone());
        }
        match &self.page {
            Page::Artist(a) if a.artist.uri == uri => return Some(a.artist.name.clone()),
            Page::ArtistLiked(a) if a.uri == uri => return Some(a.name.clone()),
            _ => {}
        }
        self.now.track.iter().chain(&self.library.liked).flat_map(|t| &t.artists).find(|a| a.uri == uri).map(|a| a.name.clone())
    }

    pub(crate) fn context_name(&self, uri: Option<&str>) -> String {
        let Some(uri) = uri else { return "your selection".into() };
        if uri == LIKED_SONGS {
            return "Liked Songs".into();
        }
        if let Some(artist) = crate::views::pages::liked_context_artist(uri) {
            return format!("Liked songs by {}", self.artist_name(&artist).unwrap_or_else(|| "this artist".into()));
        }
        // The library's own names first (mixes, albums and artists too), then the page on screen
        let lib = &self.library;
        if let Some(p) = lib.playlists.iter().chain(&lib.mixes).find(|p| p.uri == uri) {
            return p.name.clone();
        }
        if let Some(a) = lib.albums.iter().find(|a| a.uri == uri) {
            return a.name.clone();
        }
        if let Some(a) = lib.artists.iter().find(|a| a.uri == uri) {
            return a.name.clone();
        }
        match &self.page {
            Page::Album(a) if a.uri == uri => return a.name.clone(),
            Page::Playlist(p) if p.uri == uri => return p.name.clone(),
            Page::Artist(a) if a.artist.uri == uri => return a.artist.name.clone(),
            _ => {}
        }
        match uri_kind(uri) {
            UriKind::Album => "this album".into(),
            UriKind::Artist => "this artist".into(),
            UriKind::Playlist => "this playlist".into(),
            _ => "your selection".into(),
        }
    }

    /// A queue row; `index` is its place in `now.upcoming` (None: the song playing)
    /// One song in the queue. `compact` (the featured artists, maybe none)
    /// draws a one-line row without art, for songs from the album the
    /// section label names.
    /// `room`: what the row's words and cover have beside the duration
    #[allow(clippy::too_many_arguments)]
    fn queue_row(&mut self, index: Option<usize>, t: Track, compact: Option<Linked>, room: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let current = index.is_none();
        // Only the songs the owner queued light up, not the context's copy
        let flash = match index {
            Some(i) if i < self.now.manual => self.flash_level(&t.uri),
            _ => 0.,
        };
        let several = self.queue_sel.len() > 1;
        let in_sel = index.is_some_and(|i| self.queue_sel.contains(i));
        let selected = in_sel && (self.area == Area::Queue || several);
        let id: ElementId = match index {
            Some(i) => ("queue-row", i).into(),
            None => "queue-now".into(),
        };
        // The title comes first: a credit beside it goes before it's cut,
        // and it takes a second line before it's cut
        let words = if compact.is_some() { room } else { room - 40. - 12. };
        let title_w = hearth::theme::text_width(window, &t.name, FontWeight::NORMAL, QUEUE_TITLE);
        let with_w = compact.as_ref().filter(|w| !w.text.is_empty()).map(|w| hearth::theme::text_width(window, &w.text, FontWeight::NORMAL, 12.));
        let (credit, two_lines) = queue_words(words, title_w, with_w);
        let compact = compact.map(|w| if credit { w } else { Linked::default() });
        let row = div()
            .id(id)
            .mx(px(-8.))
            .px(px(8.))
            .h(px(match (compact.is_some(), two_lines) {
                (true, false) => 36.,
                (true, true) | (false, false) => 52.,
                (false, true) => 68.,
            }))
            // A fixed pitch: the list's column must not squeeze rows
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(8.))
            .group(ROW_GROUP)
            .when(selected && several, |d| d.bg(ca(ACCENT, 0.11)))
            .when(selected && !several, |d| d.bg(c(HOVER_STRONG)))
            .when(!selected && flash > 0., |d| d.bg(ca(ACCENT, 0.2 * flash)))
            .when(!selected, |d| d.hover(|s| s.bg(c(HOVER))))
            .when(self.area == Area::Queue && index.is_some() && index == self.queue_sel.cursor, |d| {
                d.relative().child(bounds_probe(self.key_anchor.clone()))
            });
        let title = div()
            .when(two_lines, |d| d.line_clamp(2).text_ellipsis())
            .when(!two_lines, |d| d.truncate())
            .text_size(px(QUEUE_TITLE))
            .text_color(c(if current { ACCENT } else { STRONG }))
            .child(t.name.clone());
        let row = match compact {
            Some(with) => row.child(
                div()
                    .flex()
                    .items_baseline()
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .child(title.when(credit, |d| d.flex_none()).when(!credit, |d| d.flex_1().min_w_0()))
                    .when(!with.text.is_empty(), |d| {
                        d.child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(c(META)).child(Self::link_line(
                            "queue-with",
                            with,
                            BODY,
                            cx,
                        )))
                    }),
            ),
            None => {
                let (image, color) = self.cover(&t.album.art, 40., cx);
                row.child(artwork(image, color, 40.)).child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(title)
                        .child(div().truncate().text_size(px(12.)).text_color(c(META)).child(Self::link_line(
                            "queue-artists",
                            Linked::artists("", &t.artists),
                            BODY,
                            cx,
                        ))),
                )
            }
        };
        let Some(i) = index else {
            return row
                .child(div().flex_none().text_size(px(12.5)).font_features(tabular()).text_color(c(QUIET)).child(fmt_duration(t.duration_ms)))
                .into_any_element();
        };
        let drag = DraggedQueueItem(i, t.clone());
        let editable = i < self.now.editable;
        row.cursor_pointer()
            // The × takes the duration's place on hover, so titles get the
            // whole width at rest (and line up with "Now playing")
            .child(
                div()
                    .relative()
                    .flex_none()
                    .min_w(px(28.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_features(tabular())
                            .text_color(c(QUIET))
                            .when(editable, |d| d.group_hover(ROW_GROUP, |s| s.invisible()))
                            .child(fmt_duration(t.duration_ms)),
                    )
                    // Repeat's wrap-around rows can't be removed: no ×
                    .when(editable, |d| d.child(
                        div()
                            .absolute()
                            .right(px(-6.))
                            .top(px(-14.))
                            .bottom(px(-14.))
                            .flex()
                            .items_center()
                            .invisible()
                            .group_hover(ROW_GROUP, |s| s.visible())
                            .child(
                                // Pulled out short of the row's padding (8),
                                // so the ground stays inside the row
                                glyph_button(("queue-remove", i), "icons/x.svg", QUEUE_ICON, QUEUE_GLYPH)
                                    .tooltip(tip("Remove  ⌫"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.queue_sel.single(i);
                                        this.remove_queue_selection(cx);
                                    })),
                            ),
                    )),
            )
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.area = Area::Queue;
                if ev.click_count() >= 2 {
                    this.play_upcoming(i, cx);
                } else {
                    // Repeat's wrap-around rows can be played, not picked
                    if i < this.now.editable {
                        let m = ev.modifiers();
                        this.queue_sel.click(i, m.shift, m.platform);
                    }
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.queue_menu(i, ev.position, cx)))
            .on_drag(drag, |d: &DraggedQueueItem, _, _, cx| cx.new(|_| DragPreview::text(d.1.name.clone())))
            .drag_over::<DraggedQueueItem>(|s, _, _, _| s.border_t_2().border_color(c(ACCENT)))
            .drag_over::<DraggedTracks>(|s, _, _, _| s.border_t_2().border_color(c(ACCENT)))
            .drag_over::<DraggedCollection>(|s, _, _, _| s.border_t_2().border_color(c(ACCENT)))
            .on_drop(cx.listener(move |this, d: &DraggedCollection, _, cx| {
                cx.stop_propagation();
                this.drop_collection_on_queue(d.route.clone(), Some(i), cx)
            }))
            .on_drop(cx.listener(move |this, d: &DraggedQueueItem, _, cx| {
                cx.stop_propagation();
                let to = if d.0 < i { i - 1 } else { i };
                this.move_queue_item(d.0, to, cx)
            }))
            .on_drop(cx.listener(move |this, d: &DraggedTracks, _, cx| {
                cx.stop_propagation();
                this.drop_tracks_on_queue(d.0.to_vec(), Some(i), cx)
            }))
            .into_any_element()
    }
}

impl MarkifyApp {
    /// Something dragged over the bar's queue button: it springs the panel
    /// open after a moment there, and forgets once the drag leaves
    fn spring_queue(&mut self, inside: bool, cx: &mut Context<Self>) {
        match (inside, self.queue_spring) {
            (true, None) => {
                let start = std::time::Instant::now();
                self.queue_spring = Some(start);
                cx.notify();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SPRING).await;
                    this.update(cx, |this, cx| {
                        if this.queue_spring == Some(start) && !this.queue_open {
                            this.queue_open = true;
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
            (false, Some(_)) => {
                self.queue_spring = None;
                cx.notify();
            }
            _ => {}
        }
    }
}

/// "Playing on Kitchen" under the bar's song: the device's glyph and name,
/// in the accent, as Spotify marks a song playing elsewhere. `short`: the
/// glyph and the name alone (a narrow bar would cut the name off).
pub fn playing_on(device: &str, kind: markify_core::connect::cluster::DeviceKind, size: f32, short: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(size * 0.42))
        .min_w_0()
        .text_size(px(size))
        .text_color(c(ACCENT))
        .child(svg().path(crate::elsewhere::device_icon(kind)).flex_none().size(px(size)).text_color(c(ACCENT)))
        .child(div().truncate().child(if short { device.to_string() } else { format!("Playing on {device}") }))
}

/// "You're offline" under the bar's song, as the app's other offline
/// lines: Spotify Connect can't be reached, so what shows may be old.
/// `short`: the glyph alone.
pub fn offline_line(size: f32, short: bool) -> Div {
    let problem = crate::session::Problem::Offline;
    div()
        .flex()
        .items_center()
        .gap(px(size * 0.42))
        .min_w_0()
        .text_size(px(size))
        .text_color(c(META))
        .child(svg().path(super::states::problem_icon(&problem)).flex_none().size(px(size)).text_color(c(META)))
        .when(!short, |d| d.child(div().truncate().child(problem.short())))
}

/// Liked Songs in the sidebar, with its cover (the same mosaic as everywhere)
fn liked_row(active: bool, playing: bool, cover: AnyElement) -> Stateful<Div> {
    div()
        .id("sidebar-liked")
        .flex_none()
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(36.))
        .px(px(6.))
        .rounded(px(7.))
        .cursor_pointer()
        .text_size(px(13.5))
        .when(active, |d| d.bg(veil(HOVER)))
        .hover(|s| s.bg(veil(HOVER)))
        .child(cover)
        .child(div().flex_1().min_w_0().truncate().text_color(c(if active || playing { INK } else { MUTED })).child("Liked Songs"))
        // Playing from Liked Songs: the speaker, as on the other playlists
        .when(playing, |d| d.child(svg().path("icons/volume-2.svg").size(px(13.)).flex_none().text_color(c(ACCENT))))
}

/// The Liked Songs placeholder: a blue tile with a heart, for while there
/// aren't four liked covers yet (empty, or still loading)
pub fn liked_art(size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(art_radius(size)))
        .bg(c(hearth::art::mix(BG, ACCENT, 0.32)))
        .flex()
        .items_center()
        .justify_center()
        .child(svg().path("icons/heart.svg").size(px((size * 0.42).max(11.))).text_color(c(ACCENT_LIGHT)))
}

impl MarkifyApp {
    /// Liked Songs' cover: the four latest liked songs' covers as a 2×2
    /// mosaic, so it changes as the owner's taste does, at every size (the
    /// sidebar, lists, ⌘K, cards, the header). The heart tile stands in until
    /// there are four covers; the heart disc rides on it from 120 pt up.
    /// Returns the mosaic's color too (for the page's wash).
    pub fn liked_cover(&mut self, size: f32, cx: &mut Context<Self>) -> (AnyElement, Option<u32>) {
        // A few albums past the fourth, so a cover that failed to load gives
        // its place to the next album's rather than leaving a hole
        let mut arts: Vec<Art> = Vec::new();
        for t in &self.library.liked {
            if !t.album.art.is_none() && !arts.contains(&t.album.art) {
                arts.push(t.album.art.clone());
                if arts.len() == LIKED_CANDIDATES {
                    break;
                }
            }
        }
        if arts.len() < 4 {
            return (liked_art(size).into_any_element(), None);
        }
        let half = size / 2.;
        let mut color = None;
        let mut tiles: Vec<AnyElement> = Vec::new();
        // overflow_hidden clips to a rectangle, not the rounded corners, so
        // each quadrant rounds its own outer corner
        let r = px(art_radius(size));
        for art in &arts {
            let i = tiles.len();
            let (image, c0) = self.cover(art, half, cx);
            if matches!(image, hearth::art::Cover::Missing) {
                continue;
            }
            color = color.or(c0);
            let ground = c(c0.map(|f| hearth::art::mix(BG, f, 0.5)).unwrap_or(HOVER_STRONG));
            tiles.push(match image {
                // the ground rounds its corner too, or its square corner
                // shows behind the image's rounded one
                hearth::art::Cover::Ready(image, fade) => quadrant_corner(i, r, div().size_full().bg(ground))
                    .child(img(image).size_full().object_fit(ObjectFit::Cover).opacity(fade).map(|im| quadrant_corner(i, r, im)))
                    .into_any_element(),
                _ => quadrant_corner(i, r, div().size_full().bg(ground)).into_any_element(),
            });
            if tiles.len() == 4 {
                break;
            }
        }
        if tiles.len() < 4 {
            return (liked_art(size).into_any_element(), None);
        }
        let heart = (size >= 120.).then(|| {
            let d = (size * 0.16).clamp(26., 40.);
            div()
                .absolute()
                .left(px(size * 0.05))
                .bottom(px(size * 0.05))
                .size(px(d))
                .rounded_full()
                .bg(ca(0x000000, 0.55))
                .flex()
                .items_center()
                .justify_center()
                .child(svg().path("icons/heart-fill.svg").size(px(d * 0.5)).text_color(c(ACCENT)))
        });
        let cover = quadrants(size, tiles).children(heart);
        (cover.into_any_element(), color)
    }
}

/// How many of the latest liked albums Liked Songs' cover looks at for its
/// four tiles (the extra ones stand in for covers that failed to load)
const LIKED_CANDIDATES: usize = 8;

/// Rounds the one outer corner of quadrant `i` (0 top left, 1 top right, 2
/// bottom left, 3 bottom right)
fn quadrant_corner<E: Styled>(i: usize, r: Pixels, e: E) -> E {
    match i {
        0 => e.rounded_tl(r),
        1 => e.rounded_tr(r),
        2 => e.rounded_bl(r),
        _ => e.rounded_br(r),
    }
}

/// A `size`-pt square with up to four `tiles` as its quadrants, left to
/// right and top to bottom. Each tile is placed at a fixed corner at half
/// the square's size, as a fraction of it. Not a wrapping row of `size / 2`
/// tiles: GPUI rounds every length to device pixels before layout, so at a
/// zoom or size where half the square rounds up, two tiles come out wider
/// than the square, every tile wraps onto its own line, and the right
/// column is left empty (tile 1 lands under tile 0).
pub fn quadrants(size: f32, tiles: Vec<AnyElement>) -> Div {
    let r = px(art_radius(size));
    let quadrant = move |(i, tile): (usize, AnyElement)| {
        let (x, y) = ((i % 2) as f32 * 0.5, (i / 2) as f32 * 0.5);
        quadrant_corner(i, r, div().absolute().left(relative(x)).top(relative(y)).size(relative(0.5)).overflow_hidden().child(tile))
    };
    div().flex_none().relative().size(px(size)).rounded(r).overflow_hidden().children(tiles.into_iter().take(4).enumerate().map(quadrant))
}

/// An invisible element that records its own bounds after layout
pub fn bounds_probe(cell: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>) -> impl IntoElement {
    canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {}).absolute().inset_0()
}

#[cfg(test)]
mod frame_tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn at_100_percent_the_frame_is_as_drawn() {
        for (w, h) in [(900., 600.), (1440., 900.), (900., 1400.), (2560., 1600.)] {
            let f = frame_layout(w, h, 1.0, true);
            assert_eq!((f.sidebar, f.queue, f.bar, f.page_x), (SIDEBAR, QUEUE_PANEL, BAR_HEIGHT, PAGE_X), "{w}×{h}");
            assert!(!f.queue_over, "{w}×{h}: the queue beside the page");
            assert_eq!(f.content, w - SIDEBAR - QUEUE_PANEL - 2. * PAGE_X);
        }
    }

    #[::core::prelude::v1::test]
    fn zoomed_in_the_frame_keeps_to_its_share() {
        for (w, h) in [(900., 600.), (1440., 900.), (900., 1400.), (2560., 1600.)] {
            let mut last = frame_layout(w, h, 1.0, false);
            for zoom in hearth::zoom::STEPS.into_iter().filter(|z| *z > 1.0) {
                let at = format!("{w}×{h} at {zoom}");
                let f = frame_layout(w, h, zoom, true);
                // Each piece grows with zoom until it reaches its share, never past
                assert!(f.sidebar <= (w * 0.2).max(SIDEBAR) + 0.01 && f.sidebar >= last.sidebar, "{at}: sidebar {}", f.sidebar);
                let share = if f.queue_over { 0.85 } else { 0.35 };
                assert!(f.queue <= (w * share).max(QUEUE_PANEL) + 0.01, "{at}: queue {}", f.queue);
                assert!(f.bar <= (h * 0.12).max(BAR_HEIGHT) + 0.01 && f.bar >= last.bar, "{at}: bar {}", f.bar);
                assert!(f.bar_zoom * hearth::zoom::MIN_WINDOW.0 <= w.max(hearth::zoom::MIN_WINDOW.0), "{at}: the bar's row is wider than the window");
                // The queue lies over the page only where the page beside it
                // (the queue at its side panel's share) would be too narrow
                let side = QUEUE_PANEL * hearth::zoom::cap(zoom, QUEUE_PANEL, w * 0.35);
                let beside = (w - f.sidebar - side - 2. * f.page_x) / zoom;
                assert_eq!(f.queue_over, beside < PAGE_MIN, "{at}");
                let page = w - f.sidebar - 2. * f.page_x - if f.queue_over { 0. } else { f.queue };
                assert!((page / zoom - f.content).abs() < 0.01 && page > 0., "{at}: page {page}");
                if f.queue_over {
                    // A drawer grows with the zoom until it has its share,
                    // and what's in it at every step after that
                    assert!(f.queue >= last.queue.min(w * 0.85 - 0.01) || !last.queue_over, "{at}: drawer {} after {}", f.queue, last.queue);
                    assert_eq!(f.queue_zoom, zoom, "{at}: the drawer's contents");
                }
                last = f;
            }
        }
        // At 300% on a laptop's window the text is three times the size, but
        // the sidebar and the bar aren't
        let f = frame_layout(1440., 900., 3.0, false);
        assert_eq!((f.sidebar, f.bar), (288., 108.));
        assert!(f.content > 300.);
    }

    #[::core::prelude::v1::test]
    fn a_queue_rows_title_comes_before_its_credit() {
        // Room for both: both, on one line
        assert_eq!(queue_words(256., 120., Some(90.)), (true, false));
        // Short of room: the credit goes, the title stays whole
        assert_eq!(queue_words(150., 120., Some(90.)), (false, false));
        // A title wider than the row: no credit, two lines
        assert_eq!(queue_words(120., 200., Some(40.)), (false, true));
        assert_eq!(queue_words(120., 200., None), (false, true));
    }

    #[::core::prelude::v1::test]
    fn the_bars_seek_line_gives_way_before_the_song() {
        // A laptop's window: as it always was
        assert_eq!(bar_center(1440.), BAR_CENTER);
        // The narrowest: the song and the buttons keep their room
        let center = bar_center(900.);
        assert!((BAR_CENTER_MIN..BAR_CENTER).contains(&center));
        assert!((900. - 2. * 20. - 2. * 24. - center) / 2. >= BAR_SIDE_MIN - 0.01);
    }
}

/// Real GPUI layout (its test window is 2×, like a Retina Mac). Needs the
/// test platform, which `--features screenshots` brings:
/// `cargo test -p markify --features screenshots layout`.
#[cfg(all(test, feature = "screenshots"))]
mod layout {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    type Probe = Rc<Cell<Bounds<Pixels>>>;

    /// `n` elements that record where layout put them, made by `make`
    fn probed(n: usize, make: impl Fn() -> Div) -> (Vec<Probe>, Vec<AnyElement>) {
        let probes: Vec<Probe> = (0..n).map(|_| Rc::new(Cell::new(Bounds::default()))).collect();
        let els = probes.iter().map(|p| make().relative().child(bounds_probe(p.clone())).into_any_element()).collect();
        (probes, els)
    }

    fn lay_out(el: AnyElement) {
        let mut cx = gpui::TestAppContext::single();
        let win = cx.add_empty_window();
        win.draw(point(gpui_kit::px(0.), gpui_kit::px(0.)), size(gpui_kit::px(3000.), gpui_kit::px(3000.)), |_, _| el);
    }

    fn at(p: &Probe) -> (f32, f32) {
        let o = p.get().origin;
        (f32::from(o.x), f32::from(o.y))
    }

    /// 28.6 pt is the sidebar's 26-pt icon at 110% zoom: the square is
    /// 57.2 device pixels, which rounds to 57, and half of it, 28.6, rounds
    /// to 29, so two tiles don't fit across. Any size whose half is n.5 to
    /// n.75 device pixels does the same (a Home card at 110% whose art is
    /// 176 or 177 pt: 193.6 or 194.7 pt).
    #[::core::prelude::v1::test]
    fn a_mosaic_keeps_its_quadrants_when_half_its_size_rounds_up() {
        for size in [24., 28., 28.6, 30.8, 52.8, 165., 193.6, 194.7, 232.1] {
            let (probes, tiles) = probed(4, || div().size_full());
            lay_out(quadrants(size, tiles).into_any_element());
            let [a, b, c, d] = [0, 1, 2, 3].map(|i| at(&probes[i]));
            assert!(b.0 > a.0 && b.1 == a.1, "{size}: the second cover is right of the first: {a:?} {b:?}");
            assert!(c.0 == a.0 && c.1 > a.1, "{size}: the third is under the first: {a:?} {c:?}");
            assert!(d.0 == b.0 && d.1 == c.1, "{size}: the fourth is bottom right: {d:?}");
        }
        // What it was: a wrapping row of four half-size tiles, which wraps
        // every tile onto a line of its own at this size
        let half = 28.6 / 2.;
        let (probes, tiles) = probed(4, || div().flex_none().size(px(half)));
        lay_out(div().flex_none().size(px(28.6)).flex().flex_wrap().children(tiles).into_any_element());
        let (a, b) = (at(&probes[0]), at(&probes[1]));
        assert!(b.0 == a.0 && b.1 > a.1, "GPUI no longer wraps here ({a:?} {b:?}): the test's premise changed");
    }

    /// Where the element after `n` rows `h` tall (zoomed) lands in a list
    /// with `gap` between its children: the rows built, or one spacer
    fn after_rows(h: f32, n: usize, gap: f32, zoom: f32, spacer: bool) -> f32 {
        let (probes, marker) = probed(1, || div().flex_none().h(gpui_kit::px(10.)));
        let rows: Vec<AnyElement> = if spacer {
            let tall = rows_height(h, n, zoom, 2.) + rows_height(gap, n - 1, zoom, 2.);
            vec![div().flex_none().h(gpui_kit::px(tall)).into_any_element()]
        } else {
            (0..n).map(|_| div().flex_none().h(gpui_kit::px(h * zoom)).into_any_element()).collect()
        };
        lay_out(div().flex().flex_col().gap(gpui_kit::px(gap * zoom)).children(rows).children(marker).into_any_element());
        at(&probes[0]).1
    }

    /// A run of rows that weren't built is one spacer; what follows it is
    /// where it would be after the rows, at every zoom (each row's height
    /// is rounded to device pixels on its own)
    #[::core::prelude::v1::test]
    fn a_spacer_is_as_tall_as_the_rows_it_stands_for() {
        let mut drifted = false;
        for zoom in hearth::zoom::STEPS {
            // A page's rows, and the sidebar's (36 pt, 2 pt apart)
            for (h, gap) in [(56., 0.), (64., 0.), (36., 2.)] {
                let built = after_rows(h, 60, gap, zoom, false);
                assert_eq!(after_rows(h, 60, gap, zoom, true), built, "{h} pt rows at {zoom}");
                // What it was: the run's height, rounded once
                let (probes, marker) = probed(1, || div().flex_none().h(gpui_kit::px(10.)));
                let once = div().flex_none().h(gpui_kit::px((h * 60. + gap * 59.) * zoom));
                lay_out(div().flex().flex_col().gap(gpui_kit::px(gap * zoom)).child(once).children(marker).into_any_element());
                drifted |= at(&probes[0]).1 != built;
            }
        }
        assert!(drifted, "a spacer rounded once no longer drifts: the test's premise changed");
    }

    /// A one-row shelf of `width / columns` cards stays one row
    #[::core::prelude::v1::test]
    fn a_row_of_cards_does_not_wrap_when_their_widths_round_up() {
        let (width, columns) = (1001.3_f32, 5);
        let card = width / columns as f32;
        let (probes, cards) = probed(columns, || div().w(px(card)).h(px(10.)));
        lay_out(div().w(px(width)).child(crate::views::pages::grid_rows(cards, columns, 0.)).into_any_element());
        let ys: Vec<f32> = probes.iter().map(|p| at(p).1).collect();
        assert!(ys.iter().all(|y| *y == ys[0]), "one row: {ys:?}");
        // What it was: the last card wrapped to a second row
        let (probes, cards) = probed(columns, || div().w(px(card)).h(px(10.)));
        lay_out(div().w(px(width)).child(div().flex().flex_wrap().children(cards)).into_any_element());
        assert!(at(&probes[4]).1 > at(&probes[0]).1, "GPUI no longer wraps here: the test's premise changed");
    }
}
