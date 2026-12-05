//! ⌘K: one field that reaches everything. Every playlist, saved album and
//! followed artist, the pages, and every player and queue command. ↩ runs
//! the highlighted entry; on a playlist, album or artist ⌥↩ plays it next
//! and ⇧↩ adds it to the queue.

use crate::app::*;
use crate::interact::*;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::art::artwork;
use hearth::px;
use hearth::theme::*;
use hearth::widgets::*;
use markify_core::player::Command;
use markify_core::queue::Repeat;
use markify_core::*;
use std::rc::Rc;

const LIMIT: usize = 9;

pub struct Palette {
    pub input: Entity<InputState>,
    pub query: String,
    pub selected: usize,
    /// How many entries the last render listed
    shown: usize,
    _sub: Subscription,
}

impl Palette {
    pub fn move_selection(&mut self, delta: i32) {
        if self.shown == 0 {
            return;
        }
        self.selected = (self.selected as i64 + delta as i64).rem_euclid(self.shown as i64) as usize;
    }
}

#[derive(Clone)]
pub struct PaletteItem {
    pub kind: &'static str,
    /// A glyph for commands and pages
    pub icon: &'static str,
    pub title: String,
    pub subtitle: Option<String>,
    pub hint: Option<&'static str>,
    pub art: Option<Art>,
    /// A collection: ⌥↩ / ⇧↩ queue it
    pub route: Option<Route>,
    pub run: MenuAction,
}

/// How well `query` matches `text`: every query character in order, with
/// bonuses for word starts and runs. `None` if it doesn't match.
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return Some(0);
    }
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let mut score = 0;
    let mut qi = 0;
    let mut last: Option<usize> = None;
    for (ti, ch) in t.iter().enumerate() {
        if qi < q.len() && *ch == q[qi] {
            let word_start = ti == 0 || !t[ti - 1].is_alphanumeric();
            score += if word_start { 10 } else { 1 };
            if last == Some(ti.wrapping_sub(1)) {
                score += 5;
            }
            last = Some(ti);
            qi += 1;
        }
    }
    if qi < q.len() {
        return None;
    }
    // Shorter texts with the same matches rank higher
    Some(score * 4 - t.len() as i32 / 4)
}

impl MarkifyApp {
    pub fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_overlays(window, cx);
            return;
        }
        self.context_menu = None;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Go to, play, queue…"));
        let sub = cx.subscribe_in(&input, window, |this: &mut MarkifyApp, state, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                if let Some(p) = this.palette.as_mut() {
                    p.query = state.read(cx).value().to_string();
                    p.selected = 0;
                }
                cx.notify();
            }
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        self.palette = Some(Palette { input, query: String::new(), selected: 0, shown: 0, _sub: sub });
        cx.notify();
    }

    /// Every entry, before filtering
    fn palette_entries(&self) -> Vec<PaletteItem> {
        let mut out = Vec::new();
        let cmd = |icon: &'static str, title: &str, hint: Option<&'static str>, run: MenuAction| PaletteItem {
            kind: "Command",
            icon,
            title: title.into(),
            subtitle: None,
            hint,
            art: None,
            route: None,
            run,
        };
        let playing = self.now.playing;
        out.push(cmd(if playing { "icons/pause-fill.svg" } else { "icons/play-fill.svg" }, if playing { "Pause" } else { "Play" }, Some("space"), Rc::new(|this, _, cx| {
            if this.now.track.is_none() {
                this.play_row(0, cx)
            } else {
                this.send(Command::Toggle)
            }
        })));
        out.push(cmd("icons/next-fill.svg", "Next song", Some("⌘→"), Rc::new(|this, _, _| this.send(Command::Next))));
        out.push(cmd("icons/previous-fill.svg", "Previous song", Some("⌘←"), Rc::new(|this, _, _| this.send(Command::Previous))));
        out.push(cmd(
            "icons/shuffle.svg",
            if self.now.shuffle { "Turn shuffle off" } else { "Turn shuffle on" },
            None,
            Rc::new(|this, _, _| this.send(Command::Shuffle(!this.now.shuffle))),
        ));
        let repeat = match self.now.repeat.cycle() {
            Repeat::Off => "Turn repeat off",
            Repeat::All => "Repeat all",
            Repeat::One => "Repeat this song",
        };
        out.push(cmd("icons/repeat.svg", repeat, None, Rc::new(|this, _, _| this.send(Command::Repeat(this.now.repeat.cycle())))));
        out.push(cmd("icons/list-music.svg", if self.queue_open { "Hide queue" } else { "Show queue" }, Some("q"), Rc::new(|this, _, cx| {
            this.queue_open = !this.queue_open;
            this.area = if this.queue_open { Area::Queue } else { Area::Page };
            cx.notify();
        })));
        out.push(cmd("icons/x.svg", "Clear queue", None, Rc::new(|this, _, cx| this.clear_queue(cx))));
        out.push(cmd("icons/undo-2.svg", "Undo queue change", Some("⌘Z"), Rc::new(|this, _, cx| this.undo(cx))));
        out.push(cmd("icons/mic-vocal.svg", if self.lyrics_open { "Hide lyrics" } else { "Show lyrics" }, Some("l"), Rc::new(|this, _, cx| {
            this.lyrics_open = !this.lyrics_open;
            cx.notify();
        })));
        if !self.sel.is_empty() || self.sel.cursor.is_some() {
            out.push(cmd("icons/list-start.svg", "Play selected songs next", Some("⌥↩"), Rc::new(|this, _, cx| this.place_selection(Placement::Next, cx))));
            out.push(cmd("icons/list-end.svg", "Add selected songs to queue", Some("⇧↩"), Rc::new(|this, _, cx| this.place_selection(Placement::Last, cx))));
        }
        out.push(cmd("icons/volume-x.svg", "Mute", None, Rc::new(|this, _, _| this.send(Command::Volume(0.)))));
        out.push(cmd("icons/plus.svg", "Zoom in", Some("⌘="), Rc::new(|_, _, cx| {
            hearth::zoom::step(1);
            cx.notify();
        })));
        out.push(cmd("icons/minus.svg", "Zoom out", Some("⌘−"), Rc::new(|_, _, cx| {
            hearth::zoom::step(-1);
            cx.notify();
        })));
        out.push(cmd("icons/search.svg", "Actual size", Some("⌘0"), Rc::new(|_, _, cx| {
            hearth::zoom::set_zoom(1.0);
            cx.notify();
        })));

        let page = |icon: &'static str, title: &str, route: Route, hint: Option<&'static str>| PaletteItem {
            kind: "Page",
            icon,
            title: title.into(),
            subtitle: None,
            hint,
            art: None,
            route: None,
            run: Rc::new(move |this, _, cx| this.navigate(route.clone(), cx)),
        };
        out.push(page("icons/house.svg", "Home", Route::Home, Some("⌘1")));
        out.push(page("icons/library.svg", "Library", Route::Library(LibraryTab::Playlists), Some("⌘L")));
        out.push(page("icons/disc-3.svg", "Saved albums", Route::Library(LibraryTab::Albums), None));
        out.push(page("icons/user.svg", "Followed artists", Route::Library(LibraryTab::Artists), None));
        out.push(PaletteItem {
            kind: "Page",
            icon: "icons/search.svg",
            title: "Search".into(),
            subtitle: None,
            hint: Some("⌘F"),
            art: None,
            route: None,
            run: Rc::new(|this, w, cx| this.focus_search(w, cx)),
        });

        let collection = |kind: &'static str, title: String, subtitle: Option<String>, art: Option<Art>, route: Route| {
            let r = route.clone();
            PaletteItem { kind, icon: "", title, subtitle, hint: None, art, route: Some(route), run: Rc::new(move |this, _, cx| this.navigate(r.clone(), cx)) }
        };
        out.push(collection("Playlist", "Liked Songs".into(), None, None, Route::Playlist(LIKED_SONGS.into())));
        for p in self.library.playlists.iter().chain(&self.library.mixes) {
            out.push(collection("Playlist", p.name.clone(), Some(p.owner.clone()), Some(p.art.clone()), Route::Playlist(p.uri.clone())));
        }
        for a in &self.library.albums {
            out.push(collection("Album", a.name.clone(), Some(a.artist_names()), Some(a.art.clone()), Route::Album(a.uri.clone())));
        }
        for a in &self.library.artists {
            out.push(collection("Artist", a.name.clone(), None, Some(a.art.clone()), Route::Artist(a.uri.clone())));
        }
        out
    }

    /// The entries the palette shows for its query, best first
    pub fn palette_results(&self, query: &str) -> Vec<PaletteItem> {
        let entries = self.palette_entries();
        if query.trim().is_empty() {
            // Nothing typed: the player commands, then the owner's playlists
            let mut out: Vec<PaletteItem> = entries.iter().filter(|e| e.kind == "Command").take(4).cloned().collect();
            out.extend(entries.into_iter().filter(|e| e.kind == "Playlist").take(LIMIT - 4));
            return out;
        }
        let mut scored: Vec<(i32, PaletteItem)> = entries
            .into_iter()
            .filter_map(|e| {
                let s = fuzzy_score(query, &e.title)?;
                // Places a little ahead of commands with the same score
                Some((s + if e.kind == "Command" { 0 } else { 2 }, e))
            })
            .collect();
        scored.sort_by_key(|e| std::cmp::Reverse(e.0));
        scored.into_iter().take(LIMIT).map(|(_, e)| e).collect()
    }

    pub fn run_palette(&mut self, placement: Placement, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.palette else { return };
        let results = self.palette_results(&p.query);
        let Some(item) = results.get(p.selected).cloned() else { return };
        self.close_overlays(window, cx);
        match (placement, &item.route) {
            (Placement::Now, _) | (_, None) => (item.run)(self, window, cx),
            (placement, Some(route)) => self.place_collection(route.clone(), placement, cx),
        }
    }

    pub fn render_palette(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette.as_ref()?;
        let input = p.input.clone();
        let selected = p.selected;
        let query = p.query.clone();
        let results = self.palette_results(&query);
        if let Some(p) = self.palette.as_mut() {
            p.shown = results.len();
            if p.selected >= results.len() {
                p.selected = 0;
            }
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, item) in results.into_iter().enumerate() {
            let active = i == selected;
            let lead = match (&item.art, item.kind) {
                (Some(art), kind) => {
                    let (image, color) = self.cover(art, 28., cx);
                    if kind == "Artist" {
                        hearth::art::artist_picture(image, color, 28.).into_any_element()
                    } else {
                        artwork(image, color, 28.).into_any_element()
                    }
                }
                (None, "Playlist") => crate::views::root::liked_art(28.).into_any_element(),
                (None, _) => div()
                    .flex_none()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        svg().path(item.icon).size(px(15.)).text_color(c(if active { BODY } else { QUIET })),
                    )
                    .into_any_element(),
            };
            let run = item.run.clone();
            let route = item.route.clone();
            rows.push(
                div()
                    .id(("palette-item", i))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(44.))
                    .px(px(14.))
                    .mx(px(6.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(c(HOVER_STRONG)))
                    .hover(|s| s.bg(c(HOVER)))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, w, cx| {
                        let m = ev.modifiers();
                        this.close_overlays(w, cx);
                        match (&route, m.alt, m.shift) {
                            (Some(r), true, _) => this.place_collection(r.clone(), Placement::Next, cx),
                            (Some(r), _, true) => this.place_collection(r.clone(), Placement::Last, cx),
                            _ => run(this, w, cx),
                        }
                    }))
                    .child(lead)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_baseline()
                            .gap(px(8.))
                            .child(div().flex_none().max_w(relative(0.7)).truncate().text_size(px(14.)).text_color(c(if active { INK } else { BODY })).child(item.title))
                            .when_some(item.subtitle, |d, s| d.child(div().min_w_0().truncate().text_size(px(12.5)).text_color(c(META)).child(s))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(c(LABEL))
                            .child(match (active, item.route.is_some(), item.hint) {
                                (true, true, _) => "↩ open  ⌥↩ next  ⇧↩ queue".to_string(),
                                (_, _, Some(h)) => h.to_string(),
                                (_, _, None) if item.kind == "Command" => String::new(),
                                _ => item.kind.to_string(),
                            }),
                    )
                    .into_any_element(),
            );
        }
        let empty = rows.is_empty();
        let panel = div()
            .w(px(600.))
            .rounded(px(12.))
            .border_1()
            .border_color(c(EDGE))
            .bg(c(POPOVER))
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., 0.55),
                offset: point(px(0.), px(24.)),
                blur_radius: px(64.),
                spread_radius: px(0.),
                inset: false,
            }])
            .occlude()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(54.))
                    .px(px(20.))
                    .child(svg().path("icons/search.svg").size(px(16.)).flex_none().text_color(c(QUIET)))
                    .child(div().flex_1().text_size(px(16.)).text_color(c(INK)).child(gpui_kit::base::Input::new(&input)))
                    .child(key_hint("esc")),
            )
            .child(div().h(px(1.)).bg(c(LINE)))
            .child(
                div()
                    .py(px(6.))
                    .flex()
                    .flex_col()
                    .children(rows)
                    .when(empty, |d| d.child(div().px(px(20.)).py(px(14.)).text_size(px(13.5)).text_color(c(LABEL)).child("Nothing matches."))),
            );
        Some(
            div()
                .id("palette-backdrop")
                .absolute()
                .inset_0()
                .bg(hsla(0., 0., 0., 0.35))
                .flex()
                .justify_center()
                .pt(px(110.))
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close_overlays(w, cx)))
                .child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(panel))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::fuzzy_score;

    #[::core::prelude::v1::test]
    fn fuzzy() {
        assert!(fuzzy_score("dfoc", "Deep Focus").is_some());
        assert!(fuzzy_score("xyz", "Deep Focus").is_none());
        // Word starts beat the middle of words
        assert!(fuzzy_score("df", "Deep Focus") > fuzzy_score("df", "Undefined"));
        // A run beats scattered letters
        assert!(fuzzy_score("focus", "Deep Focus") > fuzzy_score("focus", "Fox Ocean Cups"));
        assert_eq!(fuzzy_score("", "anything"), Some(0));
    }
}
