//! What floats over the window: the quiet confirmation (Flint's pill, with
//! Undo), right-click menus (Flint's popover), and what a drag carries.

use crate::app::*;
use crate::interact::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::music::{ADD_TO_QUEUE_ICON, PLAY_NEXT_ICON};
use hearth::px;
use hearth::theme::*;
use hearth::widgets::*;

impl MarkifyApp {
    /// Several rows selected: how many, and the two queue verbs (glyphs,
    /// with their keys beside them), floating over the bottom of the page
    /// column
    pub fn render_selection_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.sel.len() < 2 {
            return None;
        }
        let tracks = self.selected_tracks();
        if tracks.len() < 2 {
            return None;
        }
        let total: u64 = tracks.iter().map(|t| t.duration_ms).sum();
        let summary = format!("{} songs · {}", tracks.len(), hearth::music::fmt_total(total));
        Some(
            div()
                .absolute()
                .bottom(px(16.))
                .left_0()
                .right_0()
                .px(px(12.))
                .flex()
                .justify_center()
                .child(
                    pill()
                        .occlude()
                        .child(div().flex_none().text_color(c(INK)).child(summary))
                        .child(glyph_with_key(
                            pill_icon_button("sel-next", PLAY_NEXT_ICON, true, Box::new(cx.listener(|this, _, _, cx| this.place_selection(Placement::Next, cx))))
                                .tooltip(tip("Play next  ⌥↩")),
                            "⌥↩",
                        ))
                        .child(glyph_with_key(
                            pill_icon_button("sel-queue", ADD_TO_QUEUE_ICON, false, Box::new(cx.listener(|this, _, _, cx| this.place_selection(Placement::Last, cx))))
                                .tooltip(tip("Add to queue  ⇧↩")),
                            "⇧↩",
                        ))
                        // esc clears the selection; so does a click on it
                        .child(
                            div()
                                .id("sel-clear")
                                .mr(px(8.))
                                .cursor_pointer()
                                .tooltip(tip("Clear selection"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sel.clear();
                                    cx.notify();
                                }))
                                .child(key_hint("esc")),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The quiet confirmation, `bottom` points above the bottom of whatever
    /// it floats in (the page column, or the window over lyrics)
    pub fn render_toast(&mut self, bottom: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = self.toast.as_ref()?;
        let action = toast.action;
        let undo = action == ToastAction::Undo;
        let seq = toast.seq as usize;
        Some(
            div()
                .absolute()
                .bottom(px(bottom))
                .left_0()
                .right_0()
                .px(px(12.))
                .flex()
                .justify_center()
                // Each new toast rises into place as it fades in, so a quick
                // run of them reads as a run (`AppearLook` in the theme)
                .child(kiln_ui::Appear::new(
                    ("toast-in", seq),
                    pill()
                        .max_w(px(560.))
                        .occlude()
                        .child(div().min_w_0().truncate().child(toast.text.clone()))
                        .when(undo, |d| {
                            d.child(
                                with_key(
                                    pill_button(
                                        "toast-undo",
                                        "Undo",
                                        true,
                                        Box::new(cx.listener(|this, _, _, cx| {
                                            this.toast = None;
                                            this.undo(cx);
                                        })),
                                    ),
                                    "⌘Z",
                                )
                                .mr(px(8.)),
                            )
                        })
                        .when(action == ToastAction::SetUp, |d| {
                            d.child(pill_button(
                                "toast-setup",
                                "Set up",
                                true,
                                Box::new(cx.listener(|this, _, _, cx| {
                                    this.toast = None;
                                    this.navigate(Route::Setup, cx);
                                })),
                            ))
                        })
                        .when(action == ToastAction::None, |d| d.pr(px(18.))),
                ))
                .into_any_element(),
        )
    }

    /// The pointer over an entry picks it, as ↑↓ would: one highlight,
    /// never a keyed one and a hovered one at once
    fn menu_hovered(&mut self, i: usize, hovered: bool, cx: &mut Context<Self>) {
        if let Some(menu) = self.context_menu.as_mut().filter(|m| hovered && m.selected != Some(i)) {
            menu.selected = Some(i);
            cx.notify();
        }
    }

    /// The context menu, at a zoom that keeps all of it inside the window
    /// (growing more slowly as it nears the window's height, so every step
    /// of ⌘ + still shows; it scrolls only if the estimate falls short)
    pub fn render_context_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let tall: f32 = MENU_PAD + menu.entries.iter().map(|e| if matches!(e, MenuEntry::Separator) { MENU_DIVIDER } else { MENU_ITEM }).sum::<f32>();
        let zoom = hearth::zoom::toward(hearth::zoom::chosen(), (f32::from(self.viewport.height) - 2. * MENU_MARGIN) / tall);
        hearth::zoom::scoped(zoom, || self.render_context_menu_at(cx))
    }

    fn render_context_menu_at(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let max_h = self.viewport.height - gpui_kit::px(2. * MENU_MARGIN);
        let mut panel = context_menu(menu.position, max_h);
        // Choices can be names (the devices): the menu widens for them
        if menu.entries.iter().any(|e| matches!(e, MenuEntry::Choice(..))) {
            panel = panel.w_auto().min_w(px(MENU_WIDTH)).max_w(px(MENU_WIDEST));
        }
        let keyed = menu.selected;
        for (i, entry) in menu.entries.iter().enumerate() {
            let on = keyed == Some(i);
            panel = match entry {
                MenuEntry::Separator => panel.child(popover_divider()),
                MenuEntry::Item(label, hint, action) => {
                    let action = action.clone();
                    panel.child(
                        popover_item(
                            ("ctx", i),
                            on,
                            Box::new(cx.listener(move |this, _, window, cx| {
                                this.context_menu = None;
                                action(this, window, cx);
                                cx.notify();
                            })),
                        )
                        .when(on, |d| d.bg(c(HOVER_STRONG)))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.menu_hovered(i, *hovered, cx)))
                        .child(div().flex_1().child(label.clone()))
                        .children(hint.map(key_hint)),
                    )
                }
                // Opens in the menu's place (the menu stays open)
                MenuEntry::Submenu(label, _) => panel.child(
                    popover_item(
                        ("ctx", i),
                        on,
                        Box::new(cx.listener(move |this, _, _, cx| {
                            if let Some(menu) = this.context_menu.as_mut() {
                                menu.open(i);
                            }
                            cx.notify();
                        })),
                    )
                    .when(on, |d| d.bg(c(HOVER_STRONG)))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.menu_hovered(i, *hovered, cx)))
                    .child(div().flex_1().child(label.clone()))
                    .child(svg().path("icons/chevron-right.svg").flex_none().size(px(13.)).text_color(c(QUIET))),
                ),
                // A submenu's head: its name, and the way back
                MenuEntry::Back(label) => panel.child(
                    popover_item(
                        ("ctx", i),
                        on,
                        Box::new(cx.listener(move |this, _, _, cx| {
                            if let Some(menu) = this.context_menu.as_mut() {
                                menu.back();
                            }
                            cx.notify();
                        })),
                    )
                    .when(on, |d| d.bg(c(HOVER_STRONG)))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.menu_hovered(i, *hovered, cx)))
                    .text_color(c(META))
                    .child(svg().path("icons/chevron-left.svg").flex_none().size(px(13.)).text_color(c(QUIET)).mr(px(4.)))
                    .child(div().flex_1().child(label.clone())),
                ),
                MenuEntry::Choice(label, note, chosen, action) => {
                    let action = action.clone();
                    panel.child(
                        popover_item(
                            ("ctx", i),
                            on,
                            Box::new(cx.listener(move |this, _, window, cx| {
                                this.context_menu = None;
                                action(this, window, cx);
                                cx.notify();
                            })),
                        )
                        .when(on, |d| d.bg(c(HOVER_STRONG)))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.menu_hovered(i, *hovered, cx)))
                        .child(div().flex_none().w(px(16.)).when(*chosen, |d| d.child(check())))
                        .child(div().debug_selector(|| "menu-choice-label".into()).min_w_0().truncate().child(label.clone()))
                        .children(note.map(|note| div().debug_selector(|| "menu-choice-note".into()).flex_none().child(note))),
                    )
                }
            };
        }
        Some(panel.into_any_element())
    }
}

/// A menu's rows at 100%, a little generous: an item (13.5 pt type and 7
/// above and below), a divider, the panel's padding and border; and how
/// far it keeps from the window's edges, in window points
const MENU_ITEM: f32 = 38.;
const MENU_DIVIDER: f32 = 17.;
const MENU_PAD: f32 = 18.;
const MENU_MARGIN: f32 = 8.;
/// A menu's usual width (the theme's), and the most one of names grows to
const MENU_WIDTH: f32 = 220.;
pub(crate) const MENU_WIDEST: f32 = 480.;

/// What a drag of page rows looks like under the cursor
pub struct DragPreview {
    pub label: SharedString,
    /// Up to three covers, front first (decoded ones only), and how many
    /// songs move
    pub covers: Vec<(Option<std::sync::Arc<RenderImage>>, Option<u32>)>,
    pub count: usize,
    /// Where on the row it was grabbed: it hangs beside the pointer, clear
    /// of what it's over. None: over the row it came from, as it lay.
    pub grabbed: Option<Point<Pixels>>,
}

impl DragPreview {
    pub fn text(label: impl Into<SharedString>) -> DragPreview {
        DragPreview { label: label.into(), covers: Vec::new(), count: 1, grabbed: None }
    }
}

/// The dragged covers' size, and how far each one behind steps out
const DRAG_ART: f32 = 36.;
const DRAG_STEP: f32 = 5.;
/// How far from the pointer a preview hangs, and the most it can be wide
const DRAG_ASIDE: f32 = 14.;
const DRAG_WIDEST: f32 = 340.;

impl Render for DragPreview {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let shadow = || {
            vec![BoxShadow {
                color: hsla(0., 0., 0., 0.45),
                offset: point(px(0.), px(4.)),
                blur_radius: px(12.),
                spread_radius: px(0.),
                inset: false,
            }]
        };
        // A little stack of covers: the first in front, the others peeking
        // out behind it up and to the right
        let n = self.covers.len();
        let stack = (n > 0).then(|| {
            let span = DRAG_ART + DRAG_STEP * (n.saturating_sub(1)) as f32;
            let mut stack = div().relative().flex_none().w(px(span)).h(px(span));
            for (k, (image, color)) in self.covers.iter().enumerate().rev() {
                let offset = DRAG_STEP * k as f32;
                stack = stack.child(
                    div()
                        .absolute()
                        .left(px(offset))
                        .top(px(DRAG_STEP * (n - 1) as f32 - offset))
                        .rounded(px(4.))
                        .shadow(shadow())
                        .opacity(1. - 0.18 * k as f32)
                        .child(hearth::art::artwork(image.clone(), *color, DRAG_ART)),
                );
            }
            // How many, on the stack's outer corner, clear of the covers
            // peeking out behind
            stack.when(self.count > 1, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(-7.))
                        .right(px(-7.))
                        .min_w(px(20.))
                        .h(px(20.))
                        .px(px(5.))
                        .rounded_full()
                        .bg(c(ACCENT))
                        .border_2()
                        .border_color(c(HOVER_STRONG))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(ON_ACCENT))
                        .child(self.count.to_string()),
                )
            })
        });
        let chip = div()
            .font_family(FONT)
            .flex()
            .items_center()
            .gap(px(10.))
            .p(px(6.))
            .pr(px(12.))
            .when(n == 0, |d| d.pl(px(12.)).h(px(30.)))
            .rounded(px(10.))
            .bg(c(HOVER_STRONG))
            .border_1()
            .border_color(c(EDGE))
            .shadow(shadow())
            .text_size(px(13.))
            .text_color(c(STRONG))
            .when(n == 0, |d| d.child(svg().path("icons/list-music.svg").size(px(14.)).text_color(c(ACCENT))))
            .children(stack)
            .child(div().max_w(px(240.)).truncate().child(self.label.clone()));
        let Some(grabbed) = self.grabbed else { return chip };
        // Right of the pointer, or left of it where the window ends
        let (aside, widest) = (px(DRAG_ASIDE), px(DRAG_WIDEST));
        let left = window.mouse_position().x + aside + widest > window.viewport_size().width;
        div().child(
            div()
                .absolute()
                .top(grabbed.y + aside)
                .left(if left { grabbed.x - aside - widest } else { grabbed.x + aside })
                .w(widest)
                .flex()
                .when(left, |d| d.justify_end())
                .child(chip.flex_none()),
        )
    }
}

/// A pill's button with its key right after it, quiet, as one unit
/// ("Undo ⌘Z"), instead of the key inside the button's accent label
fn with_key(button: impl IntoElement, key: &'static str) -> Div {
    div().flex().flex_none().items_center().child(button).child(key_hint(key).ml(px(-6.)))
}

/// The same for a glyph button: the key sits as far from the glyph as it
/// does from a word in `with_key`
fn glyph_with_key(button: impl IntoElement, key: &'static str) -> Div {
    let inset = (PILL_ICON - PILL_GLYPH) / 2.;
    div().flex().flex_none().items_center().child(button).child(key_hint(key).ml(px(BUTTON_PAD - 6. - inset)))
}
