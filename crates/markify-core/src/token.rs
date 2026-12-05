//! Access tokens from the librespot session (no developer app).
//!
//! The default is the login5 token, the one Spotify's own clients use. It
//! carries the account's full scope, so it could write. Markify stays
//! read-only because of the transport, not the token: the live layer only
//! sends GETs, plus POSTs to a fixed list of read endpoints
//! ([`crate::api::spclient::ReadEndpoint`] and pathfinder `query`
//! operations, never mutations). Keymaster tokens, asked for with
//! [`READ_SCOPES`] only, are a fallback; Spotify answers 403 to keymaster
//! for librespot's client id today. Tokens are kept until shortly before
//! they expire and are never logged.

use crate::session::Session;
use anyhow::{anyhow, Result};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The scopes asked for when the keymaster fallback is used (read-only)
pub const READ_SCOPES: &str = "user-read-private,user-read-email,user-library-read,user-follow-read,\
user-read-recently-played,user-top-read,playlist-read-private,playlist-read-collaborative,\
user-read-playback-state,user-read-currently-playing";

/// Renew this long before a token expires
const MARGIN: Duration = Duration::from_secs(120);

/// Where the Web API client gets its bearer token
pub trait TokenSource: Send + Sync {
    /// A valid token (fetched or renewed when needed)
    fn token(&self) -> Result<String>;
    /// The API said 401 to the last one: drop it and fetch a fresh one next
    fn invalidate(&self) {}
}

/// A fixed token: tests, and tools that got one elsewhere
pub struct StaticToken(pub String);

impl TokenSource for StaticToken {
    fn token(&self) -> Result<String> {
        Ok(self.0.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Keymaster,
    Login5,
}

struct Cached {
    token: String,
    expires: Instant,
}

/// Tokens from a live session
pub struct SessionTokens {
    session: Session,
    cached: Mutex<Option<Cached>>,
    /// Which provider worked last (keymaster first; login5 when it refuses)
    kind: Mutex<Kind>,
}

impl SessionTokens {
    pub fn new(session: Session) -> Self {
        SessionTokens { session, cached: Mutex::new(None), kind: Mutex::new(Kind::Login5) }
    }

    fn fetch(&self, kind: Kind) -> Result<(String, Duration)> {
        self.session.ensure_connected()?;
        let s = self.session.librespot();
        let token = match kind {
            Kind::Keymaster => self.session.block_on(s.token_provider().get_token(READ_SCOPES)),
            Kind::Login5 => self.session.block_on(s.login5().auth_token()),
        }
        .map_err(|e| anyhow!("getting a Web API token ({kind:?}): {e}"))?;
        // librespot keeps its own copy and hands it back until it expires;
        // count from when it was issued
        let age = token.timestamp.elapsed().unwrap_or_default();
        Ok((token.access_token, token.expires_in.saturating_sub(age)))
    }
}

impl TokenSource for SessionTokens {
    fn token(&self) -> Result<String> {
        let mut cached = self.cached.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = cached.as_ref() {
            if Instant::now() + MARGIN < c.expires {
                return Ok(c.token.clone());
            }
        }
        let first = *self.kind.lock().unwrap_or_else(|e| e.into_inner());
        let other = if first == Kind::Keymaster { Kind::Login5 } else { Kind::Keymaster };
        let (token, ttl, kind) = match self.fetch(first) {
            Ok((t, ttl)) => (t, ttl, first),
            Err(e) => {
                log::warn!("[token] {e:#}; trying {other:?}");
                let (t, ttl) = self.fetch(other)?;
                (t, ttl, other)
            }
        };
        *self.kind.lock().unwrap_or_else(|e| e.into_inner()) = kind;
        // Close to expiry (librespot handed back its own cached copy), this
        // is used once and asked for again next time; librespot renews it
        // itself shortly before it runs out
        let expires = Instant::now() + ttl;
        *cached = Some(Cached { token: token.clone(), expires });
        Ok(token)
    }

    fn invalidate(&self) {
        *self.cached.lock().unwrap_or_else(|e| e.into_inner()) = None;
        // librespot would hand the same token back: switch providers
        let mut kind = self.kind.lock().unwrap_or_else(|e| e.into_inner());
        *kind = if *kind == Kind::Keymaster { Kind::Login5 } else { Kind::Keymaster };
    }
}
