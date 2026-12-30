//! Settings: accounts (add Gmail via browser sign-in or iCloud with an
//! app-specific password, remove, sync progress), preferences, signature,
//! about.

use crate::app::*;
use crate::theme::*;
use crate::views::widgets::*;
use flint_core::*;
use gpui_kit::base::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use crate::zoom::px;
use std::time::Duration;

pub struct SettingsState {
    pub signature: Entity<TextareaState>,
    pub status: Vec<SyncStatus>,
    pub busy: bool,
    pub error: Option<String>,
    /// The "Add iCloud account" form, while open
    pub icloud: Option<IcloudForm>,
    _poll: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

pub struct IcloudForm {
    pub name: Entity<InputState>,
    pub email: Entity<InputState>,
    pub password: Entity<InputState>,
    /// Checking the login with iCloud
    pub busy: bool,
    pub error: Option<String>,
    _subs: Vec<Subscription>,
}

/// Where Apple's app-specific passwords are made
pub const APP_PASSWORD_HINT: &str = "iCloud Mail needs an app-specific password, not your Apple Account password. Create one at account.apple.com → Sign-In and Security → App-Specific Passwords.";

/// Checks before asking iCloud: a plausible address and a password at all
pub fn validate_icloud(email: &str, password: &str) -> Result<(), String> {
    let email = email.trim();
    let valid = email
        .split_once('@')
        .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.'))
        && !email.contains(char::is_whitespace);
    if !valid {
        return Err("Enter your full iCloud email address, like you@icloud.com.".into());
    }
    if password.trim().is_empty() {
        return Err("Enter an app-specific password.".into());
    }
    Ok(())
}

fn initials_of(name: &str) -> String {
    let s: String = name.split_whitespace().take(2).filter_map(|p| p.chars().next()).flat_map(char::to_uppercase).collect();
    if s.is_empty() {
        "?".into()
    } else {
        s
    }
}

impl SettingsState {
    pub fn new(app: &FlintApp, window: &mut Window, cx: &mut Context<FlintApp>) -> Self {
        let value = app.signature.clone();
        let signature = cx.new(|cx| {
            let mut s = TextareaState::new(window, cx).placeholder("— Your name").auto_grow(2, 8);
            s.set_value(value, window, cx);
            s
        });
        let sub = cx.subscribe_in(&signature, window, |this: &mut FlintApp, state, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                let v = state.read(cx).value().to_string();
                if v != this.signature {
                    this.signature = v.clone();
                    this.persist_setting(SETTING_SIGNATURE, v, cx);
                }
            }
        });
        SettingsState { signature, status: Vec::new(), busy: false, error: None, icloud: None, _poll: None, _subs: vec![sub] }
    }
}

impl FlintApp {
    /// Poll backfill progress every 3 s while settings is open
    pub fn start_status_poll(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| loop {
            let Ok(engine) = this.update(cx, |this, _| this.engine.clone()) else { break };
            let status = cx.background_spawn(async move { engine.sync_status() }).await;
            let alive = this
                .update(cx, |this, cx| {
                    if let PageState::Settings(s) = &mut this.page {
                        if let Ok(status) = status {
                            s.status = status;
                        }
                        cx.notify();
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if !alive {
                break;
            }
            cx.background_executor().timer(Duration::from_secs(3)).await;
        });
        if let PageState::Settings(s) = &mut self.page {
            s._poll = Some(task);
        }
    }

    fn add_account(&mut self, cx: &mut Context<Self>) {
        let PageState::Settings(s) = &mut self.page else { return };
        if s.busy {
            return;
        }
        s.busy = true;
        s.error = None;
        self.bg(
            cx,
            |engine| engine.add_account(),
            |this, result, cx| {
                if let PageState::Settings(s) = &mut this.page {
                    s.busy = false;
                    if let Err(err) = &result {
                        s.error = Some(format!("{err:#}"));
                    }
                }
                if result.is_ok() {
                    this.init(cx);
                }
            },
        );
    }

    fn open_icloud_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let PageState::Settings(s) = &mut self.page else { return };
        if s.icloud.is_some() || s.busy {
            return;
        }
        let field = |placeholder: &'static str, masked: bool, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).masked(masked))
        };
        let name = field("Shown to people you write to (optional)", false, window, cx);
        let email = field("you@icloud.com", false, window, cx);
        let password = field("xxxx-xxxx-xxxx-xxxx", true, window, cx);
        let mut subs = Vec::new();
        for input in [&name, &email, &password] {
            subs.push(cx.subscribe_in(input, window, |this: &mut FlintApp, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } => this.submit_icloud(cx),
                // Typing clears a stale error
                InputEvent::Change => {
                    if let PageState::Settings(s) = &mut this.page {
                        if let Some(f) = &mut s.icloud {
                            if f.error.take().is_some() {
                                cx.notify();
                            }
                        }
                    }
                }
                _ => {}
            }));
        }
        email.update(cx, |s, cx| s.focus(window, cx));
        s.icloud = Some(IcloudForm { name, email, password, busy: false, error: None, _subs: subs });
        cx.notify();
    }

    fn cancel_icloud_form(&mut self, cx: &mut Context<Self>) {
        if let PageState::Settings(s) = &mut self.page {
            if s.icloud.as_ref().is_some_and(|f| !f.busy) {
                s.icloud = None;
                cx.notify();
            }
        }
    }

    fn submit_icloud(&mut self, cx: &mut Context<Self>) {
        let PageState::Settings(s) = &mut self.page else { return };
        let Some(form) = &mut s.icloud else { return };
        if form.busy {
            return;
        }
        let name = form.name.read(cx).value().trim().to_string();
        let email = form.email.read(cx).value().trim().to_string();
        let password = form.password.read(cx).value().to_string();
        if let Err(e) = validate_icloud(&email, &password) {
            form.error = Some(e);
            cx.notify();
            return;
        }
        form.busy = true;
        form.error = None;
        cx.notify();
        let req = NewImapAccount { email, password, name: (!name.is_empty()).then_some(name), config: None };
        self.bg(
            cx,
            move |engine| engine.add_imap_account(req),
            |this, result, cx| {
                if let PageState::Settings(s) = &mut this.page {
                    match &result {
                        Ok(_) => s.icloud = None,
                        Err(err) => {
                            if let Some(f) = &mut s.icloud {
                                f.busy = false;
                                f.error = Some(format!("{err:#}"));
                            }
                        }
                    }
                }
                if result.is_ok() {
                    this.init(cx);
                }
            },
        );
    }

    fn render_icloud_form(&self, form: &IcloudForm, cx: &mut Context<Self>) -> Stateful<Div> {
        let field = |label: &'static str, state: &Entity<InputState>| {
            div()
                .mt(px(10.))
                .child(div().mb(px(4.)).text_size(px(12.5)).text_color(c(META)).child(label))
                .child(
                    div()
                        .h(px(34.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .rounded(px(7.))
                        .border_1()
                        .border_color(c(EDGE))
                        .text_size(px(14.))
                        .text_color(c(STRONG))
                        .child(gpui_kit::base::Input::new(state)),
                )
        };
        let busy = form.busy;
        div()
            .id("icloud-form")
            .mt(px(6.))
            .mb(px(4.))
            .p(px(16.))
            .rounded(px(10.))
            .border_1()
            .border_color(c(LINE_STRONG))
            .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(c(STRONG)).child("Add iCloud account"))
            .child(div().mt(px(6.)).text_size(px(12.)).line_height(px(18.)).text_color(c(META)).child(APP_PASSWORD_HINT))
            .child(field("iCloud email", &form.email))
            .child(field("App-specific password", &form.password))
            .child(field("Your name", &form.name))
            .when_some(form.error.clone(), |d, e| {
                d.child(div().id("icloud-error").mt(px(10.)).text_size(px(12.)).line_height(px(18.)).text_color(c(DANGER)).child(e))
            })
            .child(
                div()
                    .mt(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(!busy, |d| {
                        d.child(primary_button("icloud-sign-in", "Sign in", true, Box::new(cx.listener(|this, _, _, cx| this.submit_icloud(cx)))))
                            .child(quiet_button("icloud-cancel", "Cancel", true, Box::new(cx.listener(|this, _, _, cx| this.cancel_icloud_form(cx)))))
                    })
                    .when(busy, |d| {
                        d.child(spinner()).child(div().text_size(px(12.5)).text_color(c(LABEL)).child("Checking with iCloud…"))
                    }),
            )
    }

    pub fn remove_account(&mut self, id: AccountId, window: &mut Window, cx: &mut Context<Self>) {
        let own_window = window.window_handle();
        self.bg(
            cx,
            move |engine| engine.remove_account(&id).map(|()| id),
            move |this, result, cx| {
                match result {
                    Ok(removed) => {
                        let app = cx.entity();
                        cx.defer(move |cx| {
                            let _ = own_window.update(cx, |_, window, cx| app.update(cx, |this, cx| this.drop_replies_of(&removed, window, cx)));
                        });
                    }
                    Err(err) => log::error!("remove account failed: {err:#}"),
                }
                this.init(cx);
            },
        );
    }

    /// The replies being written in an account go with it: there is nowhere
    /// left to save them
    fn drop_replies_of(&mut self, removed: &AccountId, window: &mut Window, cx: &mut Context<Self>) {
        if self.thread().is_some_and(|t| t.thread_ref.account_id == *removed) {
            self.go_inbox(window, cx);
        }
        self.reply_drafts.retain(|thread, _| thread.account_id != *removed);
    }

    pub fn render_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let PageState::Settings(s) = &self.page else { return div().into_any_element() };
        let (status, busy, error, signature) = (s.status.clone(), s.busy, s.error.clone(), s.signature.clone());
        let icloud_form = s.icloud.as_ref().map(|f| self.render_icloud_form(f, cx));
        let icloud_open = icloud_form.is_some();
        let connected = self.connected();
        let label = |t: &'static str| {
            div()
                .mt(px(30.))
                .mb(px(4.))
                .pb(px(8.))
                .border_b_1()
                .border_color(c(LINE_STRONG))
                .text_size(px(13.5))
                .text_color(c(META))
                .child(t)
        };
        let row = || div().flex().items_center().min_h(px(44.));
        let _ = window;

        let mut accounts = div();
        for (i, a) in self.accounts.iter().enumerate() {
            let st = status.iter().find(|s| s.account_id == a.id);
            let id = a.id.clone();
            accounts = accounts.child(
                div()
                    .id(("settings-acct", i))
                    .group("acct")
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_h(px(48.))
                    .child(avatar(initials_of(&a.name), a.color, ROW_AVATAR))
                    .child(div().truncate().text_size(px(14.5)).text_color(c(STRONG)).child(a.name.clone()))
                    .child(spacer())
                    .child(div().truncate().text_size(px(13.)).text_color(c(META)).child(match a.provider {
                        Provider::Gmail => a.email.clone(),
                        p => format!("{} · {}", a.email, p.label()),
                    }))
                    .when_some(st, |d, st| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(13.))
                                .text_color(c(LABEL))
                                .child(format!("{} {}", group_thousands(st.message_count), if st.backfill_done { "synced" } else { "syncing…" })),
                        )
                    })
                    .child(
                        // Hangs past the column's edge, so the row's text ends
                        // level with the toggles below
                        div()
                            .id(("remove-acct", i))
                            .absolute()
                            .right(px(-40.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.))
                            .rounded(px(7.))
                            .text_size(px(12.))
                            .text_color(c(LABEL))
                            .cursor_pointer()
                            .invisible()
                            .group_hover("acct", |s| s.visible())
                            .hover(|s| s.bg(c(HOVER)).text_color(c(DANGER)))
                            .on_click(cx.listener(move |this, _, window, cx| this.remove_account(id.clone(), window, cx)))
                            .child("✕"),
                    ),
            );
        }

        let add = div()
            .id("add-gmail")
            .mx(px(-12.))
            .px(px(12.))
            .h(px(38.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(8.))
            .text_size(px(14.))
            .text_color(c(if busy { LABEL } else { ACCENT }))
            .when(!busy, |d| d.cursor_pointer().hover(|s| s.bg(c(ROW))).on_click(cx.listener(|this, _, _, cx| this.add_account(cx))))
            .when(busy, |d| d.child(spinner()).child("Waiting for Google sign-in in your browser…"))
            .when(!busy, |d| d.child("+ Add Gmail account"));

        let add_icloud = div()
            .id("add-icloud")
            .mx(px(-12.))
            .px(px(12.))
            .h(px(38.))
            .flex()
            .items_center()
            .rounded(px(8.))
            .text_size(px(14.))
            .text_color(c(if busy { LABEL } else { ACCENT }))
            .when(!busy, |d| d.cursor_pointer().hover(|s| s.bg(c(ROW))).on_click(cx.listener(|this, _, w, cx| this.open_icloud_form(w, cx))))
            .child("+ Add iCloud account");

        let prefs = div()
            .child(
                row()
                    .child(div().text_size(px(14.5)).text_color(c(STRONG)).child("Hide done emails"))
                    .child(spacer())
                    .child(toggle("toggle-hide-done", self.hide_done, Box::new(cx.listener(|this, _, w, cx| this.toggle_hide_done(w, cx))))),
            )
            .child(
                row()
                    .child(div().text_size(px(14.5)).text_color(c(STRONG)).child("Show word count while composing"))
                    .child(spacer())
                    .child(toggle("toggle-words", self.show_word_count, Box::new(cx.listener(|this, _, _, cx| this.toggle_word_count(cx))))),
            )
            .child(div().pt(px(12.)).pb(px(8.)).text_size(px(14.5)).text_color(c(STRONG)).child("Signature"))
            .child(
                div()
                    .min_h(px(48.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(EDGE))
                    .bg(c(PILL))
                    .px(px(12.))
                    .py(px(10.))
                    .text_size(px(14.))
                    .line_height(px(22.))
                    .text_color(c(BODY))
                    .child(gpui_kit::base::Textarea::new(&signature)),
            );

        let content = div()
            .child(top_row().child(self.back_link(cx)))
            .child(page_title("Settings").mt(px(12.)))
            .child(
                div()
                    .max_w(px(640.))
                    .child(label("Accounts"))
                    .child(accounts)
                    .child(add)
                    .when(!icloud_open, |d| d.child(add_icloud))
                    .when_some(icloud_form, |d, f| d.child(f))
                    .when_some(error, |d, e| d.child(div().py(px(8.)).text_size(px(13.)).text_color(c(DANGER)).child(e)))
                    .when(!connected && !busy, |d| {
                        d.child(div().py(px(4.)).text_size(px(13.)).text_color(c(META)).child("No account connected yet — add Gmail or iCloud to start syncing."))
                    })
                    .child(label("Preferences"))
                    .child(prefs)
                    .child(label("About"))
                    .child(
                        div()
                            .py(px(10.))
                            .text_size(px(13.))
                            .text_color(c(META))
                            .child(format!(
                                "Flint · v{}{}{} · {}",
                                env!("CARGO_PKG_VERSION"),
                                crate::build_info().build.map(|n| format!(" · build {n}")).unwrap_or_default(),
                                // The commit a build came from (script/app sets it)
                                option_env!("FLINT_BUILD").map(|b| format!(" ({b})")).unwrap_or_default(),
                                if connected { "live mail" } else { "no account connected" }
                            )),
                    ),
            );
        self.page("page-settings", content)
    }
}

fn group_thousands(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::validate_icloud;

    #[test]
    fn icloud_form_checks_before_asking_apple() {
        assert!(validate_icloud("emily@icloud.com", "abcd-efgh-ijkl-mnop").is_ok());
        assert!(validate_icloud(" emily@me.com ", "x").is_ok());
        assert!(validate_icloud("emily", "pw").unwrap_err().contains("full iCloud email"));
        assert!(validate_icloud("emily@icloud", "pw").is_err());
        assert!(validate_icloud("@icloud.com", "pw").is_err());
        assert!(validate_icloud("em ily@icloud.com", "pw").is_err());
        assert!(validate_icloud("emily@icloud.com", "  ").unwrap_err().contains("app-specific password"));
    }
}
