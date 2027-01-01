//! ⌘K: one field that reaches everything. Every playlist, saved album and
//! followed artist, the pages, and every player and queue command. ↩ runs
//! the highlighted entry; on a playlist, album, artist or liked song ⌥↩
//! plays it next and ⇧↩ adds it to the queue. Every query ends with
//! "Search Spotify for …", on to the catalog.

use crate::app::*;
use crate::interact::*;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::art::artwork;
use hearth::px;
use hearth::theme::*;
use hearth::widgets::*;
use kiln_ui::{ModalPanel, Scrim};
use markify_core::local_files::LOCAL_FILES;
use markify_core::player::Command;
use markify_core::queue::Repeat;
use markify_core::*;
use std::rc::Rc;

const LIMIT: usize = 10;
const PER_GROUP: usize = 3;
/// Songs the mirror's search hands the palette per query
const PALETTE_SONGS: usize = 12;
/// The order of the groups, and their labels
const GROUPS: &[(&str, &str)] =
    &[("Playlist", "Playlists"), ("Album", "Albums"), ("Artist", "Artists"), ("Song", "Your songs"), ("Page", "Go to"), ("Command", "Commands")];

/// A match a person would recognize: at most two pieces, or every piece
/// starting a word ("lnd" in Late Night Drive), not letters strewn through
/// the middle of words ("late" in Old Favourites)
fn tidy(text: &str, matched: &[std::ops::Range<usize>]) -> bool {
    let word_start = |b: usize| b == 0 || text[..b].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
    matched.len() <= 2 && matched.first().is_none_or(|r| word_start(r.start)) || matched.iter().all(|r| word_start(r.start))
}

/// A result, under its group's label, with the letters that matched
pub struct PaletteRow {
    pub group: &'static str,
    pub item: PaletteItem,
    pub matched: Vec<std::ops::Range<usize>>,
}

pub struct Palette {
    pub input: Entity<InputState>,
    caret: Entity<hearth::caret::Caret>,
    pub query: String,
    pub selected: usize,
    /// How many entries the last render listed
    shown: usize,
    /// Songs anywhere in the library that match `query` (the mirror's
    /// search), beyond the liked songs in memory
    songs: Vec<Track>,
    _search: Option<Task<()>>,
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

/// How long typing in ⌘K pauses before the library is asked
const PALETTE_SETTLE_MS: u64 = 120;

/// A library song's place among ⌘K's results: by its title when the
/// title matches tidily, else below every title match (it was found by
/// its artist or album)
fn song_score(query: &str, title: &str) -> (i32, Vec<std::ops::Range<usize>>) {
    match fuzzy_match(query, title) {
        Some((s, m)) if tidy(title, &m) => (s, m),
        _ => (NOT_BY_TITLE, Vec::new()),
    }
}
const NOT_BY_TITLE: i32 = -10_000;

/// What a palette row is, for finding it again in a list that changed
fn palette_key(item: &PaletteItem) -> String {
    match (&item.track, &item.route) {
        (Some(t), _) => t.uri.clone(),
        (None, Some(r)) => format!("{r:?}"),
        (None, None) => format!("{}:{}", item.kind, item.title),
    }
}

/// The context entry that stands for `placement` (looked up by its tag,
/// never by its position: the queue's list leads with "Play now")
fn placed<T>(entries: Vec<(Option<Placement>, T)>, placement: Placement) -> Option<T> {
    entries.into_iter().find(|(p, _)| *p == Some(placement)).map(|(_, e)| e)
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
    /// A song: ⌥↩ / ⇧↩ queue it
    pub track: Option<Track>,
    pub run: MenuAction,
}

/// How well `query` matches `text`: every query character in order, with
/// bonuses for word starts and runs. `None` if it doesn't match.
#[cfg(test)]
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    fuzzy_match(query, text).map(|(s, _)| s)
}

/// `fuzzy_score`, with the byte ranges of `text` that matched (for highlighting)
pub fn fuzzy_match(query: &str, text: &str) -> Option<(i32, Vec<std::ops::Range<usize>>)> {
    let q: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
    if q.is_empty() {
        return Some((0, Vec::new()));
    }
    let t: Vec<(usize, char)> = text.char_indices().collect();
    let lower = |ch: char| ch.to_lowercase().next().unwrap_or(ch);
    // Prefer a match that starts at a word start: try each word start first,
    // then fall back to the first possible match
    let starts: Vec<usize> = (0..t.len()).filter(|&i| i == 0 || !t[i - 1].1.is_alphanumeric()).chain([0]).collect();
    let mut best: Option<(i32, Vec<std::ops::Range<usize>>)> = None;
    for from in starts {
        let mut score = 0;
        let mut qi = 0;
        let mut last: Option<usize> = None;
        let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
        for (ti, &(byte, ch)) in t.iter().enumerate().skip(from) {
            if qi < q.len() && lower(ch) == q[qi] {
                let word_start = ti == 0 || !t[ti - 1].1.is_alphanumeric();
                score += if word_start { 10 } else { 1 };
                let end = byte + ch.len_utf8();
                if last == Some(ti.wrapping_sub(1)) {
                    score += 5;
                    if let Some(r) = ranges.last_mut() {
                        r.end = end;
                    }
                } else {
                    ranges.push(byte..end);
                }
                last = Some(ti);
                qi += 1;
            }
        }
        if qi < q.len() {
            continue;
        }
        // Shorter texts with the same matches rank higher
        let score = score * 4 - t.len() as i32 / 4;
        if best.as_ref().is_none_or(|b| score > b.0) {
            best = Some((score, ranges));
        }
    }
    best
}

impl MarkifyApp {
    /// The palette's text changed: list again from the top, and ask the
    /// mirror for the library's songs that match (replacing the last ask)
    pub fn palette_query(&mut self, query: String, cx: &mut Context<Self>) {
        let mirror = self.mirror.as_ref().map(|m| m.source.clone());
        let Some(p) = self.palette.as_mut() else { return };
        p.query = query.clone();
        p.selected = 0;
        // The last query's songs don't belong under this one
        p.songs.clear();
        // Nothing typed asks nothing; typing asks once it pauses (a newer
        // keystroke drops this task before it reaches the mirror)
        p._search = mirror.filter(|_| !query.trim().is_empty()).map(|m| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(PALETTE_SETTLE_MS)).await;
                let songs = cx.background_executor().spawn(async move { m.search_songs(&query, PALETTE_SONGS).unwrap_or_default() }).await;
                this.update(cx, |this, cx| {
                    let Some(query) = this.palette.as_ref().map(|p| p.query.clone()) else { return };
                    // Keep the highlight on the row it was on as the songs land
                    let keys = |this: &MarkifyApp| this.palette_results(&query).iter().map(|r| palette_key(&r.item)).collect::<Vec<_>>();
                    let before = keys(this);
                    let at = this.palette.as_ref().and_then(|p| before.get(p.selected).cloned());
                    if let Some(p) = this.palette.as_mut() {
                        p.songs = songs;
                    }
                    let after = keys(this);
                    if let Some(p) = this.palette.as_mut() {
                        p.selected = crate::selection::position_of(after.iter().map(String::as_str), at.as_deref()).unwrap_or(0);
                    }
                    cx.notify();
                })
                .ok();
            })
        });
        cx.notify();
    }

    pub fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_overlays(window, cx);
            return;
        }
        self.context_menu = None;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Go to, play, queue…"));
        let sub = cx.subscribe_in(&input, window, |this: &mut MarkifyApp, state, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let query = state.read(cx).value().to_string();
                this.palette_query(query, cx);
            }
        });
        let caret = hearth::caret::Caret::new(&input, cx);
        input.update(cx, |s, cx| s.focus(window, cx));
        self.palette = Some(Palette { input, caret, query: String::new(), selected: 0, shown: 0, songs: Vec::new(), _search: None, _sub: sub });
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
            track: None,
            run,
        };
        let playing = self.now.playing;
        out.push(cmd(if playing { "icons/pause-fill.svg" } else { "icons/play-fill.svg" }, if playing { "Pause" } else { "Play" }, Some("space"), Rc::new(|this, _, cx| {
            // Like space
            this.play_pause(cx)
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
        if self.now.manual > 0 {
            out.push(cmd("icons/x.svg", "Clear queue", None, Rc::new(|this, _, cx| this.clear_queue(cx))));
        }
        if self.now.track.is_some() {
            out.push(cmd("icons/disc-3.svg", "Go to the playing song", Some("⌘J"), Rc::new(|this, _, cx| this.reveal_playing(cx))));
        }
        // ⌘S's entry: the playing song into Liked Songs, or out
        if let Some(liked) = self.now.track.as_ref().filter(|t| t.uri.starts_with("spotify:track:")).and_then(|t| self.liked_state(&t.uri)) {
            let title = if liked { "Remove playing song from Liked Songs" } else { "Save playing song to Liked Songs" };
            out.push(cmd(if liked { "icons/heart-fill.svg" } else { "icons/heart.svg" }, title, Some("⌘S"), Rc::new(|this, _, cx| this.toggle_like_playing(cx))));
        }
        if self.now.can_undo {
            out.push(cmd("icons/undo-2.svg", "Undo queue change", Some("⌘Z"), Rc::new(|this, _, cx| this.undo(cx))));
        }
        // No song, no lyrics to show (as the bar's button)
        if self.now.track.is_some() || self.lyrics_open {
            out.push(cmd("icons/mic-vocal.svg", if self.lyrics_open { "Hide lyrics" } else { "Show lyrics" }, Some("l"), Rc::new(|this, _, cx| {
                this.toggle_lyrics(cx);
            })));
        }
        if !self.lyrics_open && (!self.sel.is_empty() || self.sel.cursor.is_some()) {
            out.push(cmd("icons/list-start.svg", "Play selected songs next", Some("⌥↩"), Rc::new(|this, _, cx| this.place_selection(Placement::Next, cx))));
            out.push(cmd("icons/list-end.svg", "Add selected songs to queue", Some("⇧↩"), Rc::new(|this, _, cx| this.place_selection(Placement::Last, cx))));
        }
        if self.signed_out().is_none() {
            out.push(cmd("icons/plus.svg", "New playlist", Some("⌘N"), Rc::new(|this, w, cx| this.new_playlist_dialog(Vec::new(), w, cx))));
        }
        if self.local_songs.is_some() {
            out.push(cmd("icons/folder.svg", "Choose Local Files folder…", None, Rc::new(|this, _, cx| this.choose_local_folder(cx))));
            out.push(cmd("icons/refresh-cw.svg", "Rescan Local Files", None, Rc::new(|this, _, cx| this.rescan_local_files(cx))));
        }
        // The page's playlist, when the owner made it
        if let Some(p) = self.page_playlist().filter(|p| p.owned) {
            for entry in self.manage_entries(&p.uri) {
                if let MenuEntry::Item(verb, hint, run) = entry {
                    let icon = if verb.starts_with("Delete") { "icons/x.svg" } else { "icons/ellipsis.svg" };
                    out.push(cmd(icon, &format!("{verb}: {}", p.name), hint, run));
                }
            }
        }
        if !self.now.volume_fixed {
            let muted = self.now.volume <= 0.001;
            out.push(cmd(
                if muted { "icons/volume-2.svg" } else { "icons/volume-x.svg" },
                if muted { "Unmute" } else { "Mute" },
                None,
                Rc::new(|this, _, _| this.toggle_mute()),
            ));
            out.push(cmd("icons/volume-2.svg", "Volume up", Some("⌘↑"), Rc::new(|this, _, _| this.nudge_volume(0.1))));
            out.push(cmd("icons/volume-1.svg", "Volume down", Some("⌘↓"), Rc::new(|this, _, _| this.nudge_volume(-0.1))));
        }
        if matches!(self.playback, crate::session::Playback::NeedsSetup { .. }) {
            out.push(cmd("icons/info.svg", "Set up playback", None, Rc::new(|this, _, cx| this.navigate(Route::Setup, cx))));
        }
        if self.can_sign_out() {
            out.push(cmd("icons/log-out.svg", "Sign out", None, Rc::new(|this, w, cx| this.ask_sign_out(w, cx))));
        }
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
            track: None,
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
            track: None,
            run: Rc::new(|this, w, cx| this.focus_search(w, cx)),
        });
        out.push(PaletteItem {
            kind: "Page",
            icon: "icons/settings-2.svg",
            title: "Settings".into(),
            subtitle: None,
            hint: Some("⌘,"),
            art: None,
            route: None,
            track: None,
            run: Rc::new(|this, w, cx| this.open_settings(w, cx)),
        });

        let collection = |kind: &'static str, title: String, subtitle: Option<String>, art: Option<Art>, route: Route| {
            let r = route.clone();
            PaletteItem { kind, icon: "", title, subtitle, hint: None, art, route: Some(route), track: None, run: Rc::new(move |this, _, cx| this.navigate(r.clone(), cx)) }
        };
        out.push(collection("Playlist", "Liked Songs".into(), None, None, Route::Playlist(LIKED_SONGS.into())));
        for p in self.library.playlists.iter().chain(&self.library.mixes) {
            let mine = self.is_mine(p);
            let owner = (!mine).then(|| p.owner.clone());
            out.push(collection("Playlist", p.name.clone(), owner, Some(p.art.clone()), Route::Playlist(p.uri.clone())));
        }
        for a in &self.library.albums {
            let artists = Some(a.artist_names()).filter(|s| !s.is_empty());
            out.push(collection("Album", a.name.clone(), artists, Some(a.art.clone()), Route::Album(a.uri.clone())));
        }
        for a in &self.library.artists {
            out.push(collection("Artist", a.name.clone(), None, Some(a.art.clone()), Route::Artist(a.uri.clone())));
        }
        let song = |t: &Track, run: MenuAction| PaletteItem {
            kind: "Song",
            icon: "",
            title: t.name.clone(),
            subtitle: Some(t.artist_names()),
            hint: None,
            art: Some(t.album.art.clone()),
            route: None,
            track: Some(t.clone()),
            run,
        };
        // Liked songs: local, so instant. ↩ plays Liked Songs from that song
        for (i, t) in self.library.liked.iter().enumerate() {
            out.push(song(t, Rc::new(move |this, _, cx| {
                let liked = this.library.liked.clone();
                this.play_tracks(Some(LIKED_SONGS.into()), liked, i, cx);
            })));
        }
        // And the owner's files, in Local Files
        if let Some(songs) = &self.local_songs {
            let files = songs.contents().tracks;
            for (i, t) in files.iter().enumerate() {
                let files = files.clone();
                out.push(song(t, Rc::new(move |this, _, cx| this.play_tracks(Some(LOCAL_FILES.into()), files.to_vec(), i, cx))));
            }
        }
        out
    }

    /// The last row of every query: on to Spotify's catalog
    fn palette_search_row(&self, query: &str) -> PaletteItem {
        let q = query.trim().to_string();
        PaletteItem {
            kind: "Search",
            icon: "icons/search.svg",
            title: format!("Search Spotify for “{q}”"),
            subtitle: None,
            hint: None,
            art: None,
            route: None,
            track: None,
            run: Rc::new(move |this, window, cx| {
                this.focus_search(window, cx);
                let input = this.search.input.clone();
                let q = q.clone();
                input.update(cx, |s, cx| s.set_value(q.clone(), window, cx));
                this.run_search(q, cx);
            }),
        }
    }

    /// The selection, or the page on screen, to the front or back of the
    /// queue; each entry tagged with the placement ⌥↩ (Next) or ⇧↩ (Last)
    /// stands for on it, if any
    fn palette_context(&self) -> (&'static str, Vec<(Option<Placement>, PaletteItem)>) {
        let item = |icon: &'static str, title: String, hint: &'static str, run: MenuAction| PaletteItem {
            kind: "Command",
            icon,
            title,
            subtitle: None,
            hint: Some(hint),
            art: None,
            route: None,
            track: None,
            run,
        };
        // Rows picked in the queue (it has the keyboard): the queue's own verbs
        // (Not under lyrics: the queue isn't on screen)
        let picked: Vec<&Track> = self.queue_sel.indices().into_iter().filter(|&i| i < self.now.editable).filter_map(|i| self.now.upcoming.get(i)).collect();
        if self.queue_open && self.area == Area::Queue && !self.lyrics_open && !picked.is_empty() {
            let what = match picked.as_slice() {
                [one] => format!("“{}”", one.name),
                many => format!("{} songs", many.len()),
            };
            let mut items = Vec::new();
            // The picked row itself (the cursor can sit on a row ⌘-click took out)
            if let ([i], [_]) = (self.queue_sel.indices().as_slice(), picked.as_slice()) {
                let i = *i;
                items.push((None, item("icons/play-fill.svg", format!("Play now: {what}"), "↩", Rc::new(move |this, _, cx| this.play_upcoming(i, cx)))));
            }
            // As ⌥↩ / ⇧↩ in the queue: one edit, the rows stay picked, a toast with Undo
            items.push((Some(Placement::Next), item("icons/list-start.svg", format!("Move to the top: {what}"), "⌥↩", Rc::new(|this, _, cx| this.move_queue_rows(true, cx)))));
            items.push((Some(Placement::Last), item("icons/list-end.svg", format!("Move to the end: {what}"), "⇧↩", Rc::new(|this, _, cx| this.move_queue_rows(false, cx)))));
            items.push((None, item("icons/x.svg", format!("Remove from queue: {what}"), "⌫", Rc::new(|this, _, cx| this.remove_queue_selection(cx)))));
            return ("In the queue", items);
        }
        // Under lyrics the page is hidden: no verbs for its selection or its
        // songs (and none for the page while the queue has the keys)
        if self.lyrics_open || self.queue_open && self.area == Area::Queue {
            return ("", Vec::new());
        }
        let selected = self.selected_tracks();
        if !self.sel.is_empty() && !selected.is_empty() {
            let what = match selected.as_slice() {
                [one] => format!("“{}”", one.name),
                many => format!("{} selected songs", many.len()),
            };
            return ("Selection", vec![
                (Some(Placement::Next), item("icons/list-start.svg", format!("Play next: {what}"), "⌥↩", Rc::new(|this, _, cx| this.place_selection(Placement::Next, cx)))),
                (Some(Placement::Last), item("icons/list-end.svg", format!("Add to queue: {what}"), "⇧↩", Rc::new(|this, _, cx| this.place_selection(Placement::Last, cx)))),
            ]);
        }
        let (label, title) = match &self.page {
            Page::Album(a) => ("This album", a.name.clone()),
            Page::Playlist(p) => ("This playlist", p.name.clone()),
            // Not an artist's page: what "all" of it would queue isn't clear
            // (its header has no queue buttons either)
            Page::ArtistLiked(a) => ("These songs", format!("Liked songs by {}", a.name)),
            _ => return ("", Vec::new()),
        };
        (label, vec![
            (Some(Placement::Next), item("icons/list-start.svg", format!("Play next: {title}"), "⌥↩", Rc::new(|this, _, cx| this.place_page(Placement::Next, cx)))),
            (Some(Placement::Last), item("icons/list-end.svg", format!("Add to queue: {title}"), "⇧↩", Rc::new(|this, _, cx| this.place_page(Placement::Last, cx)))),
        ])
    }

    /// Pages opened lately (not the one on screen)
    fn palette_recent(&self) -> Vec<PaletteItem> {
        self.visited
            .iter()
            .filter(|v| v.0 != self.route)
            .take(3)
            .map(|(route, title, kind, art)| {
                let r = route.clone();
                PaletteItem {
                    kind,
                    icon: "",
                    title: title.clone(),
                    subtitle: Some(kind.to_string()),
                    hint: None,
                    art: Some(art.clone()),
                    route: Some(route.clone()),
                    track: None,
                    run: Rc::new(move |this, _, cx| this.navigate(r.clone(), cx)),
                }
            })
            .collect()
    }

    /// The entries the palette shows for its query: the best match first
    /// ("Top result"), then the rest grouped by kind
    pub fn palette_results(&self, query: &str) -> Vec<PaletteRow> {
        let entries = self.palette_entries();
        let row = |group: &'static str, item: PaletteItem, matched: Vec<std::ops::Range<usize>>| PaletteRow { group, item, matched };
        if query.trim().is_empty() {
            // Nothing typed: what's in front of you first (the selection, or
            // the page), then where you've just been, then the player
            let (here, context) = self.palette_context();
            let mut out: Vec<PaletteRow> = context.into_iter().map(|(_, e)| row(here, e, vec![])).collect();
            let recent = self.palette_recent();
            if recent.is_empty() {
                let here = Some(self.route.clone());
                out.extend(entries.iter().filter(|e| e.kind == "Playlist" && e.route != here).take(4).cloned().map(|e| row("Playlists", e, vec![])));
            } else {
                out.extend(recent.into_iter().map(|e| row("Recent", e, vec![])));
            }
            out.extend(entries.into_iter().filter(|e| e.kind == "Command").take(3).map(|e| row("Commands", e, vec![])));
            return out;
        }
        let mut scored: Vec<(i32, PaletteItem, Vec<std::ops::Range<usize>>)> = entries
            .into_iter()
            .filter_map(|e| {
                let (s, m) = fuzzy_match(query, &e.title)?;
                if !tidy(&e.title, &m) {
                    return None;
                }
                // The owner's things a little ahead of commands with the same score
                Some((s + if e.kind == "Command" { 0 } else { 2 }, e, m))
            })
            .collect();
        // The library's other songs that match (by title, artist or album, typos
        // forgiven): after the liked ones the palette already lists
        if let Some(p) = &self.palette {
            for t in &p.songs {
                if scored.iter().any(|(_, e, _)| e.track.as_ref().is_some_and(|x| x.uri == t.uri)) {
                    continue;
                }
                // A title that matches ranks as one; a song found by its
                // artist or album (no tidy title match) goes below those
                let (s, m) = song_score(query, &t.name);
                let one = t.clone();
                scored.push((
                    s + 1,
                    PaletteItem {
                        kind: "Song",
                        icon: "",
                        title: t.name.clone(),
                        subtitle: Some(t.artist_names()),
                        hint: None,
                        art: Some(t.album.art.clone()),
                        route: None,
                        track: Some(t.clone()),
                        run: Rc::new(move |this, _, cx| this.play_tracks(None, vec![one.clone()], 0, cx)),
                    },
                    m,
                ));
            }
        }
        scored.sort_by_key(|e| std::cmp::Reverse(e.0));
        let mut out = Vec::new();
        let mut rest = scored.into_iter();
        if let Some((_, item, m)) = rest.next() {
            out.push(row("Top result", item, m));
        }
        let rest: Vec<_> = rest.collect();
        // Without a synced mirror only the liked songs list: say so. (Asked
        // of the mirror, not of its answer, which lands 120 ms after a key)
        let mirrored = self.mirror.as_ref().is_some_and(|m| m.source.is_ready());
        'groups: for &(kind, group) in GROUPS {
            let group = if kind == "Song" && !mirrored { "Your liked songs" } else { group };
            for (_, item, m) in rest.iter().filter(|e| e.1.kind == kind).take(PER_GROUP) {
                if out.len() >= LIMIT {
                    break 'groups;
                }
                out.push(row(group, item.clone(), m.clone()));
            }
        }
        out.push(row("Spotify", self.palette_search_row(query), vec![]));
        out
    }

    pub fn run_palette(&mut self, placement: Placement, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.palette else { return };
        let results = self.palette_results(&p.query);
        let Some(item) = results.into_iter().nth(p.selected).map(|r| r.item) else { return };
        self.close_overlays(window, cx);
        match (placement, &item.route, &item.track) {
            (Placement::Now, _, _) => (item.run)(self, window, cx),
            (placement, Some(route), _) => self.place_collection(route.clone(), placement, cx),
            (placement, None, Some(t)) => self.place_tracks(vec![t.clone()], placement, None, cx),
            // ⌥↩ / ⇧↩ on a command row: what's in front of you (the
            // selection or the page), whichever row is highlighted
            (placement, None, None) => {
                let (_, context) = self.palette_context();
                if let Some(entry) = placed(context, placement) {
                    (entry.run)(self, window, cx);
                }
            }
        }
    }

    /// The palette, at a zoom that keeps its 600 pt panel inside the window
    /// (growing more slowly as it nears the width, so every step shows)
    pub fn render_palette(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let zoom = hearth::zoom::toward(hearth::zoom::chosen(), f32::from(self.viewport.width) / (600. + 2. * 24.));
        hearth::zoom::scoped(zoom, || self.render_palette_at(cx))
    }

    fn render_palette_at(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette.as_ref()?;
        let input = p.input.clone();
        let caret = p.caret.clone();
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
        let mut group = "";
        for (i, PaletteRow { group: g, item, matched }) in results.into_iter().enumerate() {
            let active = i == selected;
            if g != group {
                group = g;
                rows.push(popover_label(g).pt(px(if i == 0 { 6. } else { 12. })).px(px(20.)).into_any_element());
            }
            // The matched letters in INK, the rest quieter
            let title = StyledText::new(item.title.clone()).with_highlights(
                matched.into_iter().map(|r| (r, HighlightStyle { color: Some(c(INK).into()), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() })),
            );
            let lead = match (&item.art, item.kind) {
                (Some(art), kind) => {
                    let (image, color) = self.cover(art, 28., cx);
                    if kind == "Artist" {
                        hearth::art::artist_picture(image, color, 28.).into_any_element()
                    } else {
                        artwork(image, color, 28.).into_any_element()
                    }
                }
                (None, "Playlist") => self.liked_cover(28., cx).0,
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
            let track = item.track.clone();
            rows.push(
                div()
                    .id(("palette-item", i))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(40.))
                    .px(px(14.))
                    .mx(px(6.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(c(HOVER_STRONG)))
                    .hover(|s| s.bg(c(HOVER)))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, w, cx| {
                        let m = ev.modifiers();
                        this.close_overlays(w, cx);
                        let placement = if m.alt { Placement::Next } else if m.shift { Placement::Last } else { Placement::Now };
                        match (&route, &track, placement) {
                            (_, _, Placement::Now) => run(this, w, cx),
                            (Some(r), _, p) => this.place_collection(r.clone(), p, cx),
                            (None, Some(t), p) => this.place_tracks(vec![t.clone()], p, None, cx),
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
                            .child(div().flex_none().max_w(relative(0.7)).truncate().text_size(px(14.)).text_color(c(if active { STRONG } else { BODY })).child(title))
                            .when_some(item.subtitle, |d, s| d.child(div().min_w_0().truncate().text_size(px(12.5)).text_color(c(META)).child(s))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(c(LABEL))
                            .children(item.hint),
                    )
                    .into_any_element(),
            );
        }
        let empty = rows.is_empty();
        // The panel and the scrim: `ModalLook` in the theme's `kiln_theme()`
        let panel = ModalPanel::new()
            .w(px(600.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(54.))
                    .px(px(20.))
                    // In a box as wide as a row's lead, so the glyph and the text line
                    // up with the icons and titles below
                    .child(
                        div()
                            .flex_none()
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(svg().path("icons/search.svg").size(px(16.)).text_color(c(QUIET))),
                    )
                    .child(div().flex_1().text_size(px(16.)).text_color(c(INK)).child(gpui_kit::base::Input::new(&input)).child(caret))
                    .child(key_hint("esc")),
            )
            .child(
                div()
                    .id("palette-results")
                    .pb(px(8.))
                    // A short window scrolls the results instead of clipping them
                    // (the window's height is in window points; px is zoomed)
                    .max_h(self.viewport.height - px(220.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows)
                    .when(empty, |d| d.child(div().px(px(20.)).py(px(14.)).text_size(px(13.5)).text_color(c(LABEL)).child("Nothing matches."))),
            );
        Some(
            Scrim::new("palette-backdrop")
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
    fn library_songs_found_by_title_outrank_ones_found_by_artist() {
        use super::song_score;
        let long = song_score("love", "Love Is a Very Long Title That Goes On and On and On (Live at Somewhere, 1998)");
        let by_artist = song_score("love", "Something Else");
        assert!(long.0 > by_artist.0, "{} vs {}", long.0, by_artist.0);
        assert!(by_artist.1.is_empty(), "no marks on a title that didn't match");
    }

    #[::core::prelude::v1::test]
    fn option_return_finds_the_entry_tagged_for_it_not_the_first() {
        use super::placed;
        use crate::interact::Placement::{Last, Next};
        // One queued row picked: Play now leads, then the two moves
        let queue = || vec![(None, "play now"), (Some(Next), "move to top"), (Some(Last), "move to end"), (None, "remove")];
        assert_eq!(placed(queue(), Next), Some("move to top"), "⌥↩ never plays (or drops songs)");
        assert_eq!(placed(queue(), Last), Some("move to end"));
        let page = vec![(Some(Next), "play next"), (Some(Last), "add to queue")];
        assert_eq!(placed(page, Last), Some("add to queue"));
        assert_eq!(placed(Vec::<(Option<crate::interact::Placement>, &str)>::new(), Next), None);
    }

    #[::core::prelude::v1::test]
    fn tidy_matches() {
        let tidy = |q: &str, t: &str| super::fuzzy_match(q, t).is_some_and(|(_, m)| super::tidy(t, &m));
        assert!(tidy("late", "Late Night Drive"));
        assert!(tidy("lnd", "Late Night Drive"));
        assert!(tidy("dfoc", "Deep Focus"));
        assert!(!tidy("late", "Old Favourites"));
        assert!(!tidy("late", "The Electric Satellites"));
    }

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
