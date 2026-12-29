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
//! **Nothing written is lost.** The restart first saves the open composer, and
//! each reply left in a conversation, as drafts.

use crate::app::*;
use crate::theme::*;
use crate::util::chips::recipients_of;
use crate::util::replying::{self, ThreadLink};
use crate::views::reply::ReplyDraft;
use crate::zoom::px;
use flint_core::{LocalMessageInput, ThreadRef, WireMessage};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{div, AnyElement, AppContext, AsyncWindowContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Styled, WeakEntity, Window};
use kiln_app_updates::{AppUpdates, UpdateNotice, Updater};
use kiln_ui::{Button, ButtonVariant};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long a restart waits for what is being written down
const WRITE_LIMIT: Duration = Duration::from_secs(30);

/// In Flint's data folder: see the top of this file
pub const DATA_PATHS: &[&str] = &["mail.db", "outgoing"];

/// Those, or the ones of the mailbox this run was given (`FLINT_DB`)
pub fn data_paths(store: &Path) -> Vec<PathBuf> {
    vec![store.to_path_buf(), flint_core::outgoing::default_dir()]
}

impl FlintApp {
    /// Follow what the updater finds. The store is open by now.
    pub fn follow_updates(updater: Option<Updater>, window: &mut Window, cx: &mut Context<Self>) -> Entity<AppUpdates> {
        let updates = AppUpdates::new(updater, cx);
        updates.update(cx, |updates, cx| {
            updates.data_is_open(cx);
            updates.watch_window(window, cx);
        });
        // (main.rs left it to here)
        let mut background_work_waits = updates.read(cx).is_on_trial();
        cx.observe(&updates, move |this, updates, cx| {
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
        updates
    }

    fn tell_of_update(&mut self, notice: UpdateNotice, cx: &mut Context<Self>) {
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
            .when(self.restarting, |b| b.opacity(0.5))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.restart_into_update(window, cx)));
        // On calm ground, and pressing it doesn't drag the window
        let ground = div().rounded_full().bg(ca(BG, 0.6)).occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        Some(div().absolute().top(px(12.)).right(px(16.)).child(ground.child(pill)).into_any_element())
    }

    /// Save what is being written, then quit and open again as the newer build.
    /// Flint stays, saying why, if something can't be saved.
    pub fn restart_into_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.restarting || !self.updates.read(cx).is_ready() {
            return;
        }
        self.composer_put_away(window, cx);
        if self.composer.is_some() {
            return;
        }
        self.restarting = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let saved = save_replies(&this, cx).await;
            let written = written_down(&this, cx).await;
            let _ = this.update_in(cx, |this, _, cx| {
                let wanted = std::mem::take(&mut this.restarting);
                cx.notify();
                if let Err(err) = saved {
                    log::error!("saving the replies for a restart failed: {err:#}");
                    this.show_toast(err.to_string(), None, cx);
                } else if !wanted || this.composer.is_some() || !this.unsent_replies().is_empty() {
                    // The composer couldn't be saved, or something was begun meanwhile
                } else if !written {
                    this.tell_of_update(UpdateNotice::CannotRestart, cx);
                } else if let Err(notice) = this.updates.read(cx).restart_into_update() {
                    this.tell_of_update(notice, cx);
                } else {
                    cx.quit();
                }
            });
        })
        .detach();
    }

    /// The replies with something in them, in the open conversation and in
    /// those left earlier
    fn unsent_replies(&self) -> Vec<(ThreadRef, ReplyDraft)> {
        let open = self.thread().map(|t| (t.thread_ref.clone(), t.reply_draft()));
        let open_thread = open.as_ref().map(|(thread, _)| thread.clone());
        let left = self.reply_drafts.iter().filter(|(thread, _)| Some(*thread) != open_thread.as_ref());
        open.into_iter()
            .chain(left.map(|(thread, reply)| (thread.clone(), reply.clone())))
            .filter(|(_, reply)| !reply.text.trim().is_empty())
            .collect()
    }

    /// A reply as the draft it is saved as, signed when it is sent
    fn draft_of_reply(&self, thread: &ThreadRef, messages: &[WireMessage], reply: &ReplyDraft) -> Option<LocalMessageInput> {
        let target = reply.target.and_then(|id| messages.iter().find(|m| m.id == id));
        let target = target.or_else(|| replying::default_target(messages, |a| self.is_own_address(a)));
        self.composed_input(Composition {
            recipients: recipients_of(&reply.chips),
            subject: &target.map(|m| replying::reply_subject(&m.subject)).unwrap_or_default(),
            markdown: &reply.text,
            quote: reply.quote.get(),
            link: &target.map(|m| ThreadLink::reply_to(m).within(messages)).unwrap_or_default(),
            account_id: &thread.account_id,
            message_id: None,
            with_signature: false,
        })
    }

    /// It is a draft now
    fn reply_was_saved(&mut self, thread: &ThreadRef, window: &mut Window, cx: &mut Context<Self>) {
        self.reply_drafts.remove(thread);
        if let Some(t) = self.thread_mut().filter(|t| t.thread_ref == *thread) {
            t.restore_reply(ReplyDraft::blank(), window, cx);
        }
    }
}

/// Save each reply that isn't sent as a draft
async fn save_replies(app: &WeakEntity<FlintApp>, cx: &mut AsyncWindowContext) -> anyhow::Result<()> {
    let (engine, replies) = app.update(cx, |app, _| (app.engine.clone(), app.unsent_replies()))?;
    for (thread, reply) in replies {
        let (store, of) = (engine.store().clone(), thread.clone());
        let messages = cx.background_spawn(async move { store.thread_messages(&of) }).await?;
        let draft = app.update(cx, |app, _| app.draft_of_reply(&thread, &messages, &reply))?;
        let draft = draft.ok_or_else(|| anyhow::anyhow!("Couldn't save a reply as a draft"))?;
        let engine = engine.clone();
        cx.background_spawn(async move { engine.save_draft(draft) }).await?;
        app.update_in(cx, |app, window, cx| app.reply_was_saved(&thread, window, cx))?;
    }
    Ok(())
}

/// Whether all that was to be written down is, in good time
async fn written_down(app: &WeakEntity<FlintApp>, cx: &mut AsyncWindowContext) -> bool {
    let started = Instant::now();
    while started.elapsed() < WRITE_LIMIT {
        match app.update(cx, |app, _| Rc::strong_count(&app.writes_under_way) == 1) {
            Ok(false) => cx.background_executor().timer(Duration::from_millis(20)).await,
            Ok(true) => return true,
            Err(_) => return false,
        }
    }
    false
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
