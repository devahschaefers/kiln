//! Music pieces in Flint's language: the track row (Flint's conversation row
//! with art or a number in the avatar's place), cover cards, transport
//! buttons, the progress line, sidebar items and time formatting.

use crate::art::{artist_picture, artwork, Cover};
use crate::link::link_text;
use crate::theme::*;
use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::{Button, ButtonVariant};
use std::sync::Arc;

/// Tabular figures, so durations and track numbers line up in a column
pub fn tabular() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

/// What leads a track row: its number on an album, its art elsewhere
pub enum Lead {
    Number(usize),
    Art(Cover, Option<u32>),
}

/// One track row's content; [`track_row`] lays it out
pub struct TrackRow {
    pub lead: Lead,
    pub title: SharedString,
    /// Under the title; on a compact row, inline after it (featured artists
    /// only, or empty)
    pub artists: SharedString,
    /// Hidden on an album's own page
    pub album: Option<SharedString>,
    pub duration_ms: u64,
    pub explicit: bool,
    /// The track the player is on: title in the accent, level bars in the lead
    pub playing: bool,
    /// The player is running (the level bars move)
    pub animate: bool,
    /// The keyboard cursor (j / k): HOVER_STRONG
    pub cursor: bool,
    /// Part of a selection of several rows: the accent's tint
    pub selected: bool,
    /// One line, 48 pt (an album's own page)
    pub compact: bool,
    /// Greyed out: not playable in the owner's market
    pub unavailable: bool,
    /// Glyph verbs (`row_icon_button`s: play next, add to queue) that show
    /// on hover just left of the duration, in space the trail column keeps
    /// for them, so nothing moves and the duration stays
    pub hover_actions: Vec<AnyElement>,
    /// Play this row: the lead turns into ▶ on hover
    pub on_play: Option<crate::widgets::OnClick>,
    /// The rows above / below are selected too: a run of selected rows reads
    /// as one block, rounded only at its ends
    pub joined: (bool, bool),
    /// A search's matches, marked in INK, semibold
    pub marks: Marks,
    /// The artists and the album as links to their pages
    pub links: RowLinks,
    /// How wide the row is, in zoomed points (`f32::INFINITY`: as wide as
    /// it likes): a narrow one gives up columns ([`row_columns`])
    pub room: f32,
}

/// A row's title and artists keep at least this much width: narrower, the
/// row gives up its other columns first
pub const ROW_TEXT_MIN: f32 = 120.;

/// Which of a row's secondary columns it shows
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowColumns {
    pub album: bool,
    /// The room kept for the hover verbs
    pub verbs: bool,
    /// The duration, or a collection's count
    pub trail: bool,
}

/// The space between a row's pieces, and the spacer that stands before a
/// track row's trail
pub const ROW_GAP: f32 = 14.;
pub const ROW_SPACER: f32 = 10.;

/// What a row `room` zoomed points wide shows, with `lead` before the text
/// and a trail `trail` wide after it (the verbs' room and the duration or
/// count): everything, where the title and artist still have
/// [`ROW_TEXT_MIN`]; narrower, it gives up the album, then the verbs' room
/// (they're in the row's menu and on the keys too), then the trail. A row
/// with no album to show starts from the second; `spacer`: a spacer (and a
/// gap) stands before its trail.
pub fn row_columns(room: f32, lead: f32, trail: f32, album: bool, spacer: bool) -> RowColumns {
    // With an album, it and the text share what's left; a spacer and a gap
    // stand between them
    let with_album = (room - lead - 4. * ROW_GAP - ROW_SPACER - trail) / 2.;
    let without = room - lead - 2. * ROW_GAP - trail - if spacer { ROW_GAP + ROW_SPACER } else { 0. };
    let verbs = ROW_VERBS_W + ROW_VERBS_GAP;
    let fits = |text: f32| text >= ROW_TEXT_MIN;
    if album && fits(with_album) {
        RowColumns { album: true, verbs: true, trail: true }
    } else if fits(without) {
        RowColumns { album: false, verbs: true, trail: true }
    } else if fits(without + verbs) {
        RowColumns { album: false, verbs: false, trail: true }
    } else {
        RowColumns { album: false, verbs: false, trail: false }
    }
}

/// Which of a row's names are links, and what following one does. A link
/// takes its own click: the row neither selects nor plays
#[derive(Default)]
pub struct RowLinks {
    /// Byte ranges of `artists`, one per artist with a page
    pub artists: Vec<std::ops::Range<usize>>,
    /// Follows the artist link at this index
    pub on_artist: Option<crate::link::OnLink>,
    /// The pointer moved onto, off or between the artist links
    pub on_artist_hover: Option<crate::link::OnHoverLink>,
    /// Opens the album (None: the album's name is plain text)
    pub on_album: Option<crate::link::OnLink>,
}

/// Byte ranges to mark in a row's title, artists and album
#[derive(Default)]
pub struct Marks {
    pub title: Vec<std::ops::Range<usize>>,
    pub artists: Vec<std::ops::Range<usize>>,
    pub album: Vec<std::ops::Range<usize>>,
}

/// `text` with `ranges` marked in INK, semibold (a search's matches)
pub fn marked_text(text: SharedString, ranges: Vec<std::ops::Range<usize>>) -> AnyElement {
    marked(text, ranges, true)
}

/// `marked_text`, or (`ink` false) semibold in the text's own color, for a
/// title already in the accent
fn marked(text: SharedString, ranges: Vec<std::ops::Range<usize>>, ink: bool) -> AnyElement {
    if ranges.is_empty() {
        return text.into_any_element();
    }
    let style = HighlightStyle { color: ink.then(|| c(INK).into()), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
    StyledText::new(text).with_highlights(ranges.into_iter().map(|r| (r, style))).into_any_element()
}

/// The group name rows use, so their hover verbs show only on hover
pub const ROW_GROUP: &str = "track-row";

/// The track list's columns, the same on every page: lead 40, title and
/// artist half, album half, then a fixed trailing column for the hover
/// verbs and the duration (room for "59:59")
pub const TRAIL_W: f32 = ROW_VERBS_W + ROW_VERBS_GAP + 38.;
const TITLE_PARTS: f32 = 1.;
const ALBUM_PARTS: f32 = 1.;

fn grow(mut d: Div, parts: f32) -> Div {
    d.style().flex_grow = Some(parts);
    d.style().flex_shrink = Some(1.);
    d.flex_basis(px(0.)).min_w_0()
}

/// Three level bars in the accent: the playing row's lead
pub fn level_bars(animate: bool) -> AnyElement {
    let bar = |i: usize| {
        let rest = [0.55, 1.0, 0.75][i];
        let b = div().w(px(3.)).rounded(px(1.)).bg(c(ACCENT));
        if animate {
            b.h(px(14. * rest))
                .with_animation(
                    ("level-bar", i),
                    Animation::new(std::time::Duration::from_millis([780, 620, 900][i])).repeat(),
                    move |b, t| {
                        let wave = (t * std::f32::consts::TAU + i as f32).sin() * 0.5 + 0.5;
                        b.h(px(14. * (0.3 + 0.7 * wave)))
                    },
                )
                .into_any_element()
        } else {
            b.h(px(14. * rest)).into_any_element()
        }
    };
    div().flex().items_end().gap(px(2.)).h(px(14.)).child(bar(0)).child(bar(1)).child(bar(2)).into_any_element()
}

/// Flint's conversation row for a track: number or art, title (STRONG) over
/// artist (META), album (DIM), duration right-aligned (QUIET, tabular
/// figures). Playing: accent title, level bars, no ground. Cursor:
/// HOVER_STRONG. Hover: ROW. A selection of several: the accent's tint.
pub fn track_row(id: impl Into<ElementId>, row: TrackRow) -> Stateful<Div> {
    let id: ElementId = id.into();
    let can_play = row.on_play.is_some();
    let lead_w = match &row.lead {
        Lead::Number(_) => 28.,
        Lead::Art(..) => ROW_ART,
    };
    let had_album = row.album.is_some();
    // (a row that never had an album keeps the spacer before its trail)
    let shown = row_columns(row.room, lead_w, TRAIL_W, had_album, !had_album);
    let play_glyph = |size: f32| svg().path("icons/play-fill.svg").size(px(size)).text_color(c(INK));
    let lead_box = match row.lead {
        Lead::Number(n) => div()
            .flex_none()
            .w(px(28.))
            .h(px(20.))
            .flex()
            .items_center()
            .justify_end()
            .relative()
            .text_size(px(13.5))
            .font_features(tabular())
            .text_color(c(QUIET))
            .child(
                div()
                    .when(can_play, |d| d.group_hover(ROW_GROUP, |s| s.invisible()))
                    .child(if row.playing { level_bars(row.animate) } else { n.to_string().into_any_element() }),
            )
            .when(can_play, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_end()
                        .invisible()
                        .group_hover(ROW_GROUP, |s| s.visible())
                        .child(play_glyph(13.)),
                )
            }),
        Lead::Art(image, fallback) => div()
            .flex_none()
            .relative()
            .child(artwork(image, fallback, ROW_ART))
            .when(row.playing, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(art_radius(ROW_ART)))
                        .bg(ca(0x000000, 0.5))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(level_bars(row.animate)),
                )
            })
            .when(can_play, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(art_radius(ROW_ART)))
                        .bg(ca(0x000000, 0.5))
                        .flex()
                        .items_center()
                        .justify_center()
                        .invisible()
                        .group_hover(ROW_GROUP, |s| s.visible())
                        .child(play_glyph(15.)),
                )
            }),
    };
    let lead = match row.on_play {
        Some(on_play) => div()
            .id((id.clone(), "lead"))
            .flex_none()
            .on_click(move |ev, window, cx| {
                cx.stop_propagation();
                on_play(ev, window, cx)
            })
            .child(lead_box)
            .into_any_element(),
        None => lead_box.into_any_element(),
    };
    let title_color = c(if row.playing { ACCENT } else { STRONG });
    let Marks { title: title_marks, artists: artist_marks, album: album_marks } = row.marks;
    // The artists (META) and album (DIM) brighten to BODY under the pointer
    let RowLinks { artists: artist_links, on_artist, on_artist_hover, on_album } = row.links;
    let artists_text = |text: SharedString, marks: Vec<std::ops::Range<usize>>| match &on_artist {
        Some(on) => {
            let text = link_text((id.clone(), "artists"), text).marks(marks).links(artist_links.clone(), on.clone());
            match &on_artist_hover {
                Some(h) => text.on_hover_link(h.clone()).into_any_element(),
                None => text.into_any_element(),
            }
        }
        None => marked_text(text, marks),
    };
    let title_line = div()
        .flex()
        .items_baseline()
        .gap(px(6.))
        .min_w_0()
        // The title gives way (with an ellipsis) before the explicit mark
        // does; the artists on a compact row give way first of all
        .child(
            div()
                .flex_shrink(1.)
                .min_w_0()
                .max_w_full()
                .truncate()
                .text_size(px(14.5))
                .line_height(px(19.))
                .text_color(title_color)
                .child(marked(row.title, title_marks, !row.playing)),
        )
        .when(row.explicit, |d| d.child(explicit_mark()))
        .when(row.compact && !row.artists.is_empty(), |d| {
            d.child(div().min_w_0().truncate().text_size(px(13.)).text_color(c(META)).child(artists_text(row.artists.clone(), artist_marks.clone())))
        });
    let text = grow(div(), TITLE_PARTS).flex().flex_col().gap(px(2.)).child(title_line).when(!row.compact, |d| {
        d.child(div().min_w_0().truncate().text_size(px(13.)).line_height(px(17.)).text_color(c(META)).child(artists_text(row.artists, artist_marks)))
    });
    let has_actions = !row.hover_actions.is_empty() && shown.verbs;
    // The verbs hold their place while hidden: hover changes no layout
    let trail = div()
        .flex_none()
        .when(shown.verbs, |d| d.w(px(TRAIL_W)))
        .flex()
        .items_center()
        .justify_end()
        .gap(px(ROW_VERBS_GAP))
        .when(has_actions, |d| d.child(row_verbs().invisible().group_hover(ROW_GROUP, |s| s.visible()).children(row.hover_actions)))
        .child(div().text_size(px(13.5)).font_features(tabular()).text_color(c(QUIET)).child(fmt_duration(row.duration_ms)));
    let album = row.album.filter(|_| shown.album).map(|album| match on_album {
        Some(on) => {
            let whole = std::iter::once(0..album.len()).collect();
            link_text((id.clone(), "album"), album).marks(album_marks).links(whole, on).into_any_element()
        }
        None => marked_text(album, album_marks),
    });
    let block = row.selected;
    div()
        .id(id)
        .mx(px(-12.))
        .px(px(12.))
        .h(px(if row.compact { 48. } else { TRACK_ROW }))
        .flex()
        .items_center()
        .gap(px(ROW_GAP))
        .rounded(px(8.))
        .when(block && row.joined.0, |d| d.rounded_t(px(0.)))
        .when(block && row.joined.1, |d| d.rounded_b(px(0.)))
        .when(!row.unavailable, |d| d.cursor_pointer())
        // Greyed, but still readable, and it says why on hover
        .when(row.unavailable, |d| d.opacity(0.55).tooltip(crate::widgets::tip("Not available in your country")))
        .group(ROW_GROUP)
        .when(block, |d| d.bg(ca(ACCENT, if row.cursor { 0.17 } else { 0.11 })))
        .when(!block && row.cursor, |d| d.bg(veil(HOVER_STRONG)))
        .when(!block && !row.cursor, |d| d.hover(|s| s.bg(veil(ROW))))
        .child(lead)
        .child(text)
        .when(shown.album || (!had_album && shown.trail), |d| d.child(div().w(px(ROW_SPACER)).flex_none()))
        .map(|d| match album {
            Some(album) => d.child(grow(div(), ALBUM_PARTS).truncate().text_size(px(13.5)).text_color(c(DIM)).child(album)),
            None => d,
        })
        .when(shown.trail, |d| d.child(trail))
}

/// "E" for explicit: a bare letter, no box
pub fn explicit_mark() -> Div {
    div()
        .flex_none()
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(HINT))
        .child("E")
}

/// The glyph for "Play next": the front of the queue
pub const PLAY_NEXT_ICON: &str = "icons/list-start.svg";
/// The glyph for "Add to queue": the back of the queue
pub const ADD_TO_QUEUE_ICON: &str = "icons/list-end.svg";

/// A row's hover glyph button: its box (the hit target, most of a 56 pt
/// row's height, a toolbar button's ground on hover) and the glyph inside
pub const ROW_ICON: f32 = 40.;
pub const ROW_ICON_GLYPH: f32 = 18.;
/// The space between a row glyph button's edge and its glyph: pull a run of
/// them out by this, so the glyphs end on the column edge
pub const ROW_ICON_INSET: f32 = (ROW_ICON - ROW_ICON_GLYPH) / 2.;
/// Between two row glyph buttons' grounds
pub const ROW_ICONS_GAP: f32 = 2.;
/// A run of two row glyph buttons (play next, add to queue)
pub const ROW_VERBS_W: f32 = 2. * ROW_ICON + ROW_ICONS_GAP;
/// Between the run's last ground and the text after it (a row's duration or
/// count): with the glyph's inset, about a row's gap of air
pub const ROW_VERBS_GAP: f32 = 4.;

/// The run that holds a row's glyph buttons, as wide as two of them
pub fn row_verbs() -> Div {
    div().flex_none().w(px(ROW_VERBS_W)).flex().items_center().justify_end().gap(px(ROW_ICONS_GAP))
}

/// A small, quiet glyph button: no ground until hovered, then the ground
/// comes up and the glyph brightens. `size` is the box, `glyph` the icon.
/// (Its look is `HearthButtons::glyph` in the theme's `kiln_theme()`.)
pub fn glyph_button(id: impl Into<ElementId>, icon: &'static str, size: f32, glyph: f32) -> Button {
    Button::bare(id)
        .variant(ButtonVariant::Themed(|t| t.look::<HearthButtons>().glyph))
        .icon(icon)
        .icon_size(glyph)
        .size(px(size))
}

/// A row's hover actions ("Play next", "Add to queue", the queue's ×)
pub fn row_icon_button(id: impl Into<ElementId>, icon: &'static str) -> Button {
    glyph_button(id, icon, ROW_ICON, ROW_ICON_GLYPH)
}

/// A cover in a grid (home shelves, the library): art over title (STRONG)
/// over a subtitle (META)
pub fn cover_card(
    id: impl Into<ElementId>,
    image: impl Into<Cover>,
    fallback: Option<u32>,
    size: f32,
    round: bool,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .w(px(size + 24.))
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(3.))
        .rounded(px(10.))
        .cursor_pointer()
        .hover(|s| s.bg(veil(ROW)))
        .child(div().mb(px(9.)).child(if round { artist_picture(image, fallback, size) } else { artwork(image, fallback, size) }))
        .child(div().truncate().text_size(px(14.)).text_color(c(STRONG)).when(round, |d| d.text_center()).child(title.into()))
        .child(div().truncate().text_size(px(12.5)).text_color(c(META)).when(round, |d| d.text_center()).child(subtitle.into()))
}

/// A transport glyph's square box, `size` points, in one of the transport
/// looks (`HearthButtons` in the theme's `kiln_theme()`); the glyph is
/// `glyph` of the box
fn transport_glyph(id: impl Into<ElementId>, look: fn(&kiln_ui::Theme) -> kiln_ui::ButtonLook, icon: &'static str, size: f32, glyph: f32) -> Button {
    Button::bare(id).variant(ButtonVariant::Themed(look)).icon(icon).icon_size(size * glyph).size(px(size))
}

/// A plain glyph control among the transport ones (a page's queue verbs
/// beside its shuffle): Shuffle-off's quiet glyph and hover ground
pub fn icon_button(id: impl Into<ElementId>, icon: &'static str, size: f32) -> Button {
    toggle_button(id, icon, size, false)
}

/// A transport glyph (previous, next, shuffle, queue). `active` lights it in
/// the accent (shuffle on, the queue open).
/// Shuffle and repeat: accent when on, a step quieter than previous and
/// next when off, so the two kinds of control read apart
/// (Its look is `HearthButtons::toggle`.)
pub fn toggle_button(id: impl Into<ElementId>, icon: &'static str, size: f32, on: bool) -> Button {
    transport_glyph(id, |t| t.look::<HearthButtons>().toggle, icon, size, 0.5)
        .relative()
        .when(on, |b| b.icon_color(c(ACCENT)).child(on_dot(size)))
}

/// A 3 pt accent dot under a toggle that's on: the state reads without
/// telling the accent from grey
fn on_dot(size: f32) -> Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom(px((size * 0.1).round()))
        .flex()
        .justify_center()
        .child(div().size(px(3.)).rounded_full().bg(c(ACCENT)))
}

/// (Its look is `HearthButtons::transport`.)
pub fn transport_button(id: impl Into<ElementId>, icon: &'static str, size: f32, active: bool) -> Button {
    transport_glyph(id, |t| t.look::<HearthButtons>().transport, icon, size, 0.5)
        .relative()
        .when(active, |b| b.icon_color(c(ACCENT)).child(on_dot(size)))
}

/// A transport button with nothing to act on: a faint glyph, no hover, no
/// pointer (the bar while nothing can play). It still takes a click; the
/// call site decides what that does. (Its look is `HearthButtons::inert`.)
pub fn inert_button(id: impl Into<ElementId>, icon: &'static str, size: f32) -> Button {
    transport_glyph(id, |t| t.look::<HearthButtons>().inert, icon, size, 0.5)
}

/// The play disc with nothing to play: Flint's disabled look, a grey disc
/// with a grey glyph (Its look is `HearthButtons::inert_play`.)
pub fn inert_play_button(id: impl Into<ElementId>, size: f32) -> Button {
    transport_glyph(id, |t| t.look::<HearthButtons>().inert_play, "icons/play-fill.svg", size, 0.42).rounded_full()
}

/// The round play / pause button: the accent, like every control
/// (Its look is `HearthButtons::play`.)
pub fn play_button(id: impl Into<ElementId>, playing: bool, size: f32) -> Button {
    let icon = if playing { "icons/pause-fill.svg" } else { "icons/play-fill.svg" };
    transport_glyph(id, |t| t.look::<HearthButtons>().play, icon, size, 0.42).rounded_full()
}

/// A thin progress line: the played part in the accent
pub fn progress_line(fraction: f32, height: f32) -> Div {
    line_with_fill(fraction, height, None)
}

/// A line whose fill rests in a quiet grey and takes the accent while
/// `group` is hovered (the volume: present, not shouting)
pub fn quiet_seek_line(fraction: f32, height: f32, group: &'static str) -> Div {
    slider_line(fraction, height, group, true, false)
}

/// A seek line or volume line. While `held` (being dragged) it keeps its
/// knob and the accent even when the pointer wanders off the strip.
pub fn slider_line(fraction: f32, height: f32, group: &'static str, quiet: bool, held: bool) -> Div {
    let quiet = (quiet && !held).then_some(group);
    with_knob(line_with_fill(fraction, height, quiet), fraction, height, group, held)
}

fn line_with_fill(fraction: f32, height: f32, quiet: Option<&'static str>) -> Div {
    let f = fraction.clamp(0., 1.);
    div()
        .relative()
        .w_full()
        .h(px(height))
        .rounded_full()
        .bg(c(STACK))
        // Nothing filled at the very start: an empty fill's rounded ends
        // still draw a sliver of accent
        .when(f > 0.001, |d| {
            let fill = div().absolute().left_0().top_0().h_full().w(relative(f)).rounded_full();
            d.child(match quiet {
                None => fill.bg(c(ACCENT)),
                Some(group) => fill.bg(c(DIM)).group_hover(group, |s| s.bg(c(ACCENT))),
            })
        })
}

/// A progress line that shows its knob while `group` is hovered (the bar's
/// seek line, the volume)
pub fn seek_line(fraction: f32, height: f32, group: &'static str) -> Div {
    slider_line(fraction, height, group, false, false)
}

fn with_knob(line: Div, fraction: f32, height: f32, group: &'static str, held: bool) -> Div {
    let f = fraction.clamp(0., 1.);
    line.child(
        div()
            .absolute()
            .top(px(height / 2. - 5.))
            .left(relative(f))
            .ml(px(-5.))
            .size(px(10.))
            .rounded_full()
            .bg(c(INK))
            .when(!held, |d| d.invisible().group_hover(group, |s| s.visible())),
    )
}

/// A sidebar destination ("Home", "Search", "Library")
pub fn nav_item(id: impl Into<ElementId>, icon: &'static str, label: impl Into<SharedString>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        // The icon sits in a box as wide as a playlist's art, so nav labels
        // and playlist names start on one line
        .gap(px(10.))
        .h(px(36.))
        .px(px(6.))
        .rounded(px(8.))
        .cursor_pointer()
        .text_size(px(14.))
        .when(active, |d| d.bg(veil(HOVER)).text_color(c(INK)).font_weight(FontWeight::MEDIUM))
        .when(!active, |d| d.text_color(c(DIM)))
        .hover(|s| s.bg(veil(HOVER)).text_color(c(INK)))
        .child(
            div()
                .flex_none()
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .child(svg().path(icon).size(px(17.)).text_color(c(if active { INK } else { QUIET }))),
        )
        .child(label.into())
}

/// A playlist in the sidebar: small art and a truncated name
pub fn sidebar_playlist(
    id: impl Into<ElementId>,
    image: impl Into<Cover>,
    fallback: Option<u32>,
    name: impl Into<SharedString>,
    active: bool,
    playing: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        // A fixed pitch: a long list scrolls instead of squeezing its rows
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
        .child(artwork(image, fallback, 26.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(c(if active || playing { INK } else { MUTED }))
                .child(name.into()),
        )
        // The playing playlist: a small speaker at the row's end
        .when(playing, |d| d.child(svg().path("icons/volume-2.svg").size(px(13.)).flex_none().text_color(c(ACCENT))))
}

/// A playlist folder in the sidebar: a playlist's row with a folder glyph
/// for its art, and a chevron that says whether its inside shows
pub fn sidebar_folder(id: impl Into<ElementId>, name: impl Into<SharedString>, open: bool, playing: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(10.))
        .h(px(36.))
        .px(px(6.))
        .rounded(px(7.))
        .cursor_pointer()
        .text_size(px(13.5))
        .hover(|s| s.bg(veil(HOVER)))
        .child(folder_tile(26.))
        .child(div().flex_1().min_w_0().truncate().text_color(c(if playing { INK } else { MUTED })).child(name.into()))
        .when(playing, |d| d.child(svg().path("icons/volume-2.svg").size(px(13.)).flex_none().text_color(c(ACCENT))))
        .child(svg().path(if open { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" }).size(px(13.)).flex_none().text_color(c(QUIET)))
}

/// A folder's glyph on a tile the size and shape of a cover
pub fn folder_tile(size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(art_radius(size)))
        .bg(veil(HOVER_STRONG))
        .flex()
        .items_center()
        .justify_center()
        .child(svg().path("icons/folder.svg").size(px((size * 0.5).max(13.))).text_color(c(QUIET)))
}

/// "3:07", or "1:02:03" past an hour
pub fn fmt_duration(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// A collection's running time: "47 min", "2 hr 5 min"
pub fn fmt_total(ms: u64) -> String {
    let min = (ms + 30_000) / 60_000;
    match (min / 60, min % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} hr"),
        (h, m) => format!("{h} hr {m} min"),
    }
}

/// "1 song", "12 songs"
pub fn fmt_count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::{fmt_count, fmt_duration, fmt_total};

    #[test]
    fn durations() {
        assert_eq!(fmt_duration(0), "0:00");
        assert_eq!(fmt_duration(187_400), "3:07");
        assert_eq!(fmt_duration(3_723_000), "1:02:03");
        assert_eq!(fmt_total(47 * 60_000 + 10_000), "47 min");
        assert_eq!(fmt_total(125 * 60_000), "2 hr 5 min");
        assert_eq!(fmt_total(120 * 60_000), "2 hr");
        assert_eq!(fmt_count(1, "song", "songs"), "1 song");
        assert_eq!(fmt_count(12, "song", "songs"), "12 songs");
    }
}

#[cfg(test)]
mod row_tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_narrow_row_gives_up_album_then_verbs_then_duration() {
        let all = RowColumns { album: true, verbs: true, trail: true };
        // A playlist's rows at 100% in a laptop's window, and in an infinitely wide one
        assert_eq!(row_columns(1088., ROW_ART, TRAIL_W, true, false), all);
        assert_eq!(row_columns(f32::INFINITY, ROW_ART, TRAIL_W, true, false), all);
        // An album's own rows have no album column, and keep the rest
        assert_eq!(row_columns(1088., 28., TRAIL_W, false, true), RowColumns { album: false, ..all });
        // Narrowing: the album goes first, then the verbs' room, then the duration
        let mut last = all;
        let mut seen = vec![all];
        for room in (100..1088).rev().map(|r| r as f32) {
            let now = row_columns(room, ROW_ART, TRAIL_W, true, false);
            assert!(now.album <= last.album && now.verbs <= last.verbs && now.trail <= last.trail, "{room}: {now:?} after {last:?}");
            if now != last {
                seen.push(now);
            }
            last = now;
        }
        assert_eq!(seen.len(), 4, "{seen:?}");
        // The title and artist keep their room until nothing else is left to give
        let text = |room: f32| {
            let s = row_columns(room, ROW_ART, TRAIL_W, true, false);
            room - ROW_ART - 14. - if s.trail { 14. + if s.verbs { TRAIL_W } else { TRAIL_W - ROW_VERBS_W - ROW_VERBS_GAP } } else { 0. }
        };
        for room in [163., 248., 300., 400., 500.] {
            assert!(text(room) >= ROW_TEXT_MIN.min(room - ROW_ART - 14.), "{room}: {}", text(room));
        }
    }
}
