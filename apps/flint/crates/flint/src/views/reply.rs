//! Reply, Reply all and Forward: from the conversation's top row, the reply
//! pill, a message's or a list row's right-click menu, the Message menu and
//! the keys (R, A and F while reading; ⌘R, ⇧⌘R and ⇧⌘F anywhere).
//!
//! A reply is written in the card under the conversation (`thread.rs`), a
//! forward in the New Message window, since it is a new message to someone
//! else. Without a message chosen, both act on the newest one.

use crate::app::*;
use crate::util::chips::Chips;
use crate::util::replying::{self, forward_quote, forward_subject, reply_quote, reply_recipients, switch_recipients, Recipients, ReplyKind, ThreadLink};
use crate::views::compose::Opening;
use crate::views::quote::QuoteState;
use crate::views::thread::{ReplyMode, ThreadState};
use flint_core::*;
use gpui_kit::*;
use std::rc::Rc;

/// A reply put aside: what is needed to take it up again as it was
#[derive(Clone)]
pub struct ReplyDraft {
    pub text: String,
    pub kind: ReplyKind,
    pub target: Option<MessageId>,
    pub chips: Chips,
    pub touched: bool,
    pub quote: QuoteState,
}

/// What a new reply or forward does about the message it carries
#[derive(Debug, PartialEq)]
enum Original {
    Here,
    /// Its body is being downloaded: start once it's here
    Awaited,
    /// It can't be downloaded now; a reply goes without the quote
    LeftOut,
    /// A forward without it would be empty
    Needed,
}

fn original(kind: ReplyKind, body_known: bool, fetched: bool) -> Original {
    match (body_known, fetched, kind) {
        (true, ..) => Original::Here,
        (false, false, _) => Original::Awaited,
        (false, true, ReplyKind::Forward) => Original::Needed,
        (false, true, _) => Original::LeftOut,
    }
}

impl ThreadState {
    pub fn reply_draft(&self) -> ReplyDraft {
        ReplyDraft {
            text: self.reply_text.clone(),
            kind: self.reply_kind,
            target: self.reply_target,
            chips: self.recipients.chips(),
            touched: self.recipients.touched,
            quote: self.quote.clone(),
        }
    }

    pub fn restore_reply(&mut self, d: ReplyDraft, window: &mut Window, cx: &mut Context<FlintApp>) {
        self.reply.update(cx, |s, cx| s.set_value(d.text.clone(), window, cx));
        self.reply_text = d.text;
        self.reply_kind = d.kind;
        self.reply_target = d.target;
        self.recipients.fill(d.chips, window, cx);
        self.recipients.touched = d.touched;
        self.quote = d.quote;
    }

    /// Nothing written and nobody added: the reply can start over
    fn reply_untouched(&self) -> bool {
        self.reply_text.trim().is_empty() && !self.recipients.touched
    }

    pub fn message(&self, id: MessageId) -> Option<&WireMessage> {
        self.messages.iter().find(|m| m.id == id)
    }
}

impl FlintApp {
    /// The message a reply acts on: the one asked for, the one the reply
    /// under way answers, or the newest
    fn reply_target<'a>(&self, t: &'a ThreadState, chosen: Option<MessageId>) -> Option<&'a WireMessage> {
        let under_way = t.reply_target.filter(|_| t.reply_mode != ReplyMode::Collapsed || !t.reply_untouched());
        chosen
            .or(under_way)
            .and_then(|id| t.message(id))
            .or_else(|| replying::default_target(&t.messages, |a| self.is_own_address(a)))
    }

    /// Reply all has someone to add in the open conversation
    pub fn reply_all_adds(&self, t: &ThreadState) -> bool {
        self.reply_target(t, None).is_some_and(|m| replying::has_others(m, |a| self.is_own_address(a)))
    }

    /// Whom the reply pill would answer, or the open card does
    pub fn reply_pill_label(&self, t: &ThreadState) -> String {
        if t.reply_mode != ReplyMode::Collapsed && t.reply_kind == ReplyKind::ReplyAll {
            return "Reply to all…".to_string();
        }
        let to = self.reply_target(t, None).map(|m| reply_recipients(m, false, |a| self.is_own_address(a)).to).unwrap_or_default();
        let name = |m: &Mailbox| {
            let id = self.contacts.resolve(m);
            if id.is_bare_address { id.name } else { id.name.split(' ').next().unwrap_or("").to_string() }
        };
        match to.as_slice() {
            [] => "Reply…".to_string(),
            [one] => format!("Reply to {}…", name(one)),
            [one, two] => format!("Reply to {} and {}…", name(one), name(two)),
            [one, rest @ ..] => format!("Reply to {} and {} others…", name(one), rest.len()),
        }
    }

    /// Take up the reply where it was left, or start one to the newest message
    pub fn open_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let PageState::Thread(t) = &mut self.page else { return };
        if t.reply_untouched() {
            t.reply_target = None;
        }
        let kind = if t.reply_target.is_some() { t.reply_kind } else { ReplyKind::Reply };
        self.start_reply(kind, None, window, cx);
    }

    /// Open the reply card for `kind` (or, for Forward, the composer) on
    /// message `chosen`. What is already typed stays; so do people added by
    /// hand when switching between Reply and Reply all.
    pub fn start_reply(&mut self, kind: ReplyKind, chosen: Option<MessageId>, window: &mut Window, cx: &mut Context<Self>) {
        let PageState::Thread(t) = &self.page else { return };
        if self.composer.is_some() || !self.connected() {
            return;
        }
        let Some(m) = self.reply_target(t, chosen).cloned() else { return };
        if kind == ReplyKind::Forward || t.reply_target != Some(m.id) {
            match original(kind, m.body_known(), t.fetched) {
                Original::Here | Original::LeftOut => {}
                Original::Awaited => {
                    if let PageState::Thread(t) = &mut self.page {
                        t.waiting_reply = Some((kind, chosen));
                    }
                    return;
                }
                Original::Needed => {
                    self.show_toast("Couldn't download this message to forward it", None, cx);
                    return;
                }
            }
        }
        if kind == ReplyKind::Forward {
            self.start_forward(&m, window, cx);
            return;
        }
        let PageState::Thread(t) = &self.page else { return };
        let own = |a: &str| self.is_own_address(a);
        let same_message = t.reply_target == Some(m.id);
        let refill = (!same_message || t.reply_kind != kind).then(|| {
            let was = t.reply_target.and_then(|id| t.message(id));
            let was = was.map(|w| reply_recipients(w, t.reply_kind == ReplyKind::ReplyAll, own)).unwrap_or_default();
            switch_recipients(&t.recipients.recipients(), &was, reply_recipients(&m, kind == ReplyKind::ReplyAll, own))
        });
        let quote = (!same_message).then(|| {
            let name = self.contacts.resolve(&m.from).name;
            QuoteState::new(m.body_known().then(|| reply_quote(&m, &name)))
        });
        let PageState::Thread(t) = &mut self.page else { return };
        if let Some(r) = refill {
            let touched = t.recipients.touched;
            t.recipients.fill_with(&r, window, cx);
            t.recipients.touched = touched;
        }
        if let Some(q) = quote {
            t.quote = q;
        }
        (t.reply_kind, t.reply_target) = (kind, Some(m.id));
        let nobody = t.recipients.is_empty();
        let mode = if t.reply_mode == ReplyMode::Full { ReplyMode::Full } else { ReplyMode::Open };
        self.set_reply_mode(mode, window, cx);
        if let (true, PageState::Thread(t)) = (nobody, &self.page) {
            t.recipients.focus_to(window, cx);
        }
        self.ensure_recipient_index(cx);
    }

    /// The composer with `m` in it, ready for someone's address. Its files
    /// come along, downloaded now if they have to be.
    fn start_forward(&mut self, m: &WireMessage, window: &mut Window, cx: &mut Context<Self>) {
        self.open_composer(
            Opening {
                draft: None,
                recipients: Recipients::default(),
                subject: forward_subject(&m.subject),
                body: String::new(),
                quote: Some(forward_quote(m)),
                account_id: m.account_id.clone(),
                link: ThreadLink::forward_of(m),
                forwarding: true,
            },
            window,
            cx,
        );
        if !m.attachments_known() || !m.attachments.is_empty() {
            self.load_files_of(m.id, m.attachments.len(), cx);
        }
    }

    /// Reply from a list row: open the conversation, then the reply
    pub fn open_thread_to_reply(&mut self, r: ThreadRef, kind: ReplyKind, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_reply = Some((r.clone(), kind));
        self.open_thread(r, window, cx);
    }

    /// Start the reply a list row asked for, once its conversation is here,
    /// or one that waited for the message's body
    pub fn run_pending_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let PageState::Thread(t) = &mut self.page else {
            self.pending_reply = None;
            return;
        };
        if t.fetched {
            if let Some((kind, chosen)) = t.waiting_reply.take() {
                cx.defer_in(window, move |this, window, cx| this.start_reply(kind, chosen, window, cx));
            }
        }
        if self.pending_reply.is_none() || !t.loaded {
            return;
        }
        let Some((r, kind)) = self.pending_reply.take() else { return };
        if t.thread_ref == r {
            cx.defer_in(window, move |this, window, cx| this.start_reply(kind, None, window, cx));
        }
    }

    /// The right-click entries of one message (`chosen`), or of whatever a
    /// reply would act on
    pub fn reply_entries(chosen: MessageId, all: bool) -> Vec<MenuEntry> {
        let entry = |label: &'static str, kind: ReplyKind| {
            MenuEntry::Item(label.into(), Rc::new(move |this: &mut FlintApp, window: &mut Window, cx: &mut Context<FlintApp>| this.start_reply(kind, Some(chosen), window, cx)))
        };
        let mut entries = vec![entry("Reply", ReplyKind::Reply)];
        if all {
            entries.push(entry("Reply all", ReplyKind::ReplyAll));
        }
        entries.push(entry("Forward", ReplyKind::Forward));
        entries
    }

    /// A key or menu item; `bare` keys are letters, so never while typing
    fn reply_shortcut(&mut self, kind: ReplyKind, bare: bool, window: &mut Window, cx: &mut Context<Self>) {
        let reading = matches!(self.page, PageState::Thread(_))
            && self.composer.is_none()
            && self.search.is_none()
            && self.context_menu.is_none()
            && self.popover.is_none();
        if !reading || (bare && self.editing(window, cx)) {
            cx.propagate();
            return;
        }
        self.start_reply(kind, None, window, cx);
    }

    pub fn on_reply(&mut self, _: &Reply, window: &mut Window, cx: &mut Context<Self>) {
        self.reply_shortcut(ReplyKind::Reply, false, window, cx);
    }

    pub fn on_reply_all(&mut self, _: &ReplyAll, window: &mut Window, cx: &mut Context<Self>) {
        self.reply_shortcut(ReplyKind::ReplyAll, false, window, cx);
    }

    pub fn on_forward(&mut self, _: &Forward, window: &mut Window, cx: &mut Context<Self>) {
        self.reply_shortcut(ReplyKind::Forward, false, window, cx);
    }

    pub fn on_reply_letter(&mut self, _: &ReplyLetter, window: &mut Window, cx: &mut Context<Self>) {
        self.reply_shortcut(ReplyKind::Reply, true, window, cx);
    }

    pub fn on_reply_all_letter(&mut self, _: &ReplyAllLetter, window: &mut Window, cx: &mut Context<Self>) {
        self.reply_shortcut(ReplyKind::ReplyAll, true, window, cx);
    }

    pub fn on_forward_letter(&mut self, _: &ForwardLetter, window: &mut Window, cx: &mut Context<Self>) {
        self.reply_shortcut(ReplyKind::Forward, true, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{original, Original, ReplyKind};

    #[test]
    fn a_message_without_its_body_is_never_forwarded_empty() {
        for kind in [ReplyKind::Reply, ReplyKind::ReplyAll, ReplyKind::Forward] {
            assert_eq!(original(kind, true, false), Original::Here);
            assert_eq!(original(kind, false, false), Original::Awaited);
        }
        assert_eq!(original(ReplyKind::Forward, false, true), Original::Needed);
        assert_eq!(original(ReplyKind::ReplyAll, false, true), Original::LeftOut);
    }
}
