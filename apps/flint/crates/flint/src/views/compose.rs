//! New Message: a full window with one card, opened from the strip (⌘N), a
//! draft, or search's "Compose to …". Closing saves a draft when anything was
//! typed (or attached), or deletes the draft when every field was cleared.

use crate::app::*;
use crate::markdown::BodyEditor;
use crate::theme::*;
use crate::util::identity::{format_address_list, parse_address_list};
use crate::util::mailhtml::html_to_markdown;
use crate::views::editor::{self, editor_surface_fill, slash_active, slash_menu, toolbar};
use crate::views::widgets::*;
use flint_core::*;
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use crate::zoom::px;

pub struct ComposerState {
    /// The draft being edited; None for a new message
    pub draft: Option<WireMessage>,
    pub to: Entity<InputState>,
    pub subject: Entity<InputState>,
    pub body: Entity<BodyEditor>,
    pub account_id: AccountId,
    pub from_menu: bool,
    /// Files attached, in order (see views/compose_files.rs)
    pub files: Vec<OutgoingFile>,
    /// A draft made elsewhere: its files are still downloading
    pub files_loading: bool,
    /// ...or couldn't be downloaded (how many)
    pub files_failed: usize,
    /// From, To, subject and body as opened (a draft left as it was needn't be saved)
    opened_as: (AccountId, String, String, String),
    pub(crate) to_text: String,
    /// Suggestions for the recipient being typed in To
    pub suggest: crate::views::recipients::SuggestState,
    subject_text: String,
    body_text: String,
    _subs: Vec<Subscription>,
}

impl ComposerState {
    fn has_content(&self) -> bool {
        !self.to_text.trim().is_empty()
            || !self.subject_text.trim().is_empty()
            || !self.body_text.trim().is_empty()
            || !self.files.is_empty()
            // A draft whose own files aren't here (yet) is never empty: closing
            // must not delete it, and its files with it
            || self.files_loading
            || self.files_failed > 0
    }

    /// From, To, subject and body still as opened, and nothing attached
    fn unchanged(&self) -> bool {
        let (account, to, subject, body) = &self.opened_as;
        self.files.is_empty() && (&self.account_id, &self.to_text, &self.subject_text, &self.body_text) == (account, to, subject, body)
    }

    fn recipients(&self) -> Vec<Mailbox> {
        parse_address_list(&self.to_text)
    }
}

fn input_with(window: &mut Window, cx: &mut Context<FlintApp>, placeholder: &'static str, value: String) -> Entity<InputState> {
    cx.new(|cx| {
        let mut s = InputState::new(window, cx).placeholder(placeholder);
        s.set_value(value, window, cx);
        s
    })
}

impl FlintApp {
    /// Open the composer: blank, editing `draft`, or prefilled with a recipient
    /// Open a stored draft in the composer; the list holds no bodies, so
    /// the message is read in full off the UI thread first
    pub fn open_draft(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let load = cx.background_spawn(async move { engine.store().message(id) });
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

    pub fn open_compose(&mut self, draft: Option<WireMessage>, prefill_to: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.connected() {
            return;
        }
        self.popover = None;
        self.context_menu = None;
        let (to, subject, body, account_id) = match &draft {
            Some(d) => (
                format_address_list(&d.to),
                if d.subject == "(no subject)" { String::new() } else { d.subject.clone() },
                d.body_html.as_deref().map(html_to_markdown).unwrap_or_else(|| d.body_text.clone()),
                d.account_id.clone(),
            ),
            None => (
                prefill_to.unwrap_or_default(),
                String::new(),
                String::new(),
                self.active_account.clone().or_else(|| self.accounts.first().map(|a| a.id.clone())).unwrap_or_default(),
            ),
        };
        let to_state = input_with(window, cx, "To", to.clone());
        let subject_state = input_with(window, cx, "Subject", subject.clone());
        let body_state = cx.new(|cx| {
            let mut s = BodyEditor::new(window, cx).placeholder("Write something...");
            s.set_value(body.clone(), window, cx);
            s
        });

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&to_state, window, |this: &mut FlintApp, s, ev: &InputEvent, _, cx| {
            let Some(comp) = this.composer.as_mut() else { return };
            match ev {
                InputEvent::Change => {
                    comp.to_text = s.read(cx).value().to_string();
                    comp.suggest.dismissed = false;
                    this.refresh_suggestions(cx);
                }
                InputEvent::Focus => comp.suggest.focused = true,
                InputEvent::Blur => comp.suggest.focused = false,
                _ => return,
            }
            cx.notify();
        }));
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
        let to_focused = to.is_empty();
        if to.is_empty() {
            to_state.update(cx, |s, cx| s.focus(window, cx));
        } else if subject.is_empty() {
            subject_state.update(cx, |s, cx| s.focus(window, cx));
        } else {
            body_state.update(cx, |s, cx| s.focus(window, cx));
        }

        let reopened = draft.clone();
        let opened_as = (account_id.clone(), to.clone(), subject.clone(), body.clone());
        self.composer = Some(ComposerState {
            draft,
            to: to_state,
            subject: subject_state,
            body: body_state,
            account_id,
            from_menu: false,
            files: Vec::new(),
            files_loading: false,
            files_failed: 0,
            opened_as,
            to_text: to,
            suggest: crate::views::recipients::SuggestState { focused: to_focused, ..Default::default() },
            subject_text: subject,
            body_text: body,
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
    /// file can't be read (naming it) and while a draft's own files are
    /// still downloading: saved then, the draft would go back to Gmail
    /// without them.
    pub fn composer_save_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(comp) = &self.composer else { return false };
        if !comp.has_content() {
            return false;
        }
        if comp.files_loading {
            self.show_toast("This draft's attachments are still downloading", None, cx);
            return false;
        }
        // Its files couldn't be downloaded, and nothing changed: left as it was
        if comp.files_failed > 0 && comp.unchanged() {
            self.close_composer_ui(window, cx);
            return false;
        }
        if !self.composer_files_readable(cx) {
            return false;
        }
        let Some(comp) = &self.composer else { return false };
        let input = self
            .composed_input(&comp.to_text, &comp.subject_text, &comp.body_text, &comp.account_id, comp.draft.as_ref(), false)
            .map(|i| LocalMessageInput { files: comp.files.clone(), ..i });
        self.close_composer_ui(window, cx);
        if let Some(input) = input {
            self.save_draft_reporting(input, cx);
        }
        true
    }

    /// Save a draft off the UI thread; a file left out says so
    pub fn save_draft_reporting(&mut self, input: LocalMessageInput, cx: &mut Context<Self>) {
        self.bg(cx, move |engine| engine.save_draft(input), |this, result, cx| {
            if let Err(e) = result {
                log::error!("save draft failed: {e:#}");
                this.show_toast(e.to_string(), None, cx);
            }
        });
    }

    pub fn composer_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(comp) = &self.composer else { return };
        if !comp.has_content() || comp.recipients().is_empty() {
            return;
        }
        if !self.composer_can_send_files() || !self.composer_files_readable(cx) {
            return;
        }
        let Some(comp) = &self.composer else { return };
        let Some(input) = self
            .composed_input(&comp.to_text, &comp.subject_text, &comp.body_text, &comp.account_id, comp.draft.as_ref(), true)
            .map(|i| LocalMessageInput { files: comp.files.clone(), ..i })
        else {
            return;
        };
        let toast = match input.to.first() {
            Some(first) => format!("Message sent to {}", first.name.clone().unwrap_or_else(|| first.address.clone())),
            None => "Message sent".into(),
        };
        self.close_composer_ui(window, cx);
        // Composer sends go out immediately (the reply toast's Undo is the delayed path)
        self.show_toast(toast, None, cx);
        self.bg(cx, move |engine| engine.queue_send(input, now_ms()), |this, result, cx| {
            if let Err(e) = result {
                log::error!("send failed: {e:#}");
                this.show_toast(e.to_string(), None, cx);
            }
        });
    }

    pub fn render_composer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let comp = self.composer.as_ref()?;
        let account = self.account(&comp.account_id).or(self.accounts.first())?.clone();
        let contacts = self.contacts.clone();
        let recipients = comp.recipients();
        let can_send = comp.has_content() && !recipients.is_empty() && self.composer_can_send_files();
        let has_content = comp.has_content();
        let title = comp.draft.as_ref().map(|d| d.subject.clone()).unwrap_or_else(|| "New Message".into());
        let locked_from = comp.draft.as_ref().is_some_and(|d| d.in_reply_to.is_some()) || self.accounts.len() < 2;
        let from_menu = comp.from_menu;
        let (to, subject, body) = (comp.to.clone(), comp.subject.clone(), comp.body.clone());
        let slash = slash_active(body.read(cx));
        let suggestions = self.render_suggestions(cx);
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
            .child(div().text_color(c(META)).child("From"))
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

        let chips = (!recipients.is_empty()).then(|| {
            // Capped so a long list can't push the subject, body and Send out of the card
            div().id("compose-chips").flex().flex_wrap().gap(px(6.)).pb(px(10.)).max_h(px(96.)).overflow_y_scroll().restrict_scroll_to_axis().children(recipients.iter().map(|m| {
                let id = contacts.resolve(m);
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded_full()
                    .bg(c(LINE_STRONG))
                    .py(px(3.))
                    .pl(px(4.))
                    .pr(px(10.))
                    .text_size(px(12.5))
                    .text_color(c(BRIGHT))
                    .child(avatar(id.initials.clone(), id.color, 18.))
                    .child(id.name)
            }))
        });

        let card = div()
            .id("composer-card")
            .key_context("Compose")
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
            .child(field_row(
                div()
                    .child(div().relative().key_context("Recipients").child(input_box(&to)).children(suggestions))
                    .children(chips)
                    .into_any_element(),
            ))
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
                    .when(slash, |d| d.child(div().absolute().left(px(16.)).top(px(36.)).child(slash_menu("compose-slash", &body)))),
            )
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
