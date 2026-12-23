//! The Ask panel's chats, kept and found again. Each answer is kept in the store as it finishes
//! (or stops), with the question and passage it answered; the panel's history button lists the
//! chats, newest first, and a field above them looks through every question, passage, answer and
//! document title. A chat about the open document opens in the panel; one about another opens
//! that document first.

use crate::app::FolioApp;
use crate::ask::{State, UiTurn};
use crate::theme;
use folio_core::store::{Chat, ChatHit, ChatId, ChatTurn};
use folio_core::store_thread::Cmd;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::px as zpx;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Chats listed at most
const LIST: usize = 200;

/// The list of chats in the panel
pub struct History {
    pub input: Entity<InputState>,
    _sub: Subscription,
    /// What the field held when last looked for
    pub query: String,
    pub hits: Vec<ChatHit>,
    /// The search last sent: only its answer is shown
    pub(crate) asked: u64,
    /// Some answer has come (before it, the list shows nothing rather than "no chats")
    pub answered: bool,
    /// The row ↑ and ↓ light, and Return opens
    pub lit: usize,
    scroll: ScrollHandle,
}

static ASKED: AtomicU64 = AtomicU64::new(0);

/// A new chat's id: the time it began, in µs, and never one given before this run
fn new_chat_id() -> ChatId {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_micros() as u64);
    let prev = LAST.fetch_max(now, Ordering::Relaxed);
    let id = if now > prev { now } else { LAST.fetch_add(1, Ordering::Relaxed) + 1 };
    id as ChatId
}

impl FolioApp {
    /// Keep turn `i` (its answer finished, stopped or failed part way): an empty one isn't
    pub(crate) fn keep_turn(&mut self, i: usize) {
        let Some(v) = self.doc.viewer.as_ref() else { return };
        let (title, path) = (v.title.to_string(), v.path.clone());
        let model = match self.ai_provider() {
            Some(crate::signin::Provider::Plan) => self.ai.chatgpt.model.clone(),
            _ => self.ai.model.clone(),
        };
        let p = &mut self.doc.ask;
        let Some(t) = p.turns.get_mut(i) else { return };
        if t.turn.answer.trim().is_empty() {
            return;
        }
        let n = *t.n.get_or_insert_with(|| {
            let n = p.next_n;
            p.next_n += 1;
            n
        });
        let turn = ChatTurn { turn: t.turn.clone(), stopped: t.state != State::Done, model };
        let chat = *p.chat.get_or_insert_with(new_chat_id);
        self.store.send(Cmd::ChatTurn { chat, doc: self.doc.doc_key, open_id: self.doc.open_id, title, path, n, turn });
    }

    pub fn open_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.doc.ask.history.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search chats"));
            let sub = cx.subscribe_in(&input, window, |this: &mut FolioApp, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => this.history_changed(cx),
                InputEvent::PressEnter { .. } => {
                    let lit = this.doc.ask.history.as_ref().map_or(0, |h| h.lit);
                    this.open_chat(lit, window, cx);
                }
                _ => {}
            });
            self.doc.ask.history = Some(History { input, _sub: sub, query: String::new(), hits: Vec::new(), asked: 0, answered: false, lit: 0, scroll: ScrollHandle::new() });
            self.search_chats(cx);
        }
        if !self.doc.ask.open || self.doc.ask.squeezed {
            self.open_ask(window, cx);
        }
        if let Some(h) = &self.doc.ask.history {
            h.input.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    pub fn close_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.doc.ask.history = None;
        if let Some((i, _)) = &self.doc.ask.input {
            i.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    pub(crate) fn history_changed(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.doc.ask.history.as_mut() else { return };
        let q = h.input.read(cx).value().trim().to_string();
        if q != h.query {
            h.query = q;
            self.search_chats(cx);
        }
    }

    /// Look for the field's words (all the chats, for none)
    fn search_chats(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.doc.ask.history.as_mut() else { return };
        h.asked = ASKED.fetch_add(1, Ordering::Relaxed) + 1;
        self.store.send(Cmd::Chats { id: h.asked, query: h.query.clone(), limit: LIST });
        cx.notify();
    }

    /// The store's answer to a search
    pub(crate) fn on_chats(&mut self, id: u64, hits: Vec<ChatHit>, cx: &mut Context<Self>) {
        let Some(h) = self.doc.ask.history.as_mut().filter(|h| h.asked == id) else { return };
        h.hits = hits;
        h.answered = true;
        h.lit = 0;
        h.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    /// ↑ or ↓ in the field
    fn light_chat(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(h) = self.doc.ask.history.as_mut() else { return };
        if h.hits.is_empty() {
            return;
        }
        h.lit = if down { (h.lit + 1).min(h.hits.len() - 1) } else { h.lit.saturating_sub(1) };
        h.scroll.scroll_to_item(h.lit);
        cx.notify();
    }

    /// Open the `i`th chat listed: in the panel, after its document if that isn't the one open
    pub fn open_chat(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.doc.ask.history.as_ref().and_then(|h| h.hits.get(i)).cloned() else { return };
        if self.doc.ask.chat == Some(hit.id) {
            return self.close_history(window, cx);
        }
        let here = self.doc.viewer.as_ref().is_some_and(|v| hit.doc.is_some_and(|d| self.doc.doc_key == Some(d)) || v.path == hit.path);
        if !here {
            if !hit.path.exists() {
                self.tell(format!("\u{201c}{}\u{201d} isn\u{2019}t at {} any more, so its chat can\u{2019}t be opened.", hit.title, hit.path.display()), cx);
                return;
            }
            // (The list was over this document's chat, which stays)
            self.doc.ask.history = None;
            self.open_path(hit.path.clone(), Instant::now(), cx);
            if self.doc.ask.chat == Some(hit.id) {
                return self.open_ask(window, cx);
            }
        }
        self.ask_clear(cx);
        self.doc.ask.pending = None;
        self.doc.ask.history = None;
        self.doc.ask.loading = Some(hit.id);
        self.store.send(Cmd::Chat { chat: hit.id });
        self.open_ask(window, cx);
    }

    /// A chat read back from the store
    pub(crate) fn on_chat(&mut self, id: ChatId, chat: Option<Chat>, cx: &mut Context<Self>) {
        if self.doc.ask.loading != Some(id) {
            return;
        }
        self.doc.ask.loading = None;
        let Some(chat) = chat else {
            self.tell("That chat is gone.", cx);
            return;
        };
        let p = &mut self.doc.ask;
        p.chat = Some(chat.id);
        p.next_n = chat.next;
        p.follow = true;
        p.turns = chat.turns.into_iter().map(|t| UiTurn::new(t.turn, if t.stopped { State::Stopped } else { State::Done }, cx)).collect();
        cx.notify();
    }

    /// The list as a JSON line (dev steps)
    pub fn chats_state_line(&self) -> String {
        let p = &self.doc.ask;
        let hits: Vec<String> = p
            .history
            .iter()
            .flat_map(|h| &h.hits)
            .map(|c| {
                format!(
                    "{{\"id\":{},\"first\":{:?},\"title\":{:?},\"turns\":{},\"snippet\":{}}}",
                    c.id,
                    c.first,
                    c.title,
                    c.turns,
                    c.snippet.as_ref().map_or("null".into(), |(l, r)| format!("{:?}", format!("{}[{}]{}", &l[..r.start], &l[r.clone()], &l[r.end..])))
                )
            })
            .collect();
        format!(
            "{{\"kind\":\"chats\",\"open\":{},\"query\":{:?},\"answered\":{},\"hits\":[{}],\"chat\":{},\"turns\":{},\"loading\":{}}}",
            p.history.is_some(),
            p.history.as_ref().map_or("", |h| h.query.as_str()),
            p.history.as_ref().is_some_and(|h| h.answered),
            hits.join(","),
            p.chat.map_or("null".into(), |c| c.to_string()),
            p.turns.len(),
            p.loading.is_some(),
        )
    }

    /// The list of chats, in place of the thread and the field
    pub(crate) fn history_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(h) = self.doc.ask.history.as_ref() else { return div().into_any_element() };
        let current = self.doc.ask.chat;
        let field = div()
            .flex_none()
            .px(zpx(12.))
            .pt(zpx(10.))
            .pb(zpx(8.))
            .child(
                div()
                    .id("ask-chats-field")
                    .h(zpx(30.))
                    .px(zpx(9.))
                    .flex()
                    .items_center()
                    .gap(zpx(7.))
                    .rounded(zpx(8.))
                    .border_1()
                    .border_color(theme::hairline())
                    .bg(theme::field_bg())
                    .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| match ev.keystroke.key.as_str() {
                        "up" | "down" => {
                            this.light_chat(ev.keystroke.key == "down", cx);
                            cx.stop_propagation();
                        }
                        _ => {}
                    }))
                    .child(svg().flex_none().path("icons/folio/search.svg").size(zpx(13.)).text_color(theme::ink_subtle()))
                    .child(div().flex_1().min_w_0().text_size(zpx(13.)).child(gpui_kit::base::Input::new(&h.input))),
            );
        let empty = |text: String| {
            div().flex_1().flex().items_center().justify_center().px(zpx(28.)).pb(zpx(40.)).text_size(zpx(12.5)).line_height(rems(1.45)).text_color(theme::ink_subtle()).text_center().child(text)
        };
        let list = if !h.answered {
            div().flex_1().into_any_element()
        } else if h.hits.is_empty() && h.query.is_empty() {
            empty("No chats yet. What you ask here is kept, to find again.".into()).into_any_element()
        } else if h.hits.is_empty() {
            empty(format!("No chats with \u{201c}{}\u{201d}.", h.query)).into_any_element()
        } else {
            let mut rows = Vec::with_capacity(h.hits.len());
            for (i, hit) in h.hits.iter().enumerate() {
                // Searching, the row Return opens; else the chat open in the panel
                let lit = if h.query.is_empty() { current == Some(hit.id) } else { i == h.lit };
                let first = if hit.first.trim().is_empty() { "(No question)".to_string() } else { hit.first.replace('\n', " ") };
                let asked = match hit.turns {
                    1 => String::new(),
                    n => format!(" \u{b7} {n} questions"),
                };
                let meta = format!("{} \u{b7} {}{asked}", hit.title, crate::app::ago(hit.updated_at));
                let snippet = hit.snippet.as_ref().map(|(line, at)| {
                    let strong = HighlightStyle { color: Some(theme::ink()), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
                    div()
                        .text_size(zpx(12.))
                        .line_height(rems(1.4))
                        .text_color(theme::ink_muted())
                        .line_clamp(2)
                        .text_ellipsis()
                        .child(StyledText::new(line.clone()).with_highlights([(at.clone(), strong)]))
                });
                rows.push(
                    div()
                        .id(("ask-chat", hit.id as usize))
                        .px(zpx(10.))
                        .py(zpx(8.))
                        .rounded(zpx(8.))
                        .flex()
                        .flex_col()
                        .gap(zpx(3.))
                        .cursor_pointer()
                        .when(lit, |d| d.bg(theme::selected_bg()))
                        .when(!lit, |d| d.hover(|d| d.bg(theme::hover_bg())))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_chat(i, window, cx)))
                        .child(div().text_size(zpx(13.)).font_weight(FontWeight::MEDIUM).text_color(theme::ink()).line_clamp(2).text_ellipsis().child(first))
                        .children(snippet)
                        .child(div().text_size(zpx(11.5)).text_color(theme::ink_subtle()).truncate().child(meta)),
                );
            }
            // The rows are the list's own children, so ↑ and ↓ can scroll one into view
            div()
                .id("ask-chats")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&h.scroll)
                .flex()
                .flex_col()
                .gap(zpx(2.))
                .px(zpx(6.))
                .pb(zpx(10.))
                .children(rows)
                .into_any_element()
        };
        div().flex_1().min_h_0().w_full().flex().flex_col().child(field).child(list).into_any_element()
    }
}
