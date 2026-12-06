//! The pages: Home (the owner's own library first), Library, an album, a
//! playlist, an artist, and Search.

use crate::app::*;
use crate::interact::*;
use crate::views::overlays::DragPreview;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::art::{art_tint, artist_picture, artwork};
use hearth::music::*;
use hearth::px;
use hearth::theme::*;
use hearth::widgets::*;
use markify_core::player::Command;
use markify_core::*;
use std::rc::Rc;

/// Smallest cover in a grid; columns are as many as fit
pub const MIN_CARD: f32 = 156.;
/// Space between grid covers (each card pads by half of it)
pub const CARD_GAP: f32 = 24.;
/// Header art (album, playlist, artist)
const HEADER: f32 = HEADER_ART;
/// Below this content width a page header's art and title step down
const NARROW: f32 = 600.;

/// One card in a grid or shelf
pub struct Card {
    pub art: Art,
    pub liked: bool,
    pub round: bool,
    pub title: String,
    pub subtitle: String,
    pub route: Route,
}

pub const CARD_GROUP: &str = "card";

/// The queue glyphs in a card's hover strip
const CARD_GLYPH: f32 = 14.;

/// What a card opens and queues: a page, or an artist's liked songs (which
/// open in place on the artist's page)
#[derive(Clone, Debug, PartialEq)]
pub enum CardTarget {
    Page(Route),
    /// The artist's URI
    ArtistLiked(String),
}

impl From<Route> for CardTarget {
    fn from(route: Route) -> Self {
        CardTarget::Page(route)
    }
}

/// The artist page's liked-songs card: its cover
const LIKED_CARD_ART: f32 = 56.;
/// The artist page's liked-songs card: its play button
const LIKED_CARD_PLAY: f32 = 36.;

/// How a list of tracks reads
pub enum Rows {
    /// Art, title over artists, album, duration (playlists, search, home)
    List,
    /// An album's own page: numbers, one line, only featured artists (the
    /// album's artists' uris)
    Album(Vec<String>),
    /// An artist's own page: art, one line, only the other artists, album
    Artist(Vec<String>),
}
/// The play button over a card's art
const CARD_PLAY: f32 = 40.;

impl Card {
    pub fn album(a: &Album) -> Card {
        // The artist first; the kind only when it isn't an album
        let subtitle = match a.kind {
            AlbumKind::Album => a.artist_names(),
            kind => format!("{} · {}", a.artist_names(), kind.label()),
        };
        Card { art: a.art.clone(), liked: false, round: false, title: a.name.clone(), subtitle, route: Route::Album(a.uri.clone()) }
    }

    pub fn playlist(p: &Playlist) -> Card {
        let subtitle = if p.description.is_empty() || p.owner != "Spotify" {
            format!("{} · {}", p.owner, fmt_count(p.track_count as usize, "song", "songs"))
        } else {
            p.description.clone()
        };
        Card {
            art: p.art.clone(),
            liked: p.uri == LIKED_SONGS,
            round: false,
            title: p.name.clone(),
            subtitle,
            route: Route::Playlist(p.uri.clone()),
        }
    }

    pub fn artist(a: &Artist) -> Card {
        Card { art: a.art.clone(), liked: false, round: true, title: a.name.clone(), subtitle: "Artist".into(), route: Route::Artist(a.uri.clone()) }
    }

    pub fn liked(count: usize) -> Card {
        Card {
            art: Art::None,
            liked: true,
            round: false,
            title: "Liked Songs".into(),
            subtitle: if count > 0 { fmt_count(count, "song", "songs") } else { "Your saved songs".into() },
            route: Route::Playlist(LIKED_SONGS.into()),
        }
    }
}

impl MarkifyApp {
    /// Whether a playlist is the owner's own
    pub fn is_mine(&self, p: &Playlist) -> bool {
        p.owner == "You" || self.library.user.as_ref().is_some_and(|u| u.name == p.owner)
    }

    /// A playlist's card; the owner's own say only how many songs
    pub fn playlist_card(&self, p: &Playlist) -> Card {
        let mut card = Card::playlist(p);
        if self.is_mine(p) {
            card.subtitle = fmt_count(p.track_count as usize, "song", "songs");
        }
        card
    }

    /// A followed artist's card: what the owner has of theirs, not the
    /// word "Artist" on every card. "4 liked songs", "1 saved album", or
    /// both as "4 liked · 2 albums"
    pub fn artist_card(&self, a: &Artist) -> Card {
        let lib = &self.library;
        let liked = lib.liked.iter().filter(|t| t.artists.iter().any(|x| x.uri == a.uri)).count();
        let saved = lib.albums.iter().filter(|al| al.artists.iter().any(|x| x.uri == a.uri)).count();
        let mut card = Card::artist(a);
        match (liked, saved) {
            (0, 0) => {}
            (l, 0) => card.subtitle = fmt_count(l, "liked song", "liked songs"),
            (0, s) => card.subtitle = fmt_count(s, "saved album", "saved albums"),
            (l, s) => card.subtitle = format!("{l} liked · {}", fmt_count(s, "album", "albums")),
        }
        card
    }

    pub fn render_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Read here, where the window is at hand (the input's focus events
        // don't come for every way focus arrives)
        self.search.focused = self.search.input.read(cx).focus_handle(cx).is_focused(window);
        // The cards are noted again as they're drawn
        self.cards.clear();
        self.cards_above = 0;
        match (&self.page, self.route.clone()) {
            (Page::Loading, route) => self.render_page_loading(matches!(route, Route::Artist(_))),
            (Page::Failed(problem), _) => {
                let problem = problem.clone();
                let body = self.problem_state(&problem, None, |this, cx| this.reload_page(cx), cx);
                self.page_frame("page-failed", vec![body], vec![], vec![], None)
            }
            (Page::Album(a), _) => {
                let a = a.clone();
                self.render_album(a, cx)
            }
            (Page::Playlist(p), _) => {
                let p = p.clone();
                self.render_playlist(p, cx)
            }
            (Page::Artist(a), _) => {
                let a = a.clone();
                self.render_artist(a, cx)
            }
            (Page::Static, Route::Search) => self.render_search(cx),
            (Page::Static, Route::Library(tab)) => self.render_library(tab, window, cx),
            (Page::Static, Route::Setup) => self.render_setup(cx),
            (Page::Static, _) => self.render_home(cx),
        }
    }

    /// A grid of cards that fills the page width; `rows` limits it (a shelf is one row)
    pub fn grid(&mut self, id: &'static str, cards: Vec<Card>, rows: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let width = self.content_width() + CARD_GAP;
        let columns = ((width / (MIN_CARD + CARD_GAP)).floor() as usize).max(2);
        let card_w = width / columns as f32;
        let art = (card_w - CARD_GAP).floor();
        let limit = rows.map(|r| r * columns).unwrap_or(usize::MAX);
        let mut items: Vec<AnyElement> = Vec::new();
        for (i, card) in cards.into_iter().take(limit).enumerate() {
            let route = card.route.clone();
            let (on, probe) = self.card_slot(&route);
            let dragged = DraggedCollection::new(self, route.clone(), card.title.clone(), &card.art);
            let el = if card.liked {
                let (cover, _) = self.liked_cover(art, cx);
                liked_card((id, i), cover, card.title, card.subtitle)
            } else {
                let (image, color) = self.cover(&card.art, art, cx);
                cover_card((id, i), image, color, art, card.round, card.title, card.subtitle)
            };
            let menu_route = route.clone();
            // A play button over the art's corner while hovered; it stays,
            // as pause, on the card that is playing
            let uri = match &route {
                Route::Album(u) | Route::Playlist(u) | Route::Artist(u) => Some(u.clone()),
                _ => None,
            };
            let current = uri.is_some() && self.now.context_uri == uri;
            let playing = current && self.now.playing;
            let play_route = route.clone();
            let inset = CARD_GAP / 2. + art - CARD_PLAY - 8.;
            let play = play_button((id, 10_000 + i), playing, CARD_PLAY)
                .absolute()
                .top(px(inset))
                .left(px(inset))
                .shadow(vec![BoxShadow {
                    color: hsla(0., 0., 0., 0.5),
                    offset: point(px(0.), px(6.)),
                    blur_radius: px(20.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .when(!playing && !on, |d| d.invisible().group_hover(CARD_GROUP, |s| s.visible()))
                .tooltip(tip(if playing { "Pause" } else { "Play" }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if current {
                        this.send(Command::Toggle);
                    } else {
                        this.place_collection(play_route.clone(), Placement::Now, cx);
                    }
                }));
            // Hover: the subtitle line gives way to the queue verbs, as
            // glyphs; the first glyph lines up with the title's left edge
            let (next_route, last_route) = (route.clone(), route.clone());
            let verbs = div()
                .absolute()
                .left(px(CARD_GAP / 2.))
                .right(px(CARD_GAP / 2.))
                .bottom(px(CARD_GAP / 2. - 2.))
                .h(px(22.))
                .bg(c(ROW))
                .flex()
                .items_center()
                .gap(px(2.))
                .when(card.round, |d| d.justify_center())
                .invisible()
                .group_hover(CARD_GROUP, |s| s.visible())
                .child(
                    glyph_button((id, 20_000 + i), PLAY_NEXT_ICON, 22., CARD_GLYPH)
                        .when(!card.round, |d| d.ml(px(-(22. - CARD_GLYPH) / 2.)))
                        .tooltip(tip("Play next  ⌥↩"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.place_collection(next_route.clone(), Placement::Next, cx)
                        })),
                )
                .child(
                    glyph_button((id, 30_000 + i), ADD_TO_QUEUE_ICON, 22., CARD_GLYPH)
                        .tooltip(tip("Add to queue  ⇧↩"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.place_collection(last_route.clone(), Placement::Last, cx)
                        })),
                );
            items.push(
                el.w(px(card_w))
                    .p(px(CARD_GAP / 2.))
                    .relative()
                    .group(CARD_GROUP)
                    .rounded(px(10.))
                    .when(on, |d| d.bg(veil(HOVER)))
                    .children(probe)
                    .child(play)
                    .child(verbs)
                    .when(on, |d| d.child(cursor_ring(10.)))
                    .on_drag(dragged, |d: &DraggedCollection, _, _, cx| cx.new(|_| d.preview()))
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(route.clone(), cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.card_menu(menu_route.clone(), ev.position, cx)),
                    )
                    .into_any_element(),
            );
        }
        div().mx(px(-CARD_GAP / 2.)).flex().flex_wrap().children(items).into_any_element()
    }

    /// Compact tiles (art 48, title over subtitle), four to a row: quick
    /// ways back into things
    fn tiles(&mut self, id: &'static str, cards: Vec<Card>, cx: &mut Context<Self>) -> AnyElement {
        const COLUMNS: usize = 4;
        const GAP: f32 = 12.;
        let width = self.content_width();
        let tile_w = ((width - GAP * (COLUMNS as f32 - 1.)) / COLUMNS as f32).floor();
        let mut items: Vec<AnyElement> = Vec::new();
        // Search's library hits show where the query matched
        let words: Vec<String> = if id == "search-local" { query_words(&self.search.query) } else { Vec::new() };
        for (i, card) in cards.into_iter().enumerate() {
            let title_marks = word_marks(&words, &card.title);
            let art = if card.liked {
                self.liked_cover(48., cx).0
            } else {
                let (image, color) = self.cover(&card.art, 48., cx);
                if card.round { artist_picture(image, color, 48.).into_any_element() } else { artwork(image, color, 48.).into_any_element() }
            };
            let (route, menu_route, next_route, last_route) = (card.route.clone(), card.route.clone(), card.route.clone(), card.route.clone());
            let (on, probe) = self.card_slot(&route);
            let dragged = DraggedCollection::new(self, route.clone(), card.title.clone(), &card.art);
            items.push(
                div()
                    .id((id, i))
                    .relative()
                    .children(probe)
                    .on_drag(dragged, |d: &DraggedCollection, _, _, cx| cx.new(|_| d.preview()))
                    .w(px(tile_w))
                    .h(px(64.))
                    .p(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(8.))
                    // Light at rest: eight filled slabs were the heaviest thing on Home
                    .bg(c(if on { HOVER } else { PILL }))
                    .hover(|s| s.bg(c(ROW)))
                    .cursor_pointer()
                    .group(CARD_GROUP)
                    .when(on, |d| d.child(cursor_ring(8.)))
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(route.clone(), cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.card_menu(menu_route.clone(), ev.position, cx)),
                    )
                    .child(art)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().truncate().text_size(px(13.5)).text_color(c(STRONG)).child(marked_text(card.title.into(), title_marks)))
                            .child(
                                div()
                                    .relative()
                                    .h(px(17.))
                                    .child(div().truncate().text_size(px(12.)).text_color(c(META)).group_hover(CARD_GROUP, |s| s.invisible()).child(card.subtitle))
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(2.))
                                            .ml(px(-(20. - CARD_GLYPH) / 2.))
                                            .invisible()
                                            .group_hover(CARD_GROUP, |s| s.visible())
                                            .child(
                                                glyph_button((id, 10_000 + i), PLAY_NEXT_ICON, 20., CARD_GLYPH)
                                                    .tooltip(tip("Play next  ⌥↩"))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.place_collection(next_route.clone(), Placement::Next, cx)
                                                    })),
                                            )
                                            .child(
                                                glyph_button((id, 20_000 + i), ADD_TO_QUEUE_ICON, 20., CARD_GLYPH)
                                                    .tooltip(tip("Add to queue  ⇧↩"))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.place_collection(last_route.clone(), Placement::Last, cx)
                                                    })),
                                            ),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }
        div().flex().flex_wrap().gap(px(GAP)).children(items).into_any_element()
    }

    /// A section heading over a shelf or list, with an optional "Show all"
    fn shelf_title(&mut self, id: &'static str, title: &str, all: Option<Route>, cx: &mut Context<Self>) -> AnyElement {
        // Flint's section label: the covers and rows carry the weight
        section_row()
            .mt(px(32.))
            .mb(px(8.))
            .child(div().flex_1().child(title.to_string()))
            .when_some(all, |d, route| {
                d.child(trailing_actions().child(text_action(
                    id,
                    "Show all",
                    false,
                    Box::new(cx.listener(move |this, _, _, cx| this.navigate(route.clone(), cx))),
                )))
            })
            .into_any_element()
    }

    /// Track rows for `tracks`, in one of the list styles
    pub fn track_rows(&mut self, id: &'static str, tracks: &[Track], style: Rows, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::with_capacity(tracks.len());
        let several = self.sel.len() > 1;
        // An album that's explicit throughout says so once, in its header
        let marks = !(matches!(style, Rows::Album(_)) && all_explicit(tracks));
        // Search results show where the query's words matched
        let words: Vec<String> = if id == "search-track" { query_words(&self.search.query) } else { Vec::new() };
        for (i, t) in tracks.iter().enumerate() {
            let lead = if matches!(style, Rows::Album(_)) {
                Lead::Number(t.track_number as usize)
            } else {
                let (image, color) = self.cover(&t.album.art, ROW_ART, cx);
                Lead::Art(image, color)
            };
            // On an album's or artist's own page, only the other artists
            let artists: SharedString = match &style {
                Rows::Album(main) | Rows::Artist(main) => {
                    let others: Vec<&str> = t.artists.iter().filter(|a| !main.contains(&a.uri)).map(|a| a.name.as_str()).collect();
                    if others.is_empty() { SharedString::default() } else { format!("with {}", others.join(", ")).into() }
                }
                Rows::List => t.artist_names().into(),
            };
            let playing = self.now.is_current(&t.uri);
            let in_sel = self.sel.contains(i);
            let selected = several && in_sel;
            // Typing in search, ↩ plays the first song: it wears the cursor
            // (unless a row was picked since; then that one does)
            let cue = id == "search-track" && self.search.focused && (self.sel.is_empty() || self.sel.cursor == Some(0));
            let cursor = if cue { i == 0 } else { self.area == Area::Page && self.sel.cursor == Some(i) && (in_sel || self.sel.is_empty()) };
            let verb = |icon: &'static str, label: &'static str, n: usize, placement: Placement, cx: &mut Context<Self>| {
                row_icon_button((id, i * 2 + n), icon)
                    .tooltip(tip(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.row_place(i, placement, cx)
                    }))
                    .into_any_element()
            };
            let hover_actions = if t.playable {
                vec![
                    verb(PLAY_NEXT_ICON, "Play next  ⌥↩", 1_000_000, Placement::Next, cx),
                    verb(ADD_TO_QUEUE_ICON, "Add to queue  ⇧↩", 1_000_001, Placement::Last, cx),
                ]
            } else {
                // Say why it's grey, in the duration's place (which the
                // verbs are pulled past by their inset)
                vec![div().pr(px(ROW_ICON_INSET)).text_size(px(12.5)).text_color(c(META)).whitespace_nowrap().child("Not available").into_any_element()]
            };
            let artist_marks = word_marks(&words, &artists);
            let row = TrackRow {
                lead,
                title: t.name.clone().into(),
                artists,
                album: matches!(style, Rows::List | Rows::Artist(_)).then(|| t.album.name.clone().into()),
                duration_ms: t.duration_ms,
                explicit: t.explicit && marks,
                playing,
                animate: playing && self.now.playing,
                cursor,
                selected,
                compact: !matches!(style, Rows::List),
                unavailable: !t.playable,
                hover_actions,
                on_play: t.playable.then(|| -> OnClick {
                    Box::new(cx.listener(move |this, _, _, cx| {
                        this.area = Area::Page;
                        this.sel.single(i);
                        this.play_row(i, cx)
                    }))
                }),
                joined: (selected && i > 0 && self.sel.contains(i - 1), selected && self.sel.contains(i + 1)),
                marks: Marks { title: word_marks(&words, &t.name), artists: artist_marks, album: word_marks(&words, &t.album.name) },
            };
            let app = cx.entity().downgrade();
            let dragged = if selected {
                self.sel.indices().into_iter().filter_map(|j| tracks.get(j)).filter(|t| t.playable).cloned().collect()
            } else {
                vec![t.clone()]
            };
            let anchor = cursor.then(|| crate::views::root::bounds_probe(self.key_anchor.clone()));
            rows.push(
                track_row((id, i), row)
                    .relative()
                    .children(anchor)
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        this.area = Area::Page;
                        if ev.click_count() >= 2 {
                            this.play_row(i, cx);
                        } else {
                            let m = ev.modifiers();
                            this.sel.click(i, m.shift, m.platform);
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.row_menu(i, ev.position, cx)),
                    )
                    .on_drag(DraggedTracks(dragged), move |d: &DraggedTracks, _, _, cx| {
                        let label = match d.0.as_slice() {
                            [one] => format!("{} · {}", one.name, one.artist_names()),
                            [first, rest @ ..] => format!("{} and {} more", first.name, rest.len()),
                            [] => String::new(),
                        };
                        // The covers already on screen (a drag never starts loads)
                        let covers = app
                            .upgrade()
                            .map(|app| {
                                let app = app.read(cx);
                                let mut seen: Vec<&Art> = Vec::new();
                                d.0.iter()
                                    .filter(|t| {
                                        let fresh = !seen.contains(&&t.album.art);
                                        seen.push(&t.album.art);
                                        fresh
                                    })
                                    .take(3)
                                    .map(|t| (app.art.peek(&t.album.art, ROW_ART), app.art.color(&t.album.art)))
                                    .collect()
                            })
                            .unwrap_or_default();
                        cx.new(|_| DragPreview { label: label.into(), covers, count: d.0.len() })
                    })
                    .into_any_element(),
            );
        }
        rows
    }

    // Home: the owner's own things, nothing promoted

    fn render_home(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.signed_out().is_some() {
            let body = self.first_run(cx);
            return self.page_frame("page-home", vec![body], vec![], vec![], None);
        }
        if !self.library.loaded {
            return self.render_home_loading();
        }
        let header = vec![div().flex().items_center().h(px(TOP_ROW)).child(page_title("Home")).into_any_element()];
        // Nothing came back: say why, or that there's nothing yet
        if self.library.is_blank() && self.library.recent.is_empty() {
            let body = match self.library.problem.clone() {
                Some(problem) => {
                    let retry_at = self.library.retry_at;
                    self.problem_state(&problem, retry_at, |this, cx| this.load_library(cx), cx)
                }
                None => self.empty_library(cx),
            };
            let mut head = header;
            head.push(body);
            return self.page_frame("page-home", head, vec![], vec![], None);
        }
        let mut header = header;
        if let Some(line) = self.partial_problem(cx) {
            header.push(line);
        }

        // Recently played, as what it was played from (albums, playlists,
        // artists, Liked Songs; with the mirror), or the albums the songs
        // came from: compact tiles, two rows
        let mut recent: Vec<Card> = Vec::new();
        for p in self.library.played.clone().unwrap_or_default() {
            recent.push(match &p {
                crate::mirror::Played::Album(a) => Card::album(a),
                crate::mirror::Played::Playlist(pl) => self.playlist_card(pl),
                crate::mirror::Played::Artist(a) => self.artist_card(a),
                crate::mirror::Played::Liked(n) => Card::liked(*n),
            });
        }
        let from_songs = if recent.is_empty() { self.library.recent.as_slice() } else { &[] };
        for t in from_songs {
            let route = Route::Album(t.album.uri.clone());
            if recent.iter().any(|c| c.route == route) {
                continue;
            }
            recent.push(Card {
                art: t.album.art.clone(),
                liked: false,
                round: false,
                title: t.album.name.clone(),
                // All of these are albums: the kind would only repeat
                subtitle: t.artist_names(),
                route,
            });
            if recent.len() == 8 {
                break;
            }
        }
        let mut head = header;
        let rows = Vec::new();
        if !recent.is_empty() {
            head.push(self.shelf_title("home-recent-all", "Recently played", None, cx));
            head.push(self.tiles("home-recent", recent, cx));
        }

        let mut footer = Vec::new();
        let mut yours: Vec<Card> = vec![Card::liked(self.library.liked_count)];
        yours.extend(self.library.playlists.iter().map(|p| self.playlist_card(p)));
        footer.push(self.shelf_title("home-playlists-all", "Your playlists", Some(Route::Library(LibraryTab::Playlists)), cx));
        // One row: the sidebar lists them all, and the albums below should
        // make the first screen
        footer.push(self.grid("home-playlists", yours, Some(1), cx));

        if !self.library.albums.is_empty() {
            let cards = self.library.albums.iter().map(Card::album).collect();
            footer.push(self.shelf_title("home-albums-all", "Saved albums", Some(Route::Library(LibraryTab::Albums)), cx));
            footer.push(self.grid("home-albums", cards, Some(1), cx));
        }
        if !self.library.artists.is_empty() {
            let cards = self.library.artists.iter().map(|a| self.artist_card(a)).collect();
            footer.push(self.shelf_title("home-artists-all", "Artists you follow", Some(Route::Library(LibraryTab::Artists)), cx));
            footer.push(self.grid("home-artists", cards, Some(1), cx));
        }
        if !self.library.mixes.is_empty() {
            let cards = self.library.mixes.iter().map(Card::playlist).collect();
            footer.push(self.shelf_title("home-mixes-all", "Made for you", None, cx));
            footer.push(self.grid("home-mixes", cards, Some(1), cx));
        }
        self.page_frame("page-home", head, rows, footer, None)
    }

    // Album, playlist and artist pages share a header: art, a small kind
    // label, the title, and a line of facts

    #[allow(clippy::too_many_arguments)]
    /// The header art's size: smaller when the page is narrow (a small
    /// window, or the queue open), so the title and facts keep room
    pub fn header_art(&self) -> f32 {
        if self.content_width() < NARROW { 148. } else { HEADER }
    }

    #[allow(clippy::too_many_arguments)]
    fn collection_header(
        &mut self,
        art: AnyElement,
        kind: &str,
        title: &str,
        facts: AnyElement,
        description: Option<String>,
        context: Option<String>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let playing_here = context.is_some() && self.now.context_uri == context;
        let is_playing = playing_here && self.now.playing;
        // One hero size (a step down in a narrow window); long titles wrap
        // to two lines
        let narrow = self.content_width() < NARROW;
        let title_size = if narrow { 32. } else { 40. };
        let head = div()
            .flex()
            .items_end()
            .gap(px(28.))
            .pb(px(4.))
            .child(art)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    // The facts line's baseline sits on the art's bottom edge
                    // (its 20 pt line box hangs ~4 pt below the baseline)
                    .mb(px(-4.))
                    .when(!kind.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(MUTED))
                                .child(kind.to_uppercase()),
                        )
                    })
                    .child(
                        div()
                            .mt(px(6.))
                            .text_size(px(title_size))
                            .line_height(px(if narrow { 36. } else { 44. }))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(INK))
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(title.to_string()),
                    )
                    .when_some(description.filter(|d| !d.is_empty()), |d, desc| {
                        d.child(div().mt(px(8.)).text_size(px(13.5)).line_height(px(20.)).text_color(c(DIM)).line_clamp(2).text_ellipsis().child(desc))
                    })
                    .child(div().mt(px(10.)).h(px(20.)).min_w_0().flex().items_center().child(facts)),
            );
        // An empty playlist has nothing to play or queue: the actions show
        // but don't answer
        let empty = self.page_track_count() == 0 && !playing_here;
        let actions = div()
            .mt(px(20.))
            .mb(px(22.))
            .flex()
            .items_center()
            .gap(px(14.))
            .when(empty, |d| d.opacity(0.4))
            .child(play_button("page-play", is_playing, 48.).on_click(cx.listener(move |this, _, _, cx| {
                if playing_here {
                    this.send(markify_core::player::Command::Toggle);
                } else {
                    this.play_row(0, cx);
                }
            })))
            // Grey when off, as in the bar
            .child(
                toggle_button("page-shuffle", "icons/shuffle.svg", 36., self.now.shuffle).on_click(cx.listener(move |this, _, _, _| {
                    if !empty {
                        this.send(markify_core::player::Command::Shuffle(!this.now.shuffle))
                    }
                })),
            )
            // The whole page to the front or back of the queue: glyphs the
            // size and grey of the shuffle beside them, at the same spacing
            .child(
                icon_button("page-next", PLAY_NEXT_ICON, 36.)
                    .tooltip(tip("Play all next  ⌥↩"))
                    .on_click(cx.listener(|this, _, _, cx| this.place_page(Placement::Next, cx))),
            )
            .child(
                icon_button("page-queue", ADD_TO_QUEUE_ICON, 36.)
                    .tooltip(tip("Add all to queue  ⇧↩"))
                    .on_click(cx.listener(|this, _, _, cx| this.place_page(Placement::Last, cx))),
            );
        vec![head.into_any_element(), actions.into_any_element()]
    }

    /// "Artist · 2019 · 12 songs, 47 min": the artist links to their page
    fn facts(&mut self, lead: Option<(String, Option<String>)>, rest: Vec<String>, cx: &mut Context<Self>) -> AnyElement {
        // One line: the lead (a long list of artists) gives way with an
        // ellipsis, the counts after it never do
        let mut line = div().flex().items_center().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(13.5)).text_color(c(DIM));
        let mut first = true;
        if let Some((name, uri)) = lead {
            line = line.child(
                div()
                    .id("facts-lead")
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(STRONG))
                    .when_some(uri, |d, uri| {
                        d.cursor_pointer()
                            .hover(|s| s.text_color(c(INK)))
                            .on_click(cx.listener(move |this, _, _, cx| this.navigate(Route::Artist(uri.clone()), cx)))
                    })
                    .child(name),
            );
            first = false;
        }
        for item in rest {
            if !first {
                line = line.child(div().flex_none().px(px(7.)).text_color(c(HINT)).child("·"));
            }
            first = false;
            // The lead gives way first, then a long fact (genres). Short
            // ones (a year, the counts) never shrink: "4 hr 30…" says less
            // than the artist list losing a name
            let fact = div().child(item.clone());
            line = line.child(if item.chars().count() > 24 { fact.flex_shrink(0.5).min_w_0().truncate() } else { fact.flex_none() });
        }
        line.into_any_element()
    }

    fn render_album(&mut self, album: Rc<Album>, cx: &mut Context<Self>) -> AnyElement {
        let (image, color) = self.cover(&album.art, HEADER, cx);
        let tint = color.map(art_tint);
        let total: u64 = album.tracks.iter().map(|t| t.duration_ms).sum();
        let mut rest = Vec::new();
        if let Some(y) = album.year {
            rest.push(y.to_string());
        }
        rest.push(format!("{}, {}", fmt_count(album.tracks.len(), "song", "songs"), fmt_total(total)));
        if all_explicit(&album.tracks) {
            rest.push("Explicit".into());
        }
        let lead = album.artists.first().map(|a| (album.artist_names(), Some(a.uri.clone())));
        let facts = self.facts(lead, rest, cx);
        let header = self.collection_header(
            artwork(image, color, self.header_art()).into_any_element(),
            album.kind.label(),
            &album.name,
            facts,
            None,
            Some(album.uri.clone()),
            cx,
        );
        // Several artists on one album: show who's on each track
        let various = album.tracks.iter().any(|t| t.artists != album.artists);
        let _ = various;
        let main: Vec<String> = album.artists.iter().map(|a| a.uri.clone()).collect();
        let rows = self.track_rows("album-track", &album.tracks, Rows::Album(main), cx);
        let footer = album
            .label
            .clone()
            .map(|l| {
                vec![div()
                    .mt(px(28.))
                    .text_size(px(12.))
                    .text_color(c(HINT))
                    .child(match album.year {
                        Some(y) => format!("℗ {y} {l}"),
                        None => l,
                    })
                    .into_any_element()]
            })
            .unwrap_or_default();
        self.page_frame("page-album", header, rows, footer, tint)
    }

    fn render_playlist(&mut self, playlist: Rc<Playlist>, cx: &mut Context<Self>) -> AnyElement {
        let liked = playlist.uri == LIKED_SONGS;
        let (art, tint) = if liked {
            let (cover, color) = self.liked_cover(self.header_art(), cx);
            (cover, Some(art_tint(color.unwrap_or(ACCENT))))
        } else {
            let (image, color) = self.cover(&playlist.art, HEADER, cx);
            (artwork(image, color, self.header_art()).into_any_element(), color.map(art_tint))
        };
        let total: u64 = playlist.tracks.iter().map(|t| t.duration_ms).sum();
        let facts = self.facts(
            Some((playlist.owner.clone(), None)),
            // Not "0 songs, 0 min"
            vec![if playlist.tracks.is_empty() {
                "No songs yet".to_string()
            } else {
                format!("{}, {}", fmt_count(playlist.tracks.len(), "song", "songs"), fmt_total(total))
            }],
            cx,
        );
        let mut header = self.collection_header(
            art,
            if liked { "" } else { "Playlist" },
            &playlist.name,
            facts,
            Some(playlist.description.clone()),
            Some(playlist.uri.clone()),
            cx,
        );
        // The mirror's copy: say so quietly, with a way to ask again
        let stale = self.page_stale.clone();
        if let Some(why) = &stale {
            let reason = match why {
                crate::session::Problem::Other(_) => String::new(),
                p => format!(" ({})", p.in_sentence()),
            };
            header.push(
                div()
                    .mt(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .text_color(c(LABEL))
                    .child(svg().path(super::states::problem_icon(why)).size(px(14.)).flex_none().text_color(c(META)))
                    .child(div().truncate().child(format!("Couldn't refresh from Spotify{reason}")))
                    .child(text_action("stale-retry", "Try again", true, Box::new(cx.listener(|this, _, _, cx| this.reload_page(cx)))).ml(px(-2.)))
                    .into_any_element(),
            );
        }
        let rows = self.track_rows("playlist-track", &playlist.tracks, Rows::List, cx);
        let footer = if playlist.tracks.is_empty() {
            // The facts already say it's empty: say how that changes (or,
            // from the mirror with nothing in it, that Spotify won't say)
            let hint = if let Some(why) = &stale {
                stale_empty_hint(why)
            } else if liked {
                "Songs you like in Spotify show up here."
            } else {
                "Songs added to this playlist in Spotify show up here."
            };
            vec![div().pt(px(24.)).text_size(px(13.5)).text_color(c(LABEL)).child(hint).into_any_element()]
        } else {
            vec![]
        };
        self.page_frame("page-playlist", header, rows, footer, tint)
    }

    fn render_artist(&mut self, page: Rc<ArtistPage>, cx: &mut Context<Self>) -> AnyElement {
        let a = &page.artist;
        let (image, color) = self.cover(&a.art, HEADER, cx);
        let tint = color.map(art_tint);
        // The owner's relation to the artist first; Spotify's numbers only
        // when there is none
        let (liked_n, list) = self.artist_tracks(&page);
        let liked_total = self.library.liked.iter().filter(|t| t.artists.iter().any(|x| x.uri == a.uri)).count();
        let saved = self.library.albums.iter().filter(|al| al.artists.iter().any(|x| x.uri == a.uri)).count();
        let following = self.library.artists.iter().any(|x| x.uri == a.uri);
        let mut rest = Vec::new();
        if liked_total > 0 {
            rest.push(fmt_count(liked_total, "liked song", "liked songs"));
        }
        if saved > 0 {
            rest.push(fmt_count(saved, "saved album", "saved albums"));
        }
        if following {
            rest.push("Following".into());
        }
        if rest.is_empty() {
            if let Some(f) = a.followers {
                rest.push(format!("{} followers", thousands(f)));
            }
            if !a.genres.is_empty() {
                rest.push(a.genres.join(", "));
            }
        }
        let facts = self.facts(None, rest, cx);
        let mut header = self.collection_header(
            artist_picture(image, color, self.header_art()).into_any_element(),
            "Artist",
            &a.name,
            facts,
            None,
            Some(a.uri.clone()),
            cx,
        );
        // Your liked songs by them: one card that opens them in place (or,
        // opened, their rows then Popular as one list, so the keyboard and
        // the queue verbs walk both; Popular's label rides on its first row)
        let mut rows = self.track_rows("artist-top", &list, Rows::Artist(vec![a.uri.clone()]), cx);
        if liked_n > 0 {
            let heading = format!("Your liked songs by {}", a.name);
            let action = text_action(
                "artist-liked-all",
                "Show fewer",
                false,
                Box::new(cx.listener(|this, _, _, cx| {
                    this.artist_liked_all = false;
                    this.sel.clear();
                    cx.notify();
                })),
            );
            header.push(section_row().mt(px(32.)).mb(px(8.)).child(div().flex_1().child(heading)).child(trailing_actions().child(action)).into_any_element());
        } else {
            if liked_total > 0 {
                header.push(self.artist_liked_card(&page, liked_total, cx));
            }
            if !rows.is_empty() {
                header.push(self.shelf_title("artist-popular", "Popular", None, cx));
            }
        }
        // The cards above the songs (the liked-songs card); the albums' after them
        self.cards_above = self.cards.len();
        if liked_n > 0 && rows.len() > liked_n {
            let first = rows.remove(liked_n);
            let label = self.shelf_title("artist-popular", "Popular", None, cx);
            rows.insert(liked_n, div().child(label).child(first).into_any_element());
        }
        let mut footer = Vec::new();
        // More popular songs, when there are more
        let popular_shown = list.len() - liked_n;
        let popular_all = page.top_tracks.iter().filter(|t| !list[..liked_n].iter().any(|l| l.uri == t.uri)).count();
        if self.artist_more || popular_all > popular_shown {
            let more = self.artist_more;
            footer.push(
                div()
                    .pt(px(6.))
                    .ml(px(-BUTTON_PAD))
                    .child(text_action(
                        "artist-more",
                        if more { "Show less" } else { "Show more" },
                        false,
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.artist_more = !more;
                            cx.notify();
                        })),
                    ))
                    .into_any_element(),
            );
        }
        if !page.albums.is_empty() {
            footer.push(self.shelf_title("artist-albums-title", "Albums", None, cx));
            let cards = page.albums.iter().map(Card::album).collect();
            footer.push(self.grid("artist-albums", cards, None, cx));
        }
        if !page.singles.is_empty() {
            footer.push(self.shelf_title("artist-singles-title", "Singles and EPs", None, cx));
            let cards = page.singles.iter().map(Card::album).collect();
            footer.push(self.grid("artist-singles", cards, None, cx));
        }
        self.page_frame("page-artist", header, rows, footer, tint)
    }

    /// An artist page's songs: the owner's liked songs by them once their
    /// card is opened (none before: the card stands for them), then their
    /// popular songs not already listed (5, or 10 after "Show more"), so
    /// the discography shows without scrolling far. Returns how many are
    /// liked ones.
    pub fn artist_tracks(&self, page: &ArtistPage) -> (usize, Vec<Track>) {
        let liked = if self.artist_liked_all { liked_by(&self.library.liked, &page.artist.uri) } else { Vec::new() };
        let n = liked.len();
        let popular = if self.artist_more { 10 } else { 5 };
        let mut list = liked;
        list.extend(page.top_tracks.iter().filter(|t| !list.iter().any(|l| l.uri == t.uri)).take(popular).cloned().collect::<Vec<_>>());
        (n, list)
    }

    /// The artist page's "Liked songs" card: their picture with a heart,
    /// how many, and a play button (on hover, under the keyboard's cursor,
    /// or as pause while they play). Clicking opens the songs in place.
    fn artist_liked_card(&mut self, page: &ArtistPage, count: usize, cx: &mut Context<Self>) -> AnyElement {
        let a = &page.artist;
        let target = CardTarget::ArtistLiked(a.uri.clone());
        let (on, probe) = self.card_slot_for(target.clone());
        let (image, color) = self.cover(&a.art, LIKED_CARD_ART, cx);
        let peek = (self.art.peek(&a.art, ROW_ART), self.art.color(&a.art));
        let liked = liked_by(&self.library.liked, &a.uri);
        // Playing from here: the artist is the context and the song is one of these
        let current = self.now.context_uri.as_deref() == Some(a.uri.as_str()) && liked.iter().any(|t| self.now.is_current(&t.uri));
        let playing = current && self.now.playing;
        let width = self.content_width().min(360.);
        let badge = div()
            .absolute()
            .right(px(-3.))
            .bottom(px(-3.))
            .size(px(22.))
            .rounded_full()
            .bg(c(ACCENT))
            .border_2()
            .border_color(c(BG))
            .flex()
            .items_center()
            .justify_center()
            .child(svg().path("icons/heart-fill.svg").size(px(10.)).text_color(c(ON_ACCENT)));
        let cover = div().relative().flex_none().child(artist_picture(image, color, LIKED_CARD_ART)).child(badge);
        let verb = |n: usize, icon: &'static str, hint: &'static str, placement: Placement, target: CardTarget, cx: &mut Context<Self>| {
            glyph_button(("artist-liked-verb", n), icon, 20., CARD_GLYPH).tooltip(tip(hint)).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.place_card(target.clone(), placement, cx)
            }))
        };
        let subtitle = format!("{} by {}", fmt_count(count, "song", "songs"), a.name);
        let text = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(div().truncate().text_size(px(14.)).text_color(c(STRONG)).child("Liked songs"))
            .child(
                div()
                    .relative()
                    .h(px(18.))
                    .child(div().truncate().text_size(px(12.5)).text_color(c(META)).group_hover(CARD_GROUP, |s| s.invisible()).child(subtitle))
                    // Hover: the subtitle gives way to the queue verbs
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .ml(px(-(20. - CARD_GLYPH) / 2.))
                            .invisible()
                            .group_hover(CARD_GROUP, |s| s.visible())
                            .child(verb(0, PLAY_NEXT_ICON, "Play next  ⌥↩", Placement::Next, target.clone(), cx))
                            .child(verb(1, ADD_TO_QUEUE_ICON, "Add to queue  ⇧↩", Placement::Last, target.clone(), cx)),
                    ),
            );
        let play_target = target.clone();
        let play = play_button("artist-liked-play", playing, LIKED_CARD_PLAY)
            .when(!playing && !on, |d| d.invisible().group_hover(CARD_GROUP, |s| s.visible()))
            .tooltip(tip(if playing { "Pause" } else { "Play" }))
            .on_click(cx.listener(move |this, _, _, cx| {
                // The card underneath opens; the button only plays
                cx.stop_propagation();
                if current {
                    this.send(Command::Toggle);
                } else {
                    this.place_card(play_target.clone(), Placement::Now, cx);
                }
            }));
        let (open, menu) = (target.clone(), target);
        let name = format!("Liked songs by {}", a.name);
        div()
            .id("artist-liked-card")
            .relative()
            .mt(px(28.))
            .w(px(width))
            .p(px(10.))
            .pr(px(14.))
            .flex()
            .items_center()
            .gap(px(14.))
            .rounded(px(10.))
            .bg(c(if on { HOVER } else { PILL }))
            .hover(|s| s.bg(c(ROW)))
            .cursor_pointer()
            .group(CARD_GROUP)
            .children(probe)
            .child(cover)
            .child(text)
            .child(play)
            .when(on, |d| d.child(cursor_ring(10.)))
            .on_drag(DraggedTracks(liked), move |d: &DraggedTracks, _, _, cx| {
                cx.new(|_| DragPreview { label: name.clone().into(), covers: vec![peek.clone()], count: d.0.len() })
            })
            .on_click(cx.listener(move |this, _, _, cx| this.open_card(open.clone(), cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.card_menu(menu.clone(), ev.position, cx)))
            .into_any_element()
    }

    // Search

    fn render_search(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let input = self.search.input.clone();
        let query = input.read(cx).value().trim().to_string();
        let has_query = !query.is_empty();
        // The field is the page's title row: the query at title size, no box
        let field = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .h(px(TOP_ROW))
            // The glyph lights while the field has the keyboard
            .child(svg().path("icons/search.svg").size(px(20.)).flex_none().text_color(c(if self.search.focused { ACCENT } else { QUIET })))
            .child(
                div()
                    .flex_1()
                    .text_size(px(24.))
                    .line_height(px(30.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(INK))
                    .child(gpui_kit::base::Input::new(&input))
                    .child(self.search.caret.clone()),
            )
            // With a query: a quiet × that empties the field (and keeps it
            // focused); without one, the key that brings you here
            .when(!has_query, |d| d.child(key_hint("⌘F")))
            .when(has_query, |d| {
                d.child(
                    div()
                        .id("search-clear")
                        .size(px(26.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(7.))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(HOVER)))
                        .tooltip(tip("Clear"))
                        .child(svg().path("icons/x.svg").size(px(14.)).text_color(c(DIM)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            let input = this.search.input.clone();
                            input.update(cx, |s, cx| {
                                s.set_value("", window, cx);
                                s.focus(window, cx);
                            });
                            this.run_search(String::new(), cx);
                        })),
                )
            })
            .child(key_hint("esc"));
        let mut header = vec![field.into_any_element()];
        // The owner's library first, as they type, before the catalog answers
        let local = self.library_matches(&query);
        let has_local = !local.is_empty();
        if has_local {
            header.push(self.shelf_title("search-library", "In your library", None, cx));
            header.push(self.tiles("search-local", local.into_iter().take(8).collect(), cx));
        }
        // The tiles come before the songs; the cards after them
        self.cards_above = self.cards.len();
        if let Some(problem) = self.search.problem.clone().filter(|_| !query.is_empty()) {
            // What's in the library still shows; the catalog part says why it's missing
            let line = div()
                .pt(px(28.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.5))
                .text_color(c(LABEL))
                .child(format!("Couldn't search Spotify: {}", problem.in_sentence().trim_start_matches("you're ")))
                .child(
                    text_action("search-retry", "Try again", true, Box::new(cx.listener(move |this, _, _, cx| {
                        let q = this.search.input.read(cx).value().trim().to_string();
                        this.run_search(q, cx)
                    })))
                    .ml(px(-2.)),
                );
            // The library's songs still list (↩ and ↓ reach them), with
            // the note under them
            let (liked_n, tracks) = self.search_tracks();
            if liked_n == 0 {
                header.push(line.into_any_element());
                return self.page_frame("page-search", header, vec![], vec![], None);
            }
            header.push(self.shelf_title("search-liked", self.search_mine_label(), None, cx));
            let rows = self.track_rows("search-track", &tracks[..liked_n], Rows::List, cx);
            return self.page_frame("page-search", header, rows, vec![line.into_any_element()], None);
        }
        // Liked songs that match come first, then Spotify's
        let (liked_n, tracks) = self.search_tracks();
        let Some(results) = self.search.results.clone() else {
            if liked_n > 0 {
                header.push(self.shelf_title("search-liked", self.search_mine_label(), None, cx));
                let rows = self.track_rows("search-track", &tracks, Rows::List, cx);
                // Spotify's part is on its way, under its own label
                let mut footer = Vec::new();
                if self.search.loading {
                    footer.push(self.shelf_title("search-spotify", "From Spotify", None, cx));
                    footer.push(super::states::breathing("search-ghost", self.ghost_rows(true)));
                }
                return self.page_frame("page-search", header, rows, footer, None);
            }
            if self.search.loading && !query.is_empty() {
                // Spotify's answer is on its way: rows in their shapes
                let ghosts = div().pt(px(if has_local { 32. } else { 28. })).child(self.ghost_rows(true));
                header.push(super::states::breathing("search-ghost", ghosts));
            } else if !self.search.loading {
                header.push(
                    div().pt(px(28.)).text_size(px(13.5)).text_color(c(LABEL)).child("Find songs, albums, artists and playlists.").into_any_element(),
                );
            }
            return self.page_frame("page-search", header, vec![], vec![], None);
        };
        if results.is_empty() && !has_local && liked_n == 0 {
            header.push(
                div()
                    .pt(px(28.))
                    .text_size(px(13.5))
                    .text_color(c(LABEL))
                    .child(format!("Nothing found for “{}”.", results.query))
                    .into_any_element(),
            );
            return self.page_frame("page-search", header, vec![], vec![], None);
        }
        let mut rows = Vec::new();
        if !tracks.is_empty() {
            let spotify = if has_local || liked_n > 0 { "From Spotify" } else { "Songs" };
            header.push(self.shelf_title("search-songs", if liked_n > 0 { self.search_mine_label() } else { spotify }, None, cx));
            rows = self.track_rows("search-track", &tracks, Rows::List, cx);
            // Spotify's part gets its own label, above its first row
            if liked_n > 0 && rows.len() > liked_n {
                let first = rows.remove(liked_n);
                let label = self.shelf_title("search-spotify", spotify, None, cx);
                rows.insert(liked_n, div().child(label).child(first).into_any_element());
            }
        }
        let mut footer = Vec::new();
        if !results.artists.is_empty() {
            footer.push(self.shelf_title("search-artists", "Artists", None, cx));
            let cards = results.artists.iter().map(Card::artist).collect();
            footer.push(self.grid("search-artist", cards, Some(1), cx));
        }
        if !results.albums.is_empty() {
            footer.push(self.shelf_title("search-albums", "Albums", None, cx));
            let cards = results.albums.iter().map(Card::album).collect();
            footer.push(self.grid("search-album", cards, Some(1), cx));
        }
        if !results.playlists.is_empty() {
            footer.push(self.shelf_title("search-playlists", "Playlists", None, cx));
            let cards = results.playlists.iter().map(|p| self.playlist_card(p)).collect();
            footer.push(self.grid("search-playlist", cards, Some(1), cx));
        }
        self.page_frame("page-search", header, rows, footer, None)
    }
}

impl MarkifyApp {
    /// Note a card as it's drawn (j/k walk them in this order). True when
    /// it holds the keyboard's cursor, with a probe that scrolls it into
    /// view after a key moved the cursor there.
    pub fn card_slot(&mut self, route: &Route) -> (bool, Option<AnyElement>) {
        self.card_slot_for(CardTarget::Page(route.clone()))
    }

    /// `card_slot` for any card, not only a page's
    pub fn card_slot_for(&mut self, target: CardTarget) -> (bool, Option<AnyElement>) {
        let k = self.cards.len();
        self.cards.push(target);
        // Cards have the keys only on a page without song rows (j/k walk
        // those otherwise): no ghost highlight once a search's songs land
        let on = card_has_keys(self.card_cursor, k, self.area == Area::Page, self.rows_hold_keys());
        if !on {
            return (false, None);
        }
        let (pending, scroll, anchor) = (self.card_scroll.clone(), self.scroll.clone(), self.key_anchor.clone());
        let probe = canvas(
            move |bounds, window, _| {
                anchor.set(bounds);
                if !pending.replace(false) {
                    return;
                }
                let view = scroll.bounds();
                // Clear of the top band (and the mini header) and the foot fade
                let (top, bottom) = (view.top() + px(DRAG_BAND + PAGE_TOP + 40.), view.bottom() - px(32.));
                let mut offset = scroll.offset();
                if bounds.bottom() > bottom {
                    offset.y -= bounds.bottom() - bottom;
                } else if bounds.top() < top {
                    offset.y = (offset.y + (top - bounds.top())).min(px(0.));
                } else {
                    return;
                }
                scroll.set_offset(offset);
                window.refresh();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element();
        (true, Some(probe))
    }

    /// j / k on a page of cards (no song rows): move the card cursor
    pub fn step_card(&mut self, delta: i32, cx: &mut Context<Self>) {
        let n = self.cards.len();
        if n == 0 {
            return;
        }
        self.card_cursor = Some(next_card(self.card_cursor, delta, n));
        self.card_scroll.set(true);
        cx.notify();
    }

    /// Over the owner's songs in search: the mirror searches the whole
    /// library, the fallback only the liked songs in memory
    fn search_mine_label(&self) -> &'static str {
        if self.search.mine.is_some() {
            "Your songs"
        } else {
            "Your liked songs"
        }
    }

    /// The owner's playlists, saved albums and followed artists that match a
    /// search: every word of the query starts a word of the name (or of the
    /// album's artists / the playlist's owner)
    pub fn library_matches(&self, query: &str) -> Vec<Card> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return vec![];
        }
        let hit = |name: &str, also: &str| word_match(&words, name, also);
        let mut found: Vec<(u8, Card)> = Vec::new();
        let lib = &self.library;
        if hit("Liked Songs", "").is_some() {
            found.push((0, Card::liked(self.library.liked_count)));
        }
        for p in &lib.playlists {
            if let Some(r) = hit(&p.name, &p.owner) {
                found.push((r, self.playlist_card(p)));
            }
        }
        for a in &lib.albums {
            if let Some(r) = hit(&a.name, &a.artist_names()) {
                found.push((r, Card::album(a)));
            }
        }
        for a in &lib.artists {
            if let Some(r) = hit(&a.name, "") {
                found.push((r, Card::artist(a)));
            }
        }
        found.sort_by_key(|(r, _)| *r);
        found.into_iter().map(|(_, c)| c).collect()
    }
}

/// The keyboard cursor on a card: the accent ring Flint draws round
/// focus, laid over the card so it doesn't shift the layout
pub fn cursor_ring(radius: f32) -> Div {
    div().absolute().inset_0().rounded(px(radius)).border_2().border_color(c(ACCENT))
}

/// Where j (`delta` 1) or k (-1) takes the card cursor among `n` cards: in
/// from the first or the last, then one at a time, stopping at the ends
pub fn next_card(cursor: Option<usize>, delta: i32, n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    match cursor {
        None if delta > 0 => 0,
        None => n.saturating_sub(1),
        Some(k) => (k as i64 + delta as i64).clamp(0, n as i64 - 1) as usize,
    }
}

/// Liked Songs as a grid card
fn liked_card(id: impl Into<ElementId>, cover: AnyElement, title: String, subtitle: String) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(3.))
        .rounded(px(10.))
        .cursor_pointer()
        .hover(|s| s.bg(c(ROW)))
        .child(div().mb(px(9.)).child(cover))
        .child(div().truncate().text_size(px(14.)).text_color(c(STRONG)).child(title))
        .child(div().truncate().text_size(px(12.5)).text_color(c(META)).child(subtitle))
}

/// The owner's liked songs by the artist `uri`, in Liked Songs' order:
/// what the artist page's liked-songs card plays and queues, and what it
/// lists once opened
pub fn liked_by(liked: &[Track], uri: &str) -> Vec<Track> {
    liked.iter().filter(|t| t.artists.iter().any(|x| x.uri == uri)).cloned().collect()
}

/// 1234567 → "1,234,567"
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Every song explicit (and more than one): the album says it once
pub fn all_explicit(tracks: &[Track]) -> bool {
    tracks.len() > 1 && tracks.iter().all(|t| t.explicit)
}

/// Every query word starts a word of `name` or of `also` (the artist or
/// owner). `Some(0)` when the name alone matches, `Some(1)` when it took
/// `also`; names that match outright rank first.
pub fn word_match(words: &[String], name: &str, also: &str) -> Option<u8> {
    let split = |s: &str| -> Vec<String> { s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect() };
    let (name_words, also_words) = (split(name), split(also));
    let mut in_name = true;
    for q in words {
        if name_words.iter().any(|w| w.starts_with(q.as_str())) {
            continue;
        }
        if also_words.iter().any(|w| w.starts_with(q.as_str())) {
            in_name = false;
            continue;
        }
        return None;
    }
    Some(if in_name { 0 } else { 1 })
}

/// A query's words, lowercased, for `word_marks`
pub fn query_words(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// The byte ranges of `text` where a word of the query starts a word
/// (ignoring case), joined where they touch
pub fn word_marks(words: &[String], text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    if words.is_empty() {
        return out;
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (i, &(start, _)) in chars.iter().enumerate() {
        if i > 0 && chars[i - 1].1.is_alphanumeric() {
            continue;
        }
        // The longest word that matches here
        let mut best: Option<usize> = None;
        for w in words {
            let mut end = start;
            let mut it = chars[i..].iter();
            let fits = w.chars().all(|wc| match it.next() {
                Some(&(b, ch)) if ch.to_lowercase().eq(std::iter::once(wc)) => {
                    end = b + ch.len_utf8();
                    true
                }
                _ => false,
            });
            if fits && best.is_none_or(|e| end > e) {
                best = Some(end);
            }
        }
        if let Some(end) = best {
            match out.last_mut() {
                Some(r) if r.end >= start => r.end = r.end.max(end),
                _ => out.push(start..end),
            }
        }
    }
    out
}

/// Whether card `k` wears the keyboard's cursor (not while a song row
/// holds it)
pub(crate) fn card_has_keys(cursor: Option<usize>, k: usize, on_page: bool, rows_hold: bool) -> bool {
    cursor == Some(k) && on_page && !rows_hold
}

/// Where j / k goes on a page whose cards follow its song rows (Search)
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Walk {
    /// Among the rows, as on any page
    Rows,
    /// Back up from the first card onto this row
    Row(usize),
    Card(usize),
}

/// `cards` in all, the first `above` drawn above the rows (Search's "In
/// your library" tiles) and the rest below; `row` is the row cursor,
/// `card` the card cursor when no row has it. Down from the last song
/// goes into the cards below, up from the first into those above.
pub(crate) fn walk(rows: usize, above: usize, cards: usize, row: Option<usize>, card: Option<usize>, delta: i32) -> Walk {
    let above = above.min(cards);
    // A card cursor left over from cards no longer drawn counts for nothing
    let card = card.filter(|&k| k < cards);
    match (card, row) {
        // Above the songs: back down onto the first one past the last tile
        (Some(k), _) if k < above => match k as i64 + delta as i64 {
            next if next >= above as i64 && rows > 0 => Walk::Row(0),
            next => Walk::Card(next.clamp(0, above as i64 - 1) as usize),
        },
        // Below them: back up onto the last one past the first card
        (Some(k), _) => match k as i64 + delta as i64 {
            next if next < above as i64 && rows > 0 => Walk::Row(rows - 1),
            next => Walk::Card(next.clamp(above as i64, cards as i64 - 1) as usize),
        },
        (None, Some(i)) if delta > 0 && i + 1 >= rows && cards > above => Walk::Card(above),
        (None, Some(0)) if delta < 0 && above > 0 => Walk::Card(above - 1),
        _ => Walk::Rows,
    }
}

/// An empty playlist from the mirror while Spotify can't be asked: why
/// there are no songs depends on why Spotify didn't answer
pub(crate) fn stale_empty_hint(why: &crate::session::Problem) -> &'static str {
    use crate::session::Problem;
    match why {
        Problem::Offline | Problem::RateLimited(_) | Problem::SignedOut => "Its songs show up once Spotify can be reached.",
        _ => "Spotify doesn't list this playlist's tracks here.",
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_card_cursor_goes_dark_once_song_rows_have_the_keys() {
        use super::card_has_keys;
        assert!(card_has_keys(Some(0), 0, true, false));
        assert!(!card_has_keys(Some(0), 0, true, true), "a song row has the cursor");
        assert!(!card_has_keys(Some(0), 0, false, false), "the queue has the keys");
        assert!(!card_has_keys(Some(1), 0, true, false));
    }

    #[test]
    fn search_walks_from_its_songs_into_its_cards_and_back() {
        use super::{walk, Walk};
        // 3 songs, 4 cards below them
        assert_eq!(walk(3, 0, 4, Some(1), None, 1), Walk::Rows, "among the songs");
        assert_eq!(walk(3, 0, 4, Some(2), None, 1), Walk::Card(0), "past the last song: the first card");
        assert_eq!(walk(3, 0, 4, None, Some(0), 1), Walk::Card(1));
        assert_eq!(walk(3, 0, 4, None, Some(3), 1), Walk::Card(3), "stops at the last card");
        assert_eq!(walk(3, 0, 4, None, Some(2), -1), Walk::Card(1));
        assert_eq!(walk(3, 0, 4, None, Some(0), -1), Walk::Row(2), "up from the first card: the last song");
        assert_eq!(walk(3, 0, 0, Some(2), None, 1), Walk::Rows, "no cards: stay on the songs");
        assert_eq!(walk(3, 0, 4, Some(0), None, -1), Walk::Rows, "nothing above: stay on the first song");
        // Two library tiles above the 3 songs, 4 cards below
        assert_eq!(walk(3, 2, 6, Some(0), None, -1), Walk::Card(1), "up from the first song: the last tile");
        assert_eq!(walk(3, 2, 6, None, Some(1), -1), Walk::Card(0));
        assert_eq!(walk(3, 2, 6, None, Some(0), -1), Walk::Card(0), "stops at the first tile");
        assert_eq!(walk(3, 2, 6, None, Some(1), 1), Walk::Row(0), "down from the last tile: the first song");
        assert_eq!(walk(3, 2, 6, Some(2), None, 1), Walk::Card(2), "past the last song: the first card below");
        assert_eq!(walk(3, 2, 6, None, Some(2), -1), Walk::Row(2));
        assert_eq!(walk(3, 2, 2, Some(2), None, 1), Walk::Rows, "tiles only: down stays on the songs");
        // A card cursor with no cards drawn (or fewer than it points at)
        assert_eq!(walk(3, 0, 0, None, Some(0), 1), Walk::Rows);
        assert_eq!(walk(3, 0, 0, None, Some(2), -1), Walk::Rows);
        assert_eq!(walk(3, 1, 2, None, Some(5), 1), Walk::Rows);
    }

    #[test]
    fn an_empty_stale_playlist_says_why_by_the_problem() {
        use crate::session::Problem;
        assert!(super::stale_empty_hint(&Problem::Offline).contains("once Spotify can be reached"));
        assert!(super::stale_empty_hint(&Problem::RateLimited(None)).contains("once Spotify can be reached"));
        assert!(super::stale_empty_hint(&Problem::Other("403".into())).contains("doesn't list"));
    }

    #[::core::prelude::v1::test]
    fn an_album_says_explicit_once_only_when_every_song_is() {
        use markify_core::model::{AlbumRef, Art, Track};
        let t = |explicit| Track {
            uri: String::new(),
            name: String::new(),
            artists: vec![],
            album: AlbumRef { uri: String::new(), name: String::new(), art: Art::None },
            duration_ms: 1,
            explicit,
            track_number: 1,
            disc_number: 1,
            playable: true,
        };
        assert!(super::all_explicit(&[t(true), t(true)]));
        assert!(!super::all_explicit(&[t(true), t(false)]));
        // A single keeps its mark on the row
        assert!(!super::all_explicit(&[t(true)]));
    }

    #[::core::prelude::v1::test]
    fn thousands_separators() {
        assert_eq!(super::thousands(0), "0");
        assert_eq!(super::thousands(999), "999");
        assert_eq!(super::thousands(1000), "1,000");
        assert_eq!(super::thousands(1234567), "1,234,567");
    }

    #[test]
    fn the_card_cursor_walks_and_stops_at_the_ends() {
        use super::next_card;
        assert_eq!(next_card(None, 1, 5), 0);
        assert_eq!(next_card(None, -1, 5), 4);
        assert_eq!(next_card(Some(3), 1, 5), 4);
        assert_eq!(next_card(Some(4), 1, 5), 4);
        assert_eq!(next_card(Some(0), -1, 5), 0);
        // The filter shrank the list under the cursor
        assert_eq!(next_card(Some(9), 1, 5), 4);
        // No cards at all: no panic
        assert_eq!(next_card(Some(0), 1, 0), 0);
        assert_eq!(next_card(None, -1, 0), 0);
    }

    #[test]
    fn search_marks_word_starts_only() {
        use super::{query_words, word_marks};
        let w = query_words("Deep fo");
        assert_eq!(word_marks(&w, "Deep Focus"), vec![0..4, 5..7]);
        assert!(word_marks(&w, "Sleepy Afoot").is_empty(), "the middle of a word isn't a match");
        assert_eq!(word_marks(&query_words("élan"), "Le Élan"), vec![3..8]);
        assert!(word_marks(&[], "Deep").is_empty());
    }
}
