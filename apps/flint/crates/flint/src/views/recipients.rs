//! Recipient suggestions under the composer's To field: who the user has
//! written to or heard from, and the system address book, ranked as
//! `util/suggest.rs` describes. ↑/↓ choose, ↩ or ⇥ take one, Esc hides them.
//!
//! The index is built off the main thread when the composer opens (again
//! only if mail changed since). The address book is asked for once, the
//! first time a composer opens.

use crate::app::*;
use crate::theme::*;
use crate::util::identity::{color_for_address, format_mailbox, parse_address_list};
use crate::util::suggest::{self, current_token, Candidate, RecipientIndex};
use crate::views::widgets::*;
use crate::zoom::px;
use flint_contacts::{Access, SystemContact};
use flint_core::Mailbox;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashSet;
use std::sync::Arc;

/// What the To field's suggestions need, kept on the app
#[derive(Default)]
pub struct RecipientBook {
    pub index: Arc<RecipientIndex>,
    /// `mail_version` the index was built at
    built_at: Option<u64>,
    loading: bool,
    /// The address book; None until read
    system: Option<Arc<Vec<SystemContact>>>,
    asked: bool,
}

/// The suggestion list for the To field as typed
#[derive(Default)]
pub struct SuggestState {
    pub items: Vec<Candidate>,
    pub selected: usize,
    /// Esc, or a suggestion just taken: hidden until the field changes
    pub dismissed: bool,
    pub focused: bool,
}

impl SuggestState {
    pub fn visible(&self) -> bool {
        self.focused && !self.dismissed && !self.items.is_empty()
    }
}

fn initials(name: &str, address: &str) -> String {
    let source = if name.trim().is_empty() { address } else { name };
    let letters: String = if name.trim().is_empty() {
        source.chars().next().into_iter().collect()
    } else {
        source.split_whitespace().take(2).filter_map(|w| w.chars().next()).collect()
    };
    let up = letters.to_uppercase();
    if up.is_empty() { "?".into() } else { up }
}

impl FlintApp {
    /// Build the index if mail changed since it was built (and ask for the
    /// address book the first time)
    pub fn ensure_recipient_index(&mut self, cx: &mut Context<Self>) {
        if !self.recipient_book.asked {
            self.recipient_book.asked = true;
            if flint_contacts::access() == Access::NotDetermined {
                let (tx, rx) = futures::channel::oneshot::channel();
                flint_contacts::request_access(move |granted| {
                    let _ = tx.send(granted);
                });
                cx.spawn(async move |this, cx| {
                    if let Ok(true) = rx.await {
                        this.update(cx, |this, cx| {
                            // Read the address book and rebuild with it
                            this.recipient_book.system = None;
                            this.recipient_book.built_at = None;
                            this.ensure_recipient_index(cx);
                        })
                        .ok();
                    }
                })
                .detach();
            }
        }
        let book = &mut self.recipient_book;
        if book.loading || book.built_at == Some(self.mail_version) {
            return;
        }
        book.loading = true;
        let version = self.mail_version;
        let system = book.system.clone();
        self.bg(
            cx,
            move |engine| {
                let system = system.unwrap_or_else(|| Arc::new(flint_contacts::load()));
                let index = engine.store().correspondents().map(|list| RecipientIndex::build(&list, &system, now_ms()));
                (system, index)
            },
            move |this, (system, index), cx| {
                let book = &mut this.recipient_book;
                book.loading = false;
                book.system = Some(system);
                match index {
                    Ok(index) => {
                        log::info!("[compose] {} recipients to suggest", index.len());
                        book.index = Arc::new(index);
                        book.built_at = Some(version);
                    }
                    Err(err) => log::error!("recipient suggestions failed: {err:#}"),
                }
                this.refresh_suggestions(cx);
            },
        );
    }

    /// Recompute the To field's suggestions from its text
    pub fn refresh_suggestions(&mut self, cx: &mut Context<Self>) {
        let index = self.recipient_book.index.clone();
        let Some(comp) = self.composer.as_mut() else { return };
        let text = comp.to_text.clone();
        let (start, token) = current_token(&text);
        let taken: HashSet<String> = parse_address_list(&text[..start]).into_iter().map(|m| m.address.to_lowercase()).collect();
        let items = index.suggest(token, &taken, suggest::SHOWN);
        let s = &mut comp.suggest;
        // Keep the same person chosen while the list reshuffles under them
        let chosen = s.items.get(s.selected).map(|c| c.address.clone());
        s.selected = chosen.and_then(|a| items.iter().position(|c| c.address == a)).unwrap_or(0);
        s.items = items;
        cx.notify();
    }

    fn suggestions_visible(&self) -> bool {
        self.composer.as_ref().is_some_and(|c| c.suggest.visible())
    }

    pub fn on_recipient_up(&mut self, _: &RecipientUp, _: &mut Window, cx: &mut Context<Self>) {
        if !self.suggestions_visible() {
            cx.propagate();
            return;
        }
        if let Some(c) = self.composer.as_mut() {
            let n = c.suggest.items.len();
            c.suggest.selected = (c.suggest.selected + n - 1) % n;
        }
        cx.notify();
    }

    pub fn on_recipient_down(&mut self, _: &RecipientDown, _: &mut Window, cx: &mut Context<Self>) {
        if !self.suggestions_visible() {
            cx.propagate();
            return;
        }
        if let Some(c) = self.composer.as_mut() {
            let n = c.suggest.items.len();
            c.suggest.selected = (c.suggest.selected + 1) % n;
        }
        cx.notify();
    }

    pub fn on_recipient_accept(&mut self, _: &RecipientAccept, window: &mut Window, cx: &mut Context<Self>) {
        if !self.suggestions_visible() {
            cx.propagate();
            return;
        }
        let ix = self.composer.as_ref().map(|c| c.suggest.selected).unwrap_or(0);
        self.accept_suggestion(ix, window, cx);
    }

    pub fn on_recipient_dismiss(&mut self, _: &RecipientDismiss, _: &mut Window, cx: &mut Context<Self>) {
        if !self.suggestions_visible() {
            cx.propagate();
            return;
        }
        if let Some(c) = self.composer.as_mut() {
            c.suggest.dismissed = true;
        }
        cx.notify();
    }

    /// Put suggestion `ix` in place of what is being typed, ready for the next
    pub fn accept_suggestion(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(comp) = self.composer.as_mut() else { return };
        let Some(pick) = comp.suggest.items.get(ix).cloned() else { return };
        let mailbox = Mailbox { name: Some(pick.name.clone()).filter(|n| !n.trim().is_empty()), address: pick.address.clone() };
        let text = suggest::accept_into(&comp.to_text, &format_mailbox(&mailbox));
        comp.to_text = text.clone();
        comp.suggest.dismissed = true;
        comp.suggest.items.clear();
        let to = comp.to.clone();
        to.update(cx, |s, cx| {
            s.replace_all(text, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// The list under the To field, or nothing
    pub fn render_suggestions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let comp = self.composer.as_ref()?;
        if !comp.suggest.visible() {
            return None;
        }
        let selected = comp.suggest.selected;
        let mut panel = popover_panel(440.).text_color(c(MUTED));
        for (i, s) in comp.suggest.items.iter().enumerate() {
            let named = !s.name.trim().is_empty();
            let current = i == selected;
            panel = panel.child(
                kiln_ui::PopoverItem::new(("suggest", i), current)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.accept_suggestion(i, window, cx);
                        }),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            if let Some(c) = this.composer.as_mut() {
                                if c.suggest.selected != i {
                                    c.suggest.selected = i;
                                    cx.notify();
                                }
                            }
                        }
                    }))
                    .child(avatar(initials(&s.name, &s.address), color_for_address(&s.address), 22.))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_baseline()
                            .gap(px(8.))
                            .overflow_hidden()
                            .text_size(px(13.5))
                            .when(named, |d| {
                                d.child(div().flex_shrink_0().whitespace_nowrap().text_color(c(if current { INK } else { BODY })).child(s.name.clone()))
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(c(if named { META } else if current { INK } else { BODY }))
                                    .child(s.address.clone()),
                            ),
                    ),
            );
        }
        Some(div().absolute().top(px(40.)).left(px(-6.)).child(deferred(anchored().child(panel)).with_priority(3)).into_any_element())
    }
}
