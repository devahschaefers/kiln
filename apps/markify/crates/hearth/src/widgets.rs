//! Small building blocks shared by every screen, ported from Flint
//! (`~/Dev/Flint/crates/flint/src/views/widgets.rs`): the popover panel and its
//! rows, text actions, buttons, pills, the toggle switch, key hints. The
//! initials avatar stays for artists without a picture.

#![allow(dead_code)]

use crate::theme::*;
use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
pub type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Initials disc: the one ornament in the language, in a person's color
pub fn avatar(initials: impl Into<SharedString>, color: u32, size: f32) -> Div {
    let font = (size * 0.37 * 2.0).round() / 2.0;
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .bg(c(color))
        .text_color(c(INK))
        .text_size(px(font))
        .font_weight(FontWeight::SEMIBOLD)
        .line_height(px(font))
        .child(initials.into())
}

/// Section label ("Today", "Yesterday"); whitespace above separates
pub fn section_label(label: impl Into<SharedString>) -> Div {
    section_row().child(label.into())
}

/// The row a section label sits in, empty, for headers that carry more than
/// the label (the thread lists' "Mark all done" check in the left gutter)
pub fn section_row() -> Div {
    div()
        .mt(px(28.))
        .mb(px(4.))
        .flex()
        .items_center()
        .h(px(26.))
        .text_size(px(13.5))
        .text_color(c(META))
}

/// The first row of a page: back link on the left, actions on the right, all
/// centred on one line so nothing sits higher than its neighbour
pub fn top_row() -> Div {
    div().flex().items_center().h(px(TOP_ROW)).gap(px(8.))
}

/// A page title ("Inbox", a subject, "Settings")
pub fn page_title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(24.))
        .line_height(px(30.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(INK))
        .child(text.into())
}

/// Text actions at the end of a row, pulled out by their own padding so the
/// words end on the column edge, level with the dates below
pub fn trailing_actions() -> Div {
    div().flex().flex_none().items_center().gap(px(2.)).mr(px(-BUTTON_PAD))
}

/// Small text action ("Mark all done", "Done", "Pin")
pub fn text_action(id: impl Into<ElementId>, label: impl Into<SharedString>, accent_hover: bool, on_click: OnClick) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(BUTTON_SMALL))
        .whitespace_nowrap()
        .rounded(px(7.))
        .px(px(BUTTON_PAD))
        .text_size(px(13.))
        .text_color(c(DIM))
        .cursor_pointer()
        .hover(move |s| s.bg(veil(HOVER)).text_color(c(if accent_hover { ACCENT } else { INK })))
        .on_click(on_click)
        .child(label.into())
}

/// A verb under the cursor; appears on row hover in place of the date
pub fn row_action(id: impl Into<ElementId>, label: impl Into<SharedString>, accent: bool, on_click: OnClick) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(BUTTON_SMALL))
        .rounded(px(7.))
        .px(px(BUTTON_PAD))
        .cursor_pointer()
        .when(accent, |d| d.text_color(c(ACCENT)))
        .hover(|s| s.bg(c(LINE_STRONG)).text_color(c(ACCENT)))
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx)
        })
        .child(label.into())
}

/// A popover panel that scrolls rather than running off a short window
pub fn bounded_popover_panel(width: f32, max_height: Pixels) -> Stateful<Div> {
    popover_panel(width)
        .id("popover-panel")
        .max_h(max_height)
        .overflow_y_scroll()
        .restrict_scroll_to_axis()
}

/// The floating panel used by the header menu, the filter, and context menus
pub fn popover_panel(width: f32) -> Div {
    div()
        .w(px(width))
        .py(px(8.))
        .rounded(px(10.))
        .border_1()
        .border_color(c(EDGE))
        .bg(c(POPOVER))
        .text_size(px(13.5))
        .shadow(vec![BoxShadow {
            color: hsla(0., 0., 0., 0.5),
            offset: point(px(0.), px(16.)),
            blur_radius: px(48.),
            spread_radius: px(0.),
            inset: false,
        }])
        // Clicks inside the panel never reach the backdrop behind it
        .occlude()
}

pub fn popover_label(label: impl Into<SharedString>) -> Div {
    div()
        .px(px(16.))
        .pt(px(4.))
        .pb(px(6.))
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(LABEL))
        .child(label.into().to_uppercase())
}

pub fn popover_item(id: impl Into<ElementId>, active: bool, on_click: OnClick) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(9.))
        .px(px(16.))
        .py(px(7.))
        .cursor_pointer()
        .text_color(c(if active { INK } else { BODY }))
        .hover(|s| s.bg(c(HOVER_STRONG)).text_color(c(INK)))
        .on_click(on_click)
}

pub fn popover_divider() -> Div {
    div().my(px(8.)).h(px(1.)).bg(c(EDGE))
}

pub fn spacer() -> Div {
    div().flex_1()
}

/// Account color dot (or the hollow "all accounts" ring)
pub fn dot(color: Option<u32>) -> Div {
    let d = div().size(px(8.)).flex_shrink_0().rounded_full();
    match color {
        Some(col) => d.bg(c(col)),
        None => d.border_1().border_color(c(RULE_HOVER)),
    }
}

pub fn check() -> Div {
    div().text_color(c(ACCENT)).child("✓")
}

/// 36×20 switch: accent when on, dark when off
pub fn toggle(id: impl Into<ElementId>, on: bool, on_click: OnClick) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex_shrink_0()
        .w(px(36.))
        .h(px(20.))
        .rounded_full()
        .cursor_pointer()
        .bg(c(if on { ACCENT } else { OFF }))
        .on_click(on_click)
        .child(
            div()
                .absolute()
                .top(px(2.))
                .left(px(if on { 18. } else { 2. }))
                .size(px(16.))
                .rounded_full()
                .bg(c(INK)),
        )
}

/// Primary accent button ("Send", "Add account")
pub fn primary_button(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, on_click: OnClick) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(BUTTON))
        .min_w(px(76.))
        .rounded(px(8.))
        .px(px(18.))
        .text_size(px(13.5))
        .font_weight(FontWeight::SEMIBOLD)
        // Disabled reads as a plain grey button, not a dimmed blue one
        .when(!enabled, |d| d.bg(c(LINE_STRONG)).text_color(c(LABEL)))
        .when(enabled, |d| {
            d.bg(c(ACCENT)).text_color(c(ON_ACCENT)).cursor_pointer().hover(|s| s.bg(c(ACCENT_HOVER))).on_click(on_click)
        })
        .child(label.into())
}

/// A secondary button that reads as one at rest, with a hairline outline.
/// For the one action of a centred message ("Try again", "Search"), where a
/// borderless [`quiet_button`] would read as a label.
pub fn outline_button(id: impl Into<ElementId>, label: impl Into<SharedString>, on_click: OnClick) -> Stateful<Div> {
    pill_button(id, label, false, on_click).my(px(0.)).px(px(14.)).border_1().border_color(c(LINE_STRONG)).text_color(c(BODY))
}

/// Quiet secondary button ("Save draft", "Cancel")
pub fn quiet_button(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, on_click: OnClick) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(BUTTON))
        .rounded(px(8.))
        .px(px(12.))
        .text_size(px(13.5))
        .text_color(c(DIM))
        .when(!enabled, |d| d.opacity(0.4))
        .when(enabled, |d| {
            d.cursor_pointer().hover(|s| s.bg(c(LINE_STRONG)).text_color(c(BODY))).on_click(on_click)
        })
        .child(label.into())
}

/// The pill shape used by the toast and the outbox banner
pub fn pill() -> Div {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(px(12.))
        .rounded(px(20.))
        .border_1()
        .border_color(c(EDGE))
        .bg(c(HOVER_STRONG))
        .py(px(8.))
        .pl(px(18.))
        .pr(px(8.))
        .text_size(px(13.))
        .text_color(c(STRONG))
        .shadow(vec![BoxShadow {
            color: hsla(0., 0., 0., 0.5),
            offset: point(px(0.), px(6.)),
            blur_radius: px(20.),
            spread_radius: px(0.),
            inset: false,
        }])
}

pub fn pill_button(id: impl Into<ElementId>, label: impl Into<SharedString>, primary: bool, on_click: OnClick) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .h(px(BUTTON_SMALL))
        .rounded(px(7.))
        .px(px(BUTTON_PAD))
        .my(px(-4.))
        .cursor_pointer()
        .when(primary, |d| d.font_weight(FontWeight::SEMIBOLD).text_color(c(ACCENT)))
        .when(!primary, |d| d.text_color(c(QUIET)))
        .hover(|s| s.bg(c(BUTTON_HOVER)).text_color(c(INK)))
        .on_click(on_click)
        .child(label.into())
}

/// A glyph in the pill (the selection bar's queue verbs), sized and
/// grounded like `pill_button`. `primary` lights the glyph in the accent
pub fn pill_icon_button(id: impl Into<ElementId>, icon: &'static str, primary: bool, on_click: OnClick) -> Stateful<Div> {
    div()
        .id(id)
        .group(PILL_GLYPH_GROUP)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(PILL_ICON))
        .rounded(px(8.))
        .my(px(-4.))
        .cursor_pointer()
        .hover(|s| s.bg(c(BUTTON_HOVER)))
        .on_click(on_click)
        // An svg takes no colour from its parent: the hover rides on the group
        .child(
            svg()
                .path(icon)
                .size(px(PILL_GLYPH))
                .text_color(c(if primary { ACCENT } else { QUIET }))
                .group_hover(PILL_GLYPH_GROUP, |s| s.text_color(c(INK))),
        )
}

/// A `pill_icon_button`'s box (the hit target; it sets the pill's height)
/// and the glyph inside it, a row glyph's size
pub const PILL_ICON: f32 = 36.;
pub const PILL_GLYPH: f32 = 18.;
const PILL_GLYPH_GROUP: &str = "hearth-pill-glyph";

/// Small in-flight marker (the CSS spinner's stand-in)
pub fn spinner() -> Div {
    div()
        .size(px(11.))
        .flex_shrink_0()
        .rounded_full()
        .border(px(1.5))
        .border_color(c(META))
}

/// A keyboard shortcut or usage hint beside a control ("⌘,", "esc", "⏎ open")
pub fn key_hint(text: impl Into<SharedString>) -> Div {
    div().flex_none().whitespace_nowrap().text_size(px(11.5)).text_color(c(LABEL)).child(text.into())
}

/// A small tooltip in the popover's ground: `.tooltip(tip("Play next  ⌥↩"))`
pub fn tip(text: &'static str) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| cx.new(|_| Tip(text.into())).into()
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .font_family(FONT)
            .px(px(9.))
            .py(px(5.))
            .rounded(px(7.))
            .border_1()
            .border_color(c(EDGE))
            .bg(c(POPOVER))
            .text_size(px(12.))
            .text_color(c(BODY))
            .child(self.0.clone())
    }
}
