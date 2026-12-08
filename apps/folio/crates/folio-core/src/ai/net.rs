//! The two calls Folio makes to OpenAI: upload a PDF (`POST /files`, multipart) and ask
//! (`POST /responses`, streamed as server-sent events). Blocking, for a background thread;
//! a stream stops at the next chunk once `cancel` is set. Logs carry the path and the status,
//! never a header, a body or a key (`kiln_net::redact` keeps query strings out too).
//!
//! `kiln_net::Client` has GET and streaming GET only; these POSTs live here until Kiln grows
//! them (SPEC §4).

use super::openai::{self, AskError, Event};
use super::sse;
use serde_json::Value;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// An API root and the key to call it with. Not `Debug`: the key never reaches a log.
pub struct Api {
    agent: ureq::Agent,
    base: String,
    key: String,
}

/// How a streamed answer ended without an error
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    Done,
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

impl Api {
    pub fn new(base: &str, key: String) -> Api {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            // A reasoning model can think a while before its first words, but not silently forever
            .timeout_per_read(Some(Duration::from_secs(300)))
            .user_agent(concat!("Folio/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Api { agent, base: base.trim_end_matches('/').to_string(), key }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{}", self.base, path)
    }

    fn auth(&self) -> String {
        format!("Bearer {}", self.key)
    }

    /// Whether OpenAI accepts the key (`GET /models`): Ok, or why not
    pub fn check(&self) -> Result<(), AskError> {
        let url = self.url("models");
        let res = self.agent.get(&url).header("Authorization", &self.auth()).call().map_err(offline)?;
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

    /// Upload `pdf` for use as model input: its file id and expiry (Unix seconds)
    pub fn upload(&self, filename: &str, pdf: &[u8]) -> Result<(String, Option<u64>), AskError> {
        let boundary = format!("folio-{}", random_hex(12));
        let body = openai::upload_body(&boundary, filename, pdf);
        let url = self.url("files");
        let res = self
            .agent
            .post(&url)
            .header("Authorization", &self.auth())
            .content_type(format!("multipart/form-data; boundary={boundary}"))
            .send(&body[..])
            .map_err(offline)?;
        let status = res.status().as_u16();
        let retry = retry_after(&res);
        let mut b = Vec::new();
        let _ = res.into_body().into_reader().take(MAX_ERROR_BODY).read_to_end(&mut b);
        log::info!("ask: upload {} bytes to {} -> {status}", pdf.len(), kiln_net::redact(&url));
        if !(200..300).contains(&status) {
            return Err(openai::classify(status, &b, retry));
        }
        openai::parse_upload(&b).ok_or_else(|| AskError::Other("OpenAI's answer to the upload made no sense.".into()))
    }

    /// Ask: stream the response to `body`, handing each event to `on` (text as it comes, then
    /// `Done`), until it ends, fails, or `cancel` is set
    pub fn ask(&self, body: &Value, cancel: &AtomicBool, mut on: impl FnMut(Event)) -> Result<End, Failure> {
        let url = self.url("responses");
        let bytes = serde_json::to_vec(body).unwrap_or_default();
        let res = self
            .agent
            .post(&url)
            .header("Authorization", &self.auth())
            .header("Accept", "text/event-stream")
            .content_type("application/json")
            .send(&bytes[..])
            .map_err(offline)?;
        let status = res.status().as_u16();
        log::info!("ask: {} bytes to {} -> {status}", bytes.len(), kiln_net::redact(&url));
        if !(200..300).contains(&status) {
            let retry = retry_after(&res);
            let mut b = Vec::new();
            let _ = res.into_body().into_reader().take(MAX_ERROR_BODY).read_to_end(&mut b);
            if openai::is_missing_file(status, &b) {
                return Err(Failure::MissingFile);
            }
            return Err(Failure::Ask(openai::classify(status, &b, retry)));
        }
        read_stream(res.into_body().into_reader(), cancel, &mut on)
    }
}

/// Events from an SSE body, to the end
pub fn read_stream(mut r: impl Read, cancel: &AtomicBool, on: &mut impl FnMut(Event)) -> Result<End, Failure> {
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
                e => on(e),
            }
        }
    }
    Err(Failure::Ask(AskError::Other("The connection closed before the answer was finished.".into())))
}

fn offline(e: ureq::Error) -> AskError {
    let e = kiln_net::Error::from_ureq(e);
    match e.kind {
        kiln_net::ErrorKind::Offline | kiln_net::ErrorKind::Timeout | kiln_net::ErrorKind::Tls => AskError::Offline,
        _ => AskError::Other(e.to_string()),
    }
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
        let end = read_stream(Cursor::new(body), &AtomicBool::new(false), &mut |e| got.push(e));
        assert_eq!(end, Ok(End::Done));
        assert_eq!(got, vec![Event::Delta("Hello".into()), Event::Delta(", world".into()), Event::Done]);
    }

    #[test]
    fn a_stream_stops_on_failure_on_cancel_and_when_cut_short() {
        let body = sse(&[r#"{"type":"response.output_text.delta","delta":"a"}"#, r#"{"type":"error","code":"rate_limit_exceeded","message":"x"}"#]);
        let end = read_stream(Cursor::new(body), &AtomicBool::new(false), &mut |_| {});
        assert_eq!(end, Err(Failure::Ask(AskError::RateLimit { retry_after: None })));
        let body = sse(&[r#"{"type":"response.output_text.delta","delta":"a"}"#]);
        let end = read_stream(Cursor::new(body.clone()), &AtomicBool::new(true), &mut |_| panic!("cancelled"));
        assert_eq!(end, Ok(End::Cancelled));
        assert!(matches!(read_stream(Cursor::new(body), &AtomicBool::new(false), &mut |_| {}), Err(Failure::Ask(AskError::Other(_)))));
    }

    #[test]
    fn a_key_tag_is_short_stable_and_not_the_key() {
        let t = key_tag("sk-test-123");
        assert_eq!(t.len(), 16);
        assert_eq!(t, key_tag("sk-test-123"));
        assert_ne!(t, key_tag("sk-test-124"));
        assert_eq!(random_hex(4).len(), 8);
    }
}
