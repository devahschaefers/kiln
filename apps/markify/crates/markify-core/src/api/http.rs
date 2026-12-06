//! The transport under the Web API client: GET only, so the client can't
//! change anything on Spotify's side even by mistake.

use anyhow::{anyhow, Result};
use std::time::Duration;

/// One response, whatever its status
#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    /// `Retry-After`, in seconds, when the server sent one
    pub retry_after: Option<Duration>,
    pub body: Vec<u8>,
}

/// Something that can GET a URL with a bearer token
pub trait Http: Send + Sync {
    fn get(&self, url: &str, bearer: Option<&str>, headers: &[(&str, &str)]) -> Result<Response>;
}

/// Largest body we read (a full album page with all markets is ~1 MB)
const MAX_BODY: u64 = 32 * 1024 * 1024;

/// The real transport (ureq, rustls, through [`kiln_net::Client`])
pub struct Ureq {
    client: kiln_net::Client,
}

impl Ureq {
    pub fn new() -> Self {
        let client = kiln_net::Client::new(kiln_net::Config {
            timeout: Some(Duration::from_secs(30)),
            connect_timeout: None,
            max_body: MAX_BODY,
            user_agent: Some(concat!("Markify/", env!("CARGO_PKG_VERSION")).to_string()),
            web_only: false,
            // Statuses come back as responses: the client decides what a 429 means
            status_as_error: false,
        });
        Ureq { client }
    }
}

impl Default for Ureq {
    fn default() -> Self {
        Self::new()
    }
}

impl Http for Ureq {
    fn get(&self, url: &str, bearer: Option<&str>, headers: &[(&str, &str)]) -> Result<Response> {
        let auth = bearer.map(|token| format!("Bearer {token}"));
        let mut all = Vec::with_capacity(headers.len() + 1);
        if let Some(auth) = &auth {
            all.push(("Authorization", auth.as_str()));
        }
        all.extend_from_slice(headers);
        let res = self.client.get(url, &all).map_err(|e| match e.kind {
            kiln_net::ErrorKind::Body => anyhow!("reading {}: {e}", redact(url)),
            _ => anyhow!("GET {}: {e}", redact(url)),
        })?;
        // Seconds only, as always (an HTTP-date is no Retry-After)
        let retry_after = res.retry_after_secs().map(Duration::from_secs);
        Ok(Response { status: res.status, retry_after, body: res.body })
    }
}

/// A URL for logs: no query string (search terms stay out of logs)
pub use kiln_net::redact;
