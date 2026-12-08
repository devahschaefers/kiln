//! Sign in with ChatGPT, in the app: Ask AI paid for by the reader's ChatGPT plan
//! (developers.openai.com/siwc/token-sharing-open-source; `folio_core::ai::auth` does the work).
//!
//! - Settings → Ask AI leads with "Use your ChatGPT plan" and the approved **Continue with
//!   ChatGPT** button (/siwc/ui-ux-guidelines: black, the ChatGPT mark, Inter Medium 15, 45 high,
//!   12 round; white in the dark looks). The API key is the fallback, folded under "Use an API key
//!   instead". When both are set up, the reader picks which pays.
//! - Signing in opens the system browser at ChatGPT's sign-in and listens on 127.0.0.1 for its
//!   return; Settings (or the Ask panel) says it is waiting, with Cancel; it gives up after 5
//!   minutes. A saved account signs in again with its own registration ("Continue as …"); "Use a
//!   different account" registers another.
//! - The first time plan use is on, "You're using your ChatGPT plan" says so once (Got it).
//!   The Ask panel shows "Using ChatGPT plan · Manage usage" by its field; a usage limit offers
//!   Manage usage first and an API key second.
//! - Signing out stops a question under way, revokes the sign-in with ChatGPT and forgets the
//!   tokens; when ChatGPT can't confirm the revocation, Settings says so and where to disconnect.
//!
//! What is remembered in Folio's store is only what shows without the keyring: who is signed in,
//! whether plan use is allowed, the chosen model, this install's host id. Tokens stay in the
//! secret store.

use crate::app::FolioApp;
use crate::theme;
use folio_core::ai::auth::{self, AuthError, SignedOut};
use folio_core::ai::openai::AskError;
use folio_core::ai::{net, secrets, session};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kiln_ui::px as zpx;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const SET_PROVIDER: &str = "ai_provider";
pub const SET_PLAN_WHO: &str = "ai_plan_who";
pub const SET_PLAN_LAST: &str = "ai_plan_last";
pub const SET_PLAN_MODEL: &str = "ai_plan_model";
pub const SET_PLAN_MODELS: &str = "ai_plan_models";
pub const SET_HOST_ID: &str = "ai_host_id";
pub const SET_WELCOMED: &str = "ai_plan_welcomed";

/// Who pays for questions
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    /// The reader's ChatGPT plan
    Plan,
    /// An OpenAI API key
    Key,
}

/// Who is signed in, as shown (kept in the store so Settings shows it without the keyring)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub name: String,
    pub email: String,
    /// Folio may use the plan (`chatgpt.tokens.use.direct` was granted)
    pub plan_ok: bool,
}

impl Who {
    fn encode(&self) -> String {
        format!("{}\u{1f}{}\u{1f}{}", self.name, self.email, if self.plan_ok { 1 } else { 0 })
    }

    fn decode(s: &str) -> Option<Who> {
        let mut p = s.split('\u{1f}');
        let (name, email, ok) = (p.next()?, p.next()?, p.next()?);
        Some(Who { name: name.into(), email: email.into(), plan_ok: ok == "1" })
    }

    /// The name, else the email
    pub fn title(&self) -> String {
        if self.name.is_empty() {
            self.email.clone()
        } else {
            self.name.clone()
        }
    }
}

/// How a sign-in starts
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// The account signed in last (its registration), else a new one
    Continue,
    /// Another account: a new registration
    Another,
    /// Ask again for plan use (it was declined): `prompt=consent`
    AllowPlan,
}

/// The ChatGPT side of Ask AI's state
pub struct ChatGpt {
    /// What the reader chose to pay with (used when it's set up)
    pub provider: Provider,
    pub who: Option<Who>,
    /// The account signed in last, after signing out: its email (for "Continue as")
    pub last: Option<String>,
    pub account: Option<Arc<auth::Account>>,
    /// A sign-in under way: what cancels it, and when it began
    pub signing_in: Option<(Arc<AtomicBool>, Instant)>,
    /// Working on it ("Signing out…")
    pub busy: Option<&'static str>,
    /// The last outcome: its text, and whether it's a problem
    pub msg: Option<(String, bool)>,
    pub models: Vec<(String, String)>,
    pub model: String,
    /// "You're using your ChatGPT plan" is showing; it has been shown before
    pub welcome: bool,
    pub welcomed: bool,
    pub host_id: String,
    /// The Settings disclosure "Use an API key instead" is open
    pub key_open: bool,
}

impl ChatGpt {
    pub fn new() -> ChatGpt {
        ChatGpt {
            provider: Provider::Plan,
            who: None,
            last: None,
            account: None,
            signing_in: None,
            busy: None,
            msg: None,
            models: Vec::new(),
            model: String::new(),
            welcome: false,
            welcomed: false,
            host_id: String::new(),
            key_open: false,
        }
    }

    /// From the store's settings at startup
    pub fn load(&mut self, s: &HashMap<String, String>) {
        self.provider = if s.get(SET_PROVIDER).map(String::as_str) == Some("key") { Provider::Key } else { Provider::Plan };
        self.who = s.get(SET_PLAN_WHO).and_then(|w| Who::decode(w));
        self.last = s.get(SET_PLAN_LAST).filter(|l| !l.is_empty()).cloned();
        self.model = s.get(SET_PLAN_MODEL).cloned().unwrap_or_default();
        self.models = s.get(SET_PLAN_MODELS).map(|m| decode_models(m)).unwrap_or_default();
        self.welcomed = s.get(SET_WELCOMED).map(String::as_str) == Some("1");
        self.host_id = s.get(SET_HOST_ID).filter(|h| auth::is_host_id(h)).cloned().unwrap_or_default();
    }
}

fn encode_models(m: &[(String, String)]) -> String {
    m.iter().map(|(s, n)| format!("{s}\u{1f}{n}")).collect::<Vec<_>>().join("\u{1e}")
}

fn decode_models(s: &str) -> Vec<(String, String)> {
    s.split('\u{1e}').filter_map(|p| p.split_once('\u{1f}')).map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

/// What the sign-in's thread tells the app
enum Step {
    /// Open this in the browser
    Open(String),
    Done(Box<Result<auth::Creds, AuthError>>, Arc<secrets::Store>),
}

/// How long the browser has (FOLIO_SIGNIN_TIMEOUT seconds in development)
fn timeout() -> Duration {
    std::env::var("FOLIO_SIGNIN_TIMEOUT").ok().and_then(|s| s.parse().ok()).filter(|_| net::dev_run()).map_or(auth::SIGN_IN_TIMEOUT, Duration::from_secs)
}

impl FolioApp {
    /// Who pays for the next question: the reader's choice when it's set up, else whichever is.
    /// Not the key when the reader chose their plan and its sign-in ended without them (ChatGPT
    /// forgot it): questions would quietly start costing money. Then nobody, until the reader
    /// signs in again or picks the key.
    pub fn ai_provider(&self) -> Option<Provider> {
        let c = &self.ai.chatgpt;
        let plan = c.who.is_some();
        let key = self.ai.connected;
        match c.provider {
            Provider::Plan if plan => Some(Provider::Plan),
            Provider::Key if key => Some(Provider::Key),
            _ if plan => Some(Provider::Plan),
            Provider::Plan if self.ai_plan_lapsed() => None,
            _ if key => Some(Provider::Key),
            _ => None,
        }
    }

    /// The reader chose their plan and was signed in, but no longer is (and didn't sign out)
    pub fn ai_plan_lapsed(&self) -> bool {
        let c = &self.ai.chatgpt;
        c.provider == Provider::Plan && c.who.is_none() && c.last.is_some()
    }

    /// Questions can be asked (a key, or a sign-in that allows plan use)
    pub fn ai_ready(&self) -> bool {
        match self.ai_provider() {
            Some(Provider::Plan) => self.ai.chatgpt.who.as_ref().is_some_and(|w| w.plan_ok),
            Some(Provider::Key) => true,
            None => false,
        }
    }

    pub fn ai_set_provider(&mut self, p: Provider, cx: &mut Context<Self>) {
        self.ai.chatgpt.provider = p;
        self.remember_setting(SET_PROVIDER, if p == Provider::Key { "key" } else { "plan" }.into());
        cx.notify();
    }

    /// Sign in with ChatGPT (the button). Opens the browser; Settings and the Ask panel say
    /// what's happening.
    pub fn ai_sign_in(&mut self, how: How, cx: &mut Context<Self>) {
        let c = &mut self.ai.chatgpt;
        if c.signing_in.is_some() || c.busy.is_some() {
            return;
        }
        let issuer = net::auth_issuer();
        if let Err(why) = &issuer {
            c.msg = Some((why.clone(), true));
            cx.notify();
            return;
        }
        // The host id is made once, and kept before the first sign-in
        if c.host_id.is_empty() {
            c.host_id = auth::new_host_id();
            let id = c.host_id.clone();
            self.remember_setting(SET_HOST_ID, id);
        }
        let c = &mut self.ai.chatgpt;
        let cancel = Arc::new(AtomicBool::new(false));
        c.signing_in = Some((cancel.clone(), Instant::now()));
        c.msg = None;
        let host_id = c.host_id.clone();
        let store = self.ai.store.clone();
        let dir = crate::DIRS.data_dir();
        let wait = timeout();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Step>();
        std::thread::Builder::new()
            .name("folio-signin".into())
            .spawn(move || {
                let store = store.unwrap_or_else(|| Arc::new(secrets::open(&dir)));
                let issuer = issuer.unwrap_or_default();
                let http = auth::Http::new(&issuer);
                let result = (|| {
                    let record = auth::read_record(&store)?;
                    let active = record.active.as_ref();
                    let opts = match how {
                        How::Another => auth::Options::default(),
                        How::Continue | How::AllowPlan => {
                            // The account signed in now, else the last one
                            let saved = active.map(|c| c.reg.clone()).or_else(|| record.registrations.first().cloned());
                            let hint = active.filter(|c| saved.as_ref().is_some_and(|s| s.client_id == c.reg.client_id)).map(|c| c.id_token.clone());
                            auth::Options { saved, id_token_hint: hint, consent: how == How::AllowPlan }
                        }
                    };
                    let pending = auth::begin(&http, &issuer, &host_id, opts)?;
                    let _ = tx.unbounded_send(Step::Open(pending.url.clone()));
                    pending.finish(&http, &cancel, wait, |c| auth::keep_signed_in(&store, c))
                })();
                let _ = tx.unbounded_send(Step::Done(Box::new(result), store));
            })
            .ok();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(step) = rx.next().await {
                let alive = this
                    .update(cx, |this, cx| match step {
                        Step::Open(url) => this.open_browser(&url, cx),
                        Step::Done(r, store) => this.signed_in(*r, store, cx),
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Open `url` in the system browser. A development run opens none, unless FOLIO_BROWSER
    /// names a program to run with it instead (script/fake-browser). The URL is never logged: it
    /// can carry an ID token as a hint.
    fn open_browser(&mut self, url: &str, cx: &mut Context<Self>) {
        let dev = crate::dev::requested() || net::dev_run();
        if let Some(cmd) = std::env::var_os("FOLIO_BROWSER").filter(|_| dev) {
            let cmd = cmd.to_string_lossy().into_owned();
            let mut words = cmd.split_whitespace();
            let Some(prog) = words.next() else { return };
            match std::process::Command::new(prog).args(words).arg(url).stdin(std::process::Stdio::null()).spawn() {
                // Reaped when it ends, so no zombie is left
                Ok(mut child) => drop(std::thread::Builder::new().name("folio-browser".into()).spawn(move || child.wait())),
                Err(e) => log::warn!("sign-in: FOLIO_BROWSER didn't start ({})", e.kind()),
            }
            return;
        }
        if dev {
            log::info!("sign-in: a development run opens no browser (FOLIO_BROWSER runs a program instead)");
            return;
        }
        log::info!("sign-in: opening the browser");
        cx.open_url(url);
    }

    /// The sign-in ended
    fn signed_in(&mut self, r: Result<auth::Creds, AuthError>, store: Arc<secrets::Store>, cx: &mut Context<Self>) {
        let issuer = net::auth_issuer();
        self.ai.store = Some(store.clone());
        let c = &mut self.ai.chatgpt;
        c.signing_in = None;
        match r {
            Ok(creds) => {
                let who = Who { name: creds.reg.name.clone(), email: creds.reg.email.clone(), plan_ok: creds.plan_ok() };
                c.msg = Some(if who.plan_ok {
                    (format!("Signed in as {}.", creds.reg.label()), false)
                } else {
                    ("Signed in, but Folio isn't allowed to use your ChatGPT plan, so questions can't use it yet.".into(), true)
                });
                // A new account's models may differ: fetched again
                let changed = c.who.as_ref().map(|w| &w.email) != Some(&who.email);
                if changed {
                    c.models.clear();
                }
                c.who = Some(who.clone());
                c.last = Some(creds.reg.email.clone());
                c.account = Some(Arc::new(auth::Account::new(store, issuer)));
                c.provider = Provider::Plan;
                if who.plan_ok && !c.welcomed {
                    c.welcome = true;
                }
                let (enc, last) = (who.encode(), creds.reg.email.clone());
                self.remember_setting(SET_PLAN_WHO, enc);
                self.remember_setting(SET_PLAN_LAST, last);
                self.remember_setting(SET_PROVIDER, "plan".into());
                if who.plan_ok {
                    self.ai_fetch_models(cx);
                }
            }
            Err(AuthError::Cancelled) => c.msg = Some(("Sign-in cancelled.".into(), false)),
            Err(e) => {
                log::info!("sign-in: {}", e.title());
                c.msg = Some((format!("{} {}", sentence(e.title()), e.detail()), true));
            }
        }
        cx.notify();
    }

    pub fn ai_sign_in_cancel(&mut self, cx: &mut Context<Self>) {
        if let Some((cancel, _)) = &self.ai.chatgpt.signing_in {
            cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    /// The account's models, for the model list (after signing in, or when Settings shows them)
    pub fn ai_fetch_models(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.ai.chatgpt.account.clone() else { return };
        let base = net::base();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let token = account.token(None).map_err(session::ask_error)?;
                    net::Api::new(base, token).plan_models()
                })
                .await;
            this.update(cx, |this, cx| match got {
                Ok(m) if !m.is_empty() => this.ai_plan_models(m, cx),
                Ok(_) => log::info!("sign-in: the account lists no models"),
                Err(e) => log::info!("sign-in: couldn't list the account's models ({})", e.title()),
            })
            .ok();
        })
        .detach();
    }

    /// The account's models arrived: keep them, and the chosen one if it is still among them
    pub fn ai_plan_models(&mut self, m: Vec<(String, String)>, cx: &mut Context<Self>) {
        let c = &mut self.ai.chatgpt;
        if !m.iter().any(|(s, _)| *s == c.model) {
            c.model = m[0].0.clone();
        }
        c.models = m;
        let (enc, model) = (encode_models(&c.models), c.model.clone());
        self.remember_setting(SET_PLAN_MODELS, enc);
        self.remember_setting(SET_PLAN_MODEL, model);
        cx.notify();
    }

    pub fn set_plan_model(&mut self, slug: &str, cx: &mut Context<Self>) {
        self.ai.chatgpt.model = slug.to_string();
        self.remember_setting(SET_PLAN_MODEL, slug.to_string());
        cx.notify();
    }

    /// Sign out: stop a question under way, revoke, forget the tokens
    pub fn ai_sign_out(&mut self, cx: &mut Context<Self>) {
        if self.ai.chatgpt.busy.is_some() || self.ai.chatgpt.signing_in.is_some() {
            return;
        }
        if self.ai_provider() == Some(Provider::Plan) {
            self.ask_stop(cx);
        }
        self.ai.chatgpt.busy = Some("Signing out…");
        self.ai.chatgpt.msg = None;
        let store = self.ai.store.clone();
        let dir = crate::DIRS.data_dir();
        let issuer = net::auth_issuer();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (store, r) = cx
                .background_executor()
                .spawn(async move {
                    let store = store.unwrap_or_else(|| Arc::new(secrets::open(&dir)));
                    let r = auth::sign_out(&store, issuer, &auth::backoff);
                    (store, r)
                })
                .await;
            this.update(cx, |this, cx| {
                this.ai.store = Some(store);
                let c = &mut this.ai.chatgpt;
                c.busy = None;
                match r {
                    Ok(out) => {
                        c.msg = Some(match out {
                            SignedOut::Revoked => ("Signed out. Folio's access to your ChatGPT plan was revoked.".into(), false),
                            SignedOut::Already => ("Signed out.".into(), false),
                            SignedOut::Unconfirmed(why) => (
                                format!(
                                    "Signed out of Folio, but ChatGPT didn't confirm it ({why}). To be sure, disconnect Folio in ChatGPT \u{2192} Settings."
                                ),
                                true,
                            ),
                        });
                        this.ai_plan_ended(cx);
                        // The reader signed out themselves: their key, if any, is what pays now
                        if this.ai.connected {
                            this.ai_set_provider(Provider::Key, cx);
                            if let Some(m) = this.ai.chatgpt.msg.as_mut() {
                                m.0.push_str(" Questions now use your API key.");
                            }
                        }
                    }
                    Err(AuthError::Locked) => {
                        let name = this.ai.store.as_ref().map_or("The keyring".to_string(), |s| crate::settings::capital(&s.name));
                        this.ai.chatgpt.msg = Some((format!("{name} is locked, so Folio is still signed in. Unlock it and sign out again."), true));
                    }
                    Err(e) => this.ai.chatgpt.msg = Some((e.detail(), true)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The sign-in is gone (signed out, or found ended): forget who it was
    pub fn ai_plan_ended(&mut self, cx: &mut Context<Self>) {
        let c = &mut self.ai.chatgpt;
        c.who = None;
        c.account = None;
        c.welcome = false;
        self.remember_setting(SET_PLAN_WHO, String::new());
        cx.notify();
    }

    /// Plan use was found not allowed (the token's scopes)
    pub fn ai_plan_off(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.ai.chatgpt.who.as_mut() {
            w.plan_ok = false;
            let enc = w.encode();
            self.remember_setting(SET_PLAN_WHO, enc);
        }
        cx.notify();
    }

    pub fn ai_welcome_done(&mut self, cx: &mut Context<Self>) {
        self.ai.chatgpt.welcome = false;
        self.ai.chatgpt.welcomed = true;
        self.remember_setting(SET_WELCOMED, "1".into());
        cx.notify();
    }

    pub fn open_usage(&mut self, cx: &mut Context<Self>) {
        self.open_browser(auth::USAGE_URL, cx);
    }

    /// Run `then` with what pays for a question: the key (read from the store the first
    /// time), or the signed-in account (its record read from the store the first time); or why
    /// there is none
    pub fn with_auth(&mut self, cx: &mut Context<Self>, then: impl FnOnce(&mut FolioApp, Result<session::Auth, AskError>, &mut Context<Self>) + 'static) {
        match self.ai_provider() {
            None => then(self, Err(AskError::NoKey), cx),
            Some(Provider::Key) => self.with_key(cx, move |this, cx| {
                let r = match this.ai.key_now() {
                    Some(k) => Ok(session::Auth::Key(k)),
                    None if this.ai.locked => Err(AskError::Locked),
                    None => Err(AskError::NoKey),
                };
                then(this, r, cx)
            }),
            Some(Provider::Plan) => {
                if let Some(a) = self.ai.chatgpt.account.clone() {
                    return then(self, Ok(session::Auth::Plan(a)), cx);
                }
                let store = self.ai.store.clone();
                let dir = crate::DIRS.data_dir();
                cx.spawn(async move |this, cx| {
                    let (store, account, creds) = cx
                        .background_executor()
                        .spawn(async move {
                            let store = store.unwrap_or_else(|| Arc::new(secrets::open(&dir)));
                            let account = Arc::new(auth::Account::new(store.clone(), net::auth_issuer()));
                            let creds = account.creds();
                            (store, account, creds)
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        this.ai.store = Some(store);
                        let r = match creds {
                            Ok(Some(c)) if c.plan_ok() => {
                                this.ai.chatgpt.account = Some(account.clone());
                                Ok(session::Auth::Plan(account))
                            }
                            Ok(Some(_)) => {
                                this.ai_plan_off(cx);
                                Err(AskError::PlanOff)
                            }
                            Ok(None) => {
                                this.ai_plan_ended(cx);
                                Err(AskError::SignedOut)
                            }
                            Err(e) => Err(session::ask_error(e)),
                        };
                        then(this, r, cx)
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// A line for the dev steps: the sign-in's state (never a token)
    pub fn ai_state_line(&self) -> String {
        let c = &self.ai.chatgpt;
        let q = |s: Option<&str>| s.map_or("null".into(), |s| format!("{s:?}"));
        format!(
            "{{\"kind\":\"signin\",\"provider\":{},\"chosen\":{:?},\"who\":{},\"plan_ok\":{},\"key\":{},\"ready\":{},\"signing_in\":{},\"busy\":{},\"message\":{},\"problem\":{},\"welcome\":{},\"models\":{:?},\"model\":{:?},\"host_id_ok\":{},\"last\":{}}}",
            q(self.ai_provider().map(|p| if p == Provider::Plan { "plan" } else { "key" })),
            if c.provider == Provider::Plan { "plan" } else { "key" },
            q(c.who.as_ref().map(|w| w.email.as_str())),
            c.who.as_ref().is_some_and(|w| w.plan_ok),
            self.ai.connected,
            self.ai_ready(),
            c.signing_in.is_some(),
            q(c.busy),
            q(c.msg.as_ref().map(|m| m.0.as_str())),
            c.msg.as_ref().is_some_and(|m| m.1),
            c.welcome,
            c.models.iter().map(|m| m.0.as_str()).collect::<Vec<_>>(),
            c.model,
            auth::is_host_id(&c.host_id),
            q(c.last.as_deref()),
        )
    }

    // ---- drawing ---------------------------------------------------------------------------

    /// The approved "Continue with ChatGPT" button (/siwc/ui-ux-guidelines): black with the
    /// white ChatGPT mark, or white with the black mark in the dark looks
    pub fn chatgpt_button(&self, id: &'static str, how: How, cx: &mut Context<Self>) -> Stateful<Div> {
        let dark = theme::is_dark();
        let (bg, fg) = if dark { (gpui_kit::white(), gpui_kit::black()) } else { (gpui_kit::black(), gpui_kit::white()) };
        let waiting = self.ai.chatgpt.signing_in.is_some() || self.ai.chatgpt.busy.is_some();
        div()
            .id(id)
            .tab_index(0)
            .flex_none()
            .w(zpx(242.))
            .max_w_full()
            .h(zpx(45.))
            .px(zpx(20.))
            .flex()
            .items_center()
            .justify_center()
            .gap(zpx(12.))
            .rounded(zpx(12.))
            .bg(bg)
            .when(dark, |d| d.border_1().border_color(theme::hairline()))
            .text_color(fg)
            .font_family(theme::FONT)
            .text_size(zpx(15.))
            .font_weight(FontWeight::MEDIUM)
            .line_height(zpx(18.))
            .when(waiting, |d| d.opacity(0.55))
            .when(!waiting, |d| d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.ai_sign_in(how, cx))))
            .focus_visible(|s| s.shadow(theme::focus_ring().to_vec()))
            .child(svg().flex_none().path("icons/folio/chatgpt.svg").size(zpx(21.)).text_color(fg))
            .child("Continue with ChatGPT")
    }

    /// Settings → Ask AI: the ChatGPT part (signed in, signing in, or the invitation)
    pub fn plan_settings(&self, cx: &mut Context<Self>) -> Div {
        let c = &self.ai.chatgpt;
        let small = |t: String| div().text_size(zpx(12.)).line_height(rems(1.45)).text_color(theme::ink_muted()).child(t);
        let link = |id: &'static str, label: &'static str| {
            div().id(id).tab_index(0).text_size(zpx(12.)).text_color(theme::accent()).cursor_pointer().hover(|d| d.underline()).focus_visible(|s| s.underline()).child(label)
        };
        let mut out = div().flex().flex_col().gap(zpx(10.));
        if let Some(w) = &c.who {
            let card = div()
                .p(zpx(12.))
                .rounded(zpx(10.))
                .border_1()
                .border_color(theme::hairline())
                .bg(theme::field_bg())
                .flex()
                .flex_col()
                .gap(zpx(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(zpx(10.))
                        .child(
                            div()
                                .flex_none()
                                .size(zpx(34.))
                                .rounded_full()
                                .bg(if theme::is_dark() { gpui_kit::white() } else { gpui_kit::black() })
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(svg().path("icons/folio/chatgpt.svg").size(zpx(19.)).text_color(if theme::is_dark() { gpui_kit::black() } else { gpui_kit::white() })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().text_size(zpx(13.)).font_weight(FontWeight::MEDIUM).text_color(theme::ink()).truncate().child(w.title()))
                                .when(!w.name.is_empty() && !w.email.is_empty(), |d| {
                                    d.child(div().text_size(zpx(12.)).text_color(theme::ink_muted()).truncate().child(w.email.clone()))
                                }),
                        )
                        .child(
                            kiln_ui::Button::new("set-signout", "Sign Out")
                                .variant(kiln_ui::ButtonVariant::Secondary)
                                .disabled(c.busy.is_some())
                                .on_click(cx.listener(|this, _, _, cx| this.ai_sign_out(cx))),
                        ),
                );
            let card = if w.plan_ok {
                card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(zpx(6.))
                        .text_size(zpx(12.))
                        .text_color(theme::ink_muted())
                        .child(svg().flex_none().path("icons/folio/check.svg").size(zpx(13.)).text_color(theme::accent()))
                        .child(div().flex_1().child("Questions use your ChatGPT plan."))
                        .child(link("set-usage", "Manage usage").on_click(cx.listener(|this, _, _, cx| this.open_usage(cx)))),
                )
            } else {
                card.child(small("Folio isn't allowed to use your ChatGPT plan: it was declined when you signed in, or this account can't share it.".into())).child(
                    div().flex().gap(zpx(8.)).child(
                        kiln_ui::Button::new("set-allow-plan", "Allow Plan Use…")
                            .variant(kiln_ui::ButtonVariant::Primary)
                            .disabled(c.signing_in.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.ai_sign_in(How::AllowPlan, cx))),
                    ),
                )
            };
            out = out.child(card);
        } else {
            let mut invite = div()
                .p(zpx(14.))
                .rounded(zpx(10.))
                .border_1()
                .border_color(theme::hairline())
                .bg(theme::field_bg())
                .flex()
                .flex_col()
                .gap(zpx(10.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(zpx(3.))
                        .child(div().text_size(zpx(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child("Use your ChatGPT plan"))
                        .child(small("Ask about what you read with the usage included in your ChatGPT plan or credits. Folio has no subscription or charges of its own.".into())),
                )
                .child(self.chatgpt_button("set-chatgpt", How::Continue, cx));
            if let Some(last) = &c.last {
                invite = invite.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(zpx(6.))
                        .text_size(zpx(12.))
                        .text_color(theme::ink_subtle())
                        .child(format!("Continues as {last}."))
                        .child(link("set-chatgpt-other", "Use a different account").on_click(cx.listener(|this, _, _, cx| this.ai_sign_in(How::Another, cx)))),
                );
            }
            out = out.child(invite);
        }
        if let Some((_, since)) = &c.signing_in {
            let secs = since.elapsed().as_secs();
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(10.))
                    .child(div().flex_1().text_size(zpx(12.)).text_color(theme::ink_muted()).child(if secs < 2 {
                        "Opening ChatGPT in your browser…".to_string()
                    } else {
                        "Finish signing in in your browser. Folio is waiting for it to come back.".to_string()
                    }))
                    .child(kiln_ui::Button::new("set-signin-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| this.ai_sign_in_cancel(cx)))),
            );
        } else if let Some(b) = c.busy {
            out = out.child(div().text_size(zpx(12.)).text_color(theme::ink_subtle()).child(b));
        } else if let Some((m, bad)) = &c.msg {
            out = out.child(div().text_size(zpx(12.)).text_color(if *bad { problem() } else { theme::ink_muted() }).child(m.clone()));
        }
        out
    }

    /// "You're using your ChatGPT plan": once, after the first sign-in that allows it
    pub fn plan_welcome(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.ai.chatgpt.welcome {
            return None;
        }
        let panel = kiln_ui::ModalPanel::new()
            .w(zpx(380.))
            .rounded(zpx(14.))
            .p(zpx(22.))
            .flex()
            .flex_col()
            .gap(zpx(10.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .size(zpx(40.))
                    .rounded_full()
                    .bg(if theme::is_dark() { gpui_kit::white() } else { gpui_kit::black() })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(svg().path("icons/folio/chatgpt.svg").size(zpx(22.)).text_color(if theme::is_dark() { gpui_kit::black() } else { gpui_kit::white() })),
            )
            .child(div().pt(zpx(4.)).text_size(zpx(16.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::ink()).child("You\u{2019}re using your ChatGPT plan"))
            .child(
                div()
                    .text_size(zpx(13.))
                    .line_height(rems(1.5))
                    .text_color(theme::ink_muted())
                    .child("Questions you ask in Folio use your ChatGPT plan. Manage usage, and Folio\u{2019}s own limit, in your ChatGPT settings."),
            )
            .child(
                div()
                    .pt(zpx(8.))
                    .flex()
                    .items_center()
                    .gap(zpx(8.))
                    .child(
                        div()
                            .id("welcome-usage")
                            .tab_index(0)
                            .text_size(zpx(12.5))
                            .text_color(theme::accent())
                            .cursor_pointer()
                            .hover(|d| d.underline())
                            .on_click(cx.listener(|this, _, _, cx| this.open_usage(cx)))
                            .child("Manage usage"),
                    )
                    .child(div().flex_1())
                    .child(kiln_ui::Button::new("welcome-ok", "Got It").variant(kiln_ui::ButtonVariant::Primary).on_click(cx.listener(|this, _, _, cx| this.ai_welcome_done(cx)))),
            );
        Some(
            kiln_ui::Scrim::new("welcome-scrim")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.ai_welcome_done(cx)))
                .child(panel)
                .into_any_element(),
        )
    }
}

/// A problem's colour
pub fn problem() -> Hsla {
    theme::hsl(12., 75., if theme::is_dark() { 65. } else { 42. })
}

fn sentence(t: &str) -> String {
    format!("{t}.")
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that brings GPUI's own `test` attribute, which would shadow the standard one
    use super::{decode_models, encode_models, ChatGpt, Provider, Who, SET_HOST_ID, SET_PLAN_WHO, SET_PROVIDER};
    use std::collections::HashMap;

    #[test]
    fn what_is_remembered_round_trips() {
        let w = Who { name: "Rea Der".into(), email: "reader@example.com".into(), plan_ok: true };
        assert_eq!(Who::decode(&w.encode()), Some(w.clone()));
        assert_eq!(Who::decode(""), None);
        let m = vec![("gpt-6.2-sol".to_string(), "GPT-6.2 Sol".to_string()), ("x".to_string(), "X".to_string())];
        assert_eq!(decode_models(&encode_models(&m)), m);
        let mut c = ChatGpt::new();
        let mut s = HashMap::new();
        s.insert(SET_PLAN_WHO.to_string(), w.encode());
        s.insert(SET_PROVIDER.to_string(), "key".to_string());
        s.insert(SET_HOST_ID.to_string(), "not a host id".to_string());
        c.load(&s);
        assert_eq!(c.who, Some(w));
        assert_eq!(c.provider, Provider::Key);
        assert!(c.host_id.is_empty(), "a damaged host id is made again");
    }
}
