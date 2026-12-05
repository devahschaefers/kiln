//! What floats over the window: the quiet confirmation (Flint's pill, with
//! Undo), right-click menus (Flint's popover), and what a drag carries.

use crate::app::*;
use crate::interact::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hearth::px;
use hearth::theme::*;
use hearth::widgets::*;

impl MarkifyApp {
    pub fn render_toast(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = self.toast.as_ref()?;
        let undo = toast.undo;
        Some(
            div()
                .absolute()
                .bottom(px(BAR_HEIGHT + 20.))
                .left_0()
                .right_0()
                .px(px(12.))
                .flex()
                .justify_center()
                .child(
                    pill()
                        .max_w(px(560.))
                        .occlude()
                        .child(div().min_w_0().truncate().child(toast.text.clone()))
                        .when(undo, |d| {
                            d.child(pill_button(
                                "toast-undo",
                                "Undo",
                                true,
                                Box::new(cx.listener(|this, _, _, cx| {
                                    this.toast = None;
                                    this.undo(cx);
                                })),
                            ))
                            .child(key_hint("⌘Z").mr(px(8.)))
                        })
                        .when(!undo, |d| d.pr(px(18.))),
                )
                .into_any_element(),
        )
    }

    pub fn render_context_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let max_h = self.viewport.height - px(24.);
        let mut panel = bounded_popover_panel(220., max_h).text_color(c(BODY));
        for (i, entry) in menu.entries.iter().enumerate() {
            panel = match entry {
                MenuEntry::Separator => panel.child(popover_divider()),
                MenuEntry::Item(label, hint, action) => {
                    let action = action.clone();
                    panel.child(
                        popover_item(
                            ("ctx", i),
                            false,
                            Box::new(cx.listener(move |this, _, window, cx| {
                                this.context_menu = None;
                                action(this, window, cx);
                                cx.notify();
                            })),
                        )
                        .child(div().flex_1().child(label.clone()))
                        .children(hint.map(key_hint)),
                    )
                }
            };
        }
        Some(deferred(anchored().position(menu.position).snap_to_window_with_margin(px(8.)).child(panel)).with_priority(2).into_any_element())
    }
}

/// What a drag of page rows looks like under the cursor
pub struct DragPreview {
    pub label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .font_family(FONT)
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .h(px(30.))
            .rounded(px(8.))
            .bg(c(HOVER_STRONG))
            .border_1()
            .border_color(c(EDGE))
            .text_size(px(13.))
            .text_color(c(STRONG))
            .child(svg().path("icons/list-music.svg").size(px(14.)).text_color(c(ACCENT)))
            .child(self.label.clone())
    }
}
