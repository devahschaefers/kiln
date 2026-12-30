//! New Message: a full window with one card, opened from the strip (⌘N), a
//! draft, or search's "Compose to …". Closing saves a draft when anything was
//! typed (or attached), or deletes the draft when every field was cleared.

use crate::app::*;
use crate::markdown::BodyEditor;
use crate::theme::*;
use crate::util::chips::Chips;
use crate::util::identity::parse_address_list;
use crate::util::replying::{taken_apart, Quote, Recipients, Signature, ThreadLink};
use crate::views::editor::{self, editor_surface_fill, slash_active, slash_menu, toolbar};
use crate::views::quote::QuoteState;
use crate::views::recipients::{RecipientFields, RECIPIENT_LABEL};
use crate::views::widgets::*;
use flint_core::*;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use crate::zoom::px;

pub struct ComposerState {
    /// The draft being edited; None for a new message
    pub draft: Option<WireMessage>,
    pub recipients: RecipientFields,
    pub subject: Entity<InputState>,
    pub body: Entity<BodyEditor>,
    /// The original under a forward, or under a reply draft
    pub quote: QuoteState,
    pub link: ThreadLink,
    pub account_id: AccountId,
    pub from_menu: bool,
    /// Opened by Forward: not worth a draft until something is written
    forwarding: bool,
    /// Files attached, in order (see views/compose_files.rs)
    pub files: Vec<OutgoingFile>,
    /// The message whose files come along (a forward's, a draft made
    /// elsewhere); they are still downloading
    pub files_from: Option<MessageId>,
    pub files_loading: bool,
    /// ...or couldn't be downloaded (how many)
    pub files_failed: usize,
    /// Files as opened, once they are here
    pub files_as_opened: Vec<OutgoingFile>,
    /// From, recipients, subject and body as opened (a draft left as it was
    /// needn't be saved)
    opened_as: (AccountId, Chips, String, String),
    subject_text: String,
    body_text: String,
    /// The Message-ID it is saved and sent under when it isn't a stored draft:
    /// the same each time, so saving it again never makes a second draft
    new_message_id: MsgIdHeader,
    _subs: Vec<Subscription>,
}

impl ComposerState {
    fn has_content(&self) -> bool {
        !self.recipients.is_empty()
            || self.quote.get().is_some()
            || !self.subject_text.trim().is_empty()
            || !self.body_text.trim().is_empty()
            || !self.files.is_empty()
            // A draft whose own files aren't here (yet) is never empty: closing
            // must not delete it, and its files with it
            || self.files_loading
            || self.files_failed > 0
    }

    /// Closing Flint now would lose something: the message isn't stored as it
    /// stands, or it is a stored draft that was emptied and is to go
    pub fn would_be_lost(&self) -> bool {
        let as_it_came = self.unchanged() && (self.forwarding || self.draft.is_some());
        !as_it_came && (self.has_content() || self.draft.is_some())
    }

    /// Everything still as opened
    fn unchanged(&self) -> bool {
        let (account, chips, subject, body) = &self.opened_as;
        self.files == self.files_as_opened
            && (&self.account_id, &self.recipients.chips(), &self.subject_text, &self.body_text) == (account, chips, subject, body)
    }

    /// The message as it stands, to save or to send
    pub fn composition(&self, with_signature: bool) -> Composition<'_> {
        Composition {
            recipients: self.recipients.recipients(),
            subject: &self.subject_text,
            markdown: &self.body_text,
            quote: self.quote.get(),
            link: &self.link,
            account_id: &self.account_id,
            // Moved to another account, it is a new message there
            message_id: Some(self.stored_as().unwrap_or_else(|| self.new_message_id.clone())),
            with_signature,
        }
    }

    /// The Message-ID of the draft it is, unless that stays on another account
    fn stored_as(&self) -> Option<MsgIdHeader> {
        self.draft.as_ref().filter(|_| self.left_behind().is_none())?.message_id_hdr.clone()
    }

    /// The draft this one replaces on another account (From was changed)
    fn left_behind(&self) -> Option<(AccountId, MsgIdHeader)> {
        let d = self.draft.as_ref().filter(|d| d.account_id != self.account_id)?;
        Some((d.account_id.clone(), d.message_id_hdr.clone()?))
    }

    /// The files that go with `html`: an image it no longer shows (the quote
    /// was left out) stays behind
    fn files_for(&self, html: Option<&str>) -> Vec<OutgoingFile> {
        let shown = html.map(flint_core::attachments::referenced_cids).unwrap_or_default();
        let goes = |f: &&OutgoingFile| f.content_id.as_deref().is_none_or(|c| shown.contains(&flint_core::attachments::normalize_cid(c)));
        self.files.iter().filter(goes).cloned().collect()
    }
}

/// A draft as it is stored
pub struct StoredDraft {
    pub message: WireMessage,
    /// What the user typed in it, if that was here
    pub source: Option<String>,
}

/// What the composer opens with
pub struct Opening {
    pub draft: Option<WireMessage>,
    pub recipients: Recipients,
    pub subject: String,
    pub body: String,
    pub quote: Option<Quote>,
    pub account_id: AccountId,
    pub link: ThreadLink,
    pub forwarding: bool,
}

fn input_with(window: &mut Window, cx: &mut Context<FlintApp>, placeholder: &'static str, value: String) -> Entity<InputState> {
    cx.new(|cx| {
        let mut s = InputState::new(window, cx).placeholder(placeholder);
        s.set_value(value, window, cx);
        s
    })
}

impl FlintApp {
    /// Open a stored draft in the composer; the list holds no bodies, so
    /// the message is read in full off the UI thread first
    pub fn open_draft(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let load = cx.background_spawn(async move {
            let store = engine.store();
            let Some(message) = store.message(id)? else { return Ok(None) };
            anyhow::Ok(Some(StoredDraft { message, source: store.draft_source(id)? }))
        });
        cx.spawn_in(window, async move |this, cx| match load.await {
            Ok(Some(draft)) => {
                this.update_in(cx, |this, window, cx| {
                    this.open_compose(Some(draft), None, window, cx);
                    cx.notify();
                })
                .ok();
            }
            Ok(None) => {} // sent or deleted meanwhile
            Err(err) => log::error!("open draft failed: {err:#}"),
        })
        .detach();
    }

    /// Open the composer: blank, editing `draft`, or prefilled with a recipient
    pub fn open_compose(&mut self, draft: Option<StoredDraft>, prefill_to: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.connected() {
            return;
        }
        let opening = match draft {
            Some(StoredDraft { message: d, source }) => {
                let signature = Signature { html: &self.with_signature_html(""), text: &self.signature };
                // Its quoted original is kept apart from what the user wrote
                let (body, quote) = match &d.body_html {
                    Some(html) => taken_apart(html, &d.body_text, source.as_deref(), signature),
                    None => (d.body_text.clone(), None),
                };
                Opening {
                    recipients: Recipients { to: d.to.clone(), cc: d.cc.clone(), bcc: d.bcc.clone() },
                    subject: if d.subject == "(no subject)" { String::new() } else { d.subject.clone() },
                    body,
                    quote,
                    account_id: d.account_id.clone(),
                    link: ThreadLink::of_draft(&d),
                    forwarding: false,
                    draft: Some(d),
                }
            }
            None => Opening {
                draft: None,
                recipients: Recipients::to(prefill_to.as_deref().map(parse_address_list).unwrap_or_default()),
                subject: String::new(),
                body: String::new(),
                quote: None,
                account_id: self.active_account.clone().or_else(|| self.accounts.first().map(|a| a.id.clone())).unwrap_or_default(),
                link: ThreadLink::default(),
                forwarding: false,
            },
        };
        self.open_composer(opening, window, cx);
    }

    pub fn open_composer(&mut self, opening: Opening, window: &mut Window, cx: &mut Context<Self>) {
        self.popover = None;
        self.context_menu = None;
        // Its place may be wanted for the one being saved, if that fails
        if self.quitting.is_some() {
            return;
        }
        let Opening { draft, recipients, subject, body, quote, account_id, link, forwarding } = opening;
        let fields = RecipientFields::new(crate::util::chips::chips_of(&recipients), window, cx);
        let subject_state = input_with(window, cx, "Subject", subject.clone());
        let body_state = cx.new(|cx| {
            let mut s = BodyEditor::new(window, cx).placeholder("Write something...");
            s.set_value(body.clone(), window, cx);
            s
        });

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&subject_state, window, |this: &mut FlintApp, s, ev: &InputEvent, _, cx| {
            if let (InputEvent::Change, Some(comp)) = (ev, this.composer.as_mut()) {
                comp.subject_text = s.read(cx).value().to_string();
                cx.notify();
            }
        }));
        subs.push(cx.subscribe_in(&body_state, window, |this: &mut FlintApp, s, ev: &InputEvent, _, cx| {
            if let (InputEvent::Change, Some(comp)) = (ev, this.composer.as_mut()) {
                comp.body_text = s.read(cx).value().to_string();
                cx.notify();
            }
        }));

        // Focus the first empty field
        if recipients.is_empty() {
            fields.focus_to(window, cx);
        } else if subject.is_empty() {
            subject_state.update(cx, |s, cx| s.focus(window, cx));
        } else {
            body_state.update(cx, |s, cx| s.focus(window, cx));
        }

        let reopened = draft.clone();
        let opened_as = (account_id.clone(), fields.chips(), subject.clone(), body.clone());
        self.composer = Some(ComposerState {
            draft,
            recipients: fields,
            subject: subject_state,
            body: body_state,
            quote: QuoteState::new(quote),
            link,
            account_id,
            from_menu: false,
            forwarding,
            files: Vec::new(),
            files_from: None,
            files_loading: false,
            files_failed: 0,
            files_as_opened: Vec::new(),
            opened_as,
            subject_text: subject,
            body_text: body,
            new_message_id: make_message_id(),
            _subs: subs,
        });
        self.ensure_recipient_index(cx);
        if let Some(d) = &reopened {
            self.load_draft_files(d, cx);
        }
        cx.notify();
    }

    fn close_composer_ui(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// ✕ / Escape: save when anything was typed, delete a draft that was emptied
    pub fn composer_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(comp) = &self.composer else { return };
        if comp.from_menu {
            if let Some(comp) = self.composer.as_mut() {
                comp.from_menu = false;
            }
            self.keep_writing(window, cx);
            cx.notify();
            return;
        }
        if slash_active(comp.body.read(cx)) {
            let body = comp.body.clone();
            editor::apply_slash(&body, editor::EditOp::Paragraph, window, cx);
            return;
        }
        self.composer_put_away(window, cx);
    }

    /// Close the composer now: saved as a draft if anything was typed, a draft
    /// deleted if it was emptied. True when a draft was saved; the composer
    /// may also stay open (see `composer_save_draft`).
    pub fn composer_put_away(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(comp) = &self.composer else { return false };
        // A forward nothing was done to is no loss
        if comp.forwarding && comp.unchanged() {
            self.close_composer_ui(window, cx);
            return false;
        }
        if comp.has_content() {
            return self.composer_save_draft(window, cx);
        }
        if let Some(d) = &comp.draft {
            self.delete_draft(d.account_id.clone(), d.message_id_hdr.clone().unwrap_or_default(), cx);
        }
        self.close_composer_ui(window, cx);
        false
    }

    /// Save and close. True when a draft was saved. It stays open while a
    /// file can't be read (naming it) and while its own files are still
    /// downloading or couldn't be: saved then, a draft would go back to Gmail
    /// without them. If saving fails, it is open again.
    pub fn composer_save_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(comp) = &self.composer else { return false };
        if !comp.has_content() {
            return false;
        }
        if comp.files_loading {
            self.show_toast("The attachments are still downloading", None, cx);
            return false;
        }
        // Its files couldn't be downloaded, and nothing changed: left as it was
        if comp.files_failed > 0 && comp.unchanged() {
            self.close_composer_ui(window, cx);
            return false;
        }
        // (Beside them it offers to try again and to leave them out)
        if comp.files_failed > 0 {
            self.show_toast("Couldn't download the attachments, so this isn't saved", None, cx);
            return false;
        }
        if !self.composer_files_readable(cx) {
            return false;
        }
        let Some(comp) = &self.composer else { return false };
        let input = self
            .composed_input(comp.composition(false))
            .map(|i| LocalMessageInput { files: comp.files_for(i.html.as_deref()), ..i });
        let Some(input) = input else {
            self.show_toast("There's no account to save this draft in", None, cx);
            return false;
        };
        // Off the UI thread; then the copy left behind on another account goes
        let old = comp.left_behind();
        self.close_composer_until_stored("Couldn't save the draft", window, cx, move |engine| {
            engine.save_draft(input)?;
            old.map_or(Ok(()), |(account, hdr)| engine.delete_local(&account, &hdr))
        });
        true
    }

    /// Close the composer while `store` puts its message in the store. It is
    /// back as it was if that fails (`problem`), so what was written isn't lost.
    fn close_composer_until_stored(
        &mut self,
        problem: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        store: impl FnOnce(&Engine) -> anyhow::Result<()> + Send + 'static,
    ) {
        let closed = self.composer.take();
        let own_window = window.window_handle();
        self.close_composer_ui(window, cx);
        self.write(cx, store, move |this, result, cx| {
            if let Err(err) = result {
                this.report_unsaved(problem, &err, cx);
                let Some(closed) = closed.filter(|_| this.composer.is_none()) else { return };
                let body = closed.body.clone();
                this.composer = Some(closed);
                cx.defer(move |cx| {
                    let _ = own_window.update(cx, |_, window, cx| body.update(cx, |body, cx| body.focus(window, cx)));
                });
            }
        });
    }

    pub fn composer_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(comp) = &self.composer else { return };
        if let Some(text) = comp.recipients.mistake() {
            self.show_toast(not_an_address(&text), None, cx);
            return;
        }
        if !comp.has_content() || !comp.recipients.ready() {
            return;
        }
        if !self.composer_can_send_files() || !self.composer_files_readable(cx) {
            return;
        }
        let Some(comp) = &self.composer else { return };
        let Some(input) = self
            .composed_input(comp.composition(true))
            .map(|i| LocalMessageInput { files: comp.files_for(i.html.as_deref()), ..i })
        else {
            return;
        };
        let old = comp.left_behind();
        let toast = match input.to.iter().chain(&input.cc).chain(&input.bcc).next() {
            Some(first) => format!("Message sent to {}", first.name.clone().unwrap_or_else(|| first.address.clone())),
            None => "Message sent".into(),
        };
        // Composer sends go out immediately (the reply toast's Undo is the delayed path)
        self.show_toast(toast, None, cx);
        self.close_composer_until_stored("Couldn't send the message", window, cx, move |engine| {
            engine.queue_send(input, now_ms())?;
            // It goes from here on, whatever becomes of the copy left behind
            if let Some(Err(err)) = old.map(|(account, hdr)| engine.delete_local(&account, &hdr)) {
                log::error!("deleting the draft of a message sent from another account failed: {err:#}");
            }
            Ok(())
        });
    }

    pub fn render_composer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let comp = self.composer.as_ref()?;
        let account = self.account(&comp.account_id).or(self.accounts.first())?.clone();
        let can_send = comp.has_content() && comp.recipients.ready() && self.composer_can_send_files();
        let has_content = comp.has_content();
        let title = comp.draft.as_ref().map(|d| d.subject.clone()).unwrap_or_else(|| if comp.forwarding { "Forward".into() } else { "New Message".into() });
        let locked_from = comp.draft.as_ref().is_some_and(|d| d.in_reply_to.is_some()) || self.accounts.len() < 2;
        let from_menu = comp.from_menu;
        let (subject, body) = (comp.subject.clone(), comp.body.clone());
        let slash = slash_active(body.read(cx));
        let recipients = self.render_recipients(&comp.recipients, 16., 16., cx);
        let quote = self.render_quote(&comp.quote, 16., cx);
        let files = self.render_composer_files(cx);
        let words = self.show_word_count.then(|| editor::word_count(&comp.body_text));

        let field_row = |content: AnyElement| div().flex_shrink_0().border_b_1().border_color(c(LINE_STRONG)).px(px(16.)).child(content);
        let input_box = |state: &Entity<InputState>| {
            div().h(px(42.)).flex().items_center().text_size(px(14.)).text_color(c(STRONG)).child(gpui_kit::base::Input::new(state))
        };

        let from_label = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_w_0()
            .text_color(c(STRONG))
            .child(div().size(px(10.)).flex_shrink_0().rounded_full().bg(c(account.color)))
            .child(div().truncate().child(account.name.clone()))
            .child(div().truncate().text_color(c(META)).child(account.email.clone()));

        let from_row = div()
            .flex_shrink_0()
            .h(px(42.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(c(LINE_STRONG))
            .px(px(16.))
            .text_size(px(14.))
            .child(div().flex_none().w(px(RECIPIENT_LABEL)).text_color(c(META)).child("From"))
            .child(if locked_from {
                // A reply draft stays on the account that owns its thread
                from_label.into_any_element()
            } else {
                div()
                    .relative()
                    .child(
                        div()
                            .id("from-picker")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(c) = this.composer.as_mut() {
                                    c.from_menu = !c.from_menu;
                                }
                                cx.notify();
                            }))
                            .child(from_label)
                            .child(div().text_size(px(11.)).text_color(c(META)).child("▾")),
                    )
                    .when(from_menu, |d| {
                        let mut panel = popover_panel(220.).text_color(c(MUTED));
                        for (i, a) in self.accounts.iter().enumerate() {
                            let id = a.id.clone();
                            panel = panel.child(
                                popover_item(("from-acct", i), false, Box::new(cx.listener(move |this, _, _, cx| {
                                    if let Some(c) = this.composer.as_mut() {
                                        c.account_id = id.clone();
                                        c.from_menu = false;
                                    }
                                    cx.notify();
                                })))
                                .child(dot(Some(a.color)))
                                .child(div().truncate().child(a.email.clone())),
                            );
                        }
                        d.child(div().absolute().top(px(26.)).left_0().child(deferred(anchored().child(panel)).with_priority(3)))
                    })
                    .into_any_element()
            });

        let card = div()
            .id("composer-card")
            .key_context("Compose")
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.press_on_draft(window, cx)))
            .relative()
            .w(px(720.))
            .max_w(relative(0.92))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            // A short window or high zoom scrolls the card instead of losing the footer
            .overflow_y_scroll().restrict_scroll_to_axis()
            .rounded(px(14.))
            .border_1()
            .border_color(c(EDGE))
            .bg(c(PANEL))
            // Files dragged in from Finder attach where they land
            .drag_over::<ExternalPaths>(|s, _, _, _| s.border_color(c(ACCENT)).bg(c(ROW)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.attach_paths(paths.paths().to_vec(), cx)))
            .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.55), offset: point(px(0.), px(24.)), blur_radius: px(70.), spread_radius: px(0.), inset: false, }])
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(px(4.))
                    .child(div().truncate().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(c(INK)).child(title))
                    .child(
                        div()
                            .id("composer-close")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(30.))
                            .mr(px(-8.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .text_size(px(13.))
                            .text_color(c(QUIET))
                            .hover(|s| s.bg(c(HOVER_STRONG)).text_color(c(INK)))
                            .on_click(cx.listener(|this, _, window, cx| this.composer_close(window, cx)))
                            .child("✕"),
                    ),
            )
            .child(from_row)
            .child(recipients)
            .child(field_row(input_box(&subject).into_any_element()))
            .child(div().flex_shrink_0().border_b_1().border_color(c(LINE_STRONG)).px(px(10.)).py(px(5.)).child(toolbar("compose-tb", &body)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(96.))
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().overflow_hidden().pt(px(6.)).child(editor_surface_fill(&body)))
                    .when(slash, |d| d.child(slash_menu("compose-slash", &body))),
            )
            .children(quote)
            .children(files)
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(14.))
                    .border_t_1()
                    .border_color(c(LINE_STRONG))
                    .px(px(16.))
                    .py(px(12.))
                    .child(primary_button("compose-send", "Send", can_send, Box::new(cx.listener(|this, _, window, cx| this.composer_send(window, cx)))).flex_none())
                    .child(quiet_button("compose-save", "Save draft", has_content, Box::new(cx.listener(|this, _, window, cx| {
                        this.composer_save_draft(window, cx);
                    }))).flex_none())
                    .child(
                        div()
                            .id("compose-attach")
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.))
                            .h(px(32.))
                            .px(px(10.))
                            .rounded(px(7.))
                            .cursor_pointer()
                            .text_size(px(13.5))
                            .text_color(c(MUTED))
                            .hover(|s| s.bg(c(HOVER_STRONG)).text_color(c(INK)))
                            .on_click(cx.listener(|this, _, window, cx| this.pick_files(window, cx)))
                            .child(svg().path("icons/paperclip.svg").size(px(14.)).flex_shrink_0().text_color(c(META)))
                            .child("Attach"),
                    )
                    .child(spacer())
                    .child(key_hint(editor::hint(words)).min_w_0().truncate()),
            );

        Some(
            div()
                .id("composer")
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(28.))
                .pb(px(20.))
                .bg(c(BG))
                .occlude()
                .child(card)
                .into_any_element(),
        )
    }
}

/// Why Send did nothing
pub fn not_an_address(text: &str) -> String {
    format!("“{}” isn't an email address", crate::attachments::middle_truncate(text, 40))
}
