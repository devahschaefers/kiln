//! The library: playlists, saved albums and followed artists, as a grid or
//! a list, sorted the owner's way, and filtered as they type (`/`).

use crate::app::*;
use crate::interact::*;
use crate::session::Problem;
use crate::views::pages::{word_match, Card, CARD_GROUP};
use crate::views::states::breathing;
use gpui_kit::base::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::art::{artist_picture, artwork};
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
            LibraryTab::Albums => &[
                LibSort::Recent,
                LibSort::Az,
                LibSort::Creator,
                LibSort::Year,
            ],
            LibraryTab::Artists => &[LibSort::Recent, LibSort::Az],
        }
    }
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
    pub query: String,
    _sub: Subscription,
}

impl LibView {
    pub fn new(window: &mut Window, cx: &mut Context<MarkifyApp>) -> LibView {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let sub = cx.subscribe_in(
            &filter,
            window,
            |this: &mut MarkifyApp, state, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.lib_view.query = state.read(cx).value().trim().to_string();
                    this.sel.clear();
                    cx.notify();
                }
            },
        );
        LibView {
            sorts: [LibSort::Recent; 3],
            list: false,
            filter,
            query: String::new(),
            _sub: sub,
        }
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
                    list_sub: Some(if p.owner == "Spotify" && !p.description.is_empty() {
                        p.description.clone()
                    } else {
                        p.owner.clone()
                    }),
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
                    Entry {
                        card,
                        creator: String::new(),
                        year: 0,
                        trail: String::new(),
                        list_sub: None,
                    }
                })
                .collect(),
        };
        let words: Vec<String> = self
            .lib_view
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        if !words.is_empty() {
            entries.retain(|e| word_match(&words, &e.card.title, &e.creator).is_some());
        }
        let az = |e: &Entry| e.card.title.to_lowercase();
        match self.lib_view.sorts[tab_index(tab)] {
            LibSort::Recent => {}
            LibSort::Az => entries.sort_by_key(az),
            LibSort::Creator => {
                entries.sort_by(|a, b| a.creator.cmp(&b.creator).then_with(|| az(a).cmp(&az(b))))
            }
            LibSort::Year => {
                entries.sort_by(|a, b| b.year.cmp(&a.year).then_with(|| az(a).cmp(&az(b))))
            }
        }
        // Liked Songs leads the playlists (unless the filter leaves it out)
        if tab == LibraryTab::Playlists
            && (words.is_empty() || word_match(&words, "Liked Songs", "").is_some())
        {
            entries.insert(
                0,
                Entry {
                    card: Card::liked(lib.liked_count),
                    creator: String::new(),
                    year: 0,
                    trail: hearth::music::fmt_count(lib.liked_count, "song", "songs"),
                    list_sub: Some("Your saved songs".into()),
                },
            );
        }
        entries
    }

    pub(crate) fn sort_menu(
        &mut self,
        tab: LibraryTab,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let current = self.lib_view.sorts[tab_index(tab)];
        let entries = LibSort::options(tab)
            .iter()
            .map(|&sort| {
                MenuEntry::Choice(
                    sort.label(tab).to_string(),
                    sort == current,
                    std::rc::Rc::new(
                        move |this: &mut MarkifyApp,
                              _: &mut Window,
                              cx: &mut Context<MarkifyApp>| {
                            this.lib_view.sorts[tab_index(tab)] = sort;
                            cx.notify();
                        },
                    ),
                )
            })
            .collect();
        self.context_menu = Some(ContextMenu::new(position, entries));
        cx.notify();
    }

    pub fn render_library(
        &mut self,
        tab: LibraryTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab_button = |id: &'static str,
                          label: &'static str,
                          this_tab: LibraryTab,
                          cx: &mut Context<Self>| {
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
                .when(!active, |d| {
                    d.text_color(c(DIM))
                        .hover(|s| s.bg(c(HOVER)).text_color(c(BODY)))
                })
                .on_click(
                    cx.listener(move |this, _, _, cx| this.navigate(Route::Library(this_tab), cx)),
                )
                .child(label)
        };
        let filter_focused = self
            .lib_view
            .filter
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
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
            .bg(c(if filter_focused || has_query {
                HOVER
            } else {
                PILL
            }))
            .when(!filter_focused && !has_query, |d| {
                d.hover(|s| s.bg(c(HOVER)))
            })
            .cursor_text()
            .on_click(cx.listener(|this, _, window, cx| this.focus_library_filter(window, cx)))
            .child(
                svg()
                    .path("icons/list-filter.svg")
                    .size(px(14.))
                    .flex_none()
                    .text_color(c(if has_query { BODY } else { QUIET })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.lib_view.filter)),
            )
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.sort_menu(tab, ev.position, cx)
                }),
            )
            .child(sort.label(tab))
            .child(
                svg()
                    .path("icons/chevron-down.svg")
                    .size(px(13.))
                    .text_color(c(QUIET)),
            );
        let view_button = |id: &'static str,
                           icon: &'static str,
                           list: bool,
                           tip_text: &'static str,
                           cx: &mut Context<Self>| {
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
                .child(
                    svg()
                        .path(icon)
                        .size(px(15.))
                        .text_color(c(if on { INK } else { QUIET })),
                )
        };
        let controls = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(filter)
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .child(view_button(
                        "lib-grid",
                        "icons/layout-grid.svg",
                        false,
                        "Grid",
                        cx,
                    ))
                    .child(view_button("lib-list", "icons/list.svg", true, "List", cx)),
            )
            .child(sort_button);
        let header = vec![
            div()
                .flex()
                .items_center()
                .h(px(TOP_ROW))
                .child(page_title("Library"))
                .into_any_element(),
            div()
                .mt(px(18.))
                .mb(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(tab_button(
                    "lib-playlists",
                    "Playlists",
                    LibraryTab::Playlists,
                    cx,
                ))
                .child(tab_button("lib-albums", "Albums", LibraryTab::Albums, cx))
                .child(tab_button(
                    "lib-artists",
                    "Artists",
                    LibraryTab::Artists,
                    cx,
                ))
                .child(div().flex_1())
                .child(controls)
                .into_any_element(),
        ];
        let entries = self.library_entries(tab);
        let failed_here = match tab {
            LibraryTab::Playlists => self.library.failed.contains(&"playlists"),
            LibraryTab::Albums => self.library.failed.contains(&"saved albums"),
            LibraryTab::Artists => self.library.failed.contains(&"artists"),
        };
        let only_liked = tab == LibraryTab::Playlists && entries.len() == 1;
        let footer = if !self.library.loaded {
            vec![breathing(
                "lib-ghost",
                self.ghost_grid(3, tab == LibraryTab::Artists),
            )]
        } else if failed_here && (entries.is_empty() || only_liked) {
            let problem = self.library.problem.clone().unwrap_or(Problem::Other(
                "Couldn't load this part of your library.".into(),
            ));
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
                    text_action(
                        "lib-search-spotify",
                        "Search Spotify",
                        true,
                        Box::new(cx.listener(move |this, _, window, cx| {
                            let q = this.lib_view.query.clone();
                            this.focus_search(window, cx);
                            let input = this.search.input.clone();
                            input.update(cx, |s, cx| s.set_value(q.clone(), window, cx));
                            this.run_search(q, cx);
                        })),
                    )
                    .ml(px(-2.)),
                )
                .into_any_element()]
        } else if entries.is_empty() {
            let what = match tab {
                LibraryTab::Playlists => "playlists",
                LibraryTab::Albums => "saved albums",
                LibraryTab::Artists => "followed artists",
            };
            vec![div()
                .pt(px(40.))
                .text_size(px(13.5))
                .text_color(c(LABEL))
                .child(format!("No {what} yet."))
                .into_any_element()]
        } else if self.lib_view.list {
            vec![self.library_list(
                entries
                    .into_iter()
                    .map(|mut e| {
                        if let Some(sub) = e.list_sub {
                            e.card.subtitle = sub;
                        }
                        (e.card, e.trail)
                    })
                    .collect(),
                cx,
            )]
        } else {
            vec![self.grid(
                "lib-grid",
                entries.into_iter().map(|e| e.card).collect(),
                None,
                cx,
            )]
        };
        self.page_frame("page-library", header, vec![], footer, None)
    }

    /// The library as rows: art, title over subtitle, the queue verbs on hover
    fn library_list(&mut self, cards: Vec<(Card, String)>, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, (card, trail)) in cards.into_iter().enumerate() {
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
            let (route, menu_route, next_route, last_route) = (
                card.route.clone(),
                card.route.clone(),
                card.route.clone(),
                card.route.clone(),
            );
            let (on, probe) = self.card_slot(&route);
            rows.push(
                div()
                    .id(("lib-row", i))
                    .relative()
                    .when(on, |d| d.bg(veil(HOVER)))
                    .children(probe)
                    .h(px(56.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(ROW)))
                    .group(CARD_GROUP)
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(route.clone(), cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.card_menu(menu_route.clone(), ev.position, cx)
                        }),
                    )
                    .child(art)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .text_color(c(STRONG))
                                    .child(card.title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .text_color(c(META))
                                    .child(card.subtitle),
                            ),
                    )
                    // The sort's value at rest; the queue verbs in its place on hover
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(13.))
                            .text_color(c(META))
                            .group_hover(CARD_GROUP, |s| s.invisible())
                            .child(trail),
                    )
                    .child(
                        trailing_actions()
                            .absolute()
                            .right(px(10.))
                            .invisible()
                            .group_hover(CARD_GROUP, |s| s.visible())
                            .text_size(px(13.))
                            .child(
                                row_action(
                                    ("lib-next", i),
                                    "Next",
                                    false,
                                    Box::new(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.place_collection(
                                            next_route.clone(),
                                            Placement::Next,
                                            cx,
                                        )
                                    })),
                                )
                                .text_color(c(DIM))
                                .tooltip(tip("Play next")),
                            )
                            .child(
                                row_action(
                                    ("lib-queue", i),
                                    "Queue",
                                    false,
                                    Box::new(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.place_collection(
                                            last_route.clone(),
                                            Placement::Last,
                                            cx,
                                        )
                                    })),
                                )
                                .text_color(c(DIM))
                                .tooltip(tip("Add to queue")),
                            ),
                    )
                    .into_any_element(),
            );
        }
        div()
            .mx(px(-10.))
            .flex()
            .flex_col()
            .children(rows)
            .into_any_element()
    }
}
