//! Sign in with ChatGPT, for ChatGPT plan usage in an open-source app
//! (developers.openai.com/siwc/token-sharing-open-source and its pages: sign-in,
//! profiles-and-sessions, token-reference, errors-and-recovery; read December 2026).
//!
//! The flow, as those pages lay it out:
//! - This install has a stable, opaque host id (`urn:uuid:…`), made once and kept
//!   ([`new_host_id`]).
//! - The first sign-in for an account registers Folio dynamically (`client_id=
//!   dynamic_agent_client`, `agent_name_hint=Folio`, the host id); the callback brings the issued
//!   client id, kept with that account's registration and reused for its later sign-ins (with
//!   `id_token_hint`/`login_hint` while signed in before, without after signing out).
//! - Each attempt has a fresh state, nonce and PKCE verifier (S256), and a loopback redirect on
//!   127.0.0.1 at a free port ([`super::loopback`]); the system browser does the rest.
//! - The code is exchanged at the token endpoint (no client secret), the ID token checked
//!   ([`super::jwt`]: signature by a key in the issuer's JWKS, issuer, audience, expiry, nonce),
//!   and the granted scopes read: without `chatgpt.tokens.use.direct` the sign-in is kept but the
//!   plan isn't used.
//! - Tokens (access, rotating refresh, ID) live only in the system's secret store, one record
//!   ([`Record`]). An access token is refreshed before it expires and when a request is refused
//!   with it, one refresh at a time ([`Account::token`]: a lock in this process and a file lock
//!   across processes, the record read again under it), and the replacement kept before it is
//!   used.
//! - Signing out revokes the refresh token at the issuer's `revocation_endpoint` (from its
//!   discovery document), retrying a network failure or 5xx, then clears the tokens locally,
//!   keeping the account's registration and the host id ([`sign_out`]).
//!
//! Where calls go follows Ask AI's rule ([`super::net::auth_issuer`]): auth.openai.com only from
//! a reader's own launch or with `FOLIO_LIVE=1`; `FOLIO_AUTH_BASE` points a development run at
//! a server on this machine. Every endpoint Folio is told about (by discovery) must be on the
//! issuer's host, or on this machine in development. Nothing logged carries a token, a code, a
//! verifier or an authorization URL.

use super::jwt::{self, Identity};
use super::loopback::{self, Listener};
use super::secrets;
use serde_json::{json, Value};
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// OpenAI's issuer
pub const ISSUER: &str = "https://auth.openai.com";
pub const AUTHORIZE_PATH: &str = "/api/accounts/authorize";
pub const TOKEN_PATH: &str = "/api/accounts/oauth/token";
/// First-time registration's entry point; never saved or used to exchange a code
pub const DYNAMIC_CLIENT: &str = "dynamic_agent_client";
/// Folio's name, the same on every install (the reader can rename it before approving)
pub const AGENT_NAME: &str = "Folio";
pub const SCOPES: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
/// The scope that lets Folio use the reader's ChatGPT plan
pub const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
pub const RESOURCE: &str = "https://api.openai.com/v1";
/// Where a reader reviews usage and each app's limits
pub const USAGE_URL: &str = "https://chatgpt.com/settings/usage";
/// Refresh this long before the access token expires
const MARGIN: u64 = 5 * 60;
/// How long the browser has to come back
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Why signing in, refreshing or signing out didn't work, in words a reader can act on
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthError {
    /// Folio won't call this from here (a test or script without FOLIO_LIVE=1)
    NotAllowed(String),
    Offline,
    /// The issuer failed (5xx) or said to try later
    Busy,
    Cancelled,
    TimedOut,
    /// The reader declined in the browser
    Denied,
    /// No usable sign-in: never signed in, signed out, or the refresh token is no longer good
    SignedOut,
    /// Signed in, but without permission to use the ChatGPT plan
    PlanOff,
    /// The reader signed in to a different account than the one being renewed
    WrongAccount,
    /// The keyring holding the tokens is locked
    Locked,
    /// Something didn't check out (state, the ID token, a missing client id…), in a few words
    Invalid(String),
    Other(String),
}

impl AuthError {
    pub fn title(&self) -> &'static str {
        match self {
            AuthError::NotAllowed(_) => "Folio won't sign in from here",
            AuthError::Offline => "Can't reach ChatGPT",
            AuthError::Busy => "ChatGPT's sign-in is busy",
            AuthError::Cancelled => "Sign-in cancelled",
            AuthError::TimedOut => "Sign-in timed out",
            AuthError::Denied => "Folio wasn't allowed",
            AuthError::SignedOut => "Sign in to ChatGPT again",
            AuthError::PlanOff => "ChatGPT plan use is off",
            AuthError::WrongAccount => "That's a different ChatGPT account",
            AuthError::Locked => "The keyring is locked",
            AuthError::Invalid(_) => "Sign-in didn't check out",
            AuthError::Other(_) => "Sign-in didn't work",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            AuthError::NotAllowed(why) => why.clone(),
            AuthError::Offline => "Check the connection and try again.".into(),
            AuthError::Busy => "Try again in a moment.".into(),
            AuthError::Cancelled => "Nothing was changed.".into(),
            AuthError::TimedOut => "Folio stopped waiting for the browser.".into(),
            AuthError::Denied => "You chose not to let Folio use ChatGPT.".into(),
            AuthError::SignedOut => "The sign-in ended.".into(),
            AuthError::PlanOff => "Allow it in Settings, or use an API key.".into(),
            AuthError::WrongAccount => "Sign out first to switch accounts.".into(),
            AuthError::Locked => "Folio keeps the ChatGPT sign-in in it. Unlock it and try again.".into(),
            AuthError::Invalid(why) => format!("{} Nothing was saved; try again.", sentence(why)),
            AuthError::Other(m) => sentence(m),
        }
    }
}

fn sentence(s: &str) -> String {
    let mut c = s.trim().chars();
    let mut out: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
    if !out.is_empty() && !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

fn now_s() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ---- random values ------------------------------------------------------------------------

fn random(n: usize) -> Vec<u8> {
    use ring::rand::SecureRandom;
    let mut b = vec![0u8; n];
    // SystemRandom only fails when the OS has no randomness at all
    ring::rand::SystemRandom::new().fill(&mut b).expect("the system has no randomness");
    b
}

fn b64url(b: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

/// A fresh random value for state or nonce (256 bits)
pub fn random_token() -> String {
    b64url(&random(32))
}

/// A PKCE verifier (512 bits, 86 characters) and its S256 challenge
pub fn pkce() -> (String, String) {
    let verifier = b64url(&random(64));
    let challenge = b64url(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()).as_ref());
    (verifier, challenge)
}

/// A new host id: a version 4 UUID as a URN (kept once made: it names this install)
pub fn new_host_id() -> String {
    let mut b = random(16);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("urn:uuid:{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// Whether `id` is a host id Folio would make (a kept value is checked before it is sent)
pub fn is_host_id(id: &str) -> bool {
    let Some(u) = id.strip_prefix("urn:uuid:") else { return false };
    u.len() == 36 && u.chars().enumerate().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() })
}

// ---- what is kept ---------------------------------------------------------------------------

/// An account's registration: the client id issued for it (bound to that user and workspace)
/// and who it is. Kept after signing out, so signing in again reuses the client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registration {
    pub client_id: String,
    pub subject: String,
    pub email: String,
    pub name: String,
}

impl Registration {
    /// How the reader recognises it: "Name (email)", or either
    pub fn label(&self) -> String {
        match (self.name.is_empty(), self.email.is_empty()) {
            (false, false) => format!("{} ({})", self.name, self.email),
            (false, true) => self.name.clone(),
            (true, false) => self.email.clone(),
            (true, true) => "your ChatGPT account".into(),
        }
    }
}

/// A signed-in session: the registration it belongs to and its tokens. Not `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct Creds {
    pub reg: Registration,
    pub issuer: String,
    pub host_id: String,
    pub id_token: String,
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub token_type: String,
    /// When the access token expires, Unix seconds
    pub expires_at: u64,
    pub earliest_refresh_at: Option<u64>,
    pub scopes: Vec<String>,
    pub saved_at: u64,
}

impl Creds {
    /// May Folio use the reader's ChatGPT plan with it
    pub fn plan_ok(&self) -> bool {
        self.scopes.iter().any(|s| s == PLAN_SCOPE)
    }
}

/// Everything kept in the secret store: the registrations (newest first) and the session, if
/// signed in
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Record {
    pub registrations: Vec<Registration>,
    pub active: Option<Creds>,
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

impl Record {
    pub fn to_json(&self) -> String {
        let reg = |r: &Registration| json!({"client_id": r.client_id, "subject": r.subject, "email": r.email, "name": r.name});
        let active = self.active.as_ref().map(|c| {
            // The fields OpenAI's sample record has, and when the access token expires
            json!({
                "email": c.reg.email, "name": c.reg.name, "issuer": c.issuer, "subject": c.reg.subject,
                "client_id": c.reg.client_id, "ext_agent_host_id": c.host_id, "id_token": c.id_token,
                "access_token": c.access_token, "refresh_token": c.refresh_token, "token_type": c.token_type,
                "expires_in": c.expires_at.saturating_sub(c.saved_at), "expires_at": c.expires_at,
                "earliest_refresh_at": c.earliest_refresh_at, "scopes": c.scopes, "saved_at": c.saved_at,
            })
        });
        json!({"version": 1, "registrations": self.registrations.iter().map(reg).collect::<Vec<_>>(), "active": active}).to_string()
    }

    pub fn from_json(b: &[u8]) -> Option<Record> {
        let v: Value = serde_json::from_slice(b).ok()?;
        let reg = |r: &Value| Registration { client_id: s(&r["client_id"]), subject: s(&r["subject"]), email: s(&r["email"]), name: s(&r["name"]) };
        let registrations: Vec<Registration> = v["registrations"].as_array()?.iter().map(reg).filter(|r| !r.client_id.is_empty()).collect();
        let a = &v["active"];
        let active = a.is_object().then(|| Creds {
            reg: reg(a),
            issuer: s(&a["issuer"]),
            host_id: s(&a["ext_agent_host_id"]),
            id_token: s(&a["id_token"]),
            access_token: s(&a["access_token"]),
            refresh_token: a["refresh_token"].as_str().map(str::to_string),
            token_type: s(&a["token_type"]),
            expires_at: a["expires_at"].as_u64().unwrap_or(0),
            earliest_refresh_at: a["earliest_refresh_at"].as_u64(),
            scopes: a["scopes"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect(),
            saved_at: a["saved_at"].as_u64().unwrap_or(0),
        });
        Some(Record { registrations, active: active.filter(|c| !c.access_token.is_empty() && !c.reg.client_id.is_empty()) })
    }

    /// Keep `reg` first, replacing its earlier copy (same client id); at most 8 are kept
    pub fn remember(&mut self, reg: Registration) {
        self.registrations.retain(|r| r.client_id != reg.client_id);
        self.registrations.insert(0, reg);
        self.registrations.truncate(8);
    }
}

/// The record in `store` (an empty one when there is none, or it can't be read as one)
pub fn read_record(store: &secrets::Store) -> Result<Record, AuthError> {
    match store.store.get(secrets::SERVICE, secrets::CHATGPT) {
        Ok(Some(b)) => Ok(Record::from_json(&b).unwrap_or_else(|| {
            log::warn!("sign-in: the kept ChatGPT sign-in couldn't be read; treating it as signed out");
            Record::default()
        })),
        Ok(None) => Ok(Record::default()),
        Err(e) if secrets::is_locked(&e) => Err(AuthError::Locked),
        Err(e) => Err(AuthError::Other(format!("Folio couldn't read the ChatGPT sign-in from {} ({e})", store.name))),
    }
}

pub fn write_record(store: &secrets::Store, r: &Record) -> Result<(), AuthError> {
    store.store.set(secrets::SERVICE, secrets::CHATGPT, r.to_json().as_bytes()).map_err(|e| {
        if secrets::is_locked(&e) {
            AuthError::Locked
        } else {
            AuthError::Other(format!("Folio couldn't keep the ChatGPT sign-in in {} ({e})", store.name))
        }
    })
}

// ---- HTTP ---------------------------------------------------------------------------------

/// Calls to the issuer: no redirects followed, no proxy for a development server on this
/// machine, short timeouts
pub struct Http {
    agent: ureq::Agent,
}

impl Http {
    pub fn new(issuer: &str) -> Http {
        let proxy = if super::net::loopback(issuer).is_ok() { None } else { ureq::Proxy::try_from_env() };
        let config = ureq::Agent::config_builder()
            .proxy(proxy)
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(45)))
            .user_agent(concat!("Folio/", env!("CARGO_PKG_VERSION")))
            .build();
        Http { agent: ureq::Agent::new_with_config(config) }
    }

    fn get_json(&self, url: &str) -> Result<Value, AuthError> {
        let res = self.agent.get(url).header("Accept", "application/json").call().map_err(net_error)?;
        let status = res.status().as_u16();
        log::info!("sign-in: GET {} -> {status}", kiln_net::redact(url));
        let body = read_body(res);
        match status {
            200..=299 => serde_json::from_slice(&body).map_err(|_| AuthError::Other("ChatGPT's sign-in sent something Folio couldn't read".into())),
            500..=599 => Err(AuthError::Busy),
            _ => Err(AuthError::Other(format!("ChatGPT's sign-in answered {status}"))),
        }
    }

    /// POST a form; the status and body
    fn post_form(&self, url: &str, form: &[(&str, &str)]) -> Result<(u16, Vec<u8>), AuthError> {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in form {
            ser.append_pair(k, v);
        }
        let body = ser.finish();
        let res = self
            .agent
            .post(url)
            .header("Accept", "application/json")
            .content_type("application/x-www-form-urlencoded")
            .send(body.as_bytes())
            .map_err(net_error)?;
        let status = res.status().as_u16();
        let grant = form.iter().find(|(k, _)| *k == "grant_type").map_or("revoke", |(_, v)| v);
        log::info!("sign-in: POST {} ({grant}) -> {status}", kiln_net::redact(url));
        Ok((status, read_body(res)))
    }
}

fn read_body(res: ureq::http::Response<ureq::Body>) -> Vec<u8> {
    let mut b = Vec::new();
    let _ = res.into_body().into_reader().take(256 << 10).read_to_end(&mut b);
    b
}

fn net_error(e: ureq::Error) -> AuthError {
    let e = kiln_net::Error::from_ureq(e);
    match e.kind {
        kiln_net::ErrorKind::Offline | kiln_net::ErrorKind::Timeout | kiln_net::ErrorKind::Tls => AuthError::Offline,
        _ => AuthError::Other(super::openai::tidy(&e.to_string())),
    }
}

// ---- discovery ----------------------------------------------------------------------------

/// What the issuer's discovery document says, checked
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoints {
    pub issuer: String,
    pub authorize: String,
    pub token: String,
    pub jwks: String,
    pub revoke: Option<String>,
}

/// Whether Folio may send anything to `url` for `issuer`: on the issuer's own host (or another
/// openai.com host) over HTTPS, or, for a development issuer on this machine, on this machine
pub fn endpoint_ok(issuer: &str, url: &str) -> bool {
    if super::net::loopback(issuer).is_ok() {
        return super::net::loopback(url).is_ok();
    }
    let Ok(uri) = url.parse::<ureq::http::Uri>() else { return false };
    let host = uri.host().unwrap_or("");
    uri.scheme_str() == Some("https") && !uri.authority().is_some_and(|a| a.as_str().contains('@')) && (host == "openai.com" || host.ends_with(".openai.com"))
}

/// The issuer's discovery document, checked: it names this issuer, and every endpoint passes
/// [`endpoint_ok`]. The authorization and token endpoints are the documented ones when it
/// doesn't name them.
pub fn discover(http: &Http, issuer: &str) -> Result<Endpoints, AuthError> {
    let v = http.get_json(&format!("{issuer}/.well-known/openid-configuration"))?;
    parse_discovery(issuer, &v)
}

pub fn parse_discovery(issuer: &str, v: &Value) -> Result<Endpoints, AuthError> {
    if v["issuer"].as_str() != Some(issuer) {
        return Err(AuthError::Invalid("The sign-in server named a different issuer".into()));
    }
    let pick = |k: &str, default: Option<String>| -> Result<Option<String>, AuthError> {
        match v[k].as_str().map(str::to_string).or(default) {
            Some(u) if endpoint_ok(issuer, &u) => Ok(Some(u)),
            Some(_) => Err(AuthError::Invalid(format!("The sign-in server's {k} isn't on its own host"))),
            None => Ok(None),
        }
    };
    let jwks = pick("jwks_uri", None)?.ok_or_else(|| AuthError::Invalid("The sign-in server publishes no keys".into()))?;
    Ok(Endpoints {
        issuer: issuer.to_string(),
        authorize: pick("authorization_endpoint", Some(format!("{issuer}{AUTHORIZE_PATH}")))?.unwrap_or_default(),
        token: pick("token_endpoint", Some(format!("{issuer}{TOKEN_PATH}")))?.unwrap_or_default(),
        jwks,
        revoke: pick("revocation_endpoint", None)?,
    })
}

// ---- tokens -------------------------------------------------------------------------------

/// A token endpoint's answer
#[derive(Clone, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
    pub token_type: String,
    pub expires_in: u64,
    pub scope: Option<Vec<String>>,
    pub earliest_refresh_at: Option<u64>,
}

pub fn parse_tokens(body: &[u8]) -> Option<Tokens> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let access_token = v["access_token"].as_str().filter(|t| !t.is_empty())?.to_string();
    let num = |x: &Value| x.as_u64().or_else(|| x.as_str().and_then(|s| s.parse().ok()));
    Some(Tokens {
        access_token,
        refresh_token: v["refresh_token"].as_str().filter(|t| !t.is_empty()).map(str::to_string),
        id_token: v["id_token"].as_str().filter(|t| !t.is_empty()).map(str::to_string),
        token_type: v["token_type"].as_str().unwrap_or("Bearer").to_string(),
        expires_in: num(&v["expires_in"]).unwrap_or(3600),
        scope: v["scope"].as_str().map(|s| s.split_whitespace().map(str::to_string).collect()),
        earliest_refresh_at: num(&v["earliest_refresh_at"]),
    })
}

/// An OAuth error's code, in either shape (`{"error": "code"}` or `{"error": {"code": …}}`)
pub fn error_code(body: &[u8]) -> String {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    v["error"].as_str().or_else(|| v["error"]["code"].as_str()).or_else(|| v["code"].as_str()).unwrap_or("").to_string()
}

/// Codes that mean the refresh token can't be used again
fn unusable(code: &str) -> bool {
    matches!(code, "invalid_grant" | "invalid_refresh_token" | "token_expired" | "refresh_token_expired" | "refresh_token_invalidated" | "refresh_token_reused")
}

/// What a refresh's failure means
#[derive(Debug, PartialEq, Eq)]
enum RefreshFailed {
    /// The refresh token is no good: sign in again
    Unusable,
    /// The client id is no good (its registration is gone): register anew
    BadClient,
    Other(AuthError),
}

fn refresh(http: &Http, issuer: &str, client_id: &str, refresh_token: &str) -> Result<Tokens, RefreshFailed> {
    let (status, body) = http
        .post_form(
            &format!("{issuer}{TOKEN_PATH}"),
            &[("grant_type", "refresh_token"), ("client_id", client_id), ("refresh_token", refresh_token), ("resource", RESOURCE)],
        )
        .map_err(RefreshFailed::Other)?;
    if (200..300).contains(&status) {
        return parse_tokens(&body).ok_or(RefreshFailed::Other(AuthError::Other("ChatGPT's sign-in sent tokens Folio couldn't read".into())));
    }
    let code = error_code(&body);
    log::info!("sign-in: the refresh was refused ({status}, {code:?})");
    if unusable(&code) {
        Err(RefreshFailed::Unusable)
    } else if code == "invalid_client" {
        Err(RefreshFailed::BadClient)
    } else if status >= 500 {
        Err(RefreshFailed::Other(AuthError::Busy))
    } else if status == 400 || status == 401 {
        // A refusal Folio can't read isn't proof the session is over: the tokens stay, and the
        // next request tries again
        Err(RefreshFailed::Other(AuthError::Other(format!(
            "ChatGPT's sign-in wouldn't renew the session ({}). Try again later, or sign out and in again.",
            if code.is_empty() { status.to_string() } else { code }
        ))))
    } else {
        Err(RefreshFailed::Other(AuthError::Other(format!("ChatGPT's sign-in answered {status}"))))
    }
}

// ---- signing in ---------------------------------------------------------------------------

/// A sign-in under way: the URL to open in the browser, and what the callback is checked against
pub struct Pending {
    /// Open this in the system browser. It may carry an ID token as a hint: never log it.
    pub url: String,
    listener: Listener,
    state: String,
    nonce: String,
    verifier: String,
    /// The registration being signed in again
    saved: Option<Registration>,
    endpoints: Endpoints,
    host_id: String,
}

/// How to sign in
#[derive(Clone, Default)]
pub struct Options {
    /// Sign in again to this registration (its client id); None registers a new one
    pub saved: Option<Registration>,
    /// The ID token kept from this registration's last sign-in (only while signed in)
    pub id_token_hint: Option<String>,
    /// Ask for consent again (to allow plan use after it was declined): `prompt=consent`
    pub consent: bool,
}

/// Start signing in: check the issuer (discovery), listen for the callback, and build the URL.
/// Blocks briefly (one request): off the UI thread.
pub fn begin(http: &Http, issuer: &str, host_id: &str, opts: Options) -> Result<Pending, AuthError> {
    if !is_host_id(host_id) {
        return Err(AuthError::Invalid("This install's host id is damaged".into()));
    }
    let endpoints = discover(http, issuer)?;
    let listener = Listener::bind().map_err(|e| AuthError::Other(format!("Folio couldn't listen for the sign-in on this computer ({})", e.kind())))?;
    let (state, nonce) = (random_token(), random_token());
    let (verifier, challenge) = pkce();
    let client_id = opts.saved.as_ref().map_or(DYNAMIC_CLIENT.to_string(), |r| r.client_id.clone());
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("response_type", "code");
    q.append_pair("client_id", &client_id);
    if opts.saved.is_none() {
        q.append_pair("agent_name_hint", AGENT_NAME);
    }
    q.append_pair("ext_agent_host_id", host_id);
    q.append_pair("redirect_uri", &listener.redirect_uri);
    q.append_pair("scope", SCOPES);
    q.append_pair("resource", RESOURCE);
    q.append_pair("state", &state);
    q.append_pair("nonce", &nonce);
    q.append_pair("code_challenge", &challenge);
    q.append_pair("code_challenge_method", "S256");
    if let Some(r) = &opts.saved {
        if let Some(h) = opts.id_token_hint.as_deref().filter(|h| !h.is_empty()) {
            q.append_pair("id_token_hint", h);
        }
        if !r.email.is_empty() {
            q.append_pair("login_hint", &r.email);
        }
    }
    if opts.consent {
        q.append_pair("prompt", "consent");
    }
    let url = format!("{}?{}", endpoints.authorize, q.finish());
    log::info!("sign-in: listening at {}; {} registration", listener.redirect_uri, if opts.saved.is_some() { "a saved" } else { "a new" });
    Ok(Pending { url, listener, state, nonce, verifier, saved: opts.saved, endpoints, host_id: host_id.to_string() })
}

impl Pending {
    /// Wait for the browser, then exchange the code, check what comes back, and `keep` the new
    /// session (it is written to the secret store there) before the browser is told it worked.
    /// Blocks until the reader finishes, `cancel` is set, or `timeout` passes.
    pub fn finish(self, http: &Http, cancel: &AtomicBool, timeout: Duration, keep: impl FnOnce(&Creds) -> Result<(), AuthError>) -> Result<Creds, AuthError> {
        let cb = self.listener.wait(&self.state, cancel, timeout).map_err(|w| match w {
            loopback::Wait::Cancelled => AuthError::Cancelled,
            loopback::Wait::TimedOut => AuthError::TimedOut,
            loopback::Wait::Failed(why) => AuthError::Other(why),
        })?;
        let fail = |cb: loopback::Callback, e: AuthError| -> Result<Creds, AuthError> {
            cb.finish(Err(&e.detail()));
            Err(e)
        };
        if let Some(err) = cb.params.get("error").cloned() {
            log::info!("sign-in: the browser came back with {err:?}");
            let e = if err == "access_denied" {
                AuthError::Denied
            } else {
                AuthError::Other(super::openai::tidy(cb.params.get("error_description").map_or(err.as_str(), String::as_str)))
            };
            return fail(cb, e);
        }
        let Some(code) = cb.params.get("code").filter(|c| !c.is_empty()).cloned() else {
            return fail(cb, AuthError::Invalid("The browser came back without a code".into()));
        };
        let given = cb.params.get("client_id").filter(|c| !c.is_empty()).cloned();
        let client_id = match (&self.saved, given) {
            // A new registration must come back with its issued client id
            (None, Some(id)) if id != DYNAMIC_CLIENT => id,
            (None, _) => return fail(cb, AuthError::Invalid("ChatGPT didn't finish registering Folio".into())),
            // Signing in again keeps the client id; one that differs is refused
            (Some(r), Some(id)) if id != r.client_id => return fail(cb, AuthError::Invalid("ChatGPT answered for a different registration".into())),
            (Some(r), _) => r.client_id.clone(),
        };
        let issuer = &self.endpoints.issuer;
        let exchanged = http.post_form(
            &self.endpoints.token,
            &[
                ("grant_type", "authorization_code"),
                ("client_id", &client_id),
                ("code", &code),
                ("code_verifier", &self.verifier),
                ("redirect_uri", &self.listener.redirect_uri),
                ("resource", RESOURCE),
            ],
        );
        let tokens = match exchanged {
            Ok((200..=299, body)) => match parse_tokens(&body) {
                Some(t) => t,
                None => return fail(cb, AuthError::Other("ChatGPT's sign-in sent tokens Folio couldn't read".into())),
            },
            Ok((status, body)) => {
                let code = error_code(&body);
                log::info!("sign-in: the code exchange was refused ({status}, {code:?})");
                let e = match code.as_str() {
                    "invalid_grant" => AuthError::Invalid("The sign-in code had expired or was already used".into()),
                    _ if status >= 500 => AuthError::Busy,
                    _ => AuthError::Other(format!("ChatGPT's sign-in refused the code ({})", if code.is_empty() { status.to_string() } else { code })),
                };
                return fail(cb, e);
            }
            Err(e) => return fail(cb, e),
        };
        let Some(id_token) = tokens.id_token.clone() else {
            return fail(cb, AuthError::Invalid("ChatGPT's sign-in sent no ID token".into()));
        };
        let who = match http.get_json(&self.endpoints.jwks).and_then(|jwks| {
            jwt::verify(&id_token, &jwks, issuer, &client_id, &self.nonce, now_s()).map_err(|why| AuthError::Invalid(format!("The ID token didn't check out: {why}")))
        }) {
            Ok(w) => w,
            Err(e) => return fail(cb, e),
        };
        if let Some(r) = &self.saved {
            if r.subject != who.subject {
                return fail(cb, AuthError::WrongAccount);
            }
        }
        let Identity { subject, email, name } = who;
        let now = now_s();
        let creds = Creds {
            reg: Registration { client_id, subject, email, name },
            issuer: issuer.clone(),
            host_id: self.host_id.clone(),
            id_token,
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            token_type: tokens.token_type,
            expires_at: now + tokens.expires_in,
            earliest_refresh_at: tokens.earliest_refresh_at,
            // The token response's granted scopes decide plan use; the callback's are a fallback
            scopes: tokens.scope.unwrap_or_else(|| cb.params.get("scope").map(|s| s.split_whitespace().map(str::to_string).collect()).unwrap_or_default()),
            saved_at: now,
        };
        if let Err(e) = keep(&creds) {
            return fail(cb, e);
        }
        let label = creds.reg.label();
        log::info!("sign-in: signed in (plan use {})", if creds.plan_ok() { "allowed" } else { "not allowed" });
        cb.finish(Ok(&label));
        Ok(creds)
    }
}

/// Keep a new session in `store`: it becomes the active one, and its registration is
/// remembered first
pub fn keep_signed_in(store: &secrets::Store, creds: &Creds) -> Result<(), AuthError> {
    let mut r = read_record(store)?;
    r.remember(creds.reg.clone());
    r.active = Some(creds.clone());
    write_record(store, &r)
}

// ---- a signed-in account --------------------------------------------------------------------

/// The signed-in account as requests use it: hands out an access token, refreshing it when
/// due, one refresh at a time
pub struct Account {
    store: Arc<secrets::Store>,
    issuer: Result<String, String>,
    /// Held while refreshing, across processes
    lock_file: Option<PathBuf>,
    current: Mutex<Option<Creds>>,
}

impl Account {
    pub fn new(store: Arc<secrets::Store>, issuer: Result<String, String>) -> Account {
        let lock_file = store.dir.as_ref().map(|d| d.join("chatgpt-refresh.lock"));
        Account { store, issuer, lock_file, current: Mutex::new(None) }
    }

    /// The session as kept (read from the store the first time)
    pub fn creds(&self) -> Result<Option<Creds>, AuthError> {
        let mut cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        if cur.is_none() {
            *cur = read_record(&self.store)?.active;
        }
        Ok(cur.clone())
    }

    /// An access token for a request. `refused`: the token a request was just refused with
    /// (401); it is refreshed unless another request already has. Blocks for a refresh: call it
    /// off the UI thread.
    pub fn token(&self, refused: Option<&str>) -> Result<String, AuthError> {
        let mut cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let now = now_s();
        let fresh = |c: &Creds| c.expires_at > now + MARGIN || (c.expires_at > now + 30 && c.earliest_refresh_at.is_some_and(|e| now < e));
        if let Some(c) = cur.as_ref() {
            if !c.plan_ok() {
                return Err(AuthError::PlanOff);
            }
            if fresh(c) && refused != Some(c.access_token.as_str()) {
                return Ok(c.access_token.clone());
            }
        }
        // A refresh may be due: take the cross-process lock, and read the record again under
        // it (another process may have rotated the tokens already)
        let _held = self.lock(&backoff_lock)?;
        let mut record = read_record(&self.store)?;
        let Some(mut c) = record.active.clone() else {
            *cur = None;
            return Err(AuthError::SignedOut);
        };
        if !c.plan_ok() {
            *cur = Some(c);
            return Err(AuthError::PlanOff);
        }
        if fresh(&c) && refused != Some(c.access_token.as_str()) {
            let t = c.access_token.clone();
            *cur = Some(c);
            return Ok(t);
        }
        let Some(rt) = c.refresh_token.clone() else {
            *cur = None;
            return Err(AuthError::SignedOut);
        };
        let issuer = self.issuer.clone().map_err(AuthError::NotAllowed)?;
        let http = Http::new(&issuer);
        match refresh(&http, &issuer, &c.reg.client_id, &rt) {
            Ok(t) => {
                // Replace the access token, its expiry, the scopes and the rotating refresh
                // token together, and keep them before using them
                let now = now_s();
                c.access_token = t.access_token;
                c.refresh_token = t.refresh_token.or(c.refresh_token);
                c.expires_at = now + t.expires_in;
                c.earliest_refresh_at = t.earliest_refresh_at;
                if let Some(s) = t.scope {
                    c.scopes = s;
                }
                // A refresh's ID token isn't checked (no nonce to check it against), so the one
                // checked at sign-in stays: it is only ever a hint to the next sign-in
                c.saved_at = now;
                record.active = Some(c.clone());
                if let Err(e) = write_record(&self.store, &record) {
                    // The old refresh token is spent: carry on with the new one in memory
                    log::warn!("sign-in: the refreshed tokens couldn't be kept: {}", e.detail());
                }
                log::info!("sign-in: refreshed the access token");
                let token = c.access_token.clone();
                *cur = Some(c);
                if !cur.as_ref().is_some_and(Creds::plan_ok) {
                    return Err(AuthError::PlanOff);
                }
                Ok(token)
            }
            Err(RefreshFailed::Unusable) => {
                record.active = None;
                let _ = write_record(&self.store, &record);
                *cur = None;
                Err(AuthError::SignedOut)
            }
            Err(RefreshFailed::BadClient) => {
                // The registration is gone: forget it, so the next sign-in registers anew
                record.active = None;
                record.registrations.retain(|r| r.client_id != c.reg.client_id);
                let _ = write_record(&self.store, &record);
                *cur = None;
                Err(AuthError::SignedOut)
            }
            // Offline, busy: the tokens stay
            Err(RefreshFailed::Other(e)) => Err(e),
        }
    }

    /// End the session: revoke it with ChatGPT and forget its tokens here ([`sign_out`]), under
    /// the refresh lock so no refresh races it. Blocks: off the UI thread.
    pub fn end(&self, pause: &dyn Fn(u32)) -> Result<SignedOut, AuthError> {
        let mut cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let _held = self.lock(&backoff_lock)?;
        let out = sign_out(&self.store, self.issuer.clone(), pause);
        if out.is_ok() {
            *cur = None;
        }
        log::info!("sign-in: ended the session after a refusal ({out:?})");
        out
    }

    /// The cross-process refresh lock (none for a store kept in memory). Two processes that
    /// refreshed at once would spend the same rotating refresh token, and the loser would be
    /// signed out, so a lock that can't be taken is retried and then an error, never skipped.
    fn lock(&self, pause: &dyn Fn(u32)) -> Result<Option<std::fs::File>, AuthError> {
        let Some(path) = self.lock_file.as_ref() else { return Ok(None) };
        let take = || -> std::io::Result<std::fs::File> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
            f.lock()?;
            Ok(f)
        };
        let mut last = None;
        for attempt in 0..5 {
            if attempt > 0 {
                pause(attempt);
            }
            match take() {
                Ok(f) => return Ok(Some(f)),
                Err(e) => last = Some(e),
            }
        }
        let why = last.map(|e| e.to_string()).unwrap_or_default();
        log::warn!("sign-in: the refresh lock {} couldn't be taken: {why}", path.display());
        Err(AuthError::Other(format!("Folio couldn't take its sign-in lock ({why}), so it didn't renew the session.")))
    }
}

/// How signing out went
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignedOut {
    /// Revoked with ChatGPT, and cleared here
    Revoked,
    /// Cleared here, but ChatGPT didn't confirm the revocation (why); the reader can disconnect
    /// Folio in ChatGPT's settings
    Unconfirmed(String),
    /// There was no session
    Already,
}

/// Sign out: revoke the refresh token (retrying a network failure or 5xx a few times), then
/// clear the tokens, keeping the registration (and the host id, which isn't here). Blocks:
/// off the UI thread. `pause` waits between tries (tests pass a short one).
pub fn sign_out(store: &secrets::Store, issuer: Result<String, String>, pause: &dyn Fn(u32)) -> Result<SignedOut, AuthError> {
    let mut record = read_record(store)?;
    let Some(c) = record.active.take() else { return Ok(SignedOut::Already) };
    let outcome = match (issuer, c.refresh_token.as_deref()) {
        (Err(why), _) => SignedOut::Unconfirmed(why),
        (Ok(_), None) => SignedOut::Unconfirmed("there was no refresh token to revoke".into()),
        (Ok(issuer), Some(rt)) => revoke(&issuer, &c.reg.client_id, rt, pause),
    };
    write_record(store, &record)?;
    Ok(outcome)
}

fn revoke(issuer: &str, client_id: &str, refresh_token: &str, pause: &dyn Fn(u32)) -> SignedOut {
    let http = Http::new(issuer);
    let endpoint = match discover(&http, issuer) {
        Ok(Endpoints { revoke: Some(r), .. }) => r,
        Ok(_) => return SignedOut::Unconfirmed("ChatGPT's sign-in offers no revocation".into()),
        Err(e) => return SignedOut::Unconfirmed(e.title().to_lowercase()),
    };
    let mut last = String::new();
    for attempt in 0..4 {
        if attempt > 0 {
            pause(attempt);
        }
        match http.post_form(&endpoint, &[("token", refresh_token), ("token_type_hint", "refresh_token"), ("client_id", client_id)]) {
            // An empty 200 is success, also for a token that was already invalid
            Ok((200..=299, _)) => return SignedOut::Revoked,
            Ok((status @ 500..=599, _)) => last = format!("ChatGPT answered {status}"),
            Ok((status, body)) => {
                let code = error_code(&body);
                return SignedOut::Unconfirmed(format!("ChatGPT refused it ({})", if code.is_empty() { status.to_string() } else { code }));
            }
            Err(AuthError::Offline) => last = "ChatGPT couldn't be reached".into(),
            Err(e) => return SignedOut::Unconfirmed(e.title().to_lowercase()),
        }
    }
    SignedOut::Unconfirmed(last)
}

/// The pause between tries for the refresh lock: 80 ms, doubling to 640
fn backoff_lock(attempt: u32) {
    std::thread::sleep(Duration::from_millis(80 << (attempt.saturating_sub(1)).min(3)));
}

/// The pause between revocation tries: half a second, then 1 and 2
pub fn backoff(attempt: u32) {
    std::thread::sleep(Duration::from_millis(500 << (attempt.saturating_sub(1)).min(3)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_ids_pkce_and_random_values_are_well_formed() {
        let h = new_host_id();
        assert!(is_host_id(&h), "{h}");
        assert_eq!(&h[23..24], "4", "version 4: {h}");
        assert!(matches!(&h[28..29], "8" | "9" | "a" | "b"), "variant: {h}");
        assert_ne!(new_host_id(), h);
        assert!(!is_host_id("urn:uuid:not-a-uuid") && !is_host_id("reader@example.com"));
        let (v, c) = pkce();
        assert_eq!(v.len(), 86);
        assert_eq!(c.len(), 43);
        assert!(v.chars().chain(c.chars()).all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'));
        // RFC 7636's own example
        let rfc = b64url(ring::digest::digest(&ring::digest::SHA256, b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk").as_ref());
        assert_eq!(rfc, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_ne!(random_token(), random_token());
    }

    fn creds(client: &str) -> Creds {
        Creds {
            reg: Registration { client_id: client.into(), subject: "sub-1".into(), email: "r@example.com".into(), name: "R".into() },
            issuer: "http://127.0.0.1:1".into(),
            host_id: new_host_id(),
            id_token: "id".into(),
            access_token: "at".into(),
            refresh_token: Some("rt".into()),
            token_type: "Bearer".into(),
            expires_at: 2000,
            earliest_refresh_at: Some(1500),
            scopes: SCOPES.split(' ').map(str::to_string).collect(),
            saved_at: 1000,
        }
    }

    #[test]
    fn the_record_round_trips_and_keeps_registrations_after_sign_out() {
        let mut r = Record::default();
        r.remember(creds("oaiapp_1").reg);
        r.remember(creds("oaiapp_2").reg);
        r.remember(creds("oaiapp_1").reg);
        assert_eq!(r.registrations.iter().map(|x| x.client_id.as_str()).collect::<Vec<_>>(), ["oaiapp_1", "oaiapp_2"]);
        r.active = Some(creds("oaiapp_1"));
        let back = Record::from_json(r.to_json().as_bytes()).unwrap();
        assert!(back == r);
        assert!(back.active.as_ref().unwrap().plan_ok());
        let v: Value = serde_json::from_str(&r.to_json()).unwrap();
        assert_eq!(v["active"]["expires_in"], 1000);
        assert_eq!(v["active"]["scopes"].as_array().unwrap().len(), 6);
        r.active = None;
        let back = Record::from_json(r.to_json().as_bytes()).unwrap();
        assert!(back.active.is_none() && back.registrations.len() == 2);
        assert!(Record::from_json(b"not json").is_none());
    }

    #[test]
    fn tokens_and_errors_are_read_in_their_shapes() {
        let t = parse_tokens(br#"{"access_token":"a","refresh_token":"r","id_token":"i","token_type":"Bearer","expires_in":3600,"scope":"openid email","earliest_refresh_at":"1790000000"}"#).unwrap();
        assert_eq!(t.scope, Some(vec!["openid".to_string(), "email".to_string()]));
        assert_eq!(t.earliest_refresh_at, Some(1_790_000_000));
        assert!(parse_tokens(br#"{"access_token":""}"#).is_none());
        assert_eq!(error_code(br#"{"error":"invalid_grant","error_description":"x"}"#), "invalid_grant");
        assert_eq!(error_code(br#"{"error":{"code":"refresh_token_reused","message":"x"}}"#), "refresh_token_reused");
        assert!(unusable("refresh_token_reused") && unusable("invalid_grant") && !unusable("invalid_client"));
    }

    #[test]
    fn endpoints_must_be_the_issuers_own() {
        assert!(endpoint_ok(ISSUER, "https://auth.openai.com/oauth/revoke"));
        assert!(endpoint_ok(ISSUER, "https://auth.openai.com/.well-known/jwks.json"));
        assert!(!endpoint_ok(ISSUER, "http://auth.openai.com/oauth/revoke"));
        assert!(!endpoint_ok(ISSUER, "https://auth.openai.com.evil.com/x"));
        assert!(!endpoint_ok(ISSUER, "https://user@auth.openai.com/x"));
        assert!(!endpoint_ok(ISSUER, "https://evil.com/auth.openai.com"));
        let dev = "http://127.0.0.1:4000";
        assert!(endpoint_ok(dev, "http://127.0.0.1:4000/oauth/revoke"));
        assert!(!endpoint_ok(dev, "https://auth.openai.com/oauth/revoke"));
        let ok = json!({"issuer": dev, "jwks_uri": format!("{dev}/jwks"), "revocation_endpoint": format!("{dev}/revoke")});
        let e = parse_discovery(dev, &ok).unwrap();
        assert_eq!(e.token, format!("{dev}{TOKEN_PATH}"));
        assert_eq!(e.authorize, format!("{dev}{AUTHORIZE_PATH}"));
        assert_eq!(e.revoke.as_deref(), Some(&*format!("{dev}/revoke")));
        let other = json!({"issuer": "http://127.0.0.1:9", "jwks_uri": format!("{dev}/jwks")});
        assert!(parse_discovery(dev, &other).is_err());
        let away = json!({"issuer": dev, "jwks_uri": "http://10.0.0.1/jwks"});
        assert!(parse_discovery(dev, &away).is_err());
    }
}

#[cfg(test)]
#[path = "auth_flow_tests.rs"]
mod flow_tests;
