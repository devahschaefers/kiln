//! Small building blocks shared by every screen: the initials avatar, the
//! popover panel and its rows, text and icon actions, the toggle switch.

use crate::theme::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use crate::zoom::px;
use kiln_ui::{Button, ButtonLook, ButtonVariant, ContextMenu, KeyHint, PopoverDivider, PopoverItem, PopoverLabel, PopoverPanel, Toast, Toggle};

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

/// Actions at the end of a row, pulled out by their own padding so the words
/// or glyphs end on the column edge, level with the dates below
pub fn trailing_actions() -> Div {
    div().flex().flex_none().items_center().gap(px(2.)).mr(px(-BUTTON_PAD))
}

/// Small text action ("Mark all done")
/// (Its look is `FlintButtons::text_action` in the theme's `kiln_theme()`.)
pub fn text_action(id: impl Into<ElementId>, label: impl Into<SharedString>, accent_hover: bool, on_click: OnClick) -> Button {
    Button::new(id, label)
        .variant(ButtonVariant::Themed(|t| t.look::<FlintButtons>().text_action))
        .when(accent_hover, |b| b.hover(|s| s.text_color(c(ACCENT))))
        .on_click(on_click)
}

/// A verb under the cursor; appears on row hover in place of the date
/// (Its look is `FlintButtons::row_action` in the theme's `kiln_theme()`.)
pub fn row_action(id: impl Into<ElementId>, label: impl Into<SharedString>, accent: bool, on_click: OnClick) -> Button {
    Button::new(id, label)
        .variant(ButtonVariant::Themed(|t| t.look::<FlintButtons>().row_action))
        .when(accent, |b| b.text_color(c(ACCENT)))
        // The row under it has its own click
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx)
        })
}

/// An action shown as a glyph (Reply, Done, Pin); `name` is its tooltip
/// (Its look is `FlintButtons::icon_action` in the theme's `kiln_theme()`.)
pub fn icon_action(id: impl Into<ElementId>, icon: &'static str, name: impl Into<SharedString>, on_click: OnClick) -> IconAction {
    IconAction { id: id.into(), icon, name: name.into(), look: |theme| theme.look::<FlintButtons>().icon_action, on_click }
}

/// [`row_action`] shown as a glyph; `name` is its tooltip
/// (Its look is `FlintButtons::row_icon_action` in the theme's `kiln_theme()`.)
pub fn row_icon_action(id: impl Into<ElementId>, icon: &'static str, name: impl Into<SharedString>, on_click: OnClick) -> IconAction {
    IconAction {
        id: id.into(),
        icon,
        name: name.into(),
        look: |theme| theme.look::<FlintButtons>().row_icon_action,
        // The row under it has its own click
        on_click: Box::new(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx)
        }),
    }
}

/// See [`icon_action`] and [`row_icon_action`]
#[derive(IntoElement)]
pub struct IconAction {
    id: ElementId,
    icon: &'static str,
    name: SharedString,
    look: fn(&kiln_ui::Theme) -> ButtonLook,
    on_click: OnClick,
}

impl RenderOnce for IconAction {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // GPUI keeps a tooltip up, as it was first built, for as long as the
        // pointer rests where the button was: over whatever the click opened
        // there, or with the old word when the click renamed the action. So a
        // click puts it away until the pointer comes back, and an action by
        // another name is another button.
        let clicked = window.use_keyed_state((self.id.clone(), "clicked"), cx, |_, _| false);
        let named = !*clicked.read(cx);
        let set_clicked = move |now: bool, cx: &mut App| {
            if *clicked.read(cx) != now {
                clicked.update(cx, |clicked, cx| {
                    *clicked = now;
                    cx.notify();
                });
            }
        };
        let (look, on_click) = (self.look, self.on_click);
        Button::bare((self.id, self.name.clone()))
            .variant(ButtonVariant::Themed(look))
            .icon(self.icon)
            .when(named, |b| b.tooltip(kiln_ui::tooltip(self.name)))
            .on_hover({
                let set_clicked = set_clicked.clone();
                move |_, _, cx| set_clicked(false, cx)
            })
            .on_click(move |ev, window, cx| {
                set_clicked(true, cx);
                on_click(ev, window, cx)
            })
    }
}

/// The glyph and name of the action that pins a conversation, or unpins it
/// if it is pinned: the pin is filled while it is
pub fn pin_toggle(pinned: bool) -> (&'static str, &'static str) {
    if pinned {
        ("icons/pin-filled.svg", "Unpin")
    } else {
        ("icons/pin.svg", "Pin")
    }
}

/// A popover panel that scrolls rather than running off a short window
/// (Its look is `PopoverLook::panel` in the theme's `kiln_theme()`.)
pub fn bounded_popover_panel(width: f32, max_height: Pixels) -> PopoverPanel {
    PopoverPanel::new(width).bounded(max_height)
}

/// The floating panel used by the header menu, the filter, and context menus
pub fn popover_panel(width: f32) -> PopoverPanel {
    PopoverPanel::new(width)
}

/// A right-click menu at `position`, scrolling past `max_height`: a bounded
/// popover panel drawn over everything else
/// (Its look is `ContextMenuLook` in the theme's `kiln_theme()`.)
pub fn context_menu(position: Point<Pixels>, max_height: Pixels) -> ContextMenu {
    ContextMenu::new(position, max_height)
}

pub fn popover_label(label: impl Into<SharedString>) -> PopoverLabel {
    PopoverLabel::new(label)
}

pub fn popover_item(id: impl Into<ElementId>, active: bool, on_click: OnClick) -> PopoverItem {
    PopoverItem::new(id, active).on_click(on_click)
}

pub fn popover_divider() -> PopoverDivider {
    PopoverDivider::new()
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
/// (Its look is `ToggleLook` in the theme's `kiln_theme()`.)
pub fn toggle(id: impl Into<ElementId>, on: bool, on_click: OnClick) -> Toggle {
    Toggle::new(id, on).on_click(on_click)
}

/// Primary accent button ("Send", "Add account")
/// (Its look is `ButtonLooks::primary` in the theme's `kiln_theme()`.)
pub fn primary_button(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, on_click: OnClick) -> Button {
    Button::new(id, label).variant(ButtonVariant::Primary).disabled(!enabled).on_click(on_click)
}

/// Quiet secondary button ("Save draft", "Cancel")
/// (Its look is `ButtonLooks::secondary` in the theme's `kiln_theme()`.)
pub fn quiet_button(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, on_click: OnClick) -> Button {
    Button::new(id, label).variant(ButtonVariant::Secondary).disabled(!enabled).on_click(on_click)
}

/// The pill shape used by the toast and the outbox banner
/// (Its look is `ToastLook` in the theme's `kiln_theme()`.)
pub fn pill() -> Toast {
    Toast::new()
}

/// A text verb in a pill. `primary` lights it in the accent. (Its look is
/// `ButtonLooks::ghost` in the theme's `kiln_theme()`.)
pub fn pill_button(id: impl Into<ElementId>, label: impl Into<SharedString>, primary: bool, on_click: OnClick) -> Button {
    Button::new(id, label)
        .variant(ButtonVariant::Ghost)
        .when(primary, |b| b.font_weight(FontWeight::SEMIBOLD).text_color(c(ACCENT)))
        .on_click(on_click)
}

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
/// (Its look is `KeyHintLook` in the theme's `kiln_theme()`.)
pub fn key_hint(text: impl Into<SharedString>) -> KeyHint {
    KeyHint::new(text)
}
