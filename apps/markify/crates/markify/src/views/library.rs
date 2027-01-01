//! The library: playlists, saved albums and followed artists, as a grid or
//! a list, sorted the owner's way, and filtered as they type (`/`). Its
//! search button (⇧⌘F) opens Library Search, the Search page over the
//! library alone.

use crate::app::*;
use crate::folders::{FolderPath, ListRow};
use crate::interact::*;
use crate::views::pages::{word_match, Card, CARD_GROUP};
use crate::views::states::breathing;
use crate::session::Problem;
use gpui_kit::base::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::art::{artist_picture, artwork};
use hearth::music::{folder_tile, glyph_button, row_icon_button, row_verbs, tabular, row_columns, ADD_TO_QUEUE_ICON, PLAY_NEXT_ICON, ROW_GAP, ROW_VERBS_GAP, ROW_VERBS_W};
use hearth::px;
use hearth::theme::*;
use hearth::widgets::*;

/// How a library tab is ordered
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibSort {
    /// As the source gives them: the owner's own order for playlists, newest
    /// first for albums and artists
    Recent,
    Az,
    /// Playlists by owner, albums by artist
    Creator,
    /// Albums, newest release first
    Year,
}

impl LibSort {
    fn label(self, tab: LibraryTab) -> &'static str {
        match (self, tab) {
            (LibSort::Recent, LibraryTab::Playlists) => "Your order",
            (LibSort::Recent, LibraryTab::Albums) => "Recently added",
            (LibSort::Recent, LibraryTab::Artists) => "Recently followed",
            (LibSort::Az, _) => "A–Z",
            (LibSort::Creator, LibraryTab::Albums) => "Artist",
            (LibSort::Creator, _) => "Creator",
            (LibSort::Year, _) => "Release year",
        }
    }

    fn options(tab: LibraryTab) -> &'static [LibSort] {
        match tab {
            LibraryTab::Playlists => &[LibSort::Recent, LibSort::Az, LibSort::Creator],
            LibraryTab::Albums => &[LibSort::Recent, LibSort::Az, LibSort::Creator, LibSort::Year],
            LibraryTab::Artists => &[LibSort::Recent, LibSort::Az],
        }
    }
}

/// Liked Songs' card and those of the playlists in no folder (`cards` has
/// Liked Songs', then one for each playlist, less those already drawn)
fn loose(playlists: &[markify_core::Playlist], cards: Vec<Option<Card>>) -> Vec<Card> {
    let in_none = std::iter::once(true).chain(playlists.iter().map(|p| p.folders.is_empty()));
    cards.into_iter().zip(in_none).filter(|(_, loose)| *loose).filter_map(|(card, _)| card).collect()
}

fn tab_index(tab: LibraryTab) -> usize {
    match tab {
        LibraryTab::Playlists => 0,
        LibraryTab::Albums => 1,
        LibraryTab::Artists => 2,
    }
}

/// The library page's own state: a sort per tab, grid or list, the filter
pub struct LibView {
    pub sorts: [LibSort; 3],
    pub list: bool,
    pub filter: Entity<InputState>,
    filter_caret: Entity<hearth::caret::Caret>,
    pub query: String,
    _sub: Subscription,
}

impl LibView {
    pub fn new(window: &mut Window, cx: &mut Context<MarkifyApp>) -> LibView {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let filter_caret = hearth::caret::Caret::new(&filter, cx);
        let sub = cx.subscribe_in(&filter, window, |this: &mut MarkifyApp, state, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.lib_view.query = state.read(cx).value().trim().to_string();
                this.sel.clear();
                // The cards reflow: the cursor's index would point at another
                this.card_cursor = None;
                cx.notify();
            }
        });
        LibView { sorts: [LibSort::Recent; 3], list: false, filter, filter_caret, query: String::new(), _sub: sub }
    }
}

/// A card with what it sorts by
struct Entry {
    card: Card,
    creator: String,
    year: u32,
    /// The list view's right-hand column (a year, a count)
    trail: String,
    /// The list view's subtitle, when it differs from the card's (the
    /// count moves to the right-hand column, so it isn't said twice)
    list_sub: Option<String>,
}

/// A row of the list view
enum LibRow {
    Folder { path: FolderPath, open: bool, holds: usize },
    Entry { card: Card, trail: String, depth: usize },
}

/// How much further in each folder's inside sits, in the list and the grid
const INDENT: f32 = 24.;

/// Library's toolbar on one line at 100%: the filter, search, grid / list
/// and the sort
const TOOLBAR_W: f32 = 200. + 30. + 62. + 150. + 3. * 8.;
/// The tabs' row with the room above and below it
const TOOLBAR_H: f32 = 18. + 30. + 10.;

impl MarkifyApp {
    /// `/`: filter the library (from anywhere)
    pub fn focus_library_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.uncover(cx);
        if !matches!(self.route, Route::Library(_)) {
            self.navigate(Route::Library(LibraryTab::Playlists), cx);
        }
        let filter = self.lib_view.filter.clone();
        filter.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// Empty the filter (esc on the library page)
    pub fn clear_library_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.lib_view.query.is_empty() {
            return false;
        }
        let filter = self.lib_view.filter.clone();
        filter.update(cx, |s, cx| s.set_value("", window, cx));
        self.lib_view.query.clear();
        self.card_cursor = None;
        cx.notify();
        true
    }

    fn library_entries(&self, tab: LibraryTab) -> Vec<Entry> {
        let lib = &self.library;
        let mut entries: Vec<Entry> = match tab {
            LibraryTab::Playlists => lib
                .playlists
                .iter()
                .map(|p| Entry {
                    card: self.playlist_card(p),
                    creator: p.owner.to_lowercase(),
                    year: 0,
                    trail: hearth::music::fmt_count(p.track_count as usize, "song", "songs"),
                    list_sub: Some(if p.owner == "Spotify" && !p.description.is_empty() { p.description.clone() } else { p.owner.clone() }),
                })
                .collect(),
            LibraryTab::Albums => lib
                .albums
                .iter()
                .map(|a| Entry {
                    card: Card::album(a),
                    creator: a.artist_names().to_lowercase(),
                    year: a.year.unwrap_or(0) as u32,
                    trail: a.year.map(|y| y.to_string()).unwrap_or_default(),
                    list_sub: None,
                })
                .collect(),
            LibraryTab::Artists => lib
                .artists
                .iter()
                .map(|a| {
                    let card = self.artist_card(a);
                    Entry { card, creator: String::new(), year: 0, trail: String::new(), list_sub: None }
                })
                .collect(),
        };
        let words: Vec<String> = self.lib_view.query.split_whitespace().map(str::to_lowercase).collect();
        if !words.is_empty() {
            entries.retain(|e| word_match(&words, &e.card.title, &e.creator).is_some());
        }
        let az = |e: &Entry| e.card.title.to_lowercase();
        match self.lib_view.sorts[tab_index(tab)] {
            LibSort::Recent => {}
            LibSort::Az => entries.sort_by_key(az),
            LibSort::Creator => entries.sort_by(|a, b| a.creator.cmp(&b.creator).then_with(|| az(a).cmp(&az(b)))),
            LibSort::Year => entries.sort_by(|a, b| b.year.cmp(&a.year).then_with(|| az(a).cmp(&az(b)))),
        }
        // Liked Songs leads the playlists (unless the filter leaves it out)
        if tab == LibraryTab::Playlists && (words.is_empty() || word_match(&words, "Liked Songs", "").is_some()) {
            entries.insert(0, Entry {
                card: Card::liked(lib.liked_count),
                creator: String::new(),
                year: 0,
                trail: hearth::music::fmt_count(lib.liked_count, "song", "songs"),
                list_sub: Some("Your saved songs".into()),
            });
        }
        entries
    }

    pub(crate) fn sort_menu(&mut self, tab: LibraryTab, position: Point<Pixels>, cx: &mut Context<Self>) {
        let current = self.lib_view.sorts[tab_index(tab)];
        let entries = LibSort::options(tab)
            .iter()
            .map(|&sort| {
                MenuEntry::Choice(
                    sort.label(tab).to_string(),
                    None,
                    sort == current,
                    std::rc::Rc::new(move |this: &mut MarkifyApp, _: &mut Window, cx: &mut Context<MarkifyApp>| {
                        this.lib_view.sorts[tab_index(tab)] = sort;
                        this.card_cursor = None;
                        cx.notify();
                    }),
                )
            })
            .collect();
        self.context_menu = Some(ContextMenu::new(position, entries));
        cx.notify();
    }

    pub fn render_library(&mut self, tab: LibraryTab, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // The tabs and the toolbar are drawn no larger than keeps the
        // toolbar on one line across the page (the tabs on one too), and
        // than 15% of the window's height
        let zoom = hearth::zoom::zoom();
        let page_w = self.content_width() * zoom;
        let toolbar_zoom = hearth::zoom::cap(zoom, TOOLBAR_W + if tab == LibraryTab::Playlists { BUTTON_SMALL + 8. } else { 0. }, page_w).min(hearth::zoom::cap(zoom, TOOLBAR_H, f32::from(self.viewport.height) * 0.15));
        let toolbar = hearth::zoom::scoped(toolbar_zoom, || self.library_toolbar(tab, window, cx));
        let header = vec![self.page_title_row("Library"), toolbar];
        let has_query = !self.lib_view.query.is_empty();
        let entries = self.library_entries(tab);
        let failed_here = match tab {
            LibraryTab::Playlists => self.library.failed.contains(&"playlists"),
            LibraryTab::Albums => self.library.failed.contains(&"saved albums"),
            LibraryTab::Artists => self.library.failed.contains(&"artists"),
        };
        let only_liked = tab == LibraryTab::Playlists && entries.len() == 1 + self.library.first_of_spotifys();
        let footer = if !self.library.loaded {
            vec![breathing("lib-ghost", self.ghost_grid(3, tab == LibraryTab::Artists))]
        } else if failed_here && (entries.is_empty() || only_liked) {
            let problem = self.library.problem.clone().unwrap_or(Problem::Other("Couldn't load this part of your library.".into()));
            let retry_at = self.library.retry_at;
            vec![self.problem_state(&problem, retry_at, |this, cx| this.load_library(cx), cx)]
        } else if entries.is_empty() && has_query {
            let query = self.lib_view.query.clone();
            vec![div()
                .pt(px(40.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(13.5))
                .text_color(c(LABEL))
                .child(format!("Nothing here matches “{query}”."))
                .child(
                    text_action("lib-search-library", "Search your library", true, Box::new(cx.listener(move |this, _, window, cx| {
                        let q = this.lib_view.query.clone();
                        this.focus_library_search(window, cx);
                        let input = this.lib_search.input.clone();
                        input.update(cx, |s, cx| s.set_value(q.clone(), window, cx));
                        this.run_library_search(q, cx);
                    })))
                    .ml(px(-2.)),
                )
                .child(
                    text_action("lib-search-spotify", "Search Spotify", true, Box::new(cx.listener(move |this, _, window, cx| {
                        let q = this.lib_view.query.clone();
                        this.search_spotify_for(q, window, cx);
                    }))),
                )
                .into_any_element()]
        } else if entries.is_empty() {
            let what = match tab {
                LibraryTab::Playlists => "playlists",
                LibraryTab::Albums => "saved albums",
                LibraryTab::Artists => "followed artists",
            };
            vec![div().pt(px(40.)).text_size(px(13.5)).text_color(c(LABEL)).child(format!("No {what} yet.")).into_any_element()]
        } else if self.lib_view.list {
            let folders = self.library_folders(tab);
            let mut entries: Vec<Option<LibRow>> = entries
                .into_iter()
                .map(|mut e| {
                    if let Some(sub) = e.list_sub {
                        e.card.subtitle = sub;
                    }
                    Some(LibRow::Entry { card: e.card, trail: e.trail, depth: 0 })
                })
                .collect();
            let rows = match folders {
                None => entries.into_iter().flatten().collect(),
                // Liked Songs leads, then the playlists in their folders
                Some(rows) => {
                    let mut out: Vec<LibRow> = entries[0].take().into_iter().collect();
                    out.extend(rows.into_iter().filter_map(|r| match r {
                        ListRow::Folder { path, open, holds } => Some(LibRow::Folder { path, open, holds: holds.len() }),
                        ListRow::Playlist { index, depth } => match entries.get_mut(index + 1)?.take()? {
                            LibRow::Entry { card, trail, .. } => Some(LibRow::Entry { card, trail, depth }),
                            folder => Some(folder),
                        },
                    }));
                    out
                }
            };
            vec![self.library_list(rows, cx)]
        } else {
            let folders = self.library_folders(tab);
            let mut cards: Vec<Option<Card>> = entries.into_iter().map(|e| Some(e.card)).collect();
            match folders {
                None => vec![self.grid("lib-grid", cards.into_iter().flatten().collect(), None, cx)],
                // The folders as rows, an open one over its own cards and
                // then the folders inside it; Liked Songs and the playlists
                // in no folder below them all
                Some(rows) => {
                    let mut out = Vec::new();
                    let mut last_open = false;
                    for (i, r) in rows.iter().enumerate() {
                        let ListRow::Folder { path, open, holds } = r else { continue };
                        out.push(self.library_folder(i, path.clone(), *open, holds.len(), cx));
                        let of_it = |r: &ListRow| match r {
                            ListRow::Playlist { index, .. } if self.library.playlists[*index].folders == *path => Some(*index),
                            _ => None,
                        };
                        let inside: Vec<Card> = rows.iter().filter_map(of_it).filter_map(|p| cards.get_mut(p + 1)?.take()).collect();
                        last_open = *open || (last_open && path.len() > 1);
                        if !inside.is_empty() {
                            // Each grid numbers its cards from 0: an id of its own around it
                            let grid = self.grid("lib-grid", inside, None, cx);
                            out.push(div().id(("lib-folder-cards", i)).mt(px(6.)).mb(px(12.)).child(grid).into_any_element());
                        }
                    }
                    // Under an open folder's cards, a line: these aren't in it
                    let rest = self.grid("lib-grid", loose(&self.library.playlists, cards), None, cx);
                    out.push(div().mt(px(12.)).when(last_open, |d| d.pt(px(24.)).border_t_1().border_color(c(EDGE))).child(rest).into_any_element());
                    out
                }
            }
        };
        self.page_frame("page-library", header, vec![], footer, None)
    }

    /// The playlists in their folders, where the page shows them so: in the
    /// owner's order, unfiltered, with any folder at all
    fn library_folders(&self, tab: LibraryTab) -> Option<Vec<ListRow>> {
        let own_order = tab == LibraryTab::Playlists && self.lib_view.sorts[tab_index(tab)] == LibSort::Recent && self.lib_view.query.trim().is_empty();
        (own_order && self.library.playlists.iter().any(|p| !p.folders.is_empty())).then(|| self.sidebar_list())
    }

    /// A playlist folder: a click opens or shuts it, here and in the sidebar
    fn library_folder(&mut self, i: usize, path: FolderPath, open: bool, holds: usize, cx: &mut Context<Self>) -> AnyElement {
        let name = path.last().cloned().unwrap_or_default();
        let depth = path.len() - 1;
        let row = div()
            .id(("lib-folder", i))
            .h(px(56.))
            .px(px(10.))
            .pl(px(10. + INDENT * depth as f32))
            .flex()
            .items_center()
            .gap(px(ROW_GAP))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(c(ROW)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.folders.toggle(&path);
                this.card_cursor = None;
                cx.notify();
            }))
            .child(folder_tile(40.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().truncate().text_size(px(14.)).text_color(c(STRONG)).child(name))
                    .child(div().truncate().text_size(px(12.5)).text_color(c(META)).child(hearth::music::fmt_count(holds, "playlist", "playlists"))),
            )
            .child(svg().path(if open { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" }).size(px(15.)).flex_none().text_color(c(QUIET)));
        if self.lib_view.list {
            row.into_any_element()
        } else {
            div().mx(px(-10.)).child(row).into_any_element()
        }
    }

    /// Library's tabs, then its filter, search, grid / list and sort: on one
    /// line where the page is wide enough, else the controls under the tabs
    fn library_toolbar(&mut self, tab: LibraryTab, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tab_button = |id: &'static str, label: &'static str, this_tab: LibraryTab, cx: &mut Context<Self>| {
            let active = tab == this_tab;
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(BUTTON_SMALL))
                .px(px(14.))
                .rounded_full()
                .text_size(px(13.5))
                .cursor_pointer()
                .when(active, |d| d.bg(c(HOVER_STRONG)).text_color(c(INK)))
                .when(!active, |d| d.text_color(c(DIM)).hover(|s| s.bg(c(HOVER)).text_color(c(BODY))))
                .on_click(cx.listener(move |this, _, _, cx| this.navigate(Route::Library(this_tab), cx)))
                .child(label)
        };
        let filter_focused = self.lib_view.filter.read(cx).focus_handle(cx).is_focused(window);
        let has_query = !self.lib_view.query.is_empty();
        let filter = div()
            .id("lib-filter")
            .flex()
            .items_center()
            .gap(px(8.))
            .w(px(200.))
            .h(px(BUTTON_SMALL))
            .px(px(10.))
            .rounded(px(7.))
            .text_size(px(13.5))
            .text_color(c(BODY))
            // A faint ground at rest so the field (and its "/") reads as one
            // thing; brighter while in use
            .bg(c(if filter_focused || has_query { HOVER } else { PILL }))
            .when(!filter_focused && !has_query, |d| d.hover(|s| s.bg(c(HOVER))))
            .cursor_text()
            .on_click(cx.listener(|this, _, window, cx| this.focus_library_filter(window, cx)))
            .child(svg().path("icons/list-filter.svg").size(px(14.)).flex_none().text_color(c(if has_query { BODY } else { QUIET })))
            .child(div().flex_1().min_w_0().child(Input::new(&self.lib_view.filter)).child(self.lib_view.filter_caret.clone()))
            .when(!filter_focused && !has_query, |d| d.child(key_hint("/")))
            .when(filter_focused, |d| d.child(key_hint("esc")));
        let sort = self.lib_view.sorts[tab_index(tab)];
        // The sort ends on the column's edge, in a box wide enough for the
        // longest label, so nothing to its left moves between tabs
        let sort_button = div()
            .id("lib-sort")
            .flex()
            .items_center()
            .justify_end()
            .min_w(px(150.))
            .mr(px(-BUTTON_PAD))
            .gap(px(4.))
            .h(px(BUTTON_SMALL))
            .px(px(BUTTON_PAD))
            .rounded(px(7.))
            .text_size(px(13.5))
            .text_color(c(DIM))
            .cursor_pointer()
            .hover(|s| s.bg(c(BUTTON_HOVER)).text_color(c(INK)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.sort_menu(tab, ev.position, cx)))
            .child(sort.label(tab))
            .child(svg().path("icons/chevron-down.svg").size(px(13.)).text_color(c(QUIET)));
        let view_button = |id: &'static str, icon: &'static str, list: bool, tip_text: &'static str, cx: &mut Context<Self>| {
            let on = self.lib_view.list == list;
            div()
                .id(id)
                .size(px(BUTTON_SMALL))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.))
                .cursor_pointer()
                .when(on, |d| d.bg(c(HOVER)))
                .hover(|s| s.bg(c(BUTTON_HOVER)))
                .tooltip(tip(tip_text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.lib_view.list = list;
                    cx.notify();
                }))
                .child(svg().path(icon).size(px(15.)).text_color(c(if on { INK } else { QUIET })))
        };
        // Library Search: songs too, not just this tab's names
        let search_button = div()
            .id("lib-search")
            .size(px(BUTTON_SMALL))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .cursor_pointer()
            .hover(|s| s.bg(c(BUTTON_HOVER)))
            .tooltip(tip("Search your library  ⇧⌘F"))
            .on_click(cx.listener(|this, _, window, cx| this.focus_library_search(window, cx)))
            .child(svg().path("icons/search.svg").size(px(15.)).text_color(c(QUIET)));
        let new_button = (tab == LibraryTab::Playlists && self.signed_out().is_none()).then(|| {
            glyph_button("lib-new", "icons/plus.svg", BUTTON_SMALL, 16.)
                .tooltip(tip("New playlist  ⌘N"))
                .on_click(cx.listener(|this, _, window, cx| this.new_playlist_dialog(Vec::new(), window, cx)))
        });
        // Where the page is too narrow for one line (a small window, the
        // queue open, zoomed in) the controls go under the tabs, and wrap
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .children(new_button)
            .child(filter)
            .child(search_button)
            .child(div().flex().gap(px(2.)).child(view_button("lib-grid", "icons/layout-grid.svg", false, "Grid", cx)).child(view_button(
                "lib-list",
                "icons/list.svg",
                true,
                "List",
                cx,
            )))
            .child(sort_button);
        div()
            .mt(px(18.))
            .mb(px(10.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(tab_button("lib-playlists", "Playlists", LibraryTab::Playlists, cx))
            .child(tab_button("lib-albums", "Albums", LibraryTab::Albums, cx))
            .child(tab_button("lib-artists", "Artists", LibraryTab::Artists, cx))
            .child(div().flex_1())
            .child(controls)
            .into_any_element()
    }

    /// The library as rows: art, title over subtitle, the queue verbs on hover
    fn library_list(&mut self, items: Vec<LibRow>, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        // One slot for the sort's value on every row, as wide as the longest
        // (about 7 pt a character at 13 pt, figures tabular), so the queue
        // glyphs left of it line up down the list
        let trail_w = items.iter().map(|r| if let LibRow::Entry { trail, .. } = r { trail.chars().count() } else { 0 }).max().unwrap_or(0) as f32 * 7.;
        // A narrow page gives up the verbs' room, then the sort's value, so
        // the name and the line under it stay readable
        let shown = row_columns(self.content_width(), 40., ROW_VERBS_W + ROW_VERBS_GAP + trail_w, false, false);
        let (verbs, trail_shown) = (shown.verbs, shown.trail);
        for (i, item) in items.into_iter().enumerate() {
            let (card, trail, depth) = match item {
                LibRow::Entry { card, trail, depth } => (card, trail, depth),
                LibRow::Folder { path, open, holds } => {
                    rows.push(self.library_folder(i, path, open, holds, cx));
                    continue;
                }
            };
            let art = if card.liked {
                self.liked_cover(40., cx).0
            } else {
                let (image, color) = self.cover(&card.art, 40., cx);
                if card.round {
                    artist_picture(image, color, 40.).into_any_element()
                } else {
                    artwork(image, color, 40.).into_any_element()
                }
            };
            let (route, menu_route, next_route, last_route) =
                (card.route.clone(), card.route.clone(), card.route.clone(), card.route.clone());
            let (on, probe) = self.card_slot(&route);
            let dragged = crate::interact::DraggedCollection::new(self, route.clone(), card.title.clone(), &card.art);
            rows.push(
                div()
                    .id(("lib-row", i))
                    .on_drag(dragged, |d: &crate::interact::DraggedCollection, _, _, cx| cx.new(|_| d.preview()))
                    .relative()
                    .when(on, |d| d.bg(veil(HOVER)))
                    .children(probe)
                    .h(px(56.))
                    .px(px(10.))
                    .pl(px(10. + INDENT * depth as f32))
                    .flex()
                    .items_center()
                    .gap(px(ROW_GAP))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(ROW)))
                    .group(CARD_GROUP)
                    .when(on, |d| d.child(super::pages::cursor_ring(8.)))
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(route.clone(), cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.card_menu(menu_route.clone(), ev.position, cx)),
                    )
                    .child(art)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().truncate().text_size(px(14.)).text_color(c(STRONG)).child(card.title))
                            .child(div().truncate().text_size(px(12.5)).text_color(c(META)).child(card.subtitle)),
                    )
                    // The queue verbs on hover, just left of the sort's value,
                    // which stays; they hold their place while hidden
                    .when(trail_shown, |d| d.child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(ROW_VERBS_GAP))
                            .when(verbs, |d| d.child(
                                row_verbs()
                                    .invisible()
                                    .group_hover(CARD_GROUP, |s| s.visible())
                                    .child(
                                        row_icon_button(("lib-next", i), PLAY_NEXT_ICON)
                                            .tooltip(tip("Play next  ⌥↩"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.place_collection(next_route.clone(), Placement::Next, cx)
                                            })),
                                    )
                                    .child(
                                        row_icon_button(("lib-queue", i), ADD_TO_QUEUE_ICON)
                                            .tooltip(tip("Add to queue  ⇧↩"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.place_collection(last_route.clone(), Placement::Last, cx)
                                            })),
                                    ),
                            ))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(trail_w))
                                    .flex()
                                    .justify_end()
                                    .whitespace_nowrap()
                                    .text_size(px(13.))
                                    .font_features(tabular())
                                    .text_color(c(META))
                                    .child(trail),
                            ),
                    ))
                    .into_any_element(),
            );
        }
        div().mx(px(-10.)).flex().flex_col().children(rows).into_any_element()
    }
}
