//! The pages: Home (the owner's own library first), Library, an album, a
//! playlist, an artist, and Search.

use crate::app::*;
use crate::interact::*;
use crate::links::{album_route, Linked};
use crate::song_drag::DragRows;
use crate::views::overlays::DragPreview;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::art::{art_tint, artist_picture, artwork, Cover};
use hearth::music::*;
use hearth::px;
use hearth::theme::*;
use hearth::widgets::*;
use markify_core::local_files::LOCAL_FILES;
use markify_core::*;
use std::rc::Rc;

/// Smallest cover in a grid; columns are as many as fit
pub const MIN_CARD: f32 = 156.;
/// Space between grid covers (each card pads by half of it)
pub const CARD_GAP: f32 = 24.;

/// `items` in rows of `columns`, `gap` apart both ways. Not one wrapping
/// row: GPUI rounds every width to device pixels before layout, so items
/// whose widths add up to exactly the row's (`width / columns`) can come
/// out a device pixel too wide, and the last of the row wraps to a line of
/// its own (a one-row shelf grows a second row, a grid goes ragged).
pub fn grid_rows(items: Vec<AnyElement>, columns: usize, gap: f32) -> Div {
    let mut items = items.into_iter().peekable();
    let mut lines = Vec::new();
    while items.peek().is_some() {
        lines.push(div().flex().gap(px(gap)).children(items.by_ref().take(columns.max(1))));
    }
    div().flex().flex_col().gap(px(gap)).children(lines)
}

/// Header art (album, playlist, artist)
pub const HEADER: f32 = HEADER_ART;
/// Below this content width a page header's art and title step down
const NARROW: f32 = 600.;
/// Below this one the art stands above the title instead of beside it
/// (beside it, the title would have under 224 pt)
const STACKED: f32 = 400.;

/// How a collection page's header is laid out, in zoomed points
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeaderShape {
    pub art: f32,
    pub title: f32,
    pub line: f32,
    /// The art above the title, not beside it
    pub stacked: bool,
    /// The width the title and the facts have
    pub text: f32,
}

/// The header for a page `content` zoomed points wide, at `zoom` in a
/// window `window_h` points tall. Zoomed in, the art stops growing at 30%
/// of the window's height, the title at 8%.
pub fn header_shape(content: f32, window_h: f32, zoom: f32) -> HeaderShape {
    use hearth::zoom::cap;
    let (art, title, line) = if content < NARROW { (148., 32., 36.) } else { (HEADER, 40., 44.) };
    let stacked = content < STACKED;
    let art = art * cap(zoom, art, window_h * 0.3) / zoom;
    let art = if stacked { art.min(content * 0.6) } else { art }.floor();
    let t = cap(zoom, title, window_h * 0.08) / zoom;
    let text = if stacked { content } else { content - art - 28. };
    HeaderShape { art, title: title * t, line: (line * t).round(), stacked, text }
}

/// Roughly how wide `text` comes out in the facts line (13.5 pt, a little
/// generous, so a line that might not fit is split)
fn fact_width(text: &str) -> f32 {
    text.chars().count() as f32 * 13.5 * 0.56
}
/// A "·" and the room either side of it
const FACT_SEPARATOR: f32 = 7. * 2. + 5.;
/// What a fact that gives way (the lead, a long one) keeps of its width
const FACT_SHRUNK: f32 = 80.;
/// A fact longer than this gives way with an ellipsis; shorter ones (a
/// year, the counts) never do
const FACT_SHRINKS: usize = 24;

/// The facts in lines that fit `room`, given the widths of the lead and
/// the rest (already shrunk where they may shrink): whether the lead takes
/// a line of its own, and the indexes of the rest on each line (the first
/// line has the lead too, unless it's alone). No line starts with a "·"
/// and none is cut: a fact that doesn't fit starts the next line.
fn fact_lines(lead: Option<f32>, rest: &[f32], room: f32) -> (bool, Vec<Vec<usize>>) {
    let rest_w = rest.iter().sum::<f32>() + FACT_SEPARATOR * rest.len().saturating_sub(1) as f32;
    let alone = lead.is_some_and(|l| !rest.is_empty() && l + FACT_SEPARATOR + rest_w > room);
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut used = if alone { None } else { lead };
    if used.is_some() {
        lines.push(Vec::new());
    }
    for (i, w) in rest.iter().enumerate() {
        match (used, lines.last_mut()) {
            (Some(u), Some(line)) if u + FACT_SEPARATOR + w <= room => {
                used = Some(u + FACT_SEPARATOR + w);
                line.push(i);
            }
            _ => {
                lines.push(vec![i]);
                used = Some(*w);
            }
        }
    }
    (alone, lines)
}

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

/// A grid card's queue glyph buttons: as tall as the subtitle line and the
/// card padding under it allow, around a row's glyph
const GRID_ICON: f32 = 30.;
/// A tile's padding, and the air right of its hover glyphs
const TILE_PAD: f32 = 8.;
/// The fade before a tile's hover glyphs, where a long title gives way
const TILE_FADE: f32 = 24.;
/// The narrowest tile that takes the hover glyphs on its right: its
/// padding, art (48) and gap (12), then about 80 pt of title still to read
/// up to the fade's middle, the fade's other half, the glyphs and padding
const TILE_ROOMY: f32 = TILE_PAD + 48. + 12. + 80. + TILE_FADE + ROW_VERBS_W + TILE_PAD - TILE_FADE / 2.;
/// A narrower tile's glyph buttons, in its subtitle's line: the glyph a
/// step under a row's, the ground a little past the 17 pt line
const TILE_ICON: f32 = 26.;
const TILE_GLYPH: f32 = 16.;

/// What a card opens and queues: a page, or an artist's liked songs (which
/// open their own page, `Route::ArtistLiked`)
#[derive(Clone, Debug, PartialEq)]
pub enum CardTarget {
    Page(Route),
    /// The artist's URI
    ArtistLiked(String),
    /// A song among Search's recents (↩ plays it)
    Song(Box<Track>),
}

impl From<Route> for CardTarget {
    fn from(route: Route) -> Self {
        CardTarget::Page(route)
    }
}

/// The artist page's liked-songs card: its cover
const LIKED_CARD_ART: f32 = 56.;
/// The artist page's liked-songs card: its play button
const LIKED_CARD_PLAY: f32 = 40.;
/// How many cards share the row above an artist's Popular songs. The liked
/// songs' card is the only one, so it spans the page; a second card (saved
/// albums, say) would make this 2, each taking half
const ARTIST_CARDS_PER_ROW: usize = 1;
/// The space between those cards
const ARTIST_CARDS_GAP: f32 = 12.;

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
        // The artist first; the kind only when it isn't an album. No
        // artist known: the kind alone (no stray separator), or nothing
        let artists = a.artist_names();
        let subtitle = match a.kind {
            AlbumKind::Album => artists,
            kind if artists.is_empty() => kind.label().to_string(),
            kind => format!("{artists} · {}", kind.label()),
        };
        Card { art: a.art.clone(), liked: false, round: false, title: a.name.clone(), subtitle, route: Route::Album(a.uri.clone()) }
    }

    /// A recently played song's album (Home without the mirror's history):
    /// the album's artists, or the song's when they aren't known
    pub fn song_album(t: &Track) -> Card {
        Card {
            art: t.album.art.clone(),
            liked: false,
            round: false,
            title: t.album.name.clone(),
            // All of these are albums: the kind would only repeat
            subtitle: t.album_artist_names(),
            route: Route::Album(t.album.uri.clone()),
        }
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
        self.lib_search.focused = self.lib_search.input.read(cx).focus_handle(cx).is_focused(window);
        // The cards are noted again as they're drawn
        self.cards.clear();
        self.cards_above = 0;
        match (&self.page, self.route.clone()) {
            (Page::Loading, route) => self.render_page_loading(matches!(route, Route::Artist(_) | Route::ArtistLiked(_))),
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
            (Page::ArtistLiked(a), _) => {
                let a = a.clone();
                self.render_artist_liked(a, cx)
            }
            (Page::Static, Route::Search) => self.render_search(SearchScope::Spotify, cx),
            (Page::Static, Route::LibrarySearch) => self.render_search(SearchScope::Library, cx),
            (Page::Static, Route::Library(tab)) => self.render_library(tab, window, cx),
            (Page::Static, Route::Setup) => self.render_setup(cx),
            (Page::Static, Route::Settings) => self.render_settings(window, cx),
            (Page::Static, _) => self.render_home(cx),
        }
    }

    /// How many cards a grid row holds, and their art's size
    pub fn card_art(&self) -> (usize, f32) {
        let width = self.content_width() + CARD_GAP;
        // At least two across, unless two would leave a card's title under
        // 100 pt (a narrow page, zoomed far in)
        let fewest = if width / 2. - CARD_GAP >= 100. { 2 } else { 1 };
        let columns = ((width / (MIN_CARD + CARD_GAP)).floor() as usize).max(fewest);
        (columns, (width / columns as f32 - CARD_GAP).floor())
    }

    /// A grid of cards that fills the page width; `rows` limits it (a shelf is one row)
    pub fn grid(&mut self, id: &'static str, cards: Vec<Card>, rows: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let width = self.content_width() + CARD_GAP;
        let (columns, art) = self.card_art();
        let card_w = width / columns as f32;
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
            // An artist's page is fetched while the pointer rests on their card
            let hover_artist = match &route {
                Route::Artist(u) => Some(u.clone()),
                _ => None,
            };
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
                        this.play_pause(cx);
                    } else {
                        this.place_card(play_route.clone().into(), Placement::Now, cx);
                    }
                }));
            // Hover: the subtitle line gives way to the queue verbs, as
            // glyphs; the first glyph lines up with the title's left edge.
            // The strip sits low, in the card's padding, so its grounds
            // stay clear of the title
            let (next_route, last_route) = (route.clone(), route.clone());
            let verbs = div()
                .absolute()
                .left(px(CARD_GAP / 2.))
                .right(px(CARD_GAP / 2.))
                .bottom(px(CARD_GAP / 2. - 8.))
                .h(px(GRID_ICON))
                .bg(c(ROW))
                .flex()
                .items_center()
                .gap(px(ROW_ICONS_GAP))
                .when(card.round, |d| d.justify_center())
                .invisible()
                .group_hover(CARD_GROUP, |s| s.visible())
                .child(
                    glyph_button((id, 20_000 + i), PLAY_NEXT_ICON, GRID_ICON, ROW_ICON_GLYPH)
                        .when(!card.round, |d| d.ml(px(-(GRID_ICON - ROW_ICON_GLYPH) / 2.)))
                        .tooltip(tip("Play next  ⌥↩"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.place_card(next_route.clone().into(), Placement::Next, cx)
                        })),
                )
                .child(
                    glyph_button((id, 30_000 + i), ADD_TO_QUEUE_ICON, GRID_ICON, ROW_ICON_GLYPH)
                        .tooltip(tip("Add to queue  ⇧↩"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.place_card(last_route.clone().into(), Placement::Last, cx)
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
                    .when_some(hover_artist, |d, uri| {
                        d.on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.artist_hover(&uri, *hovered, cx)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.open_card(route.clone().into(), cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.card_menu(menu_route.clone(), ev.position, cx)),
                    )
                    .into_any_element(),
            );
        }
        grid_rows(items, columns, 0.).mx(px(-CARD_GAP / 2.)).into_any_element()
    }

    /// Compact tiles (art 48, title over subtitle), four to a row: quick
    /// ways back into things
    fn tiles(&mut self, id: &'static str, cards: Vec<Card>, cx: &mut Context<Self>) -> AnyElement {
        const GAP: f32 = 12.;
        // Four across, fewer where four would leave a tile's title less than
        // a row's room (a narrow page: zoomed in, a small window, the queue open)
        const TILE_MIN: f32 = 2. * TILE_PAD + 48. + 12. + ROW_TEXT_MIN;
        let width = self.content_width();
        let columns = (((width + GAP) / (TILE_MIN + GAP)).floor() as usize).clamp(1, 4);
        let tile_w = ((width - GAP * (columns as f32 - 1.)) / columns as f32).floor();
        // Wide enough for the hover glyphs beside the title
        let roomy = tile_w >= TILE_ROOMY;
        let mut items: Vec<AnyElement> = Vec::new();
        for (i, card) in cards.into_iter().enumerate() {
            let art = if card.liked {
                self.liked_cover(48., cx).0
            } else {
                let (image, color) = self.cover(&card.art, 48., cx);
                if card.round { artist_picture(image, color, 48.).into_any_element() } else { artwork(image, color, 48.).into_any_element() }
            };
            let (route, menu_route, next_route, last_route) = (card.route.clone(), card.route.clone(), card.route.clone(), card.route.clone());
            let (on, probe) = self.card_slot(&route);
            let dragged = DraggedCollection::new(self, route.clone(), card.title.clone(), &card.art);
            let (size, glyph) = if roomy { (ROW_ICON, ROW_ICON_GLYPH) } else { (TILE_ICON, TILE_GLYPH) };
            let verbs = vec![
                glyph_button((id, 10_000 + i), PLAY_NEXT_ICON, size, glyph)
                    .tooltip(tip("Play next  ⌥↩"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.place_card(next_route.clone().into(), Placement::Next, cx)
                    })),
                glyph_button((id, 20_000 + i), ADD_TO_QUEUE_ICON, size, glyph)
                    .tooltip(tip("Add to queue  ⇧↩"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.place_card(last_route.clone().into(), Placement::Last, cx)
                    })),
            ];
            // One home for the glyphs: beside the title, or in the subtitle's line
            let (verbs, verbs_right) = if roomy { (Vec::new(), verbs) } else { (verbs, Vec::new()) };
            let subtitle = div().truncate().text_size(px(12.)).line_height(px(17.)).text_color(c(META)).child(card.subtitle);
            items.push(
                div()
                    .id((id, i))
                    .relative()
                    .children(probe)
                    .on_drag(dragged, |d: &DraggedCollection, _, _, cx| cx.new(|_| d.preview()))
                    .w(px(tile_w))
                    .h(px(64.))
                    .p(px(TILE_PAD))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(8.))
                    // Light at rest: eight filled slabs were the heaviest thing on Home
                    .bg(c(if on { HOVER } else { PILL }))
                    .hover(|s| s.bg(c(ROW)))
                    .cursor_pointer()
                    .group(CARD_GROUP)
                    .on_click(cx.listener(move |this, _, _, cx| this.open_card(route.clone().into(), cx)))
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
                            .child(div().truncate().text_size(px(13.5)).text_color(c(STRONG)).child(card.title))
                            .map(|d| {
                                if roomy {
                                    return d.child(subtitle);
                                }
                                // Too narrow for glyphs beside the title: the
                                // subtitle line gives way to them instead, the
                                // first glyph on the title's left edge
                                d.child(
                                    div().relative().h(px(17.)).child(subtitle.group_hover(CARD_GROUP, |s| s.invisible())).child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(ROW_ICONS_GAP))
                                            .ml(px(-(TILE_ICON - TILE_GLYPH) / 2.))
                                            .invisible()
                                            .group_hover(CARD_GROUP, |s| s.visible())
                                            .children(verbs),
                                    ),
                                )
                            }),
                    )
                    // Hover: the queue verbs on the tile's right, centred, a
                    // row's size. The title and subtitle stay; a long one
                    // fades out under the glyphs
                    .when(roomy, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right_0()
                                .pl(px(TILE_FADE))
                                .pr(px(TILE_PAD))
                                .rounded_r(px(8.))
                                .bg(linear_gradient(
                                    90.,
                                    linear_color_stop(ca(ROW, 0.), 0.),
                                    linear_color_stop(c(ROW), TILE_FADE / (TILE_FADE + ROW_VERBS_W + TILE_PAD)),
                                ))
                                .flex()
                                .items_center()
                                .invisible()
                                .group_hover(CARD_GROUP, |s| s.visible())
                                .child(row_verbs().children(verbs_right)),
                        )
                    })
                    // Last, so it rings the hover glyphs too
                    .when(on, |d| d.child(cursor_ring(8.)))
                    .into_any_element(),
            );
        }
        grid_rows(items, columns, GAP).into_any_element()
    }

    /// A section heading over a shelf or list, with an optional "Show all"
    fn shelf_title(&mut self, id: &'static str, title: &str, all: Option<Route>, cx: &mut Context<Self>) -> AnyElement {
        let all = all.map(|route| {
            text_action(id, "Show all", false, Box::new(cx.listener(move |this, _, _, cx| this.navigate(route.clone(), cx)))).into_any_element()
        });
        self.shelf_heading(title, all)
    }

    /// The same, with any action at its right end
    fn shelf_heading(&self, title: &str, action: Option<AnyElement>) -> AnyElement {
        // Flint's section label: the covers and rows carry the weight
        section_row()
            .mt(px(32.))
            .mb(px(8.))
            .child(div().flex_1().child(title.to_string()))
            .when_some(action, |d, action| d.child(trailing_actions().child(action)))
            .into_any_element()
    }

    /// Track rows for `tracks`, in one of the list styles
    pub fn track_rows(&mut self, id: &'static str, tracks: &[Track], style: Rows, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::with_capacity(tracks.len());
        let several = self.sel.len() > 1;
        // An album that's explicit throughout says so once, in its header
        let marks = !(matches!(style, Rows::Album(_)) && all_explicit(tracks));
        // Search results show where the query's words matched
        let search = self.search_scope().map(|scope| self.search_state(scope)).filter(|_| id == "search-track");
        let words: Vec<String> = search.map(|st| query_words(&st.query)).unwrap_or_default();
        let field_focused = search.is_some_and(|st| st.focused);
        let window = self.row_window.clone();
        let room = self.content_width();
        // The selection's playable songs, once for all its rows' drags
        let mut picked: Option<std::rc::Rc<[Track]>> = None;
        // On an editable playlist's page the rows can move, too
        let own = self.editable_page().filter(|_| id == "playlist-track");
        let picked_rows: std::rc::Rc<[usize]> = if own.is_some() && several { self.sel.indices().into() } else { Default::default() };
        for (i, t) in tracks.iter().enumerate() {
            // Far off screen: page_frame puts a spacer in its place (RowWindow)
            if window.as_ref().is_some_and(|w| !w.keeps(i, self.sel.cursor)) {
                rows.push(Empty.into_any_element());
                continue;
            }
            let lead = if matches!(style, Rows::Album(_)) {
                Lead::Number(t.track_number as usize)
            } else {
                let (image, color) = self.cover(&t.album.art, ROW_ART, cx);
                Lead::Art(image, color)
            };
            // On an album's or artist's own page, only the other artists
            let linked = match &style {
                Rows::Album(main) | Rows::Artist(main) => {
                    let others: Vec<&ArtistRef> = t.artists.iter().filter(|a| !main.contains(&a.uri)).collect();
                    if others.is_empty() { Linked::default() } else { Linked::artists("with ", others) }
                }
                Rows::List => Linked::artists("", &t.artists),
            };
            let artists = linked.text;
            let playing = self.now.is_current(&t.uri);
            let in_sel = self.sel.contains(i);
            let selected = several && in_sel;
            // Typing in search, ↩ plays the first song: it wears the cursor
            // (unless a row was picked since; then that one does)
            let cue = field_focused && (self.sel.is_empty() || self.sel.cursor == Some(0));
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
                // Say why it's grey, where the verbs would be, as far from
                // the duration as their glyphs
                vec![div().pr(px(ROW_ICON_INSET)).text_size(px(12.5)).text_color(c(META)).whitespace_nowrap().child(self.why_unavailable(t).short).into_any_element()]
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
                unavailable: (!t.playable).then(|| self.why_unavailable(t).in_full),
                hover_actions,
                on_play: t.playable.then(|| -> OnClick {
                    Box::new(cx.listener(move |this, _, _, cx| {
                        this.area = Area::Page;
                        this.card_cursor = None;
                        this.sel.single(i);
                        this.play_row(i, cx)
                    }))
                }),
                joined: (selected && i > 0 && self.sel.contains(i - 1), selected && self.sel.contains(i + 1)),
                marks: Marks { title: word_marks(&words, &t.name), artists: artist_marks, album: word_marks(&words, &t.album.name) },
                links: RowLinks {
                    on_artist_hover: (!linked.ranges.is_empty()).then(|| Self::on_link_hover(linked.routes.clone(), cx)),
                    on_artist: (!linked.ranges.is_empty()).then(|| Self::on_link(linked.routes, cx)),
                    artists: linked.ranges,
                    on_album: album_route(&t.album).filter(|_| matches!(style, Rows::List | Rows::Artist(_))).map(|r| Self::on_link(vec![r], cx)),
                },
                room,
            };
            let app = cx.entity().downgrade();
            let dragged: std::rc::Rc<[Track]> = if selected {
                picked
                    .get_or_insert_with(|| self.sel.indices().into_iter().filter_map(|j| tracks.get(j)).filter(|t| t.playable).cloned().collect())
                    .clone()
            } else {
                std::rc::Rc::from([t.clone()])
            };
            let from = own.clone().map(|on| DragRows { on, rows: if selected { picked_rows.clone() } else { std::rc::Rc::from([i]) } });
            let anchor = cursor.then(|| crate::views::root::bounds_probe(self.key_anchor.clone()));
            rows.push(
                track_row((id, i), row)
                    .relative()
                    .children(anchor)
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        this.area = Area::Page;
                        // The row has the cursor now: a card's mustn't come back
                        this.card_cursor = None;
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
                    .on_drag(DraggedTracks(dragged, from), move |d: &DraggedTracks, at, _, cx| {
                        let label = match &d.0[..] {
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
                        cx.new(|_| DragPreview { label: label.into(), covers, count: d.0.len(), grabbed: Some(at) })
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
        let header = vec![self.page_title_row("Home")];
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
            let card = Card::song_album(t);
            if recent.iter().any(|c| c.route == card.route) {
                continue;
            }
            recent.push(card);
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
        self.header_shape().art
    }

    pub fn header_shape(&self) -> HeaderShape {
        header_shape(self.content_width(), self.viewport.height.into(), hearth::zoom::zoom())
    }

    /// A page's title row ("Home", "Library"): zoomed in, it stops growing
    /// at 8% of the window's height, like a collection's title
    pub fn page_title_row(&self, title: &'static str) -> AnyElement {
        let z = hearth::zoom::cap(hearth::zoom::zoom(), TOP_ROW, f32::from(self.viewport.height) * 0.08);
        hearth::zoom::scoped(z, || div().flex().items_center().h(px(TOP_ROW)).child(page_title(title)).into_any_element())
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
        // to two lines. In a very narrow one the art stands above them.
        let shape = self.header_shape();
        let head = div()
            .flex()
            .when(shape.stacked, |d| d.flex_col().items_start())
            .when(!shape.stacked, |d| d.items_end())
            .gap(px(if shape.stacked { 16. } else { 28. }))
            .pb(px(4.))
            .child(art)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .when(shape.stacked, |d| d.w_full())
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
                            .text_size(px(shape.title))
                            .line_height(px(shape.line))
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(INK))
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(title.to_string()),
                    )
                    .when_some(description.filter(|d| !d.is_empty()), |d, desc| {
                        d.child(div().mt(px(8.)).text_size(px(13.5)).line_height(px(20.)).text_color(c(DIM)).line_clamp(2).text_ellipsis().child(desc))
                    })
                    .child(div().mt(px(10.)).min_w_0().flex().items_center().child(facts)),
            );
        // An empty playlist has nothing to play or queue: the actions show
        // but don't answer
        let empty = self.page_track_count() == 0 && !playing_here;
        // An artist's page plays and shuffles only: what "all" would queue
        // there (their popular songs) isn't clear
        let queue_all = !matches!(self.page, Page::Artist(_));
        let actions = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .when(empty, |d| d.opacity(0.4))
            .child(play_button("page-play", is_playing, 48.).on_click(cx.listener(move |this, _, _, cx| {
                if playing_here {
                    this.play_pause(cx);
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
            .when(queue_all, |d| {
                d.child(
                    icon_button("page-next", PLAY_NEXT_ICON, 36.)
                        .tooltip(tip("Play all next  ⌥↩"))
                        .on_click(cx.listener(|this, _, _, cx| this.place_page(Placement::Next, cx))),
                )
                .child(
                    icon_button("page-queue", ADD_TO_QUEUE_ICON, 36.)
                        .tooltip(tip("Add all to queue  ⇧↩"))
                        .on_click(cx.listener(|this, _, _, cx| this.place_page(Placement::Last, cx))),
                )
            });
        // Local Files: its folder. The owner's own playlist: its details, and deleting it (an empty
        // one's too)
        let own = match &self.page {
            Page::Playlist(p) if p.owned || p.uri == LOCAL_FILES => Some(p.uri.clone()),
            _ => None,
        };
        let actions = div().mt(px(20.)).mb(px(22.)).flex().items_center().gap(px(14.)).child(actions).children(own.map(|uri| {
            icon_button("page-more", "icons/ellipsis.svg", 36.)
                // Not over the menu it has opened
                .when(self.context_menu.is_none(), |d| d.tooltip(tip("More")))
                .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.show_context_menu(ev.position(), this.manage_entries(&uri), cx)))
        }));
        vec![head.into_any_element(), actions.into_any_element()]
    }

    /// "Artist · 2019 · 12 songs, 47 min": the artist links to their page
    fn facts(&mut self, lead: Option<(String, Option<String>)>, rest: Vec<String>, cx: &mut Context<Self>) -> AnyElement {
        // A line: the lead (a long list of artists) gives way with an
        // ellipsis, the counts after it never do. Where they don't fit
        // beside it, the lead takes a line of its own and the facts follow
        // on as many lines as they need.
        let shrunk = |text: &str| if text.chars().count() > FACT_SHRINKS { fact_width(text).min(FACT_SHRUNK) } else { fact_width(text) };
        let widths: Vec<f32> = rest.iter().map(|f| shrunk(f)).collect();
        let lead_w = lead.as_ref().map(|(name, _)| fact_width(name).min(FACT_SHRUNK));
        let (alone, lines) = fact_lines(lead_w, &widths, self.header_shape().text);
        let new_line = || div().h(px(20.)).flex().items_center().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(13.5)).text_color(c(DIM));
        let mut out: Vec<Div> = Vec::new();
        let mut line = new_line();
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
            if alone {
                out.push(std::mem::replace(&mut line, new_line()));
                first = true;
            }
        }
        let starts: Vec<usize> = lines.iter().skip(1).filter_map(|l| l.first().copied()).collect();
        for (i, item) in rest.into_iter().enumerate() {
            if starts.contains(&i) {
                out.push(std::mem::replace(&mut line, new_line()));
                first = true;
            }
            if !first {
                line = line.child(div().flex_none().px(px(7.)).text_color(c(HINT)).child("·"));
            }
            first = false;
            // The lead gives way first, then a long fact (genres). Short
            // ones (a year, the counts) never shrink: "4 hr 30…" says less
            // than the artist list losing a name
            let fact = div().child(item.clone());
            line = line.child(if item.chars().count() > FACT_SHRINKS { fact.flex_shrink(0.5).min_w_0().truncate() } else { fact.flex_none() });
        }
        out.push(line);
        if out.len() == 1 {
            return out.remove(0).into_any_element();
        }
        div().flex().flex_col().min_w_0().children(out).into_any_element()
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
        self.plan_rows(album.tracks.len(), 48.);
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
        // Not "0 songs, 0 min"
        let count = if playlist.tracks.is_empty() {
            "No songs yet".to_string()
        } else {
            format!("{}, {}", fmt_count(playlist.tracks.len(), "song", "songs"), fmt_total(total))
        };
        let files = playlist.uri == LOCAL_FILES;
        let (lead, rest) = if files { self.local_folder_facts(count) } else { (playlist.owner.clone(), vec![count]) };
        let facts = self.facts(Some((lead, None)), rest, cx);
        let mut header = self.collection_header(
            art,
            match playlist.uri.as_str() {
                LIKED_SONGS => "",
                LOCAL_FILES => "On this Mac",
                _ => "Playlist",
            },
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
        if let Some(state) = files.then(|| self.local_files_state(cx)).flatten() {
            header.push(state);
        }
        self.plan_rows(playlist.tracks.len(), TRACK_ROW);
        let rows = self.track_rows("playlist-track", &playlist.tracks, Rows::List, cx);
        // The facts already say it's empty; a page from the mirror says why
        let footer = match (&stale, playlist.tracks.is_empty()) {
            (Some(why), true) => vec![div().pt(px(24.)).text_size(px(13.5)).text_color(c(LABEL)).child(stale_empty_hint(why)).into_any_element()],
            _ => vec![],
        };
        let page = self.page_frame("page-playlist", header, rows, footer, tint);
        self.row_drops(page, cx)
    }

    /// A playlist's page, taking songs dropped among its own rows: a line
    /// shows the gap they'd go into
    fn row_drops(&mut self, page: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let x = gpui_kit::px(self.frame().page_x);
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .child(page)
            .children(self.drop_gap().map(|(_, y)| div().absolute().left(x).right(x).top(y - px(1.)).h(px(2.)).rounded_full().bg(c(ACCENT))))
            .on_drop(cx.listener(|this, d: &DraggedTracks, _, cx| {
                if let (Some(from), Some((gap, _))) = (&d.1, this.drop_gap()) {
                    this.drop_rows(&from.on, &from.rows, gap, cx);
                }
            }))
            .into_any_element()
    }

    fn render_artist(&mut self, page: Rc<ArtistPage>, cx: &mut Context<Self>) -> AnyElement {
        let a = &page.artist;
        let (image, color) = self.cover(&a.art, HEADER, cx);
        let tint = color.map(art_tint);
        // The owner's relation to the artist first; Spotify's numbers only
        // when there is none
        let list = self.artist_tracks(&page);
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
        // Your liked songs by them: a card in a row of its own above Popular,
        // opening them on their own page
        let rows = self.track_rows("artist-top", &list, Rows::Artist(vec![a.uri.clone()]), cx);
        if liked_total > 0 {
            let per_row = ARTIST_CARDS_PER_ROW as f32;
            let width = ((self.content_width() - ARTIST_CARDS_GAP * (per_row - 1.)) / per_row).floor();
            let card = self.artist_liked_card(&page, liked_total, width, cx);
            header.push(div().mt(px(28.)).flex().flex_wrap().gap(px(ARTIST_CARDS_GAP)).child(card).into_any_element());
        }
        if !rows.is_empty() {
            header.push(self.shelf_title("artist-popular", "Popular", None, cx));
        }
        // The cards above the songs (the liked-songs card); the albums' after them
        self.cards_above = self.cards.len();
        let mut footer = Vec::new();
        // More popular songs, when there are more
        if self.artist_more || page.top_tracks.len() > list.len() {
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
        // It comes after the page, so it's the last thing on it: nothing
        // above moves when it lands
        if let Some(related) = self.related.get(&page.artist.uri).filter(|r| !r.is_empty()) {
            let cards: Vec<Card> = related.iter().map(|a| self.artist_card(a)).collect();
            let all = self.related_all;
            let action = (cards.len() > self.card_art().0).then(|| {
                let toggle = cx.listener(move |this, _, _, cx| {
                    this.related_all = !all;
                    cx.notify();
                });
                text_action("artist-related-all", if all { "Show less" } else { "Show all" }, false, Box::new(toggle)).into_any_element()
            });
            footer.push(self.shelf_heading("Fans also like", action));
            footer.push(self.grid("artist-related", cards, (!all).then_some(1), cx));
        }
        self.page_frame("page-artist", header, rows, footer, tint)
    }

    /// An artist page's songs: their popular ones (5, or 10 after "Show
    /// more"), so the discography shows without scrolling far. The owner's
    /// liked songs by them have their own page, behind the "Liked songs" card
    pub fn artist_tracks(&self, page: &ArtistPage) -> Vec<Track> {
        let popular = if self.artist_more { 10 } else { 5 };
        page.top_tracks.iter().take(popular).cloned().collect()
    }

    /// The artist page's "Liked songs" card, `width` wide: their picture
    /// with a heart, how many, and a play button at its right end (pause
    /// while these songs play, from here or their page). Clicking it opens
    /// them on their own page.
    fn artist_liked_card(&mut self, page: &ArtistPage, count: usize, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let a = &page.artist;
        let target = CardTarget::ArtistLiked(a.uri.clone());
        let (on, probe) = self.card_slot_for(target.clone());
        let (image, color) = self.cover(&a.art, LIKED_CARD_ART, cx);
        let peek = (self.art.peek(&a.art, ROW_ART), self.art.color(&a.art));
        let (context, liked) = artist_liked_play(&self.library.liked, &a.uri);
        // Their own context: the artist page's Play (the artist's) doesn't
        // light up with this one
        let current = self.now.context_uri == context;
        let playing = current && self.now.playing;
        let cover = liked_picture(image, color, LIKED_CARD_ART);
        let verb = |n: usize, icon: &'static str, hint: &'static str, placement: Placement, target: CardTarget, cx: &mut Context<Self>| {
            row_icon_button(("artist-liked-verb", n), icon).tooltip(tip(hint)).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.place_card(target.clone(), placement, cx)
            }))
        };
        let text = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(3.))
            .child(div().truncate().text_size(px(15.)).font_weight(FontWeight::MEDIUM).text_color(c(STRONG)).child("Liked songs"))
            .child(div().truncate().text_size(px(13.)).text_color(c(META)).child(format!("{} by {}", fmt_count(count, "song", "songs"), a.name)));
        // Hover: the queue verbs, left of the play button, a row's size
        let verbs = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .invisible()
            .group_hover(CARD_GROUP, |s| s.visible())
            .child(verb(0, PLAY_NEXT_ICON, "Play next  ⌥↩", Placement::Next, target.clone(), cx))
            .child(verb(1, ADD_TO_QUEUE_ICON, "Add to queue  ⇧↩", Placement::Last, target.clone(), cx));
        let play_target = target.clone();
        let play = play_button("artist-liked-play", playing, LIKED_CARD_PLAY)
            .tooltip(tip(if playing { "Pause" } else { "Play" }))
            .on_click(cx.listener(move |this, _, _, cx| {
                // The card underneath opens; the button only plays
                cx.stop_propagation();
                if current {
                    this.play_pause(cx);
                } else {
                    this.place_card(play_target.clone(), Placement::Now, cx);
                }
            }));
        let (open, menu) = (target.clone(), target);
        let name = format!("Liked songs by {}", a.name);
        // The play button's centre sits as far in from the right as the
        // picture's from the left
        let pad = 10.;
        // A narrow page gives up the verbs' room, then the picture, so the
        // words keep a row's room and the play button stays on the card
        let around = 2. * pad + (LIKED_CARD_ART - LIKED_CARD_PLAY) / 2. + 16. + LIKED_CARD_PLAY;
        let (picture_w, verbs_w) = (LIKED_CARD_ART + 16., ROW_VERBS_W + 10.);
        let with_verbs = width - around - picture_w - verbs_w >= ROW_TEXT_MIN;
        let with_picture = with_verbs || width - around - picture_w >= ROW_TEXT_MIN;
        div()
            .id("artist-liked-card")
            .relative()
            .w(px(width))
            .p(px(pad))
            .pr(px(pad + (LIKED_CARD_ART - LIKED_CARD_PLAY) / 2.))
            .flex()
            .items_center()
            .gap(px(16.))
            .rounded(px(10.))
            .bg(c(if on { HOVER } else { PILL }))
            .hover(|s| s.bg(c(ROW)))
            .cursor_pointer()
            .group(CARD_GROUP)
            .children(probe)
            .when(with_picture, |d| d.child(cover))
            .child(text)
            .child(div().flex().flex_none().items_center().gap(px(10.)).when(with_verbs, |d| d.child(verbs)).child(play))
            .when(on, |d| d.child(cursor_ring(10.)))
            .on_drag(DraggedTracks(liked.into(), None), move |d: &DraggedTracks, at, _, cx| {
                cx.new(|_| DragPreview { label: name.clone().into(), covers: vec![peek.clone()], count: d.0.len(), grabbed: Some(at) })
            })
            .on_click(cx.listener(move |this, _, _, cx| this.open_card(open.clone(), cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.card_menu(menu.clone(), ev.position, cx)))
            .into_any_element()
    }

    /// The owner's liked songs by an artist, as a page of their own: the
    /// artist's picture with a heart, "Liked songs by X", how many and how
    /// long, Play and Shuffle, and the songs in Liked Songs' order. They
    /// play as the card on the artist's page plays them.
    fn render_artist_liked(&mut self, artist: Rc<Artist>, cx: &mut Context<Self>) -> AnyElement {
        let (image, color) = self.cover(&artist.art, HEADER, cx);
        let tint = color.map(art_tint);
        let (context, tracks) = artist_liked_play(&self.library.liked, &artist.uri);
        let total: u64 = tracks.iter().map(|t| t.duration_ms).sum();
        let count = if tracks.is_empty() { "No songs yet".to_string() } else { format!("{}, {}", fmt_count(tracks.len(), "song", "songs"), fmt_total(total)) };
        // The artist leads the facts, as on an album, and goes to their page
        let facts = self.facts(Some((artist.name.clone(), Some(artist.uri.clone()))), vec![count], cx);
        let art = liked_picture(image, color, self.header_art());
        let header = self.collection_header(art, "", &format!("Liked songs by {}", artist.name), facts, None, context, cx);
        self.plan_rows(tracks.len(), 48.);
        let rows = self.track_rows("artist-liked-track", &tracks, Rows::Artist(vec![artist.uri.clone()]), cx);
        self.page_frame("page-artist-liked", header, rows, vec![], tint)
    }

    // Search

    /// Search and Library Search: one page, two scopes. The field is the
    /// title row; songs list first, then artists, albums and playlists.
    fn render_search(&mut self, scope: SearchScope, cx: &mut Context<Self>) -> AnyElement {
        let library = scope == SearchScope::Library;
        let page = if library { "page-library-search" } else { "page-search" };
        let st = self.search_state(scope);
        let input = st.input.clone();
        let caret = st.caret.clone();
        let focused = st.focused;
        let query = input.read(cx).value().trim().to_string();
        let has_query = !query.is_empty();
        // The field is the page's title row: the query at title size, no box
        let field = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .h(px(TOP_ROW))
            // The glyph lights while the field has the keyboard
            .child(svg().path("icons/search.svg").size(px(20.)).flex_none().text_color(c(if focused { ACCENT } else { QUIET })))
            .child(
                div()
                    .flex_1()
                    .text_size(px(24.))
                    .line_height(px(30.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(INK))
                    .child(gpui_kit::base::Input::new(&input))
                    .child(caret),
            )
            // With a query: a quiet × that empties the field (and keeps it
            // focused); without one, the key that brings you here
            .when(!has_query, |d| d.child(key_hint(if library { "⇧⌘F" } else { "⌘F" })))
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
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let input = this.search_state(scope).input.clone();
                            input.update(cx, |s, cx| {
                                s.set_value("", window, cx);
                                s.focus(window, cx);
                            });
                            this.run_search_in(scope, String::new(), cx);
                        })),
                )
            })
            .child(key_hint("esc"));
        let mut header = vec![field.into_any_element()];
        let st = self.search_state(scope);
        let (problem, loading, results) = (st.problem.clone(), st.loading, st.results.clone());
        if let Some(problem) = problem.filter(|_| has_query) {
            // Only Spotify's catalog can fail: say why, with a retry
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
                        let q = this.search_state(scope).input.read(cx).value().trim().to_string();
                        this.run_search_in(scope, q, cx)
                    })))
                    .ml(px(-2.)),
                );
            header.push(line.into_any_element());
            return self.page_frame(page, header, vec![], vec![], None);
        }
        let Some(results) = results else {
            if loading && has_query {
                // The answer is on its way: rows in their shapes
                let ghosts = div().pt(px(28.)).child(self.ghost_rows(true));
                header.push(super::states::breathing("search-ghost", ghosts));
            } else if !has_query {
                // Nothing typed: what was picked from earlier searches, or
                // just the field
                let (title, rows) = self.render_recents(scope, cx);
                header.extend(title);
                return self.page_frame(page, header, rows, vec![], None);
            }
            return self.page_frame(page, header, vec![], vec![], None);
        };
        if results.is_empty() {
            let note = div().pt(px(28.)).flex().items_center().gap(px(8.)).text_size(px(13.5)).text_color(c(LABEL));
            let note = if library {
                // The catalog is a click away, with the same words
                note.child(format!("Nothing in your library matches “{}”.", results.query)).child(
                    text_action("libsearch-spotify", "Search Spotify", true, Box::new(cx.listener(move |this, _, window, cx| {
                        let q = this.lib_search.query.clone();
                        this.search_spotify_for(q, window, cx);
                    })))
                    .ml(px(-2.)),
                )
            } else {
                note.child(format!("Nothing found for “{}”.", results.query))
            };
            header.push(note.into_any_element());
            return self.page_frame(page, header, vec![], vec![], None);
        }
        let tracks = self.search_tracks();
        let mut rows = Vec::new();
        if !tracks.is_empty() {
            header.push(self.shelf_title("search-songs", "Songs", None, cx));
            rows = self.track_rows("search-track", &tracks, Rows::List, cx);
        }
        // Library Search is the whole answer: two rows of cards, not one
        let shelf_rows = Some(if library { 2 } else { 1 });
        let mut footer = Vec::new();
        if !results.artists.is_empty() {
            footer.push(self.shelf_title("search-artists", "Artists", None, cx));
            let cards = results.artists.iter().map(|a| if library { self.artist_card(a) } else { Card::artist(a) }).collect();
            footer.push(self.grid("search-artist", cards, shelf_rows, cx));
        }
        if !results.albums.is_empty() {
            footer.push(self.shelf_title("search-albums", "Albums", None, cx));
            let cards = results.albums.iter().map(Card::album).collect();
            footer.push(self.grid("search-album", cards, shelf_rows, cx));
        }
        if !results.playlists.is_empty() {
            footer.push(self.shelf_title("search-playlists", "Playlists", None, cx));
            let cards = results.playlists.iter().map(|p| self.playlist_card(p)).collect();
            footer.push(self.grid("search-playlist", cards, shelf_rows, cx));
        }
        self.page_frame(page, header, rows, footer, None)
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
                let (top, bottom) = (view.top() + hearth::zoom::chrome(DRAG_BAND) + px(PAGE_TOP + 40.), view.bottom() - px(32.));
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
        self.card_focused(cx);
        self.card_scroll.set(true);
        cx.notify();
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
/// what the artist page's liked-songs card plays and queues, and what their
/// page lists
pub fn liked_by(liked: &[Track], uri: &str) -> Vec<Track> {
    liked.iter().filter(|t| t.artists.iter().any(|x| x.uri == uri)).cloned().collect()
}

const LIKED_BY_PREFIX: &str = "spotify:collection:artist:";

/// The context the owner's liked songs by the artist `uri` play in: their
/// own (Spotify's shape for it, after Liked Songs' `spotify:collection:tracks`),
/// so the artist page's Play, which plays the artist, and the liked songs'
/// card each show pause only for their own songs
pub fn liked_context(artist_uri: &str) -> String {
    format!("{LIKED_BY_PREFIX}{}", uri_id(artist_uri))
}

/// The artist whose liked songs `context` is (`liked_context` undone)
pub fn liked_context_artist(context: &str) -> Option<String> {
    context.strip_prefix(LIKED_BY_PREFIX).filter(|id| !id.is_empty()).map(|id| format!("spotify:artist:{id}"))
}

/// An artist's round picture with a heart on its lower right: their liked songs
fn liked_picture(image: Cover, color: Option<u32>, size: f32) -> AnyElement {
    // The heart's disc sits on the circle's edge, at 45°
    let badge = (size * 0.2).max(22.).round();
    let inset = size / 2. * (1. - std::f32::consts::FRAC_1_SQRT_2) - badge / 2.;
    let disc = div()
        .absolute()
        .right(px(inset))
        .bottom(px(inset))
        .size(px(badge))
        .rounded_full()
        .bg(c(ACCENT))
        .when(badge > 30., |d| d.border_4())
        .when(badge <= 30., |d| d.border_2())
        .border_color(c(BG))
        .flex()
        .items_center()
        .justify_center()
        .child(svg().path("icons/heart-fill.svg").size(px((badge * 0.45).round())).text_color(c(ON_ACCENT)));
    div().relative().flex_none().child(artist_picture(image, color, size)).child(disc).into_any_element()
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

/// Where j / k goes on a page whose cards follow its song rows (Search,
/// Library Search)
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

/// `walk`, on a page that starts on its first card when `top` (an artist's,
/// whose liked-songs card is above everything) rather than its first row
pub(crate) fn walk_from(top: bool, rows: usize, above: usize, cards: usize, row: Option<usize>, card: Option<usize>, delta: i32) -> Walk {
    let fresh = row.is_none() && card.is_none_or(|k| k >= cards);
    if top && above > 0 && cards > 0 && fresh && delta > 0 {
        return Walk::Card(0);
    }
    walk(rows, above, cards, row, card, delta)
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
    fn the_header_is_as_drawn_at_100_percent() {
        use super::{header_shape, HEADER};
        let wide = header_shape(1088., 900., 1.0);
        assert_eq!((wide.art, wide.title, wide.line, wide.stacked), (HEADER, 40., 44., false));
        let narrow = header_shape(500., 600., 1.0);
        assert_eq!((narrow.art, narrow.title, narrow.line, narrow.stacked), (148., 32., 36., false));
    }

    #[test]
    fn zoomed_in_the_header_keeps_to_its_share_of_the_window() {
        use super::header_shape;
        for (w, h) in [(1440., 900.), (900., 1400.), (900., 600.)] {
            for zoom in hearth::zoom::STEPS {
                let content = crate::views::root::frame_layout(w, h, zoom, false).content;
                let s = header_shape(content, h, zoom);
                let at = format!("{w}×{h} at {zoom}");
                // Art and title, in window points, within their share
                assert!(s.art * zoom <= (h * 0.3).max(200.) + 0.5, "{at}: art {}", s.art);
                assert!(s.title * zoom <= (h * 0.08).max(40.) + 0.01, "{at}: title {}", s.title);
                // The art fits the page, and the title has room
                assert!(s.art <= content && s.text >= 120., "{at}: {s:?} in {content}");
            }
        }
    }

    #[test]
    fn a_facts_line_never_starts_with_a_dot_or_cuts_a_count() {
        use super::fact_lines;
        // Room for everything: one line, lead first
        assert_eq!(fact_lines(Some(80.), &[30., 120.], 400.), (false, vec![vec![0, 1]]));
        // Not beside the lead: the lead alone, the counts under it
        assert_eq!(fact_lines(Some(80.), &[30., 120.], 200.), (true, vec![vec![0, 1]]));
        // Not even on a line of their own: one to a line, none cut
        assert_eq!(fact_lines(Some(80.), &[30., 120.], 130.), (true, vec![vec![0], vec![1]]));
        assert_eq!(fact_lines(None, &[30., 120., 40.], 160.), (false, vec![vec![0], vec![1], vec![2]]));
        // No lead and nothing else
        assert_eq!(fact_lines(Some(80.), &[], 40.), (false, vec![vec![]]));
    }

    #[test]
    fn an_artists_liked_songs_context_is_theirs_alone() {
        use super::{liked_context, liked_context_artist};
        let a = "spotify:artist:4Z8W4fKeB5YxbusRsdQVPb";
        assert_eq!(liked_context(a), "spotify:collection:artist:4Z8W4fKeB5YxbusRsdQVPb");
        assert_eq!(liked_context_artist(&liked_context(a)).as_deref(), Some(a));
        assert_eq!(liked_context_artist(a), None, "the artist's own context isn't theirs");
        assert_eq!(liked_context_artist(markify_core::model::LIKED_SONGS), None, "nor is Liked Songs");
        assert_eq!(liked_context_artist("spotify:collection:artist:"), None);
    }

    #[test]
    fn j_starts_an_artist_page_on_its_liked_songs_card_and_walks_on() {
        use super::{walk_from, Walk};
        // One card above five popular songs, three album cards below
        let (rows, above, cards) = (5, 1, 4);
        assert_eq!(walk_from(true, rows, above, cards, None, None, 1), Walk::Card(0), "j: the card, the top of the page");
        assert_eq!(walk_from(true, rows, above, cards, None, Some(0), 1), Walk::Row(0), "j again: the first song");
        assert_eq!(walk_from(true, rows, above, cards, Some(0), None, -1), Walk::Card(0), "k from it: back up");
        assert_eq!(walk_from(true, rows, above, cards, Some(4), None, 1), Walk::Card(1), "past the last song: the albums");
        assert_eq!(walk_from(true, rows, above, cards, None, Some(1), -1), Walk::Row(4), "and back");
        assert_eq!(walk_from(true, rows, above, cards, None, Some(0), -1), Walk::Card(0), "k stops at the top");
        // No liked songs: no card above, j starts on the first song as anywhere
        assert_eq!(walk_from(true, rows, 0, 3, None, None, 1), Walk::Rows);
        // Not an artist's page (Search): the rows first
        assert_eq!(walk_from(false, rows, above, cards, None, None, 1), Walk::Rows);
    }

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
            album: AlbumRef { uri: String::new(), name: String::new(), art: Art::None, artists: Vec::new() },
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
    fn album_cards_name_an_artist_whenever_one_is_known() {
        use super::Card;
        use markify_core::model::{Album, AlbumKind, AlbumRef, ArtistRef, Art, Track};
        let drake = ArtistRef { uri: "spotify:artist:drake".into(), name: "Drake".into() };
        let guest = ArtistRef { uri: "spotify:artist:guest".into(), name: "Guest".into() };
        let album = Album { uri: "spotify:album:tc".into(), name: "Take Care (Deluxe)".into(), artists: vec![drake.clone()], ..Default::default() };
        assert_eq!(Card::album(&album).subtitle, "Drake");
        let single = Album { kind: AlbumKind::Single, ..album.clone() };
        assert_eq!(Card::album(&single).subtitle, "Drake · Single");
        // No artist known: the kind without a stray separator, or nothing (no filler)
        let unknown = Album { artists: vec![], ..single.clone() };
        assert_eq!(Card::album(&unknown).subtitle, "Single");
        assert_eq!(Card::album(&Album { artists: vec![], ..album.clone() }).subtitle, "");

        // From a played song: the album's artists, else the song's
        let song = |album_artists: Vec<ArtistRef>| Track {
            uri: "spotify:track:t".into(),
            name: "Marvins Room".into(),
            artists: vec![drake.clone(), guest.clone()],
            album: AlbumRef { uri: "spotify:album:tc".into(), name: "Take Care (Deluxe)".into(), art: Art::None, artists: album_artists },
            duration_ms: 1,
            explicit: false,
            track_number: 1,
            disc_number: 1,
            playable: true,
        };
        let c = Card::song_album(&song(vec![drake.clone()]));
        assert_eq!((c.title.as_str(), c.subtitle.as_str()), ("Take Care (Deluxe)", "Drake"));
        assert_eq!(Card::song_album(&song(vec![])).subtitle, "Drake, Guest");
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
