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
use markify_core::player::Command;
use markify_core::queue::Repeat;
use markify_core::*;
use std::rc::Rc;

const LIMIT: usize = 10;
const PER_GROUP: usize = 3;
/// Songs the mirror's search hands the palette per query
const PALETTE_SONGS: usize = 12;
/// The order of the groups, and their labels
const GROUPS: &[(&str, &str)] = &[
    ("Playlist", "Playlists"),
    ("Album", "Albums"),
    ("Artist", "Artists"),
    ("Song", "Your songs"),
    ("Page", "Go to"),
    ("Command", "Commands"),
];

/// A match a person would recognize: at most two pieces, or every piece
/// starting a word ("lnd" in Late Night Drive), not letters strewn through
/// the middle of words ("late" in Old Favourites)
fn tidy(text: &str, matched: &[std::ops::Range<usize>]) -> bool {
    let word_start = |b: usize| {
        b == 0
            || text[..b]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric())
    };
    matched.len() <= 2 && matched.first().is_none_or(|r| word_start(r.start))
        || matched.iter().all(|r| word_start(r.start))
}

/// A result, under its group's label, with the letters that matched
pub struct PaletteRow {
    pub group: &'static str,
    pub item: PaletteItem,
    pub matched: Vec<std::ops::Range<usize>>,
}

pub struct Palette {
    pub input: Entity<InputState>,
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
        self.selected =
            (self.selected as i64 + delta as i64).rem_euclid(self.shown as i64) as usize;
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
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if q.is_empty() {
        return Some((0, Vec::new()));
    }
    let t: Vec<(usize, char)> = text.char_indices().collect();
    let lower = |ch: char| ch.to_lowercase().next().unwrap_or(ch);
    // Prefer a match that starts at a word start: try each word start first,
    // then fall back to the first possible match
    let starts: Vec<usize> = (0..t.len())
        .filter(|&i| i == 0 || !t[i - 1].1.is_alphanumeric())
        .chain([0])
        .collect();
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
        let Some(p) = self.palette.as_mut() else {
            return;
        };
        p.query = query.clone();
        p.selected = 0;
        p._search = mirror.map(|m| {
            let task = cx
                .background_executor()
                .spawn(async move { m.search_songs(&query, PALETTE_SONGS).unwrap_or_default() });
            cx.spawn(async move |this, cx| {
                let songs = task.await;
                this.update(cx, |this, cx| {
                    if let Some(p) = this.palette.as_mut() {
                        p.songs = songs;
                        cx.notify();
                    }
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
        let sub = cx.subscribe_in(
            &input,
            window,
            |this: &mut MarkifyApp, state, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    let query = state.read(cx).value().to_string();
                    this.palette_query(query, cx);
                }
            },
        );
        input.update(cx, |s, cx| s.focus(window, cx));
        self.palette = Some(Palette {
            input,
            query: String::new(),
            selected: 0,
            shown: 0,
            songs: Vec::new(),
            _search: None,
            _sub: sub,
        });
        cx.notify();
    }

    /// Every entry, before filtering
    fn palette_entries(&self) -> Vec<PaletteItem> {
        let mut out = Vec::new();
        let cmd = |icon: &'static str, title: &str, hint: Option<&'static str>, run: MenuAction| {
            PaletteItem {
                kind: "Command",
                icon,
                title: title.into(),
                subtitle: None,
                hint,
                art: None,
                route: None,
                track: None,
                run,
            }
        };
        let playing = self.now.playing;
        out.push(cmd(
            if playing {
                "icons/pause-fill.svg"
            } else {
                "icons/play-fill.svg"
            },
            if playing { "Pause" } else { "Play" },
            Some("space"),
            Rc::new(|this, _, cx| {
                if this.now.track.is_none() {
                    // Like space: the queue, the cursor row, else the songs played last
                    this.resume(cx)
                } else {
                    this.send(Command::Toggle)
                }
            }),
        ));
        out.push(cmd(
            "icons/next-fill.svg",
            "Next song",
            Some("⌘→"),
            Rc::new(|this, _, _| this.send(Command::Next)),
        ));
        out.push(cmd(
            "icons/previous-fill.svg",
            "Previous song",
            Some("⌘←"),
            Rc::new(|this, _, _| this.send(Command::Previous)),
        ));
        out.push(cmd(
            "icons/shuffle.svg",
            if self.now.shuffle {
                "Turn shuffle off"
            } else {
                "Turn shuffle on"
            },
            None,
            Rc::new(|this, _, _| this.send(Command::Shuffle(!this.now.shuffle))),
        ));
        let repeat = match self.now.repeat.cycle() {
            Repeat::Off => "Turn repeat off",
            Repeat::All => "Repeat all",
            Repeat::One => "Repeat this song",
        };
        out.push(cmd(
            "icons/repeat.svg",
            repeat,
            None,
            Rc::new(|this, _, _| this.send(Command::Repeat(this.now.repeat.cycle()))),
        ));
        out.push(cmd(
            "icons/list-music.svg",
            if self.queue_open {
                "Hide queue"
            } else {
                "Show queue"
            },
            Some("q"),
            Rc::new(|this, _, cx| {
                this.queue_open = !this.queue_open;
                this.area = if this.queue_open {
                    Area::Queue
                } else {
                    Area::Page
                };
                cx.notify();
            }),
        ));
        if self.now.manual > 0 {
            out.push(cmd(
                "icons/x.svg",
                "Clear queue",
                None,
                Rc::new(|this, _, cx| this.clear_queue(cx)),
            ));
        }
        if self.now.track.is_some() {
            out.push(cmd(
                "icons/disc-3.svg",
                "Go to the playing song",
                Some("⌘J"),
                Rc::new(|this, _, cx| this.reveal_playing(cx)),
            ));
        }
        if self.now.can_undo {
            out.push(cmd(
                "icons/undo-2.svg",
                "Undo queue change",
                Some("⌘Z"),
                Rc::new(|this, _, cx| this.undo(cx)),
            ));
        }
        out.push(cmd(
            "icons/mic-vocal.svg",
            if self.lyrics_open {
                "Hide lyrics"
            } else {
                "Show lyrics"
            },
            Some("l"),
            Rc::new(|this, _, cx| {
                this.lyrics_open = !this.lyrics_open;
                cx.notify();
            }),
        ));
        if !self.sel.is_empty() || self.sel.cursor.is_some() {
            out.push(cmd(
                "icons/list-start.svg",
                "Play selected songs next",
                Some("⌥↩"),
                Rc::new(|this, _, cx| this.place_selection(Placement::Next, cx)),
            ));
            out.push(cmd(
                "icons/list-end.svg",
                "Add selected songs to queue",
                Some("⇧↩"),
                Rc::new(|this, _, cx| this.place_selection(Placement::Last, cx)),
            ));
        }
        let muted = self.now.volume <= 0.001;
        out.push(cmd(
            if muted {
                "icons/volume-2.svg"
            } else {
                "icons/volume-x.svg"
            },
            if muted { "Unmute" } else { "Mute" },
            None,
            Rc::new(|this, _, _| this.toggle_mute()),
        ));
        out.push(cmd(
            "icons/volume-2.svg",
            "Volume up",
            Some("⌘↑"),
            Rc::new(|this, _, _| this.nudge_volume(0.1)),
        ));
        out.push(cmd(
            "icons/volume-1.svg",
            "Volume down",
            Some("⌘↓"),
            Rc::new(|this, _, _| this.nudge_volume(-0.1)),
        ));
        if matches!(self.playback, crate::session::Playback::NeedsSetup { .. }) {
            out.push(cmd(
                "icons/info.svg",
                "Set up playback",
                None,
                Rc::new(|this, _, cx| this.navigate(Route::Setup, cx)),
            ));
        }
        out.push(cmd(
            "icons/plus.svg",
            "Zoom in",
            Some("⌘="),
            Rc::new(|_, _, cx| {
                hearth::zoom::step(1);
                cx.notify();
            }),
        ));
        out.push(cmd(
            "icons/minus.svg",
            "Zoom out",
            Some("⌘−"),
            Rc::new(|_, _, cx| {
                hearth::zoom::step(-1);
                cx.notify();
            }),
        ));
        out.push(cmd(
            "icons/search.svg",
            "Actual size",
            Some("⌘0"),
            Rc::new(|_, _, cx| {
                hearth::zoom::set_zoom(1.0);
                cx.notify();
            }),
        ));

        let page = |icon: &'static str, title: &str, route: Route, hint: Option<&'static str>| {
            PaletteItem {
                kind: "Page",
                icon,
                title: title.into(),
                subtitle: None,
                hint,
                art: None,
                route: None,
                track: None,
                run: Rc::new(move |this, _, cx| this.navigate(route.clone(), cx)),
            }
        };
        out.push(page("icons/house.svg", "Home", Route::Home, Some("⌘1")));
        out.push(page(
            "icons/library.svg",
            "Library",
            Route::Library(LibraryTab::Playlists),
            Some("⌘L"),
        ));
        out.push(page(
            "icons/disc-3.svg",
            "Saved albums",
            Route::Library(LibraryTab::Albums),
            None,
        ));
        out.push(page(
            "icons/user.svg",
            "Followed artists",
            Route::Library(LibraryTab::Artists),
            None,
        ));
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

        let collection = |kind: &'static str,
                          title: String,
                          subtitle: Option<String>,
                          art: Option<Art>,
                          route: Route| {
            let r = route.clone();
            PaletteItem {
                kind,
                icon: "",
                title,
                subtitle,
                hint: None,
                art,
                route: Some(route),
                track: None,
                run: Rc::new(move |this, _, cx| this.navigate(r.clone(), cx)),
            }
        };
        out.push(collection(
            "Playlist",
            "Liked Songs".into(),
            None,
            None,
            Route::Playlist(LIKED_SONGS.into()),
        ));
        for p in self.library.playlists.iter().chain(&self.library.mixes) {
            let mine = self.is_mine(p);
            let owner = (!mine).then(|| p.owner.clone());
            out.push(collection(
                "Playlist",
                p.name.clone(),
                owner,
                Some(p.art.clone()),
                Route::Playlist(p.uri.clone()),
            ));
        }
        for a in &self.library.albums {
            out.push(collection(
                "Album",
                a.name.clone(),
                Some(a.artist_names()),
                Some(a.art.clone()),
                Route::Album(a.uri.clone()),
            ));
        }
        for a in &self.library.artists {
            out.push(collection(
                "Artist",
                a.name.clone(),
                None,
                Some(a.art.clone()),
                Route::Artist(a.uri.clone()),
            ));
        }
        // Liked songs: local, so instant. ↩ plays Liked Songs from that song
        for (i, t) in self.library.liked.iter().enumerate() {
            out.push(PaletteItem {
                kind: "Song",
                icon: "",
                title: t.name.clone(),
                subtitle: Some(t.artist_names()),
                hint: None,
                art: Some(t.album.art.clone()),
                route: None,
                track: Some(t.clone()),
                run: Rc::new(move |this, _, cx| {
                    let liked = this.library.liked.clone();
                    this.play_tracks(Some(LIKED_SONGS.into()), liked, i, cx);
                }),
            });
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

    /// The selection, or the page on screen, to the front or back of the queue
    fn palette_context(&self) -> (&'static str, Vec<PaletteItem>) {
        let item =
            |icon: &'static str, title: String, hint: &'static str, run: MenuAction| PaletteItem {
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
        if self.queue_open && self.area == Area::Queue && !self.queue_sel.is_empty() {
            let picked: Vec<&Track> = self
                .queue_sel
                .indices()
                .into_iter()
                .filter_map(|i| self.now.upcoming.get(i))
                .collect();
            let what = match picked.as_slice() {
                [one] => format!("“{}”", one.name),
                many => format!("{} songs", many.len()),
            };
            let mut items = Vec::new();
            if let (Some(i), [_]) = (self.queue_sel.cursor, picked.as_slice()) {
                items.push(item(
                    "icons/play-fill.svg",
                    format!("Play now: {what}"),
                    "↩",
                    Rc::new(move |this, _, cx| this.play_upcoming(i, cx)),
                ));
            }
            items.push(item(
                "icons/list-start.svg",
                format!("Move to the top: {what}"),
                "⌥↩",
                Rc::new(|this, _, cx| {
                    let from = this.queue_sel.indices();
                    this.send(Command::MoveQueuedMany { from, to: 0 });
                    this.queue_sel.clear();
                    cx.notify();
                }),
            ));
            items.push(item(
                "icons/list-end.svg",
                format!("Move to the end: {what}"),
                "⇧↩",
                Rc::new(|this, _, cx| {
                    let from = this.queue_sel.indices();
                    this.send(Command::MoveQueuedMany {
                        from,
                        to: usize::MAX,
                    });
                    this.queue_sel.clear();
                    cx.notify();
                }),
            ));
            items.push(item(
                "icons/x.svg",
                format!("Remove from queue: {what}"),
                "⌫",
                Rc::new(|this, _, cx| this.remove_queue_selection(cx)),
            ));
            return ("In the queue", items);
        }
        let selected = self.selected_tracks();
        if !self.sel.is_empty() && !selected.is_empty() {
            let what = match selected.as_slice() {
                [one] => format!("“{}”", one.name),
                many => format!("{} selected songs", many.len()),
            };
            return (
                "Selection",
                vec![
                    item(
                        "icons/list-start.svg",
                        format!("Play next: {what}"),
                        "⌥↩",
                        Rc::new(|this, _, cx| this.place_selection(Placement::Next, cx)),
                    ),
                    item(
                        "icons/list-end.svg",
                        format!("Add to queue: {what}"),
                        "⇧↩",
                        Rc::new(|this, _, cx| this.place_selection(Placement::Last, cx)),
                    ),
                ],
            );
        }
        let (label, title) = match &self.page {
            Page::Album(a) => ("This album", a.name.clone()),
            Page::Playlist(p) => ("This playlist", p.name.clone()),
            Page::Artist(a) => ("This artist", a.artist.name.clone()),
            _ => return ("", Vec::new()),
        };
        (
            label,
            vec![
                item(
                    "icons/list-start.svg",
                    format!("Play next: {title}"),
                    "⌥↩",
                    Rc::new(|this, _, cx| this.place_page(Placement::Next, cx)),
                ),
                item(
                    "icons/list-end.svg",
                    format!("Add to queue: {title}"),
                    "⇧↩",
                    Rc::new(|this, _, cx| this.place_page(Placement::Last, cx)),
                ),
            ],
        )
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
        let row = |group: &'static str, item: PaletteItem, matched: Vec<std::ops::Range<usize>>| {
            PaletteRow {
                group,
                item,
                matched,
            }
        };
        if query.trim().is_empty() {
            // Nothing typed: what's in front of you first (the selection, or
            // the page), then where you've just been, then the player
            let (here, context) = self.palette_context();
            let mut out: Vec<PaletteRow> =
                context.into_iter().map(|e| row(here, e, vec![])).collect();
            let recent = self.palette_recent();
            if recent.is_empty() {
                let here = Some(self.route.clone());
                out.extend(
                    entries
                        .iter()
                        .filter(|e| e.kind == "Playlist" && e.route != here)
                        .take(4)
                        .cloned()
                        .map(|e| row("Playlists", e, vec![])),
                );
            } else {
                out.extend(recent.into_iter().map(|e| row("Recent", e, vec![])));
            }
            out.extend(
                entries
                    .into_iter()
                    .filter(|e| e.kind == "Command")
                    .take(3)
                    .map(|e| row("Commands", e, vec![])),
            );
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
                if scored
                    .iter()
                    .any(|(_, e, _)| e.track.as_ref().is_some_and(|x| x.uri == t.uri))
                {
                    continue;
                }
                let (s, m) = fuzzy_match(query, &t.name).unwrap_or((0, Vec::new()));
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
                        run: Rc::new(move |this, _, cx| {
                            this.play_tracks(None, vec![one.clone()], 0, cx)
                        }),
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
        'groups: for (kind, group) in GROUPS {
            for (_, item, m) in rest.iter().filter(|e| e.1.kind == *kind).take(PER_GROUP) {
                if out.len() >= LIMIT {
                    break 'groups;
                }
                out.push(row(group, item.clone(), m.clone()));
            }
        }
        out.push(row("Spotify", self.palette_search_row(query), vec![]));
        out
    }

    pub fn run_palette(
        &mut self,
        placement: Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = &self.palette else { return };
        let results = self.palette_results(&p.query);
        let Some(item) = results.into_iter().nth(p.selected).map(|r| r.item) else {
            return;
        };
        self.close_overlays(window, cx);
        match (placement, &item.route, &item.track) {
            (Placement::Now, _, _) => (item.run)(self, window, cx),
            (placement, Some(route), _) => self.place_collection(route.clone(), placement, cx),
            (placement, None, Some(t)) => self.place_tracks(vec![t.clone()], placement, None, cx),
            // ⌥↩ / ⇧↩ on a command row: what's in front of you (the
            // selection or the page), whichever row is highlighted
            (placement, None, None) => {
                let (_, context) = self.palette_context();
                let i = if placement == Placement::Next { 0 } else { 1 };
                if let Some(entry) = context.into_iter().nth(i) {
                    (entry.run)(self, window, cx);
                }
            }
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
        let mut group = "";
        for (
            i,
            PaletteRow {
                group: g,
                item,
                matched,
            },
        ) in results.into_iter().enumerate()
        {
            let active = i == selected;
            if g != group {
                group = g;
                rows.push(
                    popover_label(g)
                        .pt(px(if i == 0 { 6. } else { 12. }))
                        .px(px(20.))
                        .into_any_element(),
                );
            }
            // The matched letters in INK, the rest quieter
            let title =
                StyledText::new(item.title.clone()).with_highlights(matched.into_iter().map(|r| {
                    (
                        r,
                        HighlightStyle {
                            color: Some(c(INK).into()),
                            font_weight: Some(FontWeight::SEMIBOLD),
                            ..Default::default()
                        },
                    )
                }));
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
                    .child(svg().path(item.icon).size(px(15.)).text_color(c(if active {
                        BODY
                    } else {
                        QUIET
                    })))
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
                        let placement = if m.alt {
                            Placement::Next
                        } else if m.shift {
                            Placement::Last
                        } else {
                            Placement::Now
                        };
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
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(relative(0.7))
                                    .truncate()
                                    .text_size(px(14.))
                                    .text_color(c(if active { STRONG } else { BODY }))
                                    .child(title),
                            )
                            .when_some(item.subtitle, |d, s| {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.5))
                                        .text_color(c(META))
                                        .child(s),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(c(LABEL))
                            .child(
                                match (
                                    active,
                                    item.route.is_some(),
                                    item.track.is_some(),
                                    item.hint,
                                ) {
                                    (true, true, _, _) => "↩ open   ⌥↩ next   ⇧↩ queue".to_string(),
                                    (true, _, true, _) => "↩ play   ⌥↩ next   ⇧↩ queue".to_string(),
                                    (_, _, _, Some(h)) => h.to_string(),
                                    _ => String::new(),
                                },
                            ),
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
                    // In a box as wide as a row's lead, so the glyph and the text line
                    // up with the icons and titles below
                    .child(
                        div()
                            .flex_none()
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                svg()
                                    .path("icons/search.svg")
                                    .size(px(16.))
                                    .text_color(c(QUIET)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(16.))
                            .text_color(c(INK))
                            .child(gpui_kit::base::Input::new(&input)),
                    )
                    .child(key_hint("esc")),
            )
            .child(
                div()
                    .id("palette-results")
                    .pb(px(8.))
                    // A short window scrolls the results instead of clipping them
                    .max_h(self.viewport.height / hearth::zoom::zoom() - px(220.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows)
                    .when(empty, |d| {
                        d.child(
                            div()
                                .px(px(20.))
                                .py(px(14.))
                                .text_size(px(13.5))
                                .text_color(c(LABEL))
                                .child("Nothing matches."),
                        )
                    }),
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
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, w, cx| this.close_overlays(w, cx)),
                )
                .child(
                    div()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(panel),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::fuzzy_score;

    #[::core::prelude::v1::test]
    fn tidy_matches() {
        let tidy =
            |q: &str, t: &str| super::fuzzy_match(q, t).is_some_and(|(_, m)| super::tidy(t, &m));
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
