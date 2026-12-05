//! The window: sidebar, the current page, the queue panel when open, and the
//! now-playing bar across the bottom. A transparent band along the top drags
//! the window (there's no title bar), as in Flint.

use crate::app::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::art::{artwork, Tint};
use hearth::music::*;
use hearth::px;
use hearth::theme::*;
use hearth::widgets::*;
use markify_core::player::Command;
use markify_core::queue::Repeat;
use markify_core::*;

/// Side padding of every page
pub const PAGE_X: f32 = 40.;

impl Render for MarkifyApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.viewport = window.viewport_size();
        if self.dev_open.is_some() {
            self.dev_open_pending(window, cx);
        }
        #[cfg(feature = "screenshots")]
        self.dev_schedule_shot(window, cx);

        let main = if self.lyrics_open {
            div().flex_1().min_h_0().child(self.render_lyrics(window, cx)).into_any_element()
        } else {
            let sidebar = self.render_sidebar(cx);
            let page = self.render_page(window, cx);
            let queue = self.queue_open.then(|| self.render_queue(cx));
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(sidebar)
                .child(div().relative().flex_1().min_w_0().h_full().child(page))
                .children(queue)
                .into_any_element()
        };
        let bar = self.render_bar(cx);

        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_toggle_play))
            .on_action(cx.listener(Self::on_next))
            .on_action(cx.listener(Self::on_previous))
            .on_action(cx.listener(Self::on_seek_forward))
            .on_action(cx.listener(Self::on_seek_backward))
            .on_action(cx.listener(Self::on_focus_search))
            .on_action(cx.listener(Self::on_go_home))
            .on_action(cx.listener(Self::on_go_library))
            .on_action(cx.listener(Self::on_back))
            .on_action(cx.listener(Self::on_toggle_queue))
            .on_action(cx.listener(Self::on_toggle_lyrics))
            .on_action(cx.listener(Self::on_row_down))
            .on_action(cx.listener(Self::on_row_up))
            .on_action(cx.listener(Self::on_play_row))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_reset))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(c(BG))
            .font_family(FONT)
            .text_size(px(14.))
            .text_color(c(STRONG))
            .child(main)
            .child(bar)
            // No title bar: this band along the top drags the window
            .child(
                div()
                    .id("drag-band")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(DRAG_BAND))
                    .on_mouse_down(MouseButton::Left, |ev, window, _| {
                        if ev.click_count >= 2 {
                            window.titlebar_double_click();
                        } else {
                            window.start_window_move();
                        }
                    }),
            )
    }
}

impl MarkifyApp {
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
        self.rows_start = header.len();
        let pad = |el: AnyElement| div().px(px(PAGE_X)).child(el).into_any_element();
        let mut children: Vec<AnyElement> = Vec::new();
        for (i, el) in header.into_iter().enumerate() {
            if i == 0 {
                children.push(
                    div()
                        .px(px(PAGE_X))
                        .pt(px(DRAG_BAND + PAGE_TOP))
                        .when_some(tint, |d, t| d.bg(t.header_fade()))
                        .child(el)
                        .into_any_element(),
                );
            } else {
                children.push(pad(el));
            }
        }
        children.extend(rows.into_iter().map(pad));
        children.extend(footer.into_iter().map(pad));
        children.push(div().h(px(48.)).into_any_element());
        div()
            .id(id)
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .children(children)
            .into_any_element()
    }

    /// The width a page's content gets
    pub fn content_width(&self) -> f32 {
        let zoom = hearth::zoom::zoom();
        let mut w = f32::from(self.viewport.width) / zoom - SIDEBAR - 2. * PAGE_X;
        if self.queue_open {
            w -= QUEUE_PANEL;
        }
        w.max(300.)
    }

    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let route = self.route.clone();
        let playing_ctx = self.now.context_uri.clone();
        let nav = |id: &'static str, icon: &'static str, label: &'static str, active: bool| nav_item(id, icon, label, active);
        let is_lib = matches!(route, Route::Library(_));
        let mut playlists: Vec<AnyElement> = Vec::new();
        {
            let active = route == Route::Playlist(LIKED_SONGS.into());
            playlists.push(
                liked_row(active)
                    .on_click(cx.listener(|this, _, _, cx| this.navigate(Route::Playlist(LIKED_SONGS.into()), cx)))
                    .into_any_element(),
            );
        }
        let list: Vec<(String, String, Art)> =
            self.library.playlists.iter().map(|p| (p.uri.clone(), p.name.clone(), p.art.clone())).collect();
        for (i, (uri, name, art)) in list.into_iter().enumerate() {
            let (image, color) = self.cover(&art, 26., cx);
            let active = route == Route::Playlist(uri.clone());
            let playing = playing_ctx.as_deref() == Some(uri.as_str());
            playlists.push(
                sidebar_playlist(("sidebar-playlist", i), image, color, name, active, playing)
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(Route::Playlist(uri.clone()), cx)))
                    .into_any_element(),
            );
        }

        div()
            .flex_none()
            .w(px(SIDEBAR))
            .h_full()
            .flex()
            .flex_col()
            .pt(px(DRAG_BAND + PAGE_TOP))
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
            .child(div().px(px(10.)).child(section_label("Playlists")))
            .child(
                div()
                    .id("sidebar-playlists")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pb(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(playlists),
            )
            .into_any_element()
    }

    fn render_bar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let now = self.now.clone();
        let track = now.track.clone();
        let (image, color) = match &track {
            Some(t) => self.cover(&t.album.art, BAR_ART, cx),
            None => (None, None),
        };
        let tint = color.map(hearth::art::art_tint);
        let duration = track.as_ref().map(|t| t.duration_ms).unwrap_or(0);
        let position = now.position_ms() as u64;
        let has_track = track.is_some();

        let left = div()
            .flex()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .items_center()
            .gap(px(14.))
            .when_some(track.clone(), |d, t| {
                let album_uri = t.album.uri.clone();
                let artist_uri = t.artists.first().map(|a| a.uri.clone());
                d.child(
                    div()
                        .id("bar-art")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.navigate(Route::Album(album_uri.clone()), cx)))
                        .child(artwork(image.clone(), color, BAR_ART)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .gap(px(3.))
                        .child(div().truncate().text_size(px(14.)).text_color(c(INK)).child(t.name.clone()))
                        .child(
                            div()
                                .id("bar-artist")
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(c(META))
                                .cursor_pointer()
                                .hover(|s| s.text_color(c(BODY)))
                                .when_some(artist_uri, |d, uri| {
                                    d.on_click(cx.listener(move |this, _, _, cx| this.navigate(Route::Artist(uri.clone()), cx)))
                                })
                                .child(t.artist_names()),
                        ),
                )
            });

        let progress_bounds = self.progress_bounds.clone();
        let center = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .w(px(520.))
            .flex_shrink(1.)
            .min_w(px(280.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(
                        transport_button("bar-shuffle", "icons/shuffle.svg", 32., now.shuffle)
                            .on_click(cx.listener(|this, _, _, _| this.send(Command::Shuffle(!this.now.shuffle)))),
                    )
                    .child(
                        transport_button("bar-prev", "icons/previous-fill.svg", 32., false)
                            .on_click(cx.listener(|this, _, _, _| this.send(Command::Previous))),
                    )
                    .child(play_button("bar-play", now.playing, 36.).on_click(cx.listener(|this, _, _, cx| {
                        if this.now.track.is_none() {
                            this.play_row(this.selected.unwrap_or(0), cx);
                        } else {
                            this.send(Command::Toggle)
                        }
                    })))
                    .child(
                        transport_button("bar-next", "icons/next-fill.svg", 32., false)
                            .on_click(cx.listener(|this, _, _, _| this.send(Command::Next))),
                    )
                    .child(
                        transport_button(
                            "bar-repeat",
                            if now.repeat == Repeat::One { "icons/repeat-1.svg" } else { "icons/repeat.svg" },
                            32.,
                            now.repeat != Repeat::Off,
                        )
                        .on_click(cx.listener(|this, _, _, _| this.send(Command::Repeat(this.now.repeat.cycle())))),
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
                    .child(div().w(px(40.)).flex().justify_end().child(if has_track { fmt_duration(position) } else { String::new() }))
                    .child(
                        div()
                            .id("bar-progress")
                            .relative()
                            .flex_1()
                            .h(px(14.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .child(progress_line(now.fraction(), 4.))
                            .child(bounds_probe(progress_bounds.clone()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, _| {
                                    let b = progress_bounds.get();
                                    let Some(t) = &this.now.track else { return };
                                    if b.size.width > px(0.) {
                                        let f = ((ev.position.x - b.origin.x) / b.size.width).clamp(0., 1.);
                                        this.send(Command::Seek((f * t.duration_ms as f32) as u32));
                                    }
                                }),
                            ),
                    )
                    .child(div().w(px(40.)).child(if has_track { fmt_duration(duration) } else { String::new() })),
            );

        let volume_bounds = self.volume_bounds.clone();
        let right = div()
            .flex()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(
                transport_button("bar-lyrics", "icons/mic-vocal.svg", 32., self.lyrics_open).on_click(cx.listener(|this, _, _, cx| {
                    this.lyrics_open = !this.lyrics_open;
                    cx.notify();
                })),
            )
            .child(
                transport_button("bar-queue", "icons/list-music.svg", 32., self.queue_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.queue_open = !this.queue_open;
                        cx.notify();
                    })),
            )
            .child(
                transport_button(
                    "bar-mute",
                    if now.volume <= 0.001 {
                        "icons/volume-x.svg"
                    } else if now.volume < 0.5 {
                        "icons/volume-1.svg"
                    } else {
                        "icons/volume-2.svg"
                    },
                    32.,
                    false,
                )
                .on_click(cx.listener(|this, _, _, _| {
                    let v = if this.now.volume > 0. { 0. } else { 0.7 };
                    this.send(Command::Volume(v));
                })),
            )
            .child(
                div()
                    .id("bar-volume")
                    .relative()
                    .w(px(96.))
                    .h(px(14.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(progress_line(now.volume, 4.))
                    .child(bounds_probe(volume_bounds.clone()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, _| {
                            let b = volume_bounds.get();
                            if b.size.width > px(0.) {
                                let f = ((ev.position.x - b.origin.x) / b.size.width).clamp(0., 1.);
                                this.send(Command::Volume(f));
                            }
                        }),
                    ),
            );

        div()
            .id("now-playing")
            .flex_none()
            .h(px(BAR_HEIGHT))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(24.))
            .bg(c(BG))
            .when_some(tint, |d, t| d.bg(t.bar_fade()))
            .child(left)
            .child(center)
            .child(right)
            .into_any_element()
    }

    fn render_queue(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let now = self.now.clone();
        let mut children: Vec<AnyElement> = Vec::new();
        children.push(
            div()
                .flex()
                .items_center()
                .h(px(TOP_ROW))
                .child(div().flex_1().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK)).child("Queue"))
                .child(
                    transport_button("queue-close", "icons/x.svg", 28., false).on_click(cx.listener(|this, _, _, cx| {
                        this.queue_open = false;
                        cx.notify();
                    })),
                )
                .into_any_element(),
        );
        match &now.track {
            None => children.push(
                div()
                    .pt(px(24.))
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(c(LABEL))
                    .child("Nothing playing. Double-click a song, or press space on a page with songs.")
                    .into_any_element(),
            ),
            Some(t) => {
                children.push(section_label("Now playing").into_any_element());
                children.push(self.queue_row("queue-now", t.clone(), true, cx));
                if now.manual > 0 {
                    children.push(section_label("Next in queue").into_any_element());
                    for (i, t) in now.upcoming.iter().take(now.manual).enumerate() {
                        children.push(self.queue_row(("queue-manual", i), t.clone(), false, cx));
                    }
                }
                let rest: Vec<Track> = now.upcoming.iter().skip(now.manual).cloned().collect();
                if !rest.is_empty() {
                    let from = self.context_name(now.context_uri.as_deref());
                    children.push(section_label(format!("Next from {from}")).into_any_element());
                    for (i, t) in rest.into_iter().take(30).enumerate() {
                        children.push(self.queue_row(("queue-next", i), t, false, cx));
                    }
                }
            }
        }
        div()
            .id("queue-panel")
            .flex_none()
            .w(px(QUEUE_PANEL))
            .h_full()
            .bg(c(PANEL))
            .overflow_y_scroll()
            .pt(px(DRAG_BAND + PAGE_TOP))
            .px(px(20.))
            .pb(px(24.))
            .flex()
            .flex_col()
            .children(children)
            .into_any_element()
    }

    /// What the queue calls the context it's playing from
    fn context_name(&self, uri: Option<&str>) -> String {
        let Some(uri) = uri else { return "your selection".into() };
        if let Some(p) = self.library.playlists.iter().find(|p| p.uri == uri) {
            return p.name.clone();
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

    fn queue_row(&mut self, id: impl Into<ElementId>, t: Track, current: bool, cx: &mut Context<Self>) -> AnyElement {
        let (image, color) = self.cover(&t.album.art, 40., cx);
        div()
            .id(id)
            .mx(px(-8.))
            .px(px(8.))
            .h(px(52.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(8.))
            .hover(|s| s.bg(c(HOVER)))
            .child(artwork(image, color, 40.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(div().truncate().text_size(px(13.5)).text_color(c(if current { ACCENT } else { STRONG })).child(t.name.clone()))
                    .child(div().truncate().text_size(px(12.)).text_color(c(META)).child(t.artist_names())),
            )
            .child(div().flex_none().text_size(px(12.5)).font_features(tabular()).text_color(c(QUIET)).child(fmt_duration(t.duration_ms)))
            .into_any_element()
    }
}

/// Liked Songs in the sidebar: the accent tile and a heart
fn liked_row(active: bool) -> Stateful<Div> {
    div()
        .id("sidebar-liked")
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(36.))
        .px(px(6.))
        .rounded(px(7.))
        .cursor_pointer()
        .text_size(px(13.5))
        .when(active, |d| d.bg(c(HOVER)))
        .hover(|s| s.bg(c(HOVER)))
        .child(liked_art(26.))
        .child(div().flex_1().min_w_0().truncate().text_color(c(if active { INK } else { MUTED })).child("Liked Songs"))
}

/// The Liked Songs cover: a blue tile with a heart, at any size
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

/// An invisible element that records its own bounds after layout
pub fn bounds_probe(cell: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>) -> impl IntoElement {
    canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {}).absolute().inset_0()
}
