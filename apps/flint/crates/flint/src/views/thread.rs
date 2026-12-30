//! One conversation, fetched whole when opened (missing bodies pulled from
//! Gmail first) and re-fetched on every mail change. Older messages fold to
//! one line; HTML bodies load their remote images and their inline (`cid:`)
//! ones, and each message's files show as chips under its body
//! (`crate::attachments`). The reply composer at the
//! end has three layers: a quiet pill, a docked card (drag-resizable), and
//! fullscreen.

use crate::app::*;
use crate::markdown::BodyEditor;
use crate::theme::*;
use crate::util::dates::short_date;
use crate::util::identity::normalize_subject;
use crate::util::mailhtml::sanitize_for_display;
use crate::util::plaintext::{self, first_paragraph};
use crate::util::replying::{self, ReplyKind};
use crate::views::editor::{self, editor_surface, editor_surface_fill, slash_active, slash_menu, toolbar};
use crate::views::compose::not_an_address;
use crate::views::list::send_status;
use crate::views::quote::QuoteState;
use crate::views::recipients::RecipientFields;
use crate::views::reply::ReplyDraft;
use crate::views::widgets::*;
use flint_core::*;
use gpui_kit::base::input::InputEvent;
use gpui_kit::base::text::{TextView, TextViewStyle};
use gpui_kit::base::SelectableText;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use crate::zoom::px;
use crate::attachments::MessageParts;
use crate::views::mailview::{release, HtmlBody};
use flint_html::HtmlWorker;
use std::rc::Rc;

/// Sender disc on each message; its height is also the header line's, so the
/// name and date sit level with its centre
const MESSAGE_AVATAR: f32 = 30.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyMode {
    Collapsed,
    Open,
    Full,
}

pub struct ThreadState {
    pub thread_ref: ThreadRef,
    /// Shared with each render and send, which take a reference count
    pub messages: Rc<[WireMessage]>,
    pub loaded: bool,
    /// The usual load is back: bodies still missing couldn't be downloaded
    pub fetched: bool,
    /// Asked for before the message's body was here; started once it is
    pub waiting_reply: Option<(ReplyKind, MessageId)>,
    seq: u64,
    pub expanded: MessageSet,
    /// The find bar, while it is open (see find.rs)
    pub find: Option<crate::views::find::FindState>,
    pub reply_mode: ReplyMode,
    pub reply: Entity<BodyEditor>,
    pub reply_text: String,
    /// Who the reply goes to, what it answers and quotes (see views/reply.rs)
    pub recipients: RecipientFields,
    pub reply_kind: ReplyKind,
    /// The message answered; None until a reply is started
    pub reply_target: Option<MessageId>,
    pub quote: QuoteState,
    /// The Message-ID the reply is saved and sent under
    pub reply_message_id: MsgIdHeader,
    placeholder: String,
    custom_height: Option<Pixels>,
    drag: Option<(Pixels, Pixels)>,
    /// Rendered HTML bodies by message (documents live on the html worker)
    pub html: MessageMap<HtmlBody>,
    worker: HtmlWorker,
    _subs: Vec<Subscription>,
}

impl Drop for ThreadState {
    fn drop(&mut self) {
        release(&self.worker, self.html.values().map(|b| b.doc_id()));
    }
}

impl ThreadState {
    /// Take over a conversation laid out ahead: shown at once, then
    /// refreshed by the usual load
    pub fn adopt(&mut self, w: crate::views::mailview::WarmThread) {
        if !w.messages.is_empty() {
            self.messages = w.messages.into();
            self.loaded = true;
        }
        self.html.extend(w.html);
    }

    pub fn new(thread_ref: ThreadRef, app: &FlintApp, window: &mut Window, cx: &mut Context<FlintApp>) -> Self {
        let reply = cx.new(|cx| BodyEditor::new(window, cx).placeholder("Reply…").auto_grow(4, 18).on_page(app.scroll.clone()));
        let sub = cx.subscribe_in(&reply, window, |this: &mut FlintApp, state, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                let text = state.read(cx).value().to_string();
                if let PageState::Thread(t) = &mut this.page {
                    t.reply_text = text;
                }
                cx.notify();
            }
        });
        // A reply left behind the last time this conversation was open
        let saved = app.reply_drafts.get(&thread_ref).cloned();
        let mut state = ThreadState {
            thread_ref,
            messages: Rc::from([]),
            loaded: false,
            fetched: false,
            waiting_reply: None,
            seq: 0,
            expanded: MessageSet::default(),
            find: None,
            reply_mode: ReplyMode::Collapsed,
            reply,
            reply_text: String::new(),
            recipients: RecipientFields::new(Default::default(), window, cx),
            reply_kind: ReplyKind::Reply,
            reply_target: None,
            quote: QuoteState::default(),
            reply_message_id: make_message_id(),
            placeholder: "Reply…".into(),
            custom_height: None,
            drag: None,
            html: MessageMap::default(),
            worker: app.html.clone(),
            _subs: vec![sub],
        };
        if let Some(saved) = saved {
            state.restore_reply(saved, window, cx);
        }
        state
    }
}

impl FlintApp {
    pub fn load_thread(&mut self, cx: &mut Context<Self>) {
        let PageState::Thread(t) = &mut self.page else { return };
        t.seq += 1;
        let seq = t.seq;
        let r = t.thread_ref.clone();
        self.bg(
            cx,
            move |engine| engine.get_thread(&r),
            move |this, result, _| {
                let PageState::Thread(t) = &mut this.page else { return };
                if t.seq != seq {
                    return;
                }
                (t.loaded, t.fetched) = (true, true);
                match result {
                    Ok(mut messages) => {
                        messages.sort_by_key(|m| m.date_ms);
                        t.messages = messages.into();
                    }
                    Err(err) => log::error!("thread load failed: {err:#}"),
                }
            },
        );
    }

    pub fn thread(&self) -> Option<&ThreadState> {
        match &self.page {
            PageState::Thread(t) => Some(t),
            _ => None,
        }
    }

    /// A body on screen, or one laid out ahead from the list
    pub fn html_body_mut(&mut self, key: MessageId) -> Option<&mut HtmlBody> {
        if let PageState::Thread(t) = &mut self.page {
            if t.html.contains_key(&key) {
                return t.html.get_mut(&key);
            }
        }
        self.warm.iter_mut().rev().find_map(|w| w.html.get_mut(&key))
    }

    pub fn html_bodies(&self) -> impl Iterator<Item = &HtmlBody> {
        self.thread().into_iter().flat_map(|t| t.html.values())
    }

    pub fn thread_mut(&mut self) -> Option<&mut ThreadState> {
        match &mut self.page {
            PageState::Thread(t) => Some(t),
            _ => None,
        }
    }

    pub fn render_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.run_pending_reply(window, cx);
        self.find_sync(cx);
        let Some(t) = self.thread() else { return div().into_any_element() };
        let messages = t.messages.clone();
        let r = t.thread_ref.clone();
        if messages.is_empty() {
            // Loading, or deleted elsewhere: keep the chrome
            let back = self.back_link(cx).into_any_element();
            return self.page("page-thread", top_row().child(back));
        }

        // Quietly: it takes a moment, or it fails and says so
        let waiting = t.waiting_reply.is_some();
        const WAITING: &str = "Downloading the message…";
        let reply_label = if waiting { WAITING.to_string() } else { self.reply_pill_label(t) };
        let reply_all = self.reply_all_adds(t);
        let subject = Some(normalize_subject(&messages[0].subject)).filter(|s| !s.is_empty()).unwrap_or_else(|| "(no subject)".into());
        let flagged = messages.iter().any(|m| m.flagged);
        let in_inbox = messages.iter().any(|m| m.folder == Folder::Inbox);

        let (r_done, r_pin) = (r.clone(), r.clone());
        let (pin_icon, pin_name) = pin_toggle(flagged);
        let mut col = div()
            .child(
                top_row()
                    .child(self.back_link(cx))
                    .child(spacer())
                    .child(
                        trailing_actions()
                            .when(waiting, |d| d.child(div().mr(px(8.)).text_size(px(12.5)).text_color(c(META)).child(WAITING)))
                            .child(self.reply_action("thread-reply", ReplyKind::Reply, cx))
                            .when(reply_all, |d| d.child(self.reply_action("thread-reply-all", ReplyKind::ReplyAll, cx)))
                            .child(self.reply_action("thread-forward", ReplyKind::Forward, cx))
                            .when(in_inbox, |d| {
                                d.child(icon_action(
                                    "thread-done",
                                    "icons/done.svg",
                                    "Done",
                                    Box::new(cx.listener(move |this, _, window, cx| {
                                        this.done(r_done.clone(), cx);
                                        this.back(window, cx);
                                    })),
                                ))
                            })
                            .child(icon_action(
                                "thread-pin",
                                pin_icon,
                                pin_name,
                                Box::new(cx.listener(move |this, _, _, cx| this.thread_action(vec![r_pin.clone()], ThreadAction::ToggleFlagged, cx))),
                            )),
                    ),
            )
            .child(page_title(subject).mt(px(12.)).mb(px(4.)));

        let n = messages.len();
        let expanded = self.thread().map(|t| t.expanded.clone()).unwrap_or_default();
        for (i, m) in messages.iter().enumerate() {
            let key = m.id;
            let always = n <= 2 || i >= n - 2;
            if !(always || expanded.contains(&key)) {
                col = col.child(self.collapsed_message(i, m, cx));
                continue;
            }
            let block = self.message_block(i, m, i == 0, window, cx);
            if m.folder == Folder::Drafts {
                // An unsent draft opens in the composer instead of reading as sent mail
                col = col.child(
                    div()
                        .id(("draft-block", i))
                        .mx(px(-12.))
                        .mt(px(12.))
                        .px(px(12.))
                        .pb(px(12.))
                        .rounded(px(10.))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(ROW)))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_draft(key, window, cx)))
                        .child(block),
                );
            } else if m.state == MessageState::Failed {
                col = col.child(block);
            } else {
                let all = replying::has_others(m, |a| self.is_own_address(a));
                col = col.child(div().child(block).on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.show_context_menu(ev.position, Self::reply_entries(key, all), cx)),
                ));
            }
        }
        col = col.child(self.render_reply(reply_label, reply_all, window, cx));
        self.page("page-thread", col)
    }

    /// Reply, Reply all or Forward as a glyph, named with its keys (bound in app.rs)
    fn reply_action(&self, id: &'static str, kind: ReplyKind, cx: &mut Context<Self>) -> IconAction {
        let (icon, name) = match kind {
            ReplyKind::Reply => ("icons/reply.svg", "Reply  ⌘R"),
            ReplyKind::ReplyAll => ("icons/reply-all.svg", "Reply all  ⇧⌘R"),
            ReplyKind::Forward => ("icons/forward.svg", "Forward  ⇧⌘F"),
        };
        icon_action(id, icon, name, Box::new(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.start_reply(kind, None, window, cx)
        })))
    }

    /// "to you", "to you +2", "to Priya, Jake"
    fn recipients_label(&self, m: &WireMessage) -> String {
        let others: Vec<_> = m.to.iter().filter(|r| !self.is_own_address(&r.address)).cloned().collect();
        if others.len() < m.to.len() {
            return if others.is_empty() { "to you".into() } else { format!("to you +{}", others.len()) };
        }
        if m.to.is_empty() {
            return "to (no recipient)".into();
        }
        format!("to {}", self.contacts.names(&m.to))
    }

    fn message_block(&mut self, i: usize, m: &WireMessage, first: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = self.contacts.resolve(&m.from);
        let own = self.is_own_address(&m.from.address);
        let cc = if m.cc.is_empty() { String::new() } else { format!(", cc {}", self.contacts.names(&m.cc)) };
        // Blind copies are shown to the one who sent them, never to anyone else
        let bcc = if own && !m.bcc.is_empty() { format!(", bcc {}", self.contacts.names(&m.bcc)) } else { String::new() };
        let key = m.id;
        let is_draft = m.folder == Folder::Drafts;

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .min_h(px(MESSAGE_AVATAR))
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .min_w_0()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(INK))
                            .child(if own { "You".to_string() } else { id.name.clone() }),
                    )
                    .child(div().min_w_0().max_w_full().text_size(px(13.)).text_color(c(META)).child(format!("{}{cc}{bcc}", self.recipients_label(m))))
                    .when(is_draft, |d| d.child(div().ml(px(6.)).text_size(px(12.)).text_color(c(WARN)).child("Draft")))
                    .children(send_status(m.state).map(|s| s.ml(px(8.))))
                    .when(m.state == MessageState::Failed, |d| {
                        let (retry, edit) = (m.clone(), m.clone());
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .text_size(px(12.))
                                .text_color(c(STRONG))
                                .child(row_action(("retry", i), "Retry", false, Box::new(cx.listener(move |this, _, _, cx| this.retry_send(&retry, cx)))))
                                .child(row_action(
                                    ("edit", i),
                                    "Edit",
                                    false,
                                    Box::new(cx.listener(move |this, _, window, cx| {
                                        this.revert_to_draft(&edit, cx);
                                        this.open_draft(edit.id, window, cx);
                                    })),
                                ))
                                .when_some(m.send_error.clone(), |d, e| d.child(div().ml(px(4.)).truncate().text_color(c(LABEL)).child(e))),
                        )
                    }),
            )
            .child(div().flex_shrink_0().text_size(px(12.5)).text_color(c(META)).child(short_date(m.date_ms)));

        let chips = self.attachment_chips(i, m, cx);
        let body: Option<AnyElement> = match &m.body_html {
            Some(html) => {
                if let Some(t) = self.thread_mut() {
                    t.html.entry(key).or_insert_with(|| HtmlBody::new(html.clone())).set_parts(MessageParts::of(m));
                }
                let rendered = self.html_body(key, selection_order(i), true, window, cx);
                let failed = self.thread().and_then(|t| t.html.get(&key)).is_some_and(|b| b.failed());
                let content = match rendered {
                    Some(el) => el,
                    // Blitz could not lay it out: fall back to the document view
                    None if failed => html_view(("html", i), sanitize_for_display(html, true).html).into_any_element(),
                    None => self.html_placeholder().into_any_element(),
                };
                Some(div().mt(px(8.)).child(content).into_any_element())
            }
            None => {
                let text = crate::views::find::plain_text(m);
                // A message that is only its attachments shows just the chips
                (!text.trim().is_empty() || chips.is_none()).then(|| div().mt(px(8.)).child(self.with_marks(m, plain_body(i, text), cx)).into_any_element())
            }
        };

        div()
            .flex()
            .gap(px(12.))
            .mt(px(20.))
            .when(!first, |d| d.border_t_1().border_color(c(LINE_STRONG)).pt(px(20.)))
            .child(avatar(id.initials.clone(), if own { STACK } else { id.color }, MESSAGE_AVATAR))
            .child(div().min_w_0().flex_1().child(header).children(body).children(chips))
            .into_any_element()
    }

    /// Older messages fold to one clickable line: sender + first body line
    fn collapsed_message(&mut self, i: usize, m: &WireMessage, cx: &mut Context<Self>) -> AnyElement {
        let id = self.contacts.resolve(&m.from);
        let own = self.is_own_address(&m.from.address);
        let key = m.id;
        let mut first_line = first_paragraph(if m.body_text.trim().is_empty() { &m.snippet } else { &m.body_text });
        let files: Vec<String> = m.file_attachments().map(|a| a.display_name()).collect();
        if first_line.trim().is_empty() && !files.is_empty() {
            first_line = files.join(", ");
        }
        div()
            .id(("collapsed", i))
            .mx(px(-12.))
            .mt(px(12.))
            .px(px(12.))
            .py(px(6.))
            .flex()
            .items_center()
            .gap(px(12.))
            .min_w_0()
            .rounded(px(8.))
            .cursor_pointer()
            .text_size(px(14.))
            .text_color(c(QUIET))
            .hover(|s| s.bg(c(ROW)).text_color(c(BODY)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(t) = this.thread_mut() {
                    t.expanded.insert(key);
                }
                cx.notify();
            }))
            .child(avatar(id.initials.clone(), if own { STACK } else { id.color }, MESSAGE_AVATAR).opacity(0.6))
            .child(div().flex_shrink_0().font_weight(FontWeight::SEMIBOLD).child(if own { "You".to_string() } else { id.name }))
            .child(div().min_w_0().flex_1().truncate().child(first_line))
            .child(div().flex_shrink_0().text_size(px(12.5)).text_color(c(META)).child(short_date(m.date_ms)))
            .into_any_element()
    }

    // ---------- reply composer ----------

    pub fn set_reply_mode(&mut self, mode: ReplyMode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.thread_mut() else { return };
        t.reply_mode = mode;
        if mode == ReplyMode::Collapsed {
            t.custom_height = None;
            window.focus(&self.focus, cx);
        } else {
            let reply = t.reply.clone();
            reply.update(cx, |s, cx| s.focus(window, cx));
        }
        if mode == ReplyMode::Open {
            // The card is the page's last element; bring all of it into view
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    pub fn dev_set_reply_mode(&mut self, mode: ReplyMode, window: &mut Window, cx: &mut Context<Self>) {
        self.open_reply(window, cx);
        self.set_reply_mode(mode, window, cx);
    }

    /// Escape steps down: slash menu → fullscreen → collapsed. True when consumed.
    pub fn reply_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(t) = self.thread() else { return false };
        match t.reply_mode {
            ReplyMode::Collapsed => false,
            ReplyMode::Full => {
                self.set_reply_mode(ReplyMode::Open, window, cx);
                true
            }
            ReplyMode::Open => {
                let reply = t.reply.clone();
                if slash_active(reply.read(cx)) {
                    // Drop the lone "/" so the menu closes
                    editor::apply_slash(&reply, editor::EditOp::Paragraph, window, cx);
                    return true;
                }
                self.set_reply_mode(ReplyMode::Collapsed, window, cx);
                true
            }
        }
    }

    pub fn reply_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // It is just being saved as a draft
        if self.quitting.is_some() {
            return;
        }
        let Some(t) = self.thread() else { return };
        if t.reply_mode == ReplyMode::Collapsed {
            return;
        }
        if let Some(text) = t.recipients.mistake() {
            self.show_toast(not_an_address(&text), None, cx);
            return;
        }
        let written = ReplyDraft { text: t.reply.read(cx).value().to_string(), ..t.reply_draft() };
        // What it answers may have been deleted elsewhere meanwhile
        let target = t.reply_target.and_then(|id| t.message(id));
        let Some(target) = target.or_else(|| replying::default_target(&t.messages, |a| self.is_own_address(a))).cloned() else { return };
        let (recipients, sent_from, messages) = (t.recipients.recipients(), t.thread_ref.clone(), t.messages.clone());
        let give_back = {
            let (sent_from, written, window) = (sent_from.clone(), written.clone(), window.window_handle());
            move |_: &mut Self, cx: &mut Context<Self>| {
                let app = cx.entity();
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, cx| app.update(cx, |this, cx| this.reply_put_back(sent_from, written, window, cx)));
                });
            }
        };
        let sent = self.send_reply(&target, &messages, recipients, &written, give_back, cx);
        let Some((account_id, hdr)) = sent else { return };
        if let Some(t) = self.thread_mut() {
            t.restore_reply(ReplyDraft::blank(), window, cx);
        }
        self.set_reply_mode(ReplyMode::Collapsed, window, cx);
        let undo: Handler = Rc::new(move |this, window, cx| {
            this.unsend(account_id.clone(), hdr.clone(), cx);
            // Another message from here on: the one sent may be on its way after all
            let written = ReplyDraft { message_id: make_message_id(), ..written.clone() };
            this.reply_put_back(sent_from.clone(), written, window, cx);
        });
        self.show_toast("Message sent", Some(undo), cx);
    }

    /// A reply that isn't sent after all is there to go on with
    fn reply_put_back(&mut self, thread: ThreadRef, written: ReplyDraft, window: &mut Window, cx: &mut Context<Self>) {
        // Its account was removed meanwhile, and the conversation with it
        if self.account(&thread.account_id).is_none() {
            return;
        }
        // The reader may have moved on: never drop this text into another conversation
        if !self.thread().is_some_and(|t| t.thread_ref == thread) {
            self.reply_drafts.insert(thread, written);
            cx.notify();
            return;
        }
        if let Some(t) = self.thread_mut() {
            t.restore_reply(written, window, cx);
        }
        self.set_reply_mode(ReplyMode::Open, window, cx);
    }

    fn render_reply(&mut self, label: String, reply_all: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(t) = self.thread() else { return div().into_any_element() };
        let reply = t.reply.clone();
        if t.placeholder != label {
            let l = label.clone();
            reply.update(cx, |s, cx| s.set_placeholder(l, window, cx));
            if let Some(t) = self.thread_mut() {
                t.placeholder = label.clone();
            }
        }
        let Some(t) = self.thread() else { return div().into_any_element() };
        match t.reply_mode {
            ReplyMode::Collapsed => {
                let text = t.reply_text.clone();
                div()
                    .id("reply-pill")
                    .mt(px(32.))
                    .h(px(46.))
                    .w_full()
                    .flex()
                    .items_center()
                    .pl(px(18.))
                    .pr(px(10.))
                    .gap(px(12.))
                    .rounded(px(23.))
                    .border_1()
                    .border_color(c(EDGE))
                    .bg(c(PILL))
                    .text_size(px(14.))
                    .text_color(c(QUIET))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(PILL_HOVER)))
                    .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.25), offset: point(px(0.), px(4.)), blur_radius: px(15.), spread_radius: px(0.), inset: false, }])
                    .on_click(cx.listener(|this, _, window, cx| this.open_reply(window, cx)))
                    .child(div().flex_1().min_w_0().child(if text.trim().is_empty() {
                        div().child(label).into_any_element()
                    } else {
                        div()
                            .flex()
                            .min_w_0()
                            .gap(px(4.))
                            .child(div().text_color(c(WARN)).child("Draft"))
                            .child(div().min_w_0().truncate().child(format!("— {}", text.replace('\n', " "))))
                            .into_any_element()
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .when(reply_all, |d| d.child(self.reply_action("pill-reply-all", ReplyKind::ReplyAll, cx)))
                            .child(self.reply_action("pill-forward", ReplyKind::Forward, cx)),
                    )
                    .into_any_element()
            }
            ReplyMode::Open => div().mt(px(30.)).child(self.reply_card(false, cx)).into_any_element(),
            // Fullscreen renders as an overlay from the root (see reply_overlay)
            ReplyMode::Full => div().into_any_element(),
        }
    }

    /// Fullscreen reply, drawn over the whole window
    pub fn render_reply_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.thread()?.reply_mode != ReplyMode::Full || self.composer.is_some() {
            return None;
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(28.))
                .pb(px(20.))
                .bg(c(BG))
                .occlude()
                .child(div().w(px(720.)).max_w(relative(0.92)).flex_1().min_h_0().flex().flex_col().child(self.reply_card(true, cx)))
                .into_any_element(),
        )
    }

    fn reply_card(&mut self, full: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(t) = self.thread() else { return div().into_any_element() };
        let reply = t.reply.clone();
        let text = t.reply_text.clone();
        let has_text = !text.trim().is_empty();
        let can_send = has_text && t.recipients.ready();
        // The first row leaves room for the corner buttons
        let recipients = self.render_recipients(&t.recipients, 16., 84., cx);
        let quote = self.render_quote(&t.quote, 16., cx);
        let words = self.show_word_count.then(|| editor::word_count(&text));
        let custom = t.custom_height;
        let slash = slash_active(reply.read(cx));
        let corner = |id: &'static str, glyph: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(30.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(c(QUIET))
                .hover(|s| s.bg(ca(INK, 0.1)).text_color(c(INK)))
                .child(glyph)
        };

        let editor_box = div()
            .id("reply-editor")
            .overflow_y_scroll().restrict_scroll_to_axis()
            .when(full, |d| d.flex_1().min_h_0())
            .when(!full, |d| match custom {
                Some(h) => d.h(h),
                None => d.min_h(px(110.)).max_h(relative(0.58)),
            })
            // Full screen or dragged to a height, the text fills it and scrolls itself
            .child(if full || custom.is_some() { editor_surface_fill(&reply) } else { editor_surface(&reply) });

        div()
            .id("reply-card")
            .relative()
            .flex()
            .flex_col()
            .rounded(px(14.))
            .border_1()
            .border_color(c(EDGE))
            .bg(c(PANEL))
            .key_context("Compose")
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.press_on_draft(window, cx)))
            // When the wrapped toolbar leaves no room, scroll rather than crush the editor
            .when(full, |d| d.flex_1().min_h_0().overflow_y_scroll().restrict_scroll_to_axis())
            .when(!full, |d| d.shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.25), offset: point(px(0.), px(4.)), blur_radius: px(15.), spread_radius: px(0.), inset: false, }]))
            // Drag-resize handle along the top edge
            .when(!full, |d| {
                d.child(
                    div()
                        .id("reply-drag")
                        .absolute()
                        .left_0()
                        .right(px(80.))
                        .top_0()
                        .h(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(CursorStyle::ResizeUpDown)
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                            // (The card's own handler keeps the focus)
                            if let Some(t) = this.thread_mut() {
                                let start_h = t.custom_height.unwrap_or(px(160.));
                                t.drag = Some((ev.position.y, start_h));
                            }
                            cx.notify();
                        }))
                        .child(div().h(px(4.)).w(px(36.)).rounded_full().bg(ca(INK, 0.15))),
                )
            })
            .child(
                div()
                    .absolute()
                    .right(px(8.))
                    // Level with the To row
                    .top(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(corner("reply-full", if full { "⤡" } else { "⤢" }).on_click(cx.listener(move |this, _, window, cx| {
                        this.set_reply_mode(if full { ReplyMode::Open } else { ReplyMode::Full }, window, cx)
                    })))
                    .child(corner("reply-close", "✕").on_click(cx.listener(|this, _, window, cx| this.set_reply_mode(ReplyMode::Collapsed, window, cx)))),
            )
            .child(recipients.pt(px(6.)))
            .child(div().flex_none().px(px(10.)).pt(px(6.)).pb(px(2.)).child(toolbar("reply-tb", &reply)))
            .child(
                div()
                    .relative()
                    // At least two lines of text at any zoom
                    .when(full, |d| d.flex_1().min_h(px(69.)).flex().flex_col())
                    .child(editor_box)
                    .when(slash, |d| d.child(slash_menu("reply-slash", &reply))),
            )
            .children(quote)
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(12.))
                    .border_t_1()
                    .border_color(c(LINE_STRONG))
                    .px(px(14.))
                    .py(px(10.))
                    .child(
                        primary_button("reply-send", "Send", can_send, Box::new(cx.listener(|this, _, window, cx| this.reply_send(window, cx))))
                            .flex_none()
                    )
                    .child(quiet_button("reply-cancel", "Cancel", true, Box::new(cx.listener(|this, _, window, cx| this.set_reply_mode(ReplyMode::Collapsed, window, cx)))).flex_none())
                    .child(spacer())
                    .child(key_hint(editor::hint(if has_text { words } else { None })).min_w_0().truncate()),
            )
            .into_any_element()
    }

    /// Mouse move/up while resizing the docked reply card
    pub fn reply_drag_move(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let max = window.viewport_size().height - px(240.);
        if let Some(t) = self.thread_mut() {
            if let Some((start_y, start_h)) = t.drag {
                let h = (start_h + (start_y - position.y)).max(px(80.)).min(max);
                t.custom_height = Some(h);
                cx.notify();
            }
        }
    }

    pub fn reply_drag_end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.thread_mut() {
            if t.drag.take().is_some() {
                self.keep_writing(window, cx);
                cx.notify();
            }
        }
    }

    /// A press on a draft's card that nothing in it took for itself: the
    /// keys stay where they were, or go back to the text
    pub fn press_on_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.default_prevented() {
            window.prevent_default();
            self.keep_writing(window, cx);
        }
    }

    /// Focus the text of the draft on screen, if nothing in it has the focus
    pub fn keep_writing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing(window, cx) && in_a_field(window) {
            return;
        }
        let body = match (&self.composer, self.thread()) {
            (Some(comp), _) => comp.body.clone(),
            (None, Some(t)) if t.reply_mode != ReplyMode::Collapsed => t.reply.clone(),
            _ => return,
        };
        body.update(cx, |s, cx| s.focus(window, cx));
    }

    /// A press anywhere, on a message to select its text or on a menu, may take the keys from
    /// the draft on screen. Once it has done its work they go back, unless it put them in some
    /// other field. (What's selected in a message can still be copied: the window's root sees
    /// to that when the draft has nothing selected.)
    pub fn keys_back_after_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let before = window.focused(cx);
        let in_a_field = in_a_field(window);
        cx.defer_in(window, move |this, window, cx| {
            if this.search.is_some() || this.popover.is_some() || this.context_menu.is_some() {
                return;
            }
            if window.focused(cx) != before {
                return;
            }
            this.keep_writing(window, cx);
            if !in_a_field {
                let selected = !gpui_kit::base::TextSelection::selected_text(window, cx).is_empty();
                if let (true, None, Some(t)) = (selected, &this.composer, this.thread()) {
                    // One selection at a time, or Copy would take the other
                    t.reply.clone().update(cx, |s, cx| s.set_selected_range(s.cursor()..s.cursor(), cx));
                }
            }
        });
    }

    pub fn reply_dragging(&self) -> bool {
        self.thread().is_some_and(|t| t.drag.is_some())
    }
}

/// The keys go to some text field
fn in_a_field(window: &Window) -> bool {
    window.context_stack().iter().any(|c| c.contains("Input"))
}

/// Where message `i` falls in a text selection that runs across the
/// thread: its paragraphs follow it, in order
pub fn selection_order(i: usize) -> u64 {
    (i as u64 + 1) * 100_000
}

/// A text/plain body. One run of text, blank lines and all, so what's
/// copied from it is what's shown.
fn plain_body(i: usize, text: &str) -> Div {
    div().text_size(px(15.)).line_height(px(24.)).text_color(c(BODY)).child(
        SelectableText::new(("plain", i), plaintext::body(text))
            .document_order(selection_order(i) + 1)
            .selection_color(ca(ACCENT, 0.3).into()),
    )
}

fn html_view(id: impl Into<ElementId>, html: String) -> impl IntoElement {
    // The app's reading styles; the defaults are GPUI's light palette
    let code_block = StyleRefinement::default()
        .bg(c(BG))
        .border_1()
        .border_color(c(LINE_STRONG))
        .rounded(px(8.))
        .px(px(12.))
        .py(px(10.))
        .font_family(MONO)
        .text_size(px(12.5))
        .text_color(c(BODY));
    let style = TextViewStyle::default()
        .with_foreground(c(BODY).into())
        .with_muted_foreground(c(QUIET).into())
        .with_link(c(ACCENT).into())
        .with_selection(ca(ACCENT, 0.3).into())
        .with_border(c(LINE_STRONG).into())
        .with_code_background(c(BG).into())
        .with_code_block(code_block)
        .with_inline_code(HighlightStyle {
            background_color: Some(c(LINE_STRONG).into()),
            color: Some(c(STRONG).into()),
            ..Default::default()
        })
        .with_inline_code_style(StyleRefinement::default().font_family(MONO).text_size(px(12.5)))
        .with_blockquote_style(StyleRefinement::default().border_l_2().border_color(c(ACCENT)).pl(px(12.)).text_color(c(QUIET)))
        .with_heading(|level| {
            let size = if level <= 2 { 18. } else { 15. };
            StyleRefinement::default().text_size(px(size)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK))
        })
        .with_dark(true);
    div()
        .text_size(px(14.))
        .line_height(px(23.8))
        .text_color(c(BODY))
        .child(
            TextView::html(id, html)
                .style(style)
                .selectable(true)
                .on_link_click(|url, _, _, cx| {
                    // Mail HTML is attacker-controlled: only web links and mailto reach the OS
                    let lower = url.to_ascii_lowercase();
                    if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:") {
                        cx.open_url(url);
                    } else {
                        log::warn!("dropped link: {url}");
                    }
                }),
        )
}
