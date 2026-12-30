//! Reply, Reply all and Forward: from the conversation's top row, the reply
//! pill, a message's or a list row's right-click menu, the Message menu and
//! the keys (R, A and F while reading; ⌘R, ⇧⌘R and ⇧⌘F anywhere).
//!
//! A reply is written in the card under the conversation (`thread.rs`), a
//! forward in the New Message window, since it is a new message to someone
//! else. Without a message chosen, both act on the newest one.

use crate::app::*;
use crate::util::chips::{chips_of, refilled, Chips};
use crate::util::replying::{self, forward_quote, forward_subject, reply_quote, reply_recipients, Recipients, ReplyKind, ThreadLink};
use crate::views::compose::Opening;
use crate::views::quote::QuoteState;
use crate::views::thread::{ReplyMode, ThreadState};
use flint_core::*;
use gpui_kit::*;
use std::rc::Rc;

/// A reply as far as it has been written. Also what is kept of one put aside,
/// to take it up again as it was.
#[derive(Clone)]
pub struct ReplyDraft {
    pub text: String,
    /// Reply or Reply all
    pub kind: ReplyKind,
    /// The message answered; None until a reply is started
    pub target: Option<MessageId>,
    pub chips: Chips,
    pub quote: QuoteState,
    /// The Message-ID it is saved and sent under: the same each time, so
    /// saving it again never makes a second draft
    pub message_id: MsgIdHeader,
}

/// What was pressed to get to a reply
#[derive(Debug, Clone, Copy, PartialEq)]
enum Press {
    /// The pill under the conversation
    Pill,
    /// Reply, Reply all or Forward, on the message chosen if one was
    Button(ReplyKind, Option<MessageId>),
}

/// What pressing that does
#[derive(Debug, PartialEq)]
struct Start {
    kind: ReplyKind,
    message: MessageId,
    /// Who the reply now goes to; None leaves the fields alone
    chips: Option<Chips>,
    /// It answers something else than it did, or starts over
    quote_anew: bool,
}

impl ReplyDraft {
    pub fn blank() -> Self {
        ReplyDraft {
            text: String::new(),
            kind: ReplyKind::Reply,
            target: None,
            chips: Default::default(),
            quote: QuoteState::default(),
            message_id: make_message_id(),
        }
    }

    fn written(&self) -> bool {
        !self.text.trim().is_empty()
    }

    /// The message a reply acts on: the one asked for, the one this answers
    /// while it is open or has something in it, or the newest
    fn answers<'a>(&self, thread: &'a [WireMessage], chosen: Option<MessageId>, open: bool, is_own: impl Fn(&str) -> bool) -> Option<&'a WireMessage> {
        let begun = open || self.written() || self.chips.iter().flatten().any(|c| c.by_hand);
        chosen
            .or(self.target.filter(|_| begun))
            .and_then(|id| thread.iter().find(|m| m.id == id))
            .or_else(|| replying::default_target(thread, is_own))
    }

    /// What a press leads to; `open` when the reply's card is on screen.
    ///
    /// A button always gives the people it names, plus those added by hand to
    /// a reply to the same message. Only a card already open for just that,
    /// and the pill of a reply with something written (which says "Draft",
    /// not whom it goes to), leave the fields as they are.
    fn press(&self, press: Press, thread: &[WireMessage], open: bool, is_own: impl Fn(&str) -> bool + Copy) -> Option<Start> {
        let (kind, chosen) = match press {
            Press::Button(kind, chosen) => (kind, chosen),
            Press::Pill => match self.target {
                Some(message) if self.written() => return Some(Start { kind: self.kind, message, chips: None, quote_anew: false }),
                _ => (ReplyKind::Reply, None),
            },
        };
        let m = self.answers(thread, chosen, open, is_own)?;
        let same = self.target == Some(m.id);
        let chips = (kind != ReplyKind::Forward && !(open && same && self.kind == kind)).then(|| {
            let filled = reply_recipients(m, kind == ReplyKind::ReplyAll, is_own);
            if same { refilled(&self.chips, &filled) } else { chips_of(&filled) }
        });
        Some(Start { kind, message: m.id, chips, quote_anew: !same || !(open || self.written()) })
    }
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
            quote: self.quote.clone(),
            message_id: self.reply_message_id.clone(),
        }
    }

    pub fn restore_reply(&mut self, d: ReplyDraft, window: &mut Window, cx: &mut Context<FlintApp>) {
        self.reply.update(cx, |s, cx| {
            s.set_value(d.text.clone(), window, cx);
            s.set_selected_range(d.text.len()..d.text.len(), cx);
        });
        self.reply_text = d.text;
        self.reply_kind = d.kind;
        self.reply_target = d.target;
        self.recipients.fill(d.chips, window, cx);
        self.quote = d.quote;
        self.reply_message_id = d.message_id;
    }

    pub fn message(&self, id: MessageId) -> Option<&WireMessage> {
        self.messages.iter().find(|m| m.id == id)
    }
}

impl FlintApp {
    /// The message Reply and the others act on when none was chosen
    fn reply_target<'a>(&self, t: &'a ThreadState) -> Option<&'a WireMessage> {
        t.reply_draft().answers(&t.messages, None, t.reply_mode != ReplyMode::Collapsed, |a| self.is_own_address(a))
    }

    /// Reply all has someone to add in the open conversation
    pub fn reply_all_adds(&self, t: &ThreadState) -> bool {
        self.reply_target(t).is_some_and(|m| replying::has_others(m, |a| self.is_own_address(a)))
    }

    /// Whom the reply pill would answer, or the open card does
    pub fn reply_pill_label(&self, t: &ThreadState) -> String {
        if t.reply_mode != ReplyMode::Collapsed && t.reply_kind == ReplyKind::ReplyAll {
            return "Reply to all…".to_string();
        }
        let to = self.reply_target(t).map(|m| reply_recipients(m, false, |a| self.is_own_address(a)).to).unwrap_or_default();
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

    /// The pill: take up the reply where it was left, or start the one it names
    pub fn open_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.press_reply(Press::Pill, window, cx);
    }

    /// Open the reply card for `kind` (or, for Forward, the composer) on
    /// message `chosen`. What is already typed stays; who it goes to is as
    /// [`ReplyDraft::press`] has it.
    pub fn start_reply(&mut self, kind: ReplyKind, chosen: Option<MessageId>, window: &mut Window, cx: &mut Context<Self>) {
        self.press_reply(Press::Button(kind, chosen), window, cx);
    }

    fn press_reply(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer.is_some() || !self.connected() {
            return;
        }
        let PageState::Thread(t) = &mut self.page else { return };
        t.waiting_reply = None;
        let PageState::Thread(t) = &self.page else { return };
        let open = t.reply_mode != ReplyMode::Collapsed;
        let Some(start) = t.reply_draft().press(press, &t.messages, open, |a| self.is_own_address(a)) else { return };
        let m = t.message(start.message).cloned();
        let mut quote = None;
        if let Some(m) = m.filter(|_| start.quote_anew || start.kind == ReplyKind::Forward) {
            match original(start.kind, m.body_known(), t.fetched) {
                Original::Here | Original::LeftOut => {}
                Original::Awaited => {
                    if let PageState::Thread(t) = &mut self.page {
                        t.waiting_reply = Some((start.kind, m.id));
                    }
                    cx.notify();
                    return;
                }
                Original::Needed => {
                    self.show_toast("Couldn't download this message to forward it", None, cx);
                    return;
                }
            }
            if start.kind == ReplyKind::Forward {
                self.start_forward(&m, window, cx);
                return;
            }
            let name = self.contacts.resolve(&m.from).name;
            quote = Some(QuoteState::new(m.body_known().then(|| reply_quote(&m, &name))));
        }
        let PageState::Thread(t) = &mut self.page else { return };
        if let Some(chips) = start.chips {
            t.recipients.fill(chips, window, cx);
        }
        if let Some(q) = quote {
            t.quote = q;
        }
        (t.reply_kind, t.reply_target) = (start.kind, Some(start.message));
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
            if let Some((kind, message)) = t.waiting_reply.take() {
                cx.defer_in(window, move |this, window, cx| this.start_reply(kind, Some(message), window, cx));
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
        if !reading || (bare && !self.bare_keys_act(window, cx)) {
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
    use super::{original, Original, Press, ReplyDraft, ReplyKind};
    use crate::util::chips::{add_chips, parse_chips, recipients_of};
    use crate::util::replying::reply_recipients;
    use flint_core::{Mailbox, MessageId, WireMessage};

    #[test]
    fn a_message_without_its_body_is_never_forwarded_empty() {
        for kind in [ReplyKind::Reply, ReplyKind::ReplyAll, ReplyKind::Forward] {
            assert_eq!(original(kind, true, false), Original::Here);
            assert_eq!(original(kind, false, false), Original::Awaited);
        }
        assert_eq!(original(ReplyKind::Forward, false, true), Original::Needed);
        assert_eq!(original(ReplyKind::ReplyAll, false, true), Original::LeftOut);
    }

    fn own(a: &str) -> bool {
        a == "me@x.com"
    }

    /// A conversation with its reply, used as a person would
    struct Reader {
        thread: Vec<WireMessage>,
        reply: ReplyDraft,
        open: bool,
    }

    const REPLY: ReplyKind = ReplyKind::Reply;
    const ALL: ReplyKind = ReplyKind::ReplyAll;

    impl Reader {
        /// Message 1 is from Ann to me and Bob, 2 (the newest) from Priya to me and Jake, cc Sue
        fn new() -> Self {
            let people = |list: &[&str]| list.iter().map(|a| Mailbox { name: None, address: a.to_string() }).collect::<Vec<_>>();
            let message = |id: i64, from: &str, to: &[&str], cc: &[&str]| {
                let mut m = crate::util::replying::tests::msg(id, from, to, cc);
                (m.to, m.cc) = (people(to), people(cc));
                m
            };
            let thread = vec![message(1, "ann@x.com", &["me@x.com", "bob@x.com"], &[]), message(2, "priya@x.com", &["me@x.com", "jake@x.com"], &["sue@x.com"])];
            Reader { thread, reply: ReplyDraft::blank(), open: false }
        }

        fn press(&mut self, press: Press) -> &mut Self {
            let start = self.reply.press(press, &self.thread, self.open, own).unwrap();
            if let Some(chips) = start.chips {
                self.reply.chips = chips;
            }
            (self.reply.kind, self.reply.target, self.open) = (start.kind, Some(start.message), true);
            self
        }

        /// The pill, checking that it leads to whom it names
        fn pill(&mut self) -> &mut Self {
            let named = self.reply.answers(&self.thread, None, self.open, own).map(|m| reply_recipients(m, false, own));
            let says_draft = self.reply.written();
            self.press(Press::Pill);
            if !says_draft {
                let filled = self.reply.chips.clone().map(|row| row.into_iter().filter(|c| !c.by_hand).collect());
                assert_eq!(Some(recipients_of(&filled)), named);
            }
            self
        }

        fn button(&mut self, kind: ReplyKind) -> &mut Self {
            self.press(Press::Button(kind, None))
        }

        fn on(&mut self, message: i64, kind: ReplyKind) -> &mut Self {
            self.press(Press::Button(kind, Some(MessageId::new(message))))
        }

        fn escape(&mut self) -> &mut Self {
            self.open = false;
            self
        }

        fn write(&mut self, text: &str) -> &mut Self {
            self.reply.text = text.into();
            self
        }

        fn add(&mut self, row: usize, who: &str) -> &mut Self {
            add_chips(&mut self.reply.chips[row], parse_chips(who));
            self
        }

        fn remove(&mut self, who: &str) -> &mut Self {
            self.reply.chips.iter_mut().for_each(|row| row.retain(|c| c.mailbox.as_ref().is_none_or(|m| m.address != who)));
            self
        }

        fn goes_to(&self) -> String {
            let r = recipients_of(&self.reply.chips);
            r.iter().map(|m| m.address.split('@').next().unwrap()).collect::<Vec<_>>().join(" ")
        }
    }

    /// Reply all, thought better of, then the pill that says "Reply to Priya…"
    #[test]
    fn the_pill_answers_only_whom_it_names() {
        let mut r = Reader::new();
        assert_eq!(r.button(ALL).goes_to(), "priya jake sue");
        assert_eq!(r.escape().pill().goes_to(), "priya");
        // From a message further up, too
        assert_eq!(Reader::new().on(1, ALL).escape().pill().goes_to(), "priya");
        // Taking someone out by hand isn't adding anyone
        assert_eq!(Reader::new().button(ALL).remove("sue@x.com").escape().pill().goes_to(), "priya");
        assert_eq!(Reader::new().button(REPLY).remove("priya@x.com").escape().pill().goes_to(), "priya");
    }

    #[test]
    fn every_button_gives_the_people_it_says() {
        for first in [Press::Pill, Press::Button(REPLY, None), Press::Button(ALL, None), Press::Button(ALL, Some(MessageId::new(1)))] {
            for text in ["", "Sounds good"] {
                for closed in [false, true] {
                    let next = |then: Press| {
                        let mut r = Reader::new();
                        r.press(first).write(text);
                        if closed {
                            r.escape();
                        }
                        r.press(then).goes_to()
                    };
                    let case = format!("{first:?}, {text:?}, closed {closed}");
                    assert_eq!(next(Press::Button(REPLY, Some(MessageId::new(1)))), "ann", "{case}");
                    assert_eq!(next(Press::Button(ALL, Some(MessageId::new(1)))), "ann bob", "{case}");
                    assert_eq!(next(Press::Button(REPLY, Some(MessageId::new(2)))), "priya", "{case}");
                    assert_eq!(next(Press::Button(ALL, Some(MessageId::new(2)))), "priya jake sue", "{case}");
                    // With none chosen, the message under way while there is one
                    let under_way = !closed || !text.is_empty();
                    let up = under_way && first == Press::Button(ALL, Some(MessageId::new(1)));
                    assert_eq!(next(Press::Button(REPLY, None)), if up { "ann" } else { "priya" }, "{case}");
                    assert_eq!(next(Press::Button(ALL, None)), if up { "ann bob" } else { "priya jake sue" }, "{case}");
                }
            }
        }
    }

    #[test]
    fn people_added_by_hand_stay_with_the_message_they_were_added_for() {
        let mut r = Reader::new();
        assert_eq!(r.button(REPLY).add(1, "zoe@x.com").button(ALL).goes_to(), "priya jake sue zoe");
        assert_eq!(r.button(REPLY).goes_to(), "priya zoe");
        assert_eq!(r.escape().pill().goes_to(), "priya zoe");
        assert_eq!(r.remove("zoe@x.com").button(ALL).goes_to(), "priya jake sue");
        // A reply to another message in the conversation starts without them, and going back does too
        let mut r = Reader::new();
        assert_eq!(r.button(REPLY).add(0, "zoe@x.com").write("Hi").on(1, REPLY).goes_to(), "ann");
        assert_eq!(r.on(2, ALL).goes_to(), "priya jake sue");
        // Someone added who was in Reply all anyway is still someone added
        assert_eq!(Reader::new().button(REPLY).add(0, "jake@x.com").button(ALL).button(REPLY).goes_to(), "priya jake");
    }

    /// The pill of a reply with something in it says "Draft": it comes back as it was
    #[test]
    fn a_written_reply_is_taken_up_as_it_was_left() {
        let mut r = Reader::new();
        r.on(1, ALL).write("On it").remove("ann@x.com").add(2, "zoe@x.com").escape();
        let kept = r.reply.clone();
        assert_eq!(r.pill().goes_to(), "bob zoe");
        assert_eq!((r.reply.kind, r.reply.target), (ALL, Some(MessageId::new(1))));
        // Also after leaving the conversation, and when that message is gone
        let mut later = Reader { reply: kept, ..Reader::new() };
        later.thread.remove(0);
        assert_eq!(later.pill().goes_to(), "bob zoe");
        // Open already: pressing the same button again changes nothing
        assert_eq!(Reader::new().button(ALL).remove("sue@x.com").button(ALL).goes_to(), "priya jake");
    }
}
