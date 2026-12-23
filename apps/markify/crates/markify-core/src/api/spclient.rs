//! Spotify's internal API ("spclient"), the one the official clients use,
//! through the librespot session. Only reads: a fixed set of endpoints that
//! fetch things (some of them take their query as a POST body, like the
//! batched metadata lookup and the collection pager). The exceptions are
//! [`Spclient::connect_state`], Spotify Connect's state service, which
//! `crate::connect` uses to register its hidden controller and send the
//! owner's player commands, and [`Spclient::library_write`] (`writes.rs`),
//! which saves to Liked Songs and edits the owner's playlists when they ask
//! (a playlist's cover goes to Spotify's image host first,
//! [`Spclient::upload_image`]).
//!
//! No request outlasts the time its thread was given ([`crate::deadline`]).

use crate::deadline::{self, NoAnswer};
use crate::session::Session;
use anyhow::{anyhow, Result};

/// Read-only spclient calls
#[derive(Clone)]
pub struct Spclient {
    session: Session,
}

impl Spclient {
    pub fn new(session: Session) -> Self {
        Spclient { session }
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    /// GET an endpoint (`/playlist/v2/...`), JSON or protobuf as it comes
    pub fn get(&self, endpoint: &str, json: bool) -> Result<Vec<u8>> {
        let mut headers = http::HeaderMap::new();
        if json {
            headers.insert(http::header::ACCEPT, http::HeaderValue::from_static("application/json"));
        }
        self.send(http::Method::GET, endpoint, headers, Vec::new())
    }

    /// POST a protobuf query to one of the read endpoints below
    pub fn query(&self, endpoint: ReadEndpoint, body: Vec<u8>) -> Result<Vec<u8>> {
        let mut headers = http::HeaderMap::new();
        let kind = http::HeaderValue::from_static(endpoint.content_type());
        headers.insert(http::header::CONTENT_TYPE, kind.clone());
        headers.insert(http::header::ACCEPT, kind);
        self.send(http::Method::POST, endpoint.path(), headers, body)
    }

    /// POST a library write with the retry rules below (idempotent writes only)
    pub(super) fn post_with_retries(&self, endpoint: &str, headers: http::HeaderMap, body: Vec<u8>) -> Result<Vec<u8>> {
        self.send(http::Method::POST, endpoint, headers, body)
    }

    /// POST once, the status as it came (writes that mustn't be sent twice)
    pub(super) fn post_once(&self, endpoint: &str, headers: http::HeaderMap, body: Vec<u8>) -> Result<super::http::Response> {
        self.raw(http::Method::POST, endpoint, headers, body)
    }

    /// POST a JPEG to Spotify's image host, for a playlist's cover (once)
    pub(super) fn upload_image(&self, jpeg: Vec<u8>) -> Result<super::http::Response> {
        let mut headers = http::HeaderMap::new();
        headers.insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("image/jpeg"));
        self.raw_at(Some(IMAGE_UPLOAD), http::Method::POST, "", headers, jpeg)
    }

    /// One request with Spotify's retry rules ([`next_step`]): 429 waits
    /// for Retry-After, 5xx and network errors back off, 404 is
    /// [`super::NotFound`]
    fn send(&self, method: http::Method, endpoint: &str, headers: http::HeaderMap, body: Vec<u8>) -> Result<Vec<u8>> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let res = self.raw(method.clone(), endpoint, headers.clone(), body.clone());
            let (status, retry_after) = match &res {
                Ok(r) => (Some(r.status), r.retry_after),
                Err(_) => (None, None),
            };
            if res.as_ref().is_err_and(|e| e.is::<NoAnswer>()) {
                return res.map(|r| r.body);
            }
            match in_time(next_step(status, retry_after, attempt), status, deadline::left()) {
                Step::Done => return Ok(res.expect("a response").body),
                Step::Retry(wait) => {
                    log::info!("[spclient] {} {}: {status:?}; retrying in {wait:?}", method, strip(endpoint));
                    std::thread::sleep(wait);
                }
                Step::NotFound => return Err(super::NotFound(strip(endpoint).to_string()).into()),
                Step::RateLimited(retry_after) => return Err(super::RateLimited { retry_after }.into()),
                Step::Fail => {
                    return Err(match res {
                        Ok(r) => anyhow!("spclient {} {}: HTTP {}", method, strip(endpoint), r.status),
                        Err(e) => e.context(format!("spclient {} {}", method, strip(endpoint))),
                    })
                }
            }
        }
    }

    /// One HTTP round trip with the session's tokens; the status as it came
    fn raw(
        &self,
        method: http::Method,
        endpoint: &str,
        headers: http::HeaderMap,
        body: Vec<u8>,
    ) -> Result<super::http::Response> {
        self.raw_at(None, method, endpoint, headers, body)
    }

    /// `raw`, on `host` instead of spclient's own address
    fn raw_at(
        &self,
        host: Option<&'static str>,
        method: http::Method,
        endpoint: &str,
        headers: http::HeaderMap,
        body: Vec<u8>,
    ) -> Result<super::http::Response> {
        self.session.ensure_connected()?;
        let s = self.session.librespot();
        let endpoint = endpoint.to_string();
        self.session.block_on(deadline::answer(deadline::left(), async move {
            let sp = s.spclient();
            let base = match host {
                Some(h) => h.to_string(),
                None => sp.base_url().await.map_err(|e| anyhow!("spclient address: {e}"))?,
            };
            let url = format!("{base}{endpoint}");
            let token = s.login5().auth_token().await.map_err(|e| anyhow!("token: {e}"))?;
            let mut req = http::Request::builder()
                .method(method)
                .uri(url)
                .header(http::header::AUTHORIZATION, format!("{} {}", token.token_type, token.access_token))
                .header(http::header::CONTENT_LENGTH, body.len())
                .body(bytes::Bytes::from(body))?;
            req.headers_mut().extend(headers);
            if let Ok(client_token) = sp.client_token().await {
                if let Ok(v) = http::HeaderValue::from_str(&client_token) {
                    req.headers_mut().insert("client-token", v);
                }
            }
            response(&s, req).await
        }))
    }
}

async fn response(s: &librespot_core::Session, req: http::Request<bytes::Bytes>) -> Result<super::http::Response> {
    let res = s.http_client().request_fut(req).map_err(|e| anyhow!("{e}"))?.await?;
    let status = res.status().as_u16();
    let retry_after = res
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(std::time::Duration::from_secs);
    use http_body_util::BodyExt;
    let body = res.into_body().collect().await?.to_bytes().to_vec();
    Ok(super::http::Response { status, retry_after, body })
}

/// What to do after an attempt
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Done,
    Retry(std::time::Duration),
    NotFound,
    RateLimited(std::time::Duration),
    Fail,
}

/// Tries per request
pub const ATTEMPTS: u32 = 4;
/// Longest Retry-After worth waiting for inside a call
pub const MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Spotify's retry rules ([`kiln_net::retry::Policy::default`] is exactly
/// these): 4 tries, 0.5/1/2 s backoff, 429 waits for Retry-After up to
/// [`MAX_WAIT`], 404 and 410 are [`Step::NotFound`]
fn policy() -> kiln_net::retry::Policy {
    kiln_net::retry::Policy { attempts: ATTEMPTS, max_wait: MAX_WAIT, ..Default::default() }
}

/// Spotify's retry rules: `status` is `None` for a network error
pub fn next_step(status: Option<u16>, retry_after: Option<std::time::Duration>, attempt: u32) -> Step {
    use kiln_net::retry::{Outcome, Step as S};
    let outcome = status.map(Outcome::Status).unwrap_or(Outcome::Transport);
    // A 401 can only ask for fresh credentials on the first try, so no try
    // before this one did
    match policy().step(attempt, false, outcome, retry_after) {
        S::Done => Step::Done,
        S::Retry(wait) => Step::Retry(wait),
        // A token may have just expired: once more
        S::Reauth => Step::Retry(std::time::Duration::from_millis(200)),
        S::NotFound => Step::NotFound,
        S::RateLimited(wait) => Step::RateLimited(wait),
        S::Fail => Step::Fail,
    }
}

/// `step`, unless its wait is longer than the time left
fn in_time(step: Step, status: Option<u16>, left: Option<std::time::Duration>) -> Step {
    match (step, left) {
        (Step::Retry(wait), Some(left)) if wait >= left && status == Some(429) => Step::RateLimited(wait),
        (Step::Retry(wait), Some(left)) if wait >= left => Step::Fail,
        (step, _) => step,
    }
}

/// The only POST endpoints Markify calls: each is a read with its query in
/// the body
#[derive(Clone, Copy, Debug)]
pub enum ReadEndpoint {
    /// Pages of a collection set (Liked Songs, saved albums, followed artists)
    CollectionPage,
    /// Metadata for many entities at once
    ExtendedMetadata,
}

impl ReadEndpoint {
    fn path(self) -> &'static str {
        match self {
            ReadEndpoint::CollectionPage => "/collection/v2/paging",
            ReadEndpoint::ExtendedMetadata => "/extended-metadata/v0/extended-metadata",
        }
    }
}

impl ReadEndpoint {
    fn content_type(self) -> &'static str {
        match self {
            ReadEndpoint::CollectionPage => "application/vnd.collection-v2.spotify.proto",
            ReadEndpoint::ExtendedMetadata => "application/x-protobuf",
        }
    }
}

fn strip(endpoint: &str) -> &str {
    endpoint.split('?').next().unwrap_or(endpoint)
}

impl Spclient {
    /// POST a persisted GraphQL query to the web player's API
    /// ("pathfinder"). The status comes back as is; see `pathfinder.rs`.
    pub fn pathfinder_post(&self, body: String, token: &str) -> Result<super::http::Response> {
        self.session.ensure_connected()?;
        let s = self.session.librespot();
        let auth = format!("Bearer {token}");
        self.session.block_on(async move {
            let sp = s.spclient();
            let client_token = sp.client_token().await.map_err(|e| anyhow!("client token: {e}"))?;
            let req = http::Request::builder()
                .method(http::Method::POST)
                .uri(PATHFINDER)
                .header(http::header::AUTHORIZATION, auth)
                .header("client-token", client_token)
                .header(http::header::CONTENT_TYPE, "application/json;charset=UTF-8")
                .header(http::header::ACCEPT, "application/json")
                .header("app-platform", "WebPlayer")
                .body(bytes::Bytes::from(body))?;
            response(&s, req).await
        })
    }
}

impl Spclient {
    /// The one write path: Spotify Connect's state service
    /// (`/connect-state/v1/...`), for registering Markify's hidden
    /// controller and sending player commands. Everything else here stays
    /// read-only. No retries: a command sent twice would act twice. The
    /// status comes back as is.
    pub fn connect_state(
        &self,
        method: http::Method,
        endpoint: &str,
        headers: http::HeaderMap,
        body: Vec<u8>,
    ) -> Result<super::http::Response> {
        if !endpoint.starts_with("/connect-state/v1/") {
            return Err(anyhow!("connect_state writes /connect-state/v1/ only"));
        }
        self.raw(method, endpoint, headers, body)
    }
}

/// Where a playlist's cover is uploaded
const IMAGE_UPLOAD: &str = "https://image-upload.spotify.com/v4/playlist";

/// The web player's GraphQL endpoint
pub const PATHFINDER: &str = "https://api-partner.spotify.com/pathfinder/v2/query";

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn retry_rules() {
        assert_eq!(next_step(Some(200), None, 1), Step::Done);
        assert_eq!(next_step(Some(404), None, 1), Step::NotFound);
        // 429: wait as told, give up past 30 s or on the last try
        assert_eq!(next_step(Some(429), Some(Duration::from_secs(3)), 1), Step::Retry(Duration::from_secs(3)));
        assert_eq!(next_step(Some(429), Some(Duration::from_secs(59)), 1), Step::RateLimited(Duration::from_secs(59)));
        assert_eq!(next_step(Some(429), None, 1), Step::Retry(Duration::from_secs(1)));
        assert!(matches!(next_step(Some(429), Some(Duration::from_secs(1)), ATTEMPTS), Step::RateLimited(_)));
        // 5xx and network errors back off: 0.5, 1, 2 s, then fail
        assert_eq!(next_step(Some(503), None, 1), Step::Retry(Duration::from_millis(500)));
        assert_eq!(next_step(None, None, 2), Step::Retry(Duration::from_secs(1)));
        assert_eq!(next_step(Some(502), None, 3), Step::Retry(Duration::from_secs(2)));
        assert_eq!(next_step(Some(502), None, ATTEMPTS), Step::Fail);
        // 401 once, other 4xx never
        assert!(matches!(next_step(Some(401), None, 1), Step::Retry(_)));
        assert_eq!(next_step(Some(401), None, 2), Step::Fail);
        assert_eq!(next_step(Some(400), None, 1), Step::Fail);
    }

    #[test]
    fn no_wait_outlasts_the_time_left() {
        let (short, long) = (Duration::from_secs(1), Duration::from_secs(20));
        assert_eq!(in_time(Step::Retry(long), Some(503), None), Step::Retry(long));
        assert_eq!(in_time(Step::Retry(short), Some(503), Some(long)), Step::Retry(short));
        assert_eq!(in_time(Step::Retry(long), Some(503), Some(short)), Step::Fail);
        assert_eq!(in_time(Step::Retry(long), Some(429), Some(short)), Step::RateLimited(long));
        assert_eq!(in_time(Step::Done, Some(200), Some(Duration::ZERO)), Step::Done);
    }
}
