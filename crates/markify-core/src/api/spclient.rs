//! Spotify's internal API ("spclient"), the one the official clients use,
//! through the librespot session. Only reads: a fixed set of endpoints that
//! fetch things (some of them take their query as a POST body, like the
//! batched metadata lookup and the collection pager).

use crate::session::Session;
use anyhow::{anyhow, Result};
use librespot_core::spclient::SpClient;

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

    fn with<T>(&self, f: impl AsyncFnOnce(&SpClient) -> Result<T>) -> Result<T> {
        self.session.ensure_connected()?;
        let s = self.session.librespot();
        self.session.block_on(async move { f(s.spclient()).await })
    }

    /// GET an endpoint (`/playlist/v2/...`), JSON or protobuf as it comes
    pub fn get(&self, endpoint: &str, json: bool) -> Result<Vec<u8>> {
        let endpoint = endpoint.to_string();
        self.with(async move |sp| {
            let res = if json {
                sp.request_as_json(&http::Method::GET, &endpoint, None, None).await
            } else {
                sp.request(&http::Method::GET, &endpoint, None, None).await
            };
            res.map(|b| b.to_vec()).map_err(|e| anyhow!("spclient {}: {e}", strip(&endpoint)))
        })
    }

    /// POST a protobuf query to one of the read endpoints below
    pub fn query(&self, endpoint: ReadEndpoint, body: Vec<u8>) -> Result<Vec<u8>> {
        let path = endpoint.path();
        self.with(async move |sp| {
            let mut headers = http::HeaderMap::new();
            let kind = http::HeaderValue::from_static(endpoint.content_type());
            headers.insert(http::header::CONTENT_TYPE, kind.clone());
            headers.insert(http::header::ACCEPT, kind);
            sp.request(&http::Method::POST, path, Some(headers), Some(&body))
                .await
                .map(|b| b.to_vec())
                .map_err(|e| anyhow!("spclient {path}: {e}"))
        })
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
            let res = s.http_client().request_fut(req).map_err(|e| anyhow!("pathfinder: {e}"))?.await?;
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
        })
    }
}

/// The web player's GraphQL endpoint
pub const PATHFINDER: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
