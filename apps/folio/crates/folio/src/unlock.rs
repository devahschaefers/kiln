//! Opening a PDF that asks for a password. The question takes the pages' place in its tab: one
//! field, Return to open. The password is handed to the render workers and kept in memory
//! (`Doc::password`) until the document is closed, so whatever opens the file again (a worker
//! that's replaced, a save, coming back to the tab) can. It's never written anywhere: not to
//! the store, the log or a command line.

use crate::app::FolioApp;
use crate::theme;
use folio_engine::{OpenError, Password};
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::{px as zpx, Button, ButtonVariant};
use std::time::Instant;

/// The question for a document's password
pub struct Unlock {
    pub input: Entity<InputState>,
    _sub: Subscription,
    /// The one given last didn't open it
    pub wrong: bool,
    /// The one being tried
    trying: Option<Password>,
}

impl Unlock {
    /// One is being tried
    pub fn busy(&self) -> bool {
        self.trying.is_some()
    }

    pub fn trying(&self) -> Option<Password> {
        self.trying.clone()
    }
}

impl FolioApp {
    /// Whether the password is asked for, as a JSON line (dev steps; never what's typed)
    pub fn unlock_line(&self, cx: &App) -> String {
        let u = self.doc.unlock.as_ref();
        format!(
            "{{\"kind\":\"unlock\",\"asked\":{},\"wrong\":{},\"typed\":{},\"opened\":{},\"thumb\":{}}}",
            u.is_some(),
            u.is_some_and(|u| u.wrong),
            u.map_or(0, |u| u.input.read(cx).value().chars().count()),
            self.doc.viewer.as_ref().is_some_and(|v| v.opened),
            self.doc.thumb_saved,
        )
    }

    /// A document that needs a password has its question (made here, where the window is)
    pub fn unlock_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let needs = self.doc.viewer.as_ref().is_some_and(|v| !v.opened && matches!(v.error, Some((OpenError::Password, _))));
        if !needs || self.doc.unlock.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Password"));
        let sub = cx.subscribe_in(&input, window, |this: &mut FolioApp, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::PressEnter { .. } => this.try_password(cx),
            // Typing again: what was said about the last one is done with
            InputEvent::Change => {
                if let Some(u) = this.doc.unlock.as_mut().filter(|u| u.trying.is_none()) {
                    u.wrong = false;
                }
                cx.notify();
            }
            _ => {}
        });
        // A password that opened it before no longer does (the file was changed)
        let wrong = self.doc.password.take().is_some();
        self.doc.unlock = Some(Unlock { input, _sub: sub, wrong, trying: None });
        self.later.focus = true;
    }

    /// Open the document with what's in the field
    pub fn try_password(&mut self, cx: &mut Context<Self>) {
        let Some(u) = self.doc.unlock.as_mut().filter(|u| u.trying.is_none()) else { return };
        let Some(password) = Password::new(u.input.read(cx).value().to_string()) else { return };
        let Some(v) = self.doc.viewer.as_mut() else { return };
        u.trying = Some(password.clone());
        self.engine.close(v.doc);
        v.doc = self.engine.open(&v.path, Some(password));
        v.error = None;
        // (The first page asked for at launch was of a document that never opened)
        v.guess = None;
        // The open is timed from here
        v.t0 = Instant::now();
        cx.notify();
    }

    /// The workers answered: the pages, or the field again (in a tab that has been left since,
    /// too: `in_doc`). Whether they had.
    pub fn unlock_answered(&mut self) -> bool {
        let Some(u) = self.doc.unlock.as_mut().filter(|u| u.trying.is_some()) else { return false };
        let Some(v) = self.doc.viewer.as_ref() else { return false };
        if v.opened {
            self.doc.password = u.trying.take();
            self.doc.unlock = None;
        } else if let Some((e, _)) = v.error.as_ref() {
            u.trying = None;
            u.wrong = true;
            if *e != OpenError::Password {
                self.doc.unlock = None;
            }
        } else {
            return false;
        }
        true
    }

    /// The question, in the pages' place
    pub fn unlock_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let u = self.doc.unlock.as_ref()?;
        let title = self.doc.viewer.as_ref()?.title.clone();
        let empty = u.input.read(cx).value().is_empty();
        let busy = u.trying.is_some();
        let id = self.doc.id;
        let card = div()
            .w(zpx(300.))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .size(zpx(56.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme::alpha(theme::accent(), 0.10))
                    .child(svg().path("icons/folio/lock.svg").size(zpx(26.)).text_color(theme::accent())),
            )
            .child(
                div()
                    .mt(zpx(16.))
                    // (Wider than the field, so a usual name stays on one line)
                    .flex_none()
                    .w(zpx(420.))
                    .text_center()
                    .text_size(zpx(15.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::ink())
                    .child(format!("\u{201c}{title}\u{201d} is protected with a password")),
            )
            .child(
                div()
                    .mt(zpx(18.))
                    .w_full()
                    .h(zpx(34.))
                    .px(zpx(10.))
                    .flex()
                    .items_center()
                    .rounded(zpx(8.))
                    .bg(theme::field_bg())
                    .border_1()
                    .border_color(if u.wrong { theme::error_ink() } else { theme::accent() })
                    .text_size(zpx(14.))
                    .text_color(theme::ink())
                    .child(gpui_kit::base::Input::new(&u.input)),
            )
            // (Its line is always there: nothing moves when it's said)
            .child(
                div()
                    .mt(zpx(7.))
                    .h(zpx(18.))
                    .w_full()
                    .text_size(zpx(12.5))
                    .text_color(theme::error_ink())
                    .when(u.wrong, |d| d.child("That password didn't open it. Try again.")),
            )
            .child(
                div()
                    .mt(zpx(9.))
                    .w_full()
                    .flex()
                    .justify_end()
                    .gap(zpx(8.))
                    .child(
                        Button::new("unlock-cancel", "Cancel")
                            .variant(ButtonVariant::Secondary)
                            .on_click(cx.listener(move |this, _, _, cx| this.close_tab(id, cx))),
                    )
                    .child(
                        Button::new("unlock-open", "Open")
                            .variant(ButtonVariant::Primary)
                            .disabled(empty || busy)
                            .on_click(cx.listener(|this, _, _, cx| this.try_password(cx))),
                    ),
            );
        Some(div().size_full().flex().items_center().justify_center().bg(theme::desk()).child(card).into_any_element())
    }
}
