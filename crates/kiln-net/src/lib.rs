//! Kiln's HTTP plumbing, shared by the apps. Blocking and executor-agnostic:
//! no GPUI, no tokio. Callers sleep (async or not) and run requests on
//! whatever thread they like.
//!
//! - [`Client`]: a ureq agent built from a [`Config`] (timeouts, user agent,
//!   body cap, which URLs it accepts, whether a 4xx/5xx is an error).
//! - [`Error`]: a typed error (`kind`, `status`) whose text is the
//!   underlying error's own text, so apps keep their wording.
//! - [`retry`]: a pure retry decision ([`retry::Policy::step`]) and
//!   exponential [`retry::Backoff`]; the caller does the waiting.
//! - [`retry_after::parse`]: `Retry-After` in both of its forms.
//! - [`redact`]: a URL fit for logs.
//! - [`url_cache`]: a disk cache of URL bytes with worker threads, shared
//!   downloads, a background budget and LRU eviction.

mod client;
mod error;
pub mod retry;
pub mod retry_after;
pub mod url_cache;

pub use client::{Client, Config, Response, Stream};
pub use error::{Error, ErrorKind};

/// A URL for logs and error text: no query string (search terms and tokens
/// stay out of logs)
pub fn redact(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

#[cfg(test)]
mod tests {
    #[test]
    fn redact_drops_the_query() {
        assert_eq!(super::redact("https://a.b/c?q=secret&x=1"), "https://a.b/c");
        assert_eq!(super::redact("https://a.b/c"), "https://a.b/c");
        assert_eq!(super::redact("?only"), "");
    }
}
