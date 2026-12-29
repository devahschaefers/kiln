//! The window: drag band, the strip under the traffic lights, the current
//! page, and the overlays (outbox banner, composer, search, toast, menus).

use crate::app::*;
use crate::theme::*;
use crate::views::widgets::*;
use flint_core::{OpKind, OpState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use crate::zoom::px;
use kiln_ui::{Button, ButtonVariant};

impl Render for FlintApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.unused_images.free(window);
        if self.dev_open.is_some() {
            self.dev_open_pending(window, cx);
        }
        #[cfg(feature = "screenshots")]
        self.dev_schedule_shot(window, cx);
        self.viewport = window.viewport_size();
        let page = match &self.view {
            Screen::Thread(_) => self.render_thread(window, cx),
            Screen::Settings => self.render_settings(window, cx),
            _ => self.render_list(window, cx),
        };
        let menus_open = self.popover.is_some() || self.context_menu.is_some();

        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_open_search))
            .on_action(cx.listener(Self::on_open_search_slash))
            .on_action(cx.listener(Self::on_new_message))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_go_pins))
            .on_action(cx.listener(Self::on_go_drafts))
            .on_action(cx.listener(Self::on_go_sent))
            .on_action(cx.listener(Self::on_send))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_reset))
            .on_action(cx.listener(Self::on_search_up))
            .on_action(cx.listener(Self::on_search_down))
            .on_action(cx.listener(Self::on_search_enter))
            .on_action(cx.listener(Self::on_recipient_up))
            .on_action(cx.listener(Self::on_recipient_down))
            .on_action(cx.listener(Self::on_recipient_accept))
            .on_action(cx.listener(Self::on_recipient_dismiss))
            .on_action(cx.listener(Self::on_recipient_tab))
            .on_action(cx.listener(Self::on_recipient_backspace))
            .on_action(cx.listener(Self::on_reply))
            .on_action(cx.listener(Self::on_reply_all))
            .on_action(cx.listener(Self::on_forward))
            .on_action(cx.listener(Self::on_reply_letter))
            .on_action(cx.listener(Self::on_reply_all_letter))
            .on_action(cx.listener(Self::on_forward_letter))
            .on_action(cx.listener(Self::on_attach_files))
            .on_action(cx.listener(Self::on_find))
            .on_action(cx.listener(Self::on_find_next))
            .on_action(cx.listener(Self::on_find_previous))
            .capture_any_mouse_up(cx.listener(|this, _, window, cx| this.keys_back_after_click(window, cx)))
            .when(self.reply_dragging(), |d| {
                d.on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| this.reply_drag_move(ev.position, window, cx)))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| this.reply_drag_end(window, cx)))
            })
            // The window's ground and text (RootLook in theme.rs)
            .map(|d| kiln_ui::shell::root_frame(d, cx))
            // No title bar: this band under the traffic lights drags the window
            .child(kiln_ui::shell::drag_band().h(px(DRAG_BAND)).flex_shrink_0())
            .child(div().relative().flex_1().min_h_0().child(page))
            .child(self.render_strip(cx))
            .children(self.render_update_pill(cx))
            .children(self.render_find(cx))
            .children(self.render_outbox_banner(cx))
            .children(self.render_reply_overlay(cx))
            .children(self.render_composer(window, cx))
            .children(self.render_search(window, cx))
            .children(self.render_toast(cx))
            .when(menus_open, |d| {
                d.child(
                    div()
                        .id("menu-backdrop")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.popover = None;
                                this.context_menu = None;
                                this.keys_back_after_click(window, cx);
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, window, cx| {
                                this.popover = None;
                                this.context_menu = None;
                                this.keys_back_after_click(window, cx);
                                cx.notify();
                            }),
                        ),
                )
            })
            .children(self.render_context_menu(cx))
    }
}

impl FlintApp {
    /// Account filter, search, compose: the quiet column under the traffic lights
    fn render_strip(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        // (Its look is `FlintButtons::strip` in the theme's `kiln_theme()`.)
        let glyph = |id: &'static str, icon: &'static str, active: bool| {
            Button::bare(id)
                .variant(ButtonVariant::Themed(|t| t.look::<FlintButtons>().strip))
                .icon(icon)
                .relative()
                .when(active, |b| b.text_color(c(BODY)).bg(c(HOVER)).icon_color(c(BODY)))
        };
        let filter_open = self.popover == Some(Popover::Filter);
        let filter_active = self.active_account.is_some();

        div()
            .absolute()
            .left(px(14.))
            // The first glyph is centred on every page's first row
            .top(px(DRAG_BAND + PAGE_TOP - (STRIP_BUTTON - TOP_ROW) / 2.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .when(self.accounts.len() > 1, |d| {
                d.child(
                    div()
                        .relative()
                        .child(
                            glyph("strip-filter", "icons/filter.svg", filter_open)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_popover((!filter_open).then_some(Popover::Filter), cx)
                                }))
                                .when(filter_active, |d| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .right(px(5.))
                                            .top(px(5.))
                                            .size(px(7.))
                                            .rounded_full()
                                            .bg(c(ACCENT)),
                                    )
                                }),
                        )
                        .when(filter_open, |d| d.child(self.render_filter_popover(cx))),
                )
            })
            .child(
                glyph("strip-search", "icons/search.svg", false)
                    .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx))),
            )
            .when(self.connected(), |d| {
                d.child(
                    glyph("strip-compose", "icons/compose.svg", false).on_click(cx.listener(
                        |this, _, window, cx| {
                            if this.composer.is_none() {
                                this.open_compose(None, None, window, cx)
                            }
                        },
                    )),
                )
            })
    }

    fn render_filter_popover(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.active_account.clone();
        let mut panel = bounded_popover_panel(220., self.popover_max_height())
            .child(popover_label("Filter"))
            .child(
                popover_item("filter-all", active.is_none(), Box::new(cx.listener(|this, _, w, cx| this.set_account(None, w, cx))))
                    .child(dot(None))
                    .child("All accounts")
                    .child(spacer())
                    .when(active.is_none(), |d| d.child(check())),
            );
        for (i, a) in self.accounts.iter().enumerate() {
            let id = a.id.clone();
            let on = active.as_deref() == Some(a.id.as_str());
            panel = panel.child(
                popover_item(("filter-acct", i), on, Box::new(cx.listener(move |this, _, w, cx| this.set_account(Some(id.clone()), w, cx))))
                    .child(dot(Some(a.color)))
                    .child(div().truncate().child(a.email.clone()))
                    .child(spacer())
                    .when(on, |d| d.child(check())),
            );
        }
        div()
            .absolute()
            .left(px(STRIP_BUTTON + 8.))
            .top(px(0.))
            .child(deferred(anchored().snap_to_window_with_margin(px(12.)).child(panel)).with_priority(1))
    }

    fn render_toast(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = self.toast.as_ref()?;
        // Sit above the outbox banner when both are up
        let lifted = self.outbox.iter().any(|op| op.kind != OpKind::Send);
        let undo = toast.undo.clone();
        let action = toast.action.clone().unwrap_or_else(|| "Undo".into());
        Some(
            div()
                .absolute()
                .bottom(px(if lifted { 74. } else { 26. }))
                .left_0()
                .right_0()
                .px(px(12.))
                .flex()
                .justify_center()
                .child(
                    pill()
                        .occlude()
                        .child(div().min_w_0().truncate().child(toast.text.clone()))
                        .when_some(undo, |d, undo| {
                            d.child(pill_button(
                                "toast-undo",
                                action,
                                true,
                                Box::new(cx.listener(move |this, _, window, cx| {
                                    undo(this, window, cx);
                                    this.dismiss_toast(cx);
                                })),
                            ))
                        }),
                )
                .into_any_element(),
        )
    }

    /// Outbox operations that could not reach Gmail (label actions and drafts;
    /// sends have their own inline Retry / Edit)
    fn render_outbox_banner(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ops: Vec<_> = self.outbox.iter().filter(|op| op.kind != OpKind::Send).collect();
        if ops.is_empty() {
            return None;
        }
        let parked = ops.iter().filter(|op| op.state == OpState::Failed).count();
        let retrying = ops.len() - parked;
        let plural = |n: usize| if n == 1 { "change" } else { "changes" };
        let summary = if parked > 0 {
            format!("{parked} {} couldn't sync to Gmail", plural(parked))
        } else {
            format!("{retrying} {} waiting to sync", plural(retrying))
        };
        Some(
            div()
                .absolute()
                .bottom(px(26.))
                .left_0()
                .right_0()
                .px(px(12.))
                .flex()
                .justify_center()
                .child(
                    pill()
                        .occlude()
                        .child(div().flex_none().size(px(6.)).rounded_full().bg(c(if parked > 0 { DANGER } else { WARN })))
                        .child(div().min_w_0().truncate().child(summary))
                        .child(pill_button("outbox-retry", "Retry", true, Box::new(cx.listener(|this, _, _, cx| this.retry_outbox(cx)))))
                        .child(pill_button("outbox-discard", "Discard", false, Box::new(cx.listener(|this, _, _, cx| this.discard_outbox(cx))))),
                )
                .into_any_element(),
        )
    }

    fn render_context_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let mut panel = context_menu(menu.position, self.popover_max_height());
        for (i, entry) in menu.entries.iter().enumerate() {
            panel = match entry {
                MenuEntry::Separator => panel.child(popover_divider()),
                MenuEntry::Item(label, handler) => {
                    let handler = handler.clone();
                    panel.child(
                        popover_item(
                            ("ctx", i),
                            false,
                            Box::new(cx.listener(move |this, _, window, cx| {
                                this.context_menu = None;
                                this.keys_back_after_click(window, cx);
                                handler(this, window, cx);
                                cx.notify();
                            })),
                        )
                        .gap(px(8.))
                        .child(label.clone()),
                    )
                }
            };
        }
        Some(panel.into_any_element())
    }

    pub fn show_context_menu(&mut self, position: Point<Pixels>, entries: Vec<MenuEntry>, cx: &mut Context<Self>) {
        self.popover = None;
        self.context_menu = Some(ContextMenu { position, entries });
        cx.notify();
    }
}
