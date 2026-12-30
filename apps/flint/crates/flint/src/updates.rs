//! Flint's own updates: "Update ready" beside the traffic lights once a newer
//! build is there, and the restart into it. When to look and what to say is
//! `crates/kiln-app-updates`; docs/updates.md at Kiln's root has the whole.
//!
//! **What is put back** if a newer build doesn't come up: the mail store and
//! the attached files that wait to be sent. The store holds the mail, the
//! outbox, drafts and settings, and the accounts' sign-ins, sealed: they can't
//! be left out, and Google's stay good when newer ones are asked for. Left out
//! are the instance lock, the log and the caches (images, attachments).
//!
//! **Nothing is sent twice.** A build on trial doesn't sync or send
//! (`Engine::start_background_work` waits until it is up), and from then on
//! nothing is put back.
//!
//! **Nothing written is lost.** The restart quits as every other way does
//! (`quitting.rs`).

use crate::app::*;
use crate::quitting::AfterQuitting;
use crate::theme::*;
use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{div, AnyElement, App, ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Styled, Window};
use kiln_app_updates::{AppUpdates, UpdateNotice, Updater};
use kiln_ui::{Button, ButtonVariant};
use std::path::{Path, PathBuf};

/// In Flint's data folder: see the top of this file
pub const DATA_PATHS: &[&str] = &["mail.db", "outgoing"];

/// Those, or the ones of the mailbox this run was given (`FLINT_DB`)
pub fn data_paths(store: &Path) -> Vec<PathBuf> {
    vec![store.to_path_buf(), flint_core::outgoing::default_dir()]
}

/// Flint's updates, for as long as `window` is there. The store is open by now.
pub fn start(updater: Option<Updater>, window: &mut Window, cx: &mut App) -> Entity<AppUpdates> {
    let updates = AppUpdates::new(updater, cx);
    updates.update(cx, |updates, cx| {
        updates.report_data_open(cx);
        updates.watch_window(window, cx);
    });
    updates
}

impl FlintApp {
    /// Show what they find, from now on
    pub fn follow_updates(updates: &Entity<AppUpdates>, cx: &mut Context<Self>) {
        // (main.rs left it to here)
        let mut background_work_waits = updates.read(cx).is_on_trial();
        cx.observe(updates, move |this, updates, cx| {
            if background_work_waits && !updates.read(cx).is_on_trial() {
                background_work_waits = false;
                crate::start_background_work(&this.engine);
            }
            if let Some(notice) = updates.update(cx, |updates, _| updates.take_notice()) {
                this.tell_of_update(notice, cx);
            }
            cx.notify();
        })
        .detach();
    }

    pub fn tell_of_update(&mut self, notice: UpdateNotice, cx: &mut Context<Self>) {
        self.show_toast(notice.text("Flint"), None, cx);
    }

    /// In the band the window is dragged by, where nothing else is
    pub fn render_update_pill(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.updates.read(cx).is_ready() {
            return None;
        }
        let pill = Button::new("update", "Update ready")
            .variant(ButtonVariant::Ghost)
            .h(px(24.))
            .px(px(11.))
            .py_0()
            .rounded_full()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(c(ACCENT))
            .bg(ca(ACCENT, 0.13))
            .hover(|s| s.bg(ca(ACCENT, 0.2)).text_color(c(ACCENT_HOVER)))
            .when(self.quitting == Some(AfterQuitting::OpenNewerBuild), |b| b.opacity(0.5))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.quit(AfterQuitting::OpenNewerBuild, window, cx)));
        // On calm ground, and pressing it doesn't drag the window
        let ground = div().rounded_full().bg(ca(BG, 0.6)).occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        Some(div().absolute().top(px(12.)).right(px(16.)).child(ground.child(pill)).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_names_the_data_flint_uses() {
        if std::env::var_os("FLINT_DB").is_none() {
            let named: Vec<_> = DATA_PATHS.iter().map(|path| flint_core::DIRS.data_dir().join(path)).collect();
            assert_eq!(data_paths(&flint_core::Store::default_path()), named);
        }
    }
}
