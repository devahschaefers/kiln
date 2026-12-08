//! Settings (⌘,): a sheet over the window. Night mode, reduce motion, and Ask AI, folded away
//! until opened: sign in with ChatGPT to use the reader's plan (`signin.rs`), or, folded under
//! "Use an API key instead", connect an OpenAI API key (checked with OpenAI, then kept only in
//! the system's secret store); choose who pays when both are set up, choose the model, and read
//! what is sent and when.

use crate::app::FolioApp;
use crate::ask::{SET_CONNECTED, SET_HINT, SET_MODEL};
use crate::signin::Provider;
use crate::theme;
use folio_core::ai::openai::{self, AskError};
use folio_core::ai::{net, secrets};
use gpui_kit::base::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::{px as zpx, Button, ButtonVariant, ModalPanel, Scrim};
use std::sync::Arc;

pub struct Sheet {
    pub ai_open: bool,
    pub(crate) key_input: Entity<InputState>,
    /// The sheet has the keyboard while it's open (its key field when that shows), so the
    /// pages behind it never get keys typed into Settings, and Esc and ⌘Q always work
    focus: FocusHandle,
    _sub: Subscription,
    /// Working on it ("Checking the key…")
    pub busy: Option<&'static str>,
    /// The last outcome: its text, and whether it's a problem
    pub msg: Option<(String, bool)>,
}

impl FolioApp {
    /// ⌘, (and Settings… in the menu); `ai`: with Ask AI unfolded
    pub fn open_settings(&mut self, ai: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.text.menu = None;
        if let Some(s) = self.ai.settings.as_mut() {
            s.ai_open |= ai;
            cx.notify();
            return;
        }
        let key_input = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("sk-…"));
        let sub = cx.subscribe_in(&key_input, window, |this: &mut FolioApp, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.ai_connect(window, cx);
            }
        });
        let focus = cx.focus_handle();
        if ai && self.ai.chatgpt.key_open && !self.ai.connected {
            key_input.update(cx, |s, cx| s.focus(window, cx));
        } else {
            focus.focus(window, cx);
        }
        self.ai.settings = Some(Sheet { ai_open: ai, key_input, focus, _sub: sub, busy: None, msg: None });
        if ai && self.ai.chatgpt.who.as_ref().is_some_and(|w| w.plan_ok) && self.ai.chatgpt.models.is_empty() {
            self.ai_fetch_models(cx);
        }
        cx.notify();
    }

    /// Settings with "Use an API key instead" open, the key field ready
    pub fn open_settings_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ai.chatgpt.key_open = true;
        self.open_settings(true, window, cx);
        if let Some(s) = self.ai.settings.as_mut() {
            s.ai_open = true;
            if !self.ai.connected {
                s.key_input.update(cx, |i, cx| i.focus(window, cx));
            }
        }
        cx.notify();
    }

    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai.settings.take().is_some() {
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    /// Check the key with OpenAI, then keep it in the secret store
    pub fn ai_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.ai.settings.as_mut() else { return };
        if sheet.busy.is_some() {
            return;
        }
        let key = sheet.key_input.read(cx).value().trim().to_string();
        if key.is_empty() {
            return;
        }
        if let Some(problem) = key_problem(&key) {
            sheet.msg = Some((problem.into(), true));
            cx.notify();
            return;
        }
        sheet.busy = Some("Checking the key with OpenAI…");
        sheet.msg = None;
        let base = net::base();
        let store = self.ai.store.clone();
        let dir = crate::DIRS.data_dir();
        let _ = window;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let k = key.clone();
            let checked = cx.background_executor().spawn(async move { net::Api::new(base, k).check() }).await;
            // Saving can wait on the keyring's own prompt (its password, or making a first
            // keyring): after a moment, Settings says so (VERIFY-M4b N-7)
            let saving = Arc::new(std::sync::atomic::AtomicBool::new(true));
            let refused = matches!(checked, Err(AskError::BadKey | AskError::NotAllowed(_)));
            if !refused {
                this.update(cx, |this, cx| {
                    if let Some(s) = this.ai.settings.as_mut() {
                        s.busy = Some("Saving the key…");
                    }
                    cx.notify();
                })
                .ok();
                let (flag, weak) = (saving.clone(), this.clone());
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
                    if flag.load(std::sync::atomic::Ordering::Relaxed) {
                        weak.update(cx, |this, cx| {
                            if let Some(s) = this.ai.settings.as_mut().filter(|s| s.busy.is_some()) {
                                s.busy = Some("Waiting for the keyring… It may be asking for its password.");
                            }
                            cx.notify();
                        })
                        .ok();
                    }
                })
                .detach();
            }
            let k = key.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let Err(e @ (AskError::BadKey | AskError::NotAllowed(_))) = checked {
                        return (store, Err(e));
                    }
                    let store = store.unwrap_or_else(|| Arc::new(secrets::open(&dir)));
                    let saved = store.store.set(secrets::SERVICE, secrets::OPENAI_KEY, k.as_bytes()).map_err(|e| {
                        if secrets::is_locked(&e) {
                            AskError::Locked
                        } else {
                            AskError::Other(e.to_string())
                        }
                    });
                    (Some(store), saved.and(Ok(checked.err())))
                })
                .await;
            saving.store(false, std::sync::atomic::Ordering::Relaxed);
            this.update_in(cx, |this, window, cx| {
                let (store, outcome) = result;
                if store.is_some() {
                    this.ai.store = store;
                }
                let name = this.ai.store.as_ref().map_or("the system keyring".to_string(), |s| s.name.clone());
                let Some(sheet) = this.ai.settings.as_mut() else { return };
                sheet.busy = None;
                match outcome {
                    Err(AskError::BadKey) => sheet.msg = Some(("OpenAI didn't accept this key. Check it at platform.openai.com/api-keys.".into(), true)),
                    Err(e @ AskError::NotAllowed(_)) => sheet.msg = Some((e.detail(), true)),
                    Err(AskError::Locked) => sheet.msg = Some((format!("{} is locked and stayed locked, so the key wasn't saved. Unlock it and connect again.", capital(&name)), true)),
                    Err(e) => sheet.msg = Some((format!("Couldn't keep the key in {name}: {}", e.detail()), true)),
                    Ok(unchecked) => {
                        sheet.key_input.update(cx, |s, cx| s.set_value("", window, cx));
                        // The field goes; the sheet keeps the keyboard
                        sheet.focus.focus(window, cx);
                        sheet.msg = Some(match unchecked {
                            None => ("Connected.".to_string(), false),
                            Some(e) => (format!("Saved in {name}, but Folio couldn't check it with OpenAI just now ({}).", e.title().to_lowercase()), false),
                        });
                        let hint: String = key.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
                        this.ai.set_key(Some(key));
                        this.ai.connected = true;
                        this.ai.chatgpt.provider = Provider::Key;
                        this.remember_setting(crate::signin::SET_PROVIDER, "key".into());
                        this.ai.hint = hint.clone();
                        this.remember_setting(SET_CONNECTED, "1".into());
                        this.remember_setting(SET_HINT, hint);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Remove the key from the secret store and forget the uploaded copies' ids
    pub fn ai_disconnect(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.ai.settings.as_mut() else { return };
        sheet.busy = Some("Removing the key…");
        let store = self.ai.store.clone();
        let dir = crate::DIRS.data_dir();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (store, result) = cx
                .background_executor()
                .spawn(async move {
                    let store = store.unwrap_or_else(|| Arc::new(secrets::open(&dir)));
                    let r = store.store.delete(secrets::SERVICE, secrets::OPENAI_KEY);
                    // Gone already is as good as removed; a locked keyring is not (the key is
                    // still there, VERIFY-M4 M-1)
                    let r = match r {
                        Err(e) if e.is_not_found() => Ok(()),
                        Err(e) if secrets::is_locked(&e) => Err(None),
                        r => r.map_err(|e| Some(e.to_string())),
                    };
                    (store, r)
                })
                .await;
            this.update(cx, |this, cx| {
                let name = store.name.clone();
                this.ai.store = Some(store);
                let ok = result.is_ok();
                if ok {
                    this.ai_disconnected();
                }
                if let Some(sheet) = this.ai.settings.as_mut() {
                    sheet.busy = None;
                    sheet.msg = Some(match result {
                        Ok(()) => (format!("Disconnected. The key was removed from {name}."), false),
                        Err(None) => (format!("{} is locked, so the key is still in it. Unlock it and disconnect again.", capital(&name)), true),
                        Err(Some(e)) => (format!("Couldn't remove the key from {name}, so it is still there: {e}"), true),
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Put `key` in the key field (dev steps)
    pub fn settings_type_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.ai.settings.as_ref() {
            s.key_input.update(cx, |i, cx| i.set_value(key.to_string(), window, cx));
        }
    }

    pub fn set_model(&mut self, id: &str, cx: &mut Context<Self>) {
        self.ai.model = id.to_string();
        self.remember_setting(SET_MODEL, id.to_string());
        cx.notify();
    }

    pub fn settings_sheet(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = self.ai.settings.as_ref()?;
        let section = |title: &'static str| {
            div().pt(zpx(14.)).pb(zpx(6.)).text_size(zpx(11.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::ink_subtle()).child(title.to_uppercase())
        };
        let row = || div().flex().items_center().gap(zpx(10.)).min_h(zpx(34.));
        let small = |t: String| div().text_size(zpx(12.)).line_height(rems(1.45)).text_color(theme::ink_muted()).child(t);

        let night = row()
            .child(div().flex_1().text_size(zpx(13.)).text_color(theme::ink()).child("Dim pages at night"))
            .child(kiln_ui::Toggle::new("set-night", self.night).on_click(cx.listener(|this, _, _, cx| this.toggle_night(cx))));
        let calm = row()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(div().text_size(zpx(13.)).text_color(theme::ink()).child("Reduce motion"))
                    .child(small("Pages, zooms and jumps change at once instead of easing.".into())),
            )
            .child(
                kiln_ui::Toggle::new("set-motion", theme::reduce_motion())
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_reduce_motion(cx))),
            );

        let status = match self.ai_provider() {
            Some(Provider::Plan) => "ChatGPT plan",
            Some(Provider::Key) => "API key",
            None if self.ai_plan_lapsed() => "Signed out",
            None => "Off",
        };
        let ai_header = div()
            .id("set-ai")
            .flex()
            .items_center()
            .gap(zpx(8.))
            .h(zpx(40.))
            .px(zpx(8.))
            .mx(zpx(-8.))
            .rounded(zpx(8.))
            .cursor_pointer()
            .hover(|d| d.bg(theme::hover_bg()))
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(s) = this.ai.settings.as_mut() {
                    s.ai_open = !s.ai_open;
                    s.focus.focus(window, cx);
                }
                cx.notify();
            }))
            .child(svg().flex_none().path("icons/folio/sparkles.svg").size(zpx(15.)).text_color(theme::accent()))
            .child(div().flex_1().text_size(zpx(13.)).font_weight(FontWeight::MEDIUM).text_color(theme::ink()).child("Ask AI"))
            .child(div().text_size(zpx(12.)).text_color(theme::ink_subtle()).child(status))
            .child(svg().flex_none().path(if s.ai_open { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" }).size(zpx(14.)).text_color(theme::ink_subtle()));

        let mut ai = div().flex().flex_col().gap(zpx(10.)).pb(zpx(6.));
        if s.ai_open {
            ai = ai.child(small("Ask OpenAI about what you read: select text, then ask. Folio sends nothing until you do.".into()));
            ai = ai.child(self.plan_settings(cx));
            let mut keys = div().flex().flex_col().gap(zpx(10.));
            let store_name = self.ai.store.as_ref().map(|s| s.name.clone());
            if self.ai.connected {
                let hint = if self.ai.hint.is_empty() { String::new() } else { format!(" ending in \u{2026}{}", self.ai.hint) };
                keys = keys.child(
                    row()
                        .child(svg().flex_none().path("icons/folio/key-round.svg").size(zpx(14.)).text_color(theme::ink_muted()))
                        .child(div().flex_1().min_w_0().text_size(zpx(12.5)).text_color(theme::ink()).child(format!(
                            "Connected with an API key{hint}, kept in {}.",
                            store_name.unwrap_or_else(|| "the system keyring".into())
                        )))
                        .child(
                            Button::new("set-disconnect", "Disconnect")
                                .variant(ButtonVariant::Secondary)
                                .disabled(s.busy.is_some())
                                .on_click(cx.listener(|this, _, _, cx| this.ai_disconnect(cx))),
                        ),
                );
            } else {
                keys = keys
                    .child(div().text_size(zpx(12.5)).font_weight(FontWeight::MEDIUM).text_color(theme::ink()).child("OpenAI API key"))
                    .child(
                        row()
                            .child(
                                div()
                                    .flex_1()
                                    .h(zpx(32.))
                                    .px(zpx(8.))
                                    .flex()
                                    .items_center()
                                    .rounded(zpx(7.))
                                    .border_1()
                                    .border_color(theme::hairline())
                                    .bg(theme::field_bg())
                                    .text_size(zpx(13.))
                                    .child(Input::new(&s.key_input)),
                            )
                            .child(
                                Button::new("set-connect", "Connect")
                                    .variant(ButtonVariant::Primary)
                                    .disabled(s.busy.is_some())
                                    .on_click(cx.listener(|this, _, window, cx| this.ai_connect(window, cx))),
                            ),
                    )
                    .child(small(format!(
                        "Make one at platform.openai.com/api-keys. Folio checks it with OpenAI, then keeps it in {} and nowhere else.",
                        store_name.unwrap_or_else(|| if cfg!(target_os = "macos") { "the macOS Keychain".into() } else { "the system keyring".into() })
                    )));
            }
            if let Some(b) = s.busy {
                keys = keys.child(div().text_size(zpx(12.)).text_color(theme::ink_subtle()).child(b));
            } else if let Some((m, bad)) = &s.msg {
                keys = keys.child(
                    div()
                        .text_size(zpx(12.))
                        .text_color(if *bad { theme::hsl(12., 75., if theme::is_dark() { 65. } else { 45. }) } else { theme::ink_muted() })
                        .child(m.clone()),
                );
            }
            let key_open = self.ai.chatgpt.key_open || self.ai.connected || s.busy.is_some() || s.msg.is_some();
            ai = ai.child(
                div()
                    .id("set-key-disclosure")
                    .tab_index(0)
                    .flex()
                    .items_center()
                    .gap(zpx(6.))
                    .pt(zpx(4.))
                    .cursor_pointer()
                    .text_size(zpx(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::ink())
                    .focus_visible(|st| st.underline())
                    .on_click(cx.listener(|this, _, window, cx| {
                        let open = !this.ai.chatgpt.key_open;
                        this.ai.chatgpt.key_open = open;
                        if let Some(s) = this.ai.settings.as_ref() {
                            if open && !this.ai.connected {
                                s.key_input.update(cx, |i, cx| i.focus(window, cx));
                            } else {
                                s.focus.focus(window, cx);
                            }
                        }
                        cx.notify();
                    }))
                    .child(svg().flex_none().path(if key_open { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" }).size(zpx(13.)).text_color(theme::ink_subtle()))
                    .child(if self.ai.connected { "API key" } else { "Use an API key instead" }),
            );
            if key_open {
                ai = ai.child(div().pl(zpx(19.)).child(keys));
            }
            // Both set up: the reader picks who pays
            if self.ai.connected && (self.ai.chatgpt.who.is_some() || self.ai_plan_lapsed()) {
                let current = self.ai_provider();
                let choice = |id: &'static str, p: Provider, label: &'static str, what: &'static str| {
                    let on = current == Some(p);
                    div()
                        .id(id)
                        .tab_index(0)
                        .flex()
                        .items_start()
                        .gap(zpx(10.))
                        .px(zpx(8.))
                        .py(zpx(6.))
                        .mx(zpx(-8.))
                        .rounded(zpx(7.))
                        .cursor_pointer()
                        .hover(|d| d.bg(theme::hover_bg()))
                        .focus_visible(|st| st.shadow(theme::focus_ring().to_vec()))
                        .on_click(cx.listener(move |this, _, _, cx| this.ai_set_provider(p, cx)))
                        .child(radio(on))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .child(div().text_size(zpx(13.)).text_color(theme::ink()).child(label))
                                .child(div().text_size(zpx(11.5)).text_color(theme::ink_subtle()).child(what)),
                        )
                };
                ai = ai
                    .child(div().pt(zpx(6.)).text_size(zpx(12.5)).font_weight(FontWeight::MEDIUM).text_color(theme::ink()).child("Questions are paid for by"))
                    .child(choice(
                        "pay-plan",
                        Provider::Plan,
                        "Your ChatGPT plan",
                        if self.ai.chatgpt.who.is_some() { "Usage included in your plan or credits" } else { "Signed out: Continue with ChatGPT above" },
                    ))
                    .child(choice("pay-key", Provider::Key, "Your API key", "Billed to your OpenAI API account"));
            }
            ai = ai.child(div().pt(zpx(6.)).text_size(zpx(12.5)).font_weight(FontWeight::MEDIUM).text_color(theme::ink()).child("Model"));
            let plan = self.ai_provider() == Some(Provider::Plan);
            let models: Vec<(String, String, String)> = if plan {
                self.ai.chatgpt.models.iter().map(|(slug, name)| (slug.clone(), name.clone(), String::new())).collect()
            } else {
                openai::MODELS.iter().map(|(id, name, what)| (id.to_string(), name.to_string(), what.to_string())).collect()
            };
            if plan && models.is_empty() {
                ai = ai.child(small("Your ChatGPT account\u{2019}s models show here once Folio has asked for them; until then, questions use its first.".into()));
            }
            for (id, name, what) in models {
                let on = if plan { self.ai.chatgpt.model == id } else { self.ai.model == id };
                let pick = id.clone();
                ai = ai.child(
                    div()
                        .id(SharedString::from(format!("model-{id}")))
                        .flex()
                        .items_start()
                        .gap(zpx(10.))
                        .px(zpx(8.))
                        .py(zpx(6.))
                        .mx(zpx(-8.))
                        .rounded(zpx(7.))
                        .cursor_pointer()
                        .hover(|d| d.bg(theme::hover_bg()))
                        .tab_index(0)
                        .focus_visible(|st| st.shadow(theme::focus_ring().to_vec()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if plan {
                                this.set_plan_model(&pick, cx)
                            } else {
                                this.set_model(&pick, cx)
                            }
                        }))
                        .child(radio(on))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .child(div().text_size(zpx(13.)).text_color(theme::ink()).child(name))
                                .when(!what.is_empty(), |d| d.child(div().text_size(zpx(11.5)).text_color(theme::ink_subtle()).child(what))),
                        ),
                );
            }
            ai = ai
                .child(div().pt(zpx(6.)).text_size(zpx(12.5)).font_weight(FontWeight::MEDIUM).text_color(theme::ink()).child("What is sent"))
                .child(small(if plan {
                    "Only when you ask: the PDF itself, with each question (ChatGPT plan use keeps no files; over 50 MB, the text of the pages around your selection instead), \
                     your selection with the text around it and its page numbers, your question, and the thread's earlier questions and answers. \
                     Folio asks with storage off, so nothing is kept in your ChatGPT history, and it never sees your ChatGPT conversations. \
                     Usage counts toward your ChatGPT plan, under OpenAI's terms for it."
                        .into()
                } else {
                    "Only when you ask: the PDF (uploaded once and deleted by OpenAI after 30 days; over 50 MB, the text of the pages around your selection instead), \
                     your selection with the text around it and its page numbers, your question, and the thread's earlier questions and answers. \
                     Folio asks with storage off, so the answers aren't saved to your OpenAI account; OpenAI may still keep requests for up to 30 days to check for abuse, \
                     under its API data policy."
                        .into()
                }));
        }

        let mod_key = if cfg!(target_os = "macos") { "⌘," } else { "Ctrl+," };
        let panel = ModalPanel::new()
            .w(zpx(520.))
            .max_h(relative(0.86))
            .rounded(zpx(12.))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(zpx(48.))
                    .px(zpx(18.))
                    .border_b_1()
                    .border_color(theme::hairline())
                    .child(div().flex_1().text_size(zpx(15.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child("Settings"))
                    .child(div().text_size(zpx(11.)).text_color(theme::ink_subtle()).mr(zpx(8.)).child(mod_key))
                    .child(
                        div()
                            .id("set-close")
                            .size(zpx(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(zpx(7.))
                            .cursor_pointer()
                            .hover(|d| d.bg(theme::hover_bg()))
                            .on_click(cx.listener(|this, _, window, cx| this.close_settings(window, cx)))
                            .child(svg().flex_none().path("icons/folio/x.svg").size(zpx(15.)).text_color(theme::ink_muted())),
                    ),
            )
            .child(
                div()
                    .id("settings-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(zpx(18.))
                    .pb(zpx(16.))
                    .child(section("Reading"))
                    .child(night)
                    .child(calm)
                    .child(section("Assistant"))
                    .child(ai_header)
                    .child(ai),
            );
        Some(
            Scrim::new("settings-scrim")
                .track_focus(&s.focus)
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(zpx(72.))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_settings(window, cx)))
                .child(panel)
                .into_any_element(),
        )
    }
}

/// A radio button's dot
fn radio(on: bool) -> Div {
    div()
        .mt(zpx(2.))
        .size(zpx(14.))
        .flex_none()
        .rounded_full()
        .border_1()
        .border_color(if on { theme::accent() } else { theme::ink_subtle() })
        .flex()
        .items_center()
        .justify_center()
        .when(on, |d| d.child(div().size(zpx(7.)).rounded_full().bg(theme::accent())))
}

/// `s` with its first letter a capital ("the GNOME Keyring is locked" opens a sentence)
pub fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// What is wrong with a pasted key, before asking OpenAI (VERIFY-M4b N-4: one with a space was
/// told keys start with "sk-")
pub fn key_problem(key: &str) -> Option<&'static str> {
    if !key.starts_with("sk-") {
        Some("That doesn't look like an OpenAI API key: they start with \u{201c}sk-\u{201d}.")
    } else if key.chars().any(char::is_whitespace) {
        Some("An OpenAI API key has no spaces in it: check what was pasted.")
    } else if key.len() < 20 {
        Some("That key is too short for an OpenAI API key: check that all of it was pasted.")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{capital, key_problem};

    #[test]
    fn key_messages_say_what_is_wrong_and_store_names_open_sentences() {
        assert!(key_problem("pk-0123456789abcdefghijkl").unwrap().contains("they start with"));
        assert!(key_problem("sk-0123456789 abcdefghijkl").unwrap().contains("no spaces"));
        assert!(key_problem("sk-0123").unwrap().contains("too short"));
        assert_eq!(key_problem("sk-mock-0123456789abcdefghijklmn"), None);
        assert_eq!(capital("the GNOME Keyring is locked"), "The GNOME Keyring is locked");
        assert_eq!(capital(""), "");
    }
}
