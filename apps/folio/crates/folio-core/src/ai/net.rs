//! The two calls Folio makes to OpenAI: upload a PDF (`POST /files`, multipart, streamed from
//! the file) and ask (`POST /responses`, streamed back as server-sent events). Blocking, for a
//! background thread. Logs carry the path and the status, never a header, a body or a key
//! (`kiln_net::redact` keeps query strings out too).
//!
//! Each call has its own connection and a watchdog beside it that closes that connection at
//! once (ureq's `Agent::shutdown`, which wakes a blocked read) when the reader presses Stop,
//! when no words have come for a while (keep-alive comments don't count), or when the answer
//! has run too long: a silent "thinking" model is never left generating, and billed, after the
//! reader has given up (VERIFY-M4 M-2, M-3).
//!
//! Where calls may go is decided here too ([`base`]): OpenAI only from a reader's ordinary
//! launch or with `FOLIO_LIVE=1`; a test, a script or a dev run reaches only this machine.
//!
//! `kiln_net::Client` has GET and streaming GET only; these POSTs live here until Kiln grows
//! them (SPEC §4).

use super::openai::{self, AskError, Event};
use super::sse;
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// OpenAI's API
pub const OPENAI: &str = "https://api.openai.com/v1";

/// Where Folio's calls go, from the environment: OpenAI, a development server on this machine
/// (`FOLIO_OPENAI_BASE`), or nowhere (why, in words). See [`decide`].
pub fn base() -> Result<String, String> {
    let vars = folio_vars();
    let get = |k: &str| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    decide(get("FOLIO_OPENAI_BASE").as_deref(), get("FOLIO_LIVE").as_deref() == Some("1"), testing(&vars))
}

/// Where Sign in with ChatGPT goes (its issuer), by the same rule as [`base`]: auth.openai.com
/// from a reader's own launch or with `FOLIO_LIVE=1`, a development server on this machine
/// (`FOLIO_AUTH_BASE`), or nowhere (why, in words)
pub fn auth_issuer() -> Result<String, String> {
    let vars = folio_vars();
    let get = |k: &str| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    decide_for("FOLIO_AUTH_BASE", super::auth::ISSUER, get("FOLIO_AUTH_BASE").as_deref(), get("FOLIO_LIVE").as_deref() == Some("1"), testing(&vars))
}

/// The FOLIO_ variables, read without assuming the environment is UTF-8 (`std::env::vars`
/// panics on a variable that isn't, VERIFY-M4b N-1): a name or value that isn't is kept lossily
/// (it still counts as set)
fn folio_vars() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter(|(k, _)| k.as_encoded_bytes().starts_with(b"FOLIO_"))
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned()))
        .collect()
}

/// A test, script or development run that hasn't asked for the real thing (FOLIO_LIVE=1): it
/// reaches neither OpenAI nor the reader's keyring
pub fn dev_run() -> bool {
    let vars = folio_vars();
    testing(&vars) && !vars.iter().any(|(k, v)| k == "FOLIO_LIVE" && v == "1")
}

/// A test, script or development run: a unit test, or any FOLIO_ setting (FOLIO_OPEN's dev
/// steps, FOLIO_STORE, FOLIO_SECRETS, FOLIO_INSTANCE_DIR…; a reader's launch sets none)
fn testing(vars: &[(String, String)]) -> bool {
    cfg!(test) || vars.iter().any(|(k, _)| k != "FOLIO_LIVE")
}

/// The policy behind [`base`]: a development address must be plain HTTP to this machine
/// (127.0.0.1, ::1 or localhost, exactly, with no user part, so no setting can send the key
/// elsewhere), and a rejected one sends nothing rather than falling back to OpenAI; OpenAI
/// itself only outside tests, or when `live` (FOLIO_LIVE=1) says so
pub fn decide(dev_base: Option<&str>, live: bool, testing: bool) -> Result<String, String> {
    decide_for("FOLIO_OPENAI_BASE", OPENAI, dev_base, live, testing)
}

/// [`decide`] for the setting `var` and the real address `real`
pub fn decide_for(var: &str, real: &str, dev_base: Option<&str>, live: bool, testing: bool) -> Result<String, String> {
    if let Some(b) = dev_base {
        return loopback(b).map(|()| b.trim_end_matches('/').to_string()).map_err(|why| format!("{var} isn't allowed ({why}), so nothing was sent."));
    }
    if testing && !live {
        return Err(format!("This is a test or development run (FOLIO_ settings are set). Set FOLIO_LIVE=1 to reach OpenAI, or {var} for a local server."));
    }
    Ok(real.to_string())
}

/// Ok for `http://` to this machine and nothing else
pub fn loopback(url: &str) -> Result<(), &'static str> {
    let uri: ureq::http::Uri = url.parse().map_err(|_| "not a URL")?;
    if uri.scheme_str() != Some("http") {
        return Err("only http:// to this machine");
    }
    let auth = uri.authority().ok_or("no host")?;
    if auth.as_str().contains('@') {
        return Err("a user part isn't allowed");
    }
    match auth.host() {
        "127.0.0.1" | "localhost" | "[::1]" | "::1" => Ok(()),
        _ => Err("only 127.0.0.1, ::1 or localhost"),
    }
}

/// How long an answer may take: before its first words, between words, and in all
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub first: Duration,
    pub idle: Duration,
    pub total: Duration,
}

impl Default for Limits {
    /// A reasoning model can think a few minutes before its first words; once it writes, a
    /// minute's silence means it has stopped; no answer needs a quarter of an hour
    fn default() -> Limits {
        Limits { first: Duration::from_secs(180), idle: Duration::from_secs(60), total: Duration::from_secs(15 * 60) }
    }
}

impl Limits {
    /// The defaults, or `FOLIO_ASK_LIMITS=first,idle,total` (seconds; tests)
    pub fn from_env() -> Limits {
        let d = Limits::default();
        let Some(v) = std::env::var_os("FOLIO_ASK_LIMITS") else { return d };
        let v = v.to_string_lossy();
        let n: Vec<u64> = v.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        match n[..] {
            [f, i, t] => Limits { first: Duration::from_secs(f), idle: Duration::from_secs(i), total: Duration::from_secs(t) },
            _ => d,
        }
    }

    /// For an upload: only the overall limit (a large PDF on a slow line takes a while)
    fn upload() -> Limits {
        Limits { first: Duration::MAX, idle: Duration::MAX, total: Duration::from_secs(20 * 60) }
    }
}

/// An API root and the key to call it with. Not `Debug`: the key never reaches a log.
pub struct Api {
    config: ureq::config::Config,
    /// Where calls go, or why they may not
    base: Result<String, String>,
    key: String,
    limits: Limits,
}

/// How a streamed answer ended without an error
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    Done,
    /// The reader stopped it, or the caller did (`on` said so)
    Cancelled,
}

/// Why a call failed
#[derive(Debug, PartialEq)]
pub enum Failure {
    Ask(AskError),
    /// The request named an uploaded file the API doesn't have (expired, deleted, another
    /// account's): upload again
    MissingFile,
}

impl From<AskError> for Failure {
    fn from(e: AskError) -> Failure {
        Failure::Ask(e)
    }
}

/// Error bodies are short; anything longer is cut here
const MAX_ERROR_BODY: u64 = 64 << 10;

/// Why the watchdog closed the connection
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    Cancel,
    /// No words for this long
    Idle { secs: u64, started: bool },
    Total { secs: u64 },
}

/// What the watchdog watches: when the call began, when its last words came
struct Watch {
    start: Instant,
    /// Milliseconds from `start` to the last words; u64::MAX before the first
    last: AtomicU64,
    done: AtomicBool,
    why: Mutex<Option<Why>>,
}

impl Watch {
    /// Words came
    fn words(&self) {
        self.last.store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    fn check(&self, cancel: &AtomicBool, limits: &Limits) -> Option<Why> {
        if cancel.load(Ordering::Relaxed) {
            return Some(Why::Cancel);
        }
        let now = self.start.elapsed();
        if now > limits.total {
            return Some(Why::Total { secs: limits.total.as_secs() });
        }
        let last = self.last.load(Ordering::Relaxed);
        let (since, limit, started) = if last == u64::MAX { (now, limits.first, false) } else { (now.saturating_sub(Duration::from_millis(last)), limits.idle, true) };
        (since > limit).then_some(Why::Idle { secs: limit.as_secs(), started })
    }
}

/// Run `f` on `agent` with a watchdog beside it that shuts the agent's connection down (a
/// blocked read returns at once) on `cancel` or a limit. Returns `f`'s result and why the
/// watchdog stepped in, if it did.
fn guarded<T>(agent: &ureq::Agent, cancel: &AtomicBool, limits: Limits, f: impl FnOnce(&Watch) -> T) -> (T, Option<Why>) {
    let w = Watch { start: Instant::now(), last: AtomicU64::new(u64::MAX), done: AtomicBool::new(false), why: Mutex::new(None) };
    std::thread::scope(|scope| {
        let dog = scope.spawn(|| {
            while !w.done.load(Ordering::Relaxed) {
                if let Some(why) = w.check(cancel, &limits) {
                    *w.why.lock().unwrap_or_else(|e| e.into_inner()) = Some(why);
                    log::info!("ask: closing the connection ({why:?})");
                    agent.clone().shutdown();
                    return;
                }
                std::thread::park_timeout(Duration::from_millis(50));
            }
        });
        let out = f(&w);
        w.done.store(true, Ordering::Relaxed);
        dog.thread().unpark();
        let why = *w.why.lock().unwrap_or_else(|e| e.into_inner());
        (out, why)
    })
}

impl Api {
    /// For `base` from [`base`] (an Err sends nothing and says why)
    pub fn new(base: Result<String, String>, key: String) -> Api {
        // A development server on this machine is reached directly, never through a proxy from
        // HTTP(S)_PROXY/ALL_PROXY: plain HTTP would carry the key through it (VERIFY-M4b N-2)
        let proxy = match &base {
            Ok(b) if loopback(b).is_ok() => None,
            _ => ureq::Proxy::try_from_env(),
        };
        let config = ureq::Agent::config_builder()
            .proxy(proxy)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            // The watchdog ends silences; this only bounds a connection nothing watches
            .timeout_per_read(Some(Duration::from_secs(30 * 60)))
            .user_agent(concat!("Folio/", env!("CARGO_PKG_VERSION")))
            .build();
        Api { config, base: base.map(|b| b.trim_end_matches('/').to_string()), key, limits: Limits::from_env() }
    }

    /// Whether calls go through a proxy
    pub fn proxied(&self) -> bool {
        self.config.proxy().is_some()
    }

    /// With other limits (tests)
    pub fn with_limits(mut self, limits: Limits) -> Api {
        self.limits = limits;
        self
    }

    /// A fresh agent: its own connection, so shutting it down touches no other call
    fn agent(&self) -> ureq::Agent {
        ureq::Agent::new_with_config(self.config.clone())
    }

    fn url(&self, path: &str) -> Result<String, AskError> {
        match &self.base {
            Ok(b) => Ok(format!("{b}/{path}")),
            Err(why) => Err(AskError::NotAllowed(why.clone())),
        }
    }

    fn auth(&self) -> String {
        format!("Bearer {}", self.key)
    }

    /// Whether OpenAI accepts the key (`GET /models`): Ok, or why not
    pub fn check(&self) -> Result<(), AskError> {
        let url = self.url("models")?;
        let res = self.agent().get(&url).header("Authorization", &self.auth()).call().map_err(offline)?;
        let status = res.status().as_u16();
        log::info!("ask: check the key at {} -> {status}", kiln_net::redact(&url));
        if (200..300).contains(&status) {
            return Ok(());
        }
        let retry = retry_after(&res);
        let mut b = Vec::new();
        let _ = res.into_body().into_reader().take(MAX_ERROR_BODY).read_to_end(&mut b);
        Err(openai::classify(status, &b, retry))
    }

    /// A ChatGPT account's models (`GET /models` with its access token): the listed ones, as
    /// (slug, display name)
    pub fn plan_models(&self) -> Result<Vec<(String, String)>, AskError> {
        let url = self.url("models")?;
        let res = self.agent().get(&url).header("Authorization", &self.auth()).call().map_err(offline)?;
        let status = res.status().as_u16();
        log::info!("ask: the account's models at {} -> {status}{}", kiln_net::redact(&url), request_id(&res));
        let retry = retry_after(&res);
        let mut b = Vec::new();
        let _ = res.into_body().into_reader().take(4 << 20).read_to_end(&mut b);
        if !(200..300).contains(&status) {
            return Err(openai::classify(status, &b, retry));
        }
        openai::plan_models(&b).ok_or_else(|| AskError::Other("OpenAI's list of models made no sense.".into()))
    }

    /// Upload the PDF at `path` for use as model input, streamed from the file (it is never
    /// held in memory whole): its file id and expiry (Unix seconds). `cancel` stops it.
    pub fn upload(&self, path: &Path, filename: &str, cancel: &AtomicBool) -> Result<(String, Option<u64>), AskError> {
        let url = self.url("files")?;
        let file = std::fs::File::open(path).map_err(|e| AskError::Other(format!("Folio couldn't read the PDF again ({}).", e.kind())))?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let boundary = format!("folio-{}", random_hex(12));
        let (head, tail) = openai::upload_parts(&boundary, filename);
        let len = head.len() as u64 + size + tail.len() as u64;
        let mut body = std::io::Cursor::new(head).chain(file.take(size)).chain(std::io::Cursor::new(tail));
        let agent = self.agent();
        let (res, why) = guarded(&agent, cancel, Limits::upload(), |_| {
            agent
                .post(&url)
                .header("Authorization", &self.auth())
                .header("Content-Length", len.to_string())
                .content_type(format!("multipart/form-data; boundary={boundary}"))
                .send(ureq::SendBody::from_reader(&mut body))
        });
        match why {
            Some(Why::Cancel) => return Err(AskError::Other("Stopped.".into())),
            Some(Why::Total { secs }) => return Err(AskError::TooSlow { secs, started: false, overall: true }),
            _ => {}
        }
        let res = res.map_err(offline)?;
        let status = res.status().as_u16();
        let retry = retry_after(&res);
        let mut b = Vec::new();
        let _ = res.into_body().into_reader().take(MAX_ERROR_BODY).read_to_end(&mut b);
        log::info!("ask: upload {size} bytes to {} -> {status}", kiln_net::redact(&url));
        if !(200..300).contains(&status) {
            return Err(openai::classify(status, &b, retry));
        }
        openai::parse_upload(&b).ok_or_else(|| AskError::Other("OpenAI's answer to the upload made no sense.".into()))
    }

    /// Ask: stream the response to `body`, handing each event to `on` (text as it comes, then
    /// `Done`), until it ends, fails, runs past the limits, `cancel` is set, or `on` returns
    /// false
    pub fn ask(&self, body: &Value, cancel: &AtomicBool, mut on: impl FnMut(Event) -> bool) -> Result<End, Failure> {
        let url = self.url("responses")?;
        let bytes = serde_json::to_vec(body).unwrap_or_default();
        let agent = self.agent();
        let (out, why) = guarded(&agent, cancel, self.limits, |w| {
            let res = agent
                .post(&url)
                .header("Authorization", &self.auth())
                .header("Accept", "text/event-stream")
                .content_type("application/json")
                .send(&bytes[..])
                .map_err(offline)?;
            let status = res.status().as_u16();
            log::info!("ask: {} bytes to {} -> {status}{}", bytes.len(), kiln_net::redact(&url), request_id(&res));
            if !(200..300).contains(&status) {
                let retry = retry_after(&res);
                let mut b = Vec::new();
                let _ = res.into_body().into_reader().take(MAX_ERROR_BODY).read_to_end(&mut b);
                if openai::is_missing_file(status, &b) {
                    return Err(Failure::MissingFile);
                }
                return Err(Failure::Ask(openai::classify(status, &b, retry)));
            }
            let mut words = |e: Event| {
                if matches!(e, Event::Delta(_)) {
                    w.words();
                }
                on(e)
            };
            read_stream(res.into_body().into_reader(), cancel, &mut words)
        });
        match why {
            Some(Why::Cancel) => Ok(End::Cancelled),
            Some(Why::Idle { secs, started }) => Err(Failure::Ask(AskError::TooSlow { secs, started, overall: false })),
            Some(Why::Total { secs }) => Err(Failure::Ask(AskError::TooSlow { secs, started: true, overall: true })),
            None => out,
        }
    }
}

/// Events from an SSE body, to the end, or until `on` returns false
pub fn read_stream(mut r: impl Read, cancel: &AtomicBool, on: &mut impl FnMut(Event) -> bool) -> Result<End, Failure> {
    let mut parser = sse::Parser::new();
    let mut buf = vec![0u8; 16 << 10];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(End::Cancelled);
        }
        let n = match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) if cancel.load(Ordering::Relaxed) => return Ok(End::Cancelled),
            Err(e) => {
                log::info!("ask: the stream broke: {}", e.kind());
                return Err(Failure::Ask(AskError::Offline));
            }
        };
        for ev in parser.push(&buf[..n]) {
            if cancel.load(Ordering::Relaxed) {
                return Ok(End::Cancelled);
            }
            match openai::decode(&ev.data) {
                Event::Done => {
                    on(Event::Done);
                    return Ok(End::Done);
                }
                Event::Failed(e) => return Err(Failure::Ask(e)),
                Event::Other => {}
                e => {
                    if !on(e) {
                        return Ok(End::Cancelled);
                    }
                }
            }
        }
    }
    Err(Failure::Ask(AskError::Other("The connection closed before the answer was finished.".into())))
}

fn offline(e: ureq::Error) -> AskError {
    let e = kiln_net::Error::from_ureq(e);
    match e.kind {
        kiln_net::ErrorKind::Offline | kiln_net::ErrorKind::Timeout | kiln_net::ErrorKind::Tls => AskError::Offline,
        _ => AskError::Other(openai::tidy(&e.to_string())),
    }
}

/// The request's id, when OpenAI gave one (kept in the log, for diagnosing a refusal)
fn request_id(res: &ureq::http::Response<ureq::Body>) -> String {
    res.headers().get("x-request-id").and_then(|v| v.to_str().ok()).filter(|v| v.len() < 100 && v.chars().all(|c| c.is_ascii_graphic())).map(|v| format!(" (request {v})")).unwrap_or_default()
}

fn retry_after(res: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    let v = res.headers().get("retry-after")?.to_str().ok()?;
    kiln_net::retry_after::parse(v, std::time::SystemTime::now()).map(|d| d.as_secs().max(1))
}

pub fn random_hex(bytes: usize) -> String {
    use ring::rand::SecureRandom;
    let mut b = vec![0u8; bytes];
    let _ = ring::rand::SystemRandom::new().fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A short, stable tag for a key, so cached file ids are tied to the account that uploaded them
/// without keeping the key (the first 8 bytes of its SHA-256)
pub fn key_tag(key: &str) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, key.as_bytes());
    d.as_ref()[..8].iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sse(events: &[&str]) -> Vec<u8> {
        events.iter().map(|e| format!("event: x\ndata: {e}\n\n")).collect::<String>().into_bytes()
    }

    #[test]
    fn a_stream_hands_over_its_text_then_ends() {
        let body = sse(&[
            r#"{"type":"response.created","response":{}}"#,
            r#"{"type":"response.output_text.delta","delta":"Hello"}"#,
            r#"{"type":"response.output_text.delta","delta":", world"}"#,
            r#"{"type":"response.completed","response":{}}"#,
            r#"{"type":"response.output_text.delta","delta":"after the end"}"#,
        ]);
        let mut got = Vec::new();
        let end = read_stream(Cursor::new(body), &AtomicBool::new(false), &mut |e| {
            got.push(e);
            true
        });
        assert_eq!(end, Ok(End::Done));
        assert_eq!(got, vec![Event::Delta("Hello".into()), Event::Delta(", world".into()), Event::Done]);
    }

    #[test]
    fn a_stream_stops_on_failure_on_cancel_and_when_cut_short() {
        let body = sse(&[r#"{"type":"response.output_text.delta","delta":"a"}"#, r#"{"type":"error","code":"rate_limit_exceeded","message":"x"}"#]);
        let end = read_stream(Cursor::new(body), &AtomicBool::new(false), &mut |_| true);
        assert_eq!(end, Err(Failure::Ask(AskError::RateLimit { retry_after: None })));
        let body = sse(&[r#"{"type":"response.output_text.delta","delta":"a"}"#]);
        let end = read_stream(Cursor::new(body.clone()), &AtomicBool::new(true), &mut |_| -> bool { panic!("cancelled") });
        assert_eq!(end, Ok(End::Cancelled));
        assert!(matches!(read_stream(Cursor::new(body), &AtomicBool::new(false), &mut |_| true), Err(Failure::Ask(AskError::Other(_)))));
    }

    #[test]
    fn a_key_tag_is_short_stable_and_not_the_key() {
        let t = key_tag("sk-test-123");
        assert_eq!(t.len(), 16);
        assert_eq!(t, key_tag("sk-test-123"));
        assert_ne!(t, key_tag("sk-test-124"));
        assert_eq!(random_hex(4).len(), 8);
    }

    #[test]
    fn calls_go_only_to_this_machine_unless_live() {
        assert_eq!(decide(Some("http://127.0.0.1:8080/v1/"), false, true), Ok("http://127.0.0.1:8080/v1".into()));
        assert!(decide(Some("http://localhost:1/v1"), false, true).is_ok());
        assert!(decide(Some("http://[::1]:9/v1"), false, true).is_ok());
        for bad in [
            "https://127.0.0.1/v1",
            "http://127.0.0.1.evil.com/v1",
            "http://127.0.0.1@evil.com/v1",
            "http://user:pw@127.0.0.1/v1",
            "http://evil.com/127.0.0.1",
            "http://localhost.evil.com/v1",
            "http://10.0.0.1/v1",
            "https://api.openai.com/v1",
            "127.0.0.1:80",
            "",
        ] {
            let d = decide(Some(bad), true, false);
            assert!(d.is_err(), "{bad} -> {d:?}");
        }
        // OpenAI itself: a reader's launch, or FOLIO_LIVE=1, never a test or script
        assert_eq!(decide(None, false, false), Ok(OPENAI.into()));
        assert_eq!(decide(None, true, true), Ok(OPENAI.into()));
        assert!(decide(None, false, true).is_err());
        assert!(testing(&[]), "a unit test is always a test");
        // Sign in with ChatGPT follows the same rule, with its own setting
        assert_eq!(decide_for("FOLIO_AUTH_BASE", super::super::auth::ISSUER, None, false, false), Ok("https://auth.openai.com".into()));
        assert!(decide_for("FOLIO_AUTH_BASE", super::super::auth::ISSUER, None, false, true).unwrap_err().contains("FOLIO_AUTH_BASE"));
        assert!(decide_for("FOLIO_AUTH_BASE", super::super::auth::ISSUER, Some("https://auth.openai.com"), true, false).is_err());
        assert!(decide_for("FOLIO_AUTH_BASE", super::super::auth::ISSUER, Some("http://127.0.0.1:5/"), false, true) == Ok("http://127.0.0.1:5".into()));
    }

    #[test]
    fn a_call_that_isnt_allowed_sends_nothing() {
        let api = Api::new(Err("no".into()), "sk-mock".into());
        assert_eq!(api.check(), Err(AskError::NotAllowed("no".into())));
        assert_eq!(api.ask(&serde_json::json!({}), &AtomicBool::new(false), |_| true), Err(Failure::Ask(AskError::NotAllowed("no".into()))));
    }

    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    /// A server that answers one request with an event stream written by `talk`, then waits
    /// for the client to close the connection: the base URL, and when it saw that
    fn stream_server(talk: impl FnOnce(&mut TcpStream) + Send + 'static) -> (String, Arc<Mutex<Option<Instant>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", l.local_addr().unwrap());
        let closed: Arc<Mutex<Option<Instant>>> = Arc::default();
        let seen = closed.clone();
        std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut len = 0;
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                if h.trim().is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
            talk(&mut c);
            let mut b = [0u8; 256];
            while matches!(c.read(&mut b), Ok(n) if n > 0) {}
            *seen.lock().unwrap() = Some(Instant::now());
        });
        (base, closed)
    }

    fn delta(c: &mut TcpStream, w: &str) -> bool {
        c.write_all(format!("data: {{\"type\":\"response.output_text.delta\",\"delta\":{w:?}}}\n\n").as_bytes()).is_ok()
    }

    /// Keep-alive comments every 100 ms until the client goes (or 30 s)
    fn keep_alive(c: &mut TcpStream) {
        for _ in 0..300 {
            if c.write_all(b": keep-alive\n\n").is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn quick(first: u64, idle: u64, total: u64) -> Limits {
        Limits { first: Duration::from_secs(first), idle: Duration::from_secs(idle), total: Duration::from_secs(total) }
    }

    #[test]
    fn stop_closes_a_silent_stream_at_once() {
        // A model thinking in silence: a word, then nothing at all
        let (base, closed) = stream_server(|c| {
            delta(c, "Hm");
        });
        let api = Api::new(Ok(base), "sk-mock".into()).with_limits(quick(60, 60, 60));
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let at = Arc::new(Mutex::new(None));
        let pressed = at.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            *pressed.lock().unwrap() = Some(Instant::now());
            stop.store(true, Ordering::Relaxed);
        });
        let mut got = Vec::new();
        let end = api.ask(&serde_json::json!({}), &cancel, |e| {
            got.push(e);
            true
        });
        let returned = Instant::now();
        assert_eq!(end, Ok(End::Cancelled));
        assert_eq!(got, vec![Event::Delta("Hm".into())]);
        let pressed = at.lock().unwrap().unwrap();
        assert!(returned - pressed < Duration::from_millis(500), "returned {:?} after Stop", returned - pressed);
        std::thread::sleep(Duration::from_millis(300));
        let closed = closed.lock().unwrap().expect("the server saw the connection close");
        assert!(closed - pressed < Duration::from_secs(1), "closed {:?} after Stop", closed - pressed);
    }

    #[test]
    fn silence_past_the_limits_is_too_slow_and_keep_alives_dont_count() {
        // Words, then only keep-alives
        let (base, closed) = stream_server(|c| {
            delta(c, "Some");
            keep_alive(c);
        });
        let api = Api::new(Ok(base), "sk-mock".into()).with_limits(quick(30, 1, 30));
        let t = Instant::now();
        let end = api.ask(&serde_json::json!({}), &AtomicBool::new(false), |_| true);
        assert_eq!(end, Err(Failure::Ask(AskError::TooSlow { secs: 1, started: true, overall: false })));
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
        std::thread::sleep(Duration::from_millis(500));
        assert!(closed.lock().unwrap().is_some(), "the connection was let go");

        // No words at all: the first-words limit
        let (base, _) = stream_server(keep_alive);
        let api = Api::new(Ok(base), "sk-mock".into()).with_limits(quick(1, 30, 30));
        let end = api.ask(&serde_json::json!({}), &AtomicBool::new(false), |_| true);
        assert_eq!(end, Err(Failure::Ask(AskError::TooSlow { secs: 1, started: false, overall: false })));
    }

    #[test]
    fn an_answer_that_never_ends_meets_the_overall_limit() {
        let (base, _) = stream_server(|c| {
            for _ in 0..300 {
                if !delta(c, "more ") {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let api = Api::new(Ok(base), "sk-mock".into()).with_limits(quick(30, 30, 1));
        let mut n = 0;
        let end = api.ask(&serde_json::json!({}), &AtomicBool::new(false), |_| {
            n += 1;
            true
        });
        assert_eq!(end, Err(Failure::Ask(AskError::TooSlow { secs: 1, started: true, overall: true })));
        assert!(n > 5, "{n} words came first");
    }

    #[test]
    fn a_development_server_is_never_reached_through_a_proxy() {
        assert!(!Api::new(Ok("http://127.0.0.1:9/v1".into()), "sk-mock".into()).proxied());
        assert!(!Api::new(Ok("http://[::1]:9/v1".into()), "sk-mock".into()).proxied());
    }
}
