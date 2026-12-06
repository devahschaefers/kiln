//! The transport under the Web API client: GET only, so the client can't
//! change anything on Spotify's side even by mistake.

use anyhow::{anyhow, Result};
use std::io::Read;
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

/// The real transport (ureq, rustls)
pub struct Ureq {
    agent: ureq::Agent,
}

impl Ureq {
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            // Statuses come back as responses: the client decides what a 429 means
            .http_status_as_error(false)
            .user_agent(concat!("Markify/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Ureq { agent }
    }
}

impl Default for Ureq {
    fn default() -> Self {
        Self::new()
    }
}

impl Http for Ureq {
    fn get(&self, url: &str, bearer: Option<&str>, headers: &[(&str, &str)]) -> Result<Response> {
        let mut req = self.agent.get(url);
        if let Some(token) = bearer {
            req = req.header("Authorization", &format!("Bearer {token}"));
        }
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let mut res = req.call().map_err(|e| anyhow!("GET {}: {e}", redact(url)))?;
        let status = res.status().as_u16();
        let retry_after = res
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let mut body = Vec::new();
        res.body_mut()
            .as_reader()
            .take(MAX_BODY)
            .read_to_end(&mut body)
            .map_err(|e| anyhow!("reading {}: {e}", redact(url)))?;
        Ok(Response { status, retry_after, body })
    }
}

/// A URL for logs: no query string (search terms stay out of logs)
pub fn redact(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}
