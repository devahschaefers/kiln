//! "Recent" on an empty search page: what was picked from its results,
//! newest first, as one list of uniform rows (art, name, kind). Songs play
//! on double-click or ↩; albums, artists and playlists open on a click.
//! A × on hover (or on the keyboard's row) takes one off; "Clear" all.

use crate::app::*;
use crate::interact::*;
use crate::recents::{Recent, RecentKind};
use crate::views::pages::CardTarget;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::art::{artist_picture, artwork};
use hearth::music::*;
use hearth::px;
use hearth::theme::*;
use hearth::widgets::*;
use std::rc::Rc;

impl MarkifyApp {
    /// The "Recent" heading and its rows for `scope`'s empty page (nothing
    /// at all when there are none)
    pub fn render_recents(&mut self, scope: SearchScope, cx: &mut Context<Self>) -> (Option<AnyElement>, Vec<AnyElement>) {
        let items: Vec<(Recent, CardTarget)> =
            self.recents.get(scope).shown().iter().filter_map(|r| Some((r.clone(), r.target()?))).collect();
        if items.is_empty() {
            return (None, Vec::new());
        }
        let title = section_row()
            .mt(px(32.))
            .mb(px(8.))
            .child(div().flex_1().child("Recent"))
            .child(trailing_actions().child(text_action(
                "recent-clear",
                "Clear",
                false,
                Box::new(cx.listener(move |this, _, _, cx| this.clear_recents(scope, cx))),
            )))
            .into_any_element();
        let rows = items.into_iter().enumerate().map(|(i, (r, target))| self.recent_row(scope, i, r, target, cx)).collect();
        (Some(title), rows)
    }

    fn recent_row(&mut self, scope: SearchScope, i: usize, r: Recent, target: CardTarget, cx: &mut Context<Self>) -> AnyElement {
        let (on, probe) = self.card_slot_for(target.clone());
        let k = self.cards.len() - 1;
        let song = r.kind == RecentKind::Song;
        let playing = song && self.now.is_current(&r.uri);
        let (image, color) = self.cover(&r.art, ROW_ART, cx);
        let art = if r.kind == RecentKind::Artist { artist_picture(image, color, ROW_ART) } else { artwork(image, color, ROW_ART) };
        // A song's art turns into ▶ on hover, as its track row's does
        let lead = div().flex_none().relative().child(art).when(song, |d| {
            let play = target.clone();
            d.child(
                div()
                    .id(("recent-play", i))
                    .absolute()
                    .inset_0()
                    .rounded(px(art_radius(ROW_ART)))
                    .bg(ca(0x000000, 0.5))
                    .flex()
                    .items_center()
                    .justify_center()
                    .invisible()
                    .group_hover(ROW_GROUP, |s| s.visible())
                    .child(svg().path("icons/play-fill.svg").size(px(15.)).text_color(c(INK)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_card(play.clone(), cx)
                    })),
            )
        });
        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .truncate()
                    .text_size(px(14.5))
                    .line_height(px(19.))
                    .text_color(c(if playing { ACCENT } else { STRONG }))
                    .child(r.name.clone()),
            )
            .child(div().truncate().text_size(px(13.)).line_height(px(17.)).text_color(c(META)).child(r.subtitle.clone()));
        let uri = r.uri.clone();
        let remove = row_icon_button(("recent-remove", i), "icons/x.svg")
            .mr(px(-ROW_ICON_INSET))
            .tooltip(tip("Remove"))
            .when(!on, |d| d.invisible().group_hover(ROW_GROUP, |s| s.visible()))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.remove_recent(scope, &uri, cx)
            }));
        let (click, menu) = (target.clone(), target);
        let anchor = on.then(|| crate::views::root::bounds_probe(self.key_anchor.clone()));
        div()
            .id(("recent", i))
            .relative()
            .group(ROW_GROUP)
            .mx(px(-12.))
            .px(px(12.))
            .h(px(TRACK_ROW))
            .flex()
            .items_center()
            .gap(px(14.))
            .rounded(px(8.))
            .cursor_pointer()
            .when(on, |d| d.bg(veil(HOVER_STRONG)))
            .when(!on, |d| d.hover(|s| s.bg(veil(ROW))))
            .children(probe)
            .children(anchor)
            .child(lead)
            .child(text)
            .child(remove)
            // A song: a click puts the keyboard on it, a double-click plays
            // it (as its track row does). The rest open on a click.
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.area = Area::Page;
                if song && ev.click_count() < 2 {
                    this.card_cursor = Some(k);
                    cx.notify();
                } else {
                    this.open_card(click.clone(), cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.area = Area::Page;
                    this.card_cursor = Some(k);
                    this.recent_menu(scope, menu.clone(), ev.position, cx)
                }),
            )
            .into_any_element()
    }

    /// Right-click on a recent: play or queue it, go to it, or take it off
    pub fn recent_menu(&mut self, scope: SearchScope, target: CardTarget, position: Point<Pixels>, cx: &mut Context<Self>) {
        let t = target.clone();
        let place = move |placement: Placement| -> MenuAction {
            let t = t.clone();
            Rc::new(move |this, _, cx| match placement {
                Placement::Now => this.open_card_or_play(t.clone(), cx),
                p => this.place_card(t.clone(), p, cx),
            })
        };
        let mut entries = vec![
            MenuEntry::Item("Play".into(), None, place(Placement::Now)),
            MenuEntry::Item("Play next".into(), Some("⌥↩"), place(Placement::Next)),
            MenuEntry::Item("Add to queue".into(), Some("⇧↩"), place(Placement::Last)),
            MenuEntry::Separator,
        ];
        let go = |label: &str, route: Route| -> MenuEntry {
            MenuEntry::Item(label.into(), None, Rc::new(move |this, _, cx| this.navigate(route.clone(), cx)))
        };
        match &target {
            CardTarget::Song(t) => {
                if !t.album.uri.is_empty() {
                    entries.push(go("Go to album", Route::Album(t.album.uri.clone())));
                }
                for a in t.artists.iter().take(3) {
                    let label = if t.artists.len() > 1 { format!("Go to {}", a.name) } else { "Go to artist".into() };
                    entries.push(go(&label, Route::Artist(a.uri.clone())));
                }
            }
            CardTarget::Page(route) => {
                let label = match route {
                    Route::Artist(_) => "Go to artist",
                    Route::Album(_) => "Go to album",
                    _ => "Open playlist",
                };
                let open = target.clone();
                entries.push(MenuEntry::Item(label.into(), None, Rc::new(move |this, _, cx| this.open_card(open.clone(), cx))));
            }
            CardTarget::ArtistLiked(_) => {}
        }
        if let Some(uri) = target.uri().map(str::to_string) {
            let label = if matches!(target, CardTarget::Song(_)) { "Copy song link" } else { "Copy link" };
            let link = uri.clone();
            entries.push(MenuEntry::Item(label.into(), None, Rc::new(move |this, _, cx| this.copy_link(&link, cx))));
            push_separator(&mut entries);
            entries.push(MenuEntry::Item("Remove from Recent".into(), Some("⌫"), Rc::new(move |this, _, cx| this.remove_recent(scope, &uri, cx))));
        }
        self.show_context_menu(position, entries, cx);
    }

    /// "Play" on a recent: a song plays; an album, artist or playlist
    /// plays from its first song (it doesn't open)
    fn open_card_or_play(&mut self, target: CardTarget, cx: &mut Context<Self>) {
        match target {
            CardTarget::Song(_) => self.open_card(target, cx),
            t => self.place_card(t, Placement::Now, cx),
        }
    }
}
