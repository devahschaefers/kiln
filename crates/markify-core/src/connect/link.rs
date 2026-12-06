//! The wire under [`super::Connect`], behind a trait so tests and fixture
//! runs use [`super::fake::FakeSpotify`] and never talk to Spotify.
//!
//! [`LiveLink`] is the real one: librespot-core's dealer for pushes and
//! Markify's spclient for the three writes (register, command, transfer).

use crate::session::Session;
use anyhow::{anyhow, Result};
use librespot_protocol::connect as pb;
use librespot_protocol::devices::DeviceType;
use protobuf::{EnumOrUnknown, Message, MessageField};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the push channel says
#[derive(Clone, Debug, PartialEq)]
pub enum Push {
    /// The dealer (re)connected under this id: register again with it
    /// (`hm://pusher/v1/connections/`, header `Spotify-Connection-Id`)
    ConnectionId(String),
    /// A `ClusterUpdate`, as bytes (`hm://connect-state/v1/cluster`)
    Cluster(Vec<u8>),
    /// The channel is gone (the session dropped); open a new one
    Closed(String),
}

/// One open push channel. Dropping it closes the channel.
pub struct Channel {
    pub pushes: Receiver<Push>,
    /// Set when the receiver is done with it
    pub closed: Arc<AtomicBool>,
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

pub trait Link: Send + Sync + 'static {
    /// Open the push channel. The first push is a [`Push::ConnectionId`].
    fn open(&self) -> Result<Channel>;
    /// `PUT /connect-state/v1/devices/{device_id}` with a `PutStateRequest`
    /// (protobuf); answers with the `Cluster` (protobuf)
    fn register(&self, connection_id: &str, device_id: &str, request: &[u8]) -> Result<Vec<u8>>;
    /// `POST /connect-state/v1/player/command/from/{from}/to/{to}`
    fn command(&self, from: &str, to: &str, body: &Value) -> Result<()>;
    /// `POST /connect-state/v1/connect/transfer/from/{from}/to/{to}`
    fn transfer(&self, from: &str, to: &str, body: &Value) -> Result<()>;
    /// `DELETE /connect-state/v1/devices/{device_id}`
    fn unregister(&self, device_id: &str) -> Result<()>;
    /// The signed-in account's username, for contexts spelled with it
    /// (Liked Songs is `spotify:user:<username>:collection`)
    fn username(&self) -> Option<String> {
        None
    }
}

/// The hidden observer's device id: `hobs_` and 35 hex digits (40 in all,
/// the length of a Connect device id), stable across launches so Spotify
/// sees one controller, not a new one per launch
pub fn observer_id() -> String {
    use sha1::{Digest, Sha1};
    let hex: String = Sha1::digest(b"Markify controller").iter().map(|b| format!("{b:02x}")).collect();
    format!("hobs_{}", &hex[..35])
}

/// The registration, as Spotify's web player sends it while it only
/// watches: a hidden observer that can't be a player and wants the full
/// player state (next and previous tracks included).
///
/// ```text
/// PUT {spclient}/connect-state/v1/devices/hobs_<35 hex>
/// x-spotify-connection-id: <from hm://pusher/v1/connections/>
/// content-type: application/x-protobuf
///
/// PutStateRequest {
///   member_type: CONNECT_STATE,
///   put_state_reason: NEW_DEVICE,
///   device: { device_info: { capabilities: {
///     can_be_player: false, hidden: true, needs_full_player_state: true } } }
/// }
/// ```
///
/// The web player sends the same capabilities as JSON (and gets JSON
/// back); this sends them as protobuf, as librespot-connect does for its
/// own device (`state.rs` `ConnectState::new`, lines 137-212, sent through
/// core `spclient.rs` `put_connect_state_request`, line 552). The answer
/// is the `Cluster`. Nothing here can play, so Spotify never picks Markify
/// as a target, and it never shows in a device picker.
pub fn observer_request() -> pb::PutStateRequest {
    let capabilities = pb::Capabilities { can_be_player: false, hidden: true, needs_full_player_state: true, ..Default::default() };
    let device_info = pb::DeviceInfo {
        capabilities: MessageField::some(capabilities),
        device_type: EnumOrUnknown::new(DeviceType::OBSERVER),
        ..Default::default()
    };
    pb::PutStateRequest {
        member_type: EnumOrUnknown::new(pb::MemberType::CONNECT_STATE),
        put_state_reason: EnumOrUnknown::new(pb::PutStateReason::NEW_DEVICE),
        device: MessageField::some(pb::Device { device_info: MessageField::some(device_info), ..Default::default() }),
        ..Default::default()
    }
}

pub fn observer_request_bytes() -> Vec<u8> {
    observer_request().write_to_bytes().unwrap_or_default()
}

/// Gets Markify's session (logging in the first time; blocking)
pub type GetSession = Box<dyn Fn() -> Result<Session> + Send + Sync>;

/// The real link, over Markify's session
pub struct LiveLink {
    session: GetSession,
    /// The librespot session whose dealer was started (one start per
    /// session: librespot's `DealerManager::start` takes its builder)
    started: Mutex<Option<String>>,
}

impl LiveLink {
    pub fn new(session: Session) -> LiveLink {
        LiveLink::lazy(Box::new(move || Ok(session.clone())))
    }

    /// Logs in when first opened (the app's session is made on demand)
    pub fn lazy(session: GetSession) -> LiveLink {
        LiveLink { session, started: Mutex::new(None) }
    }

    fn spclient(&self) -> Result<crate::api::spclient::Spclient> {
        Ok(crate::api::spclient::Spclient::new((self.session)()?))
    }
}

/// The dealer's paths (librespot-connect `spirc.rs` lines 176-182)
const CONNECTIONS: &str = "hm://pusher/v1/connections/";
const CLUSTER: &str = "hm://connect-state/v1/cluster";

impl Link for LiveLink {
    fn username(&self) -> Option<String> {
        (self.session)().ok().map(|s| s.username()).filter(|u| !u.is_empty())
    }

    fn open(&self) -> Result<Channel> {
        use futures_util::StreamExt;
        use librespot_core::dealer::protocol::{Message as DealerMessage, PayloadValue};
        let markify = (self.session)()?;
        markify.ensure_connected()?;
        let s = markify.librespot();
        let (tx, rx) = channel();
        let closed = Arc::new(AtomicBool::new(false));
        let already = self.started.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(s.session_id().as_str());
        let session = s.clone();
        let stop = closed.clone();
        let started = markify.block_on(async move {
            // Listen before the dealer starts: the connection id is its first message
            let mut ids = session.dealer().listen_for(CONNECTIONS, |m: DealerMessage| {
                m.headers.get("Spotify-Connection-Id").cloned().ok_or_else(|| librespot_core::Error::invalid_argument("no connection id"))
            })?;
            let mut clusters = session.dealer().listen_for(CLUSTER, |m: DealerMessage| match m.payload {
                PayloadValue::Raw(bytes) => Ok(bytes),
                _ => Err(librespot_core::Error::invalid_argument("a cluster update that isn't protobuf")),
            })?;
            if already {
                // Opened again on the same session: the id came long ago
                let id = session.connection_id();
                if !id.is_empty() {
                    let _ = tx.send(Push::ConnectionId(id));
                }
            } else {
                session.dealer().start().await?;
            }
            tokio::spawn(async move {
                let mut check = tokio::time::interval(Duration::from_secs(1));
                loop {
                    tokio::select! {
                        id = ids.next() => match id {
                            Some(Ok(id)) => {
                                session.set_connection_id(&id);
                                if tx.send(Push::ConnectionId(id)).is_err() { break }
                            }
                            Some(Err(e)) => log::warn!("[connect] connection id: {e}"),
                            None => { let _ = tx.send(Push::Closed("the dealer stopped".into())); break }
                        },
                        c = clusters.next() => match c {
                            Some(Ok(bytes)) => if tx.send(Push::Cluster(bytes)).is_err() { break },
                            Some(Err(e)) => log::warn!("[connect] cluster update: {e}"),
                            None => { let _ = tx.send(Push::Closed("the dealer stopped".into())); break }
                        },
                        _ = check.tick() => {
                            if stop.load(Ordering::Relaxed) { break }
                            if session.is_invalid() {
                                let _ = tx.send(Push::Closed("the session dropped".into()));
                                break;
                            }
                        }
                    }
                }
            });
            Ok::<_, librespot_core::Error>(())
        });
        match started {
            Ok(()) => {
                *self.started.lock().unwrap_or_else(|e| e.into_inner()) = Some(s.session_id());
                Ok(Channel { pushes: rx, closed })
            }
            Err(e) => {
                // The builder is spent either way: this session can't start
                // a dealer again, so the next open needs a fresh session
                *self.started.lock().unwrap_or_else(|e| e.into_inner()) = Some(s.session_id());
                Err(anyhow!("starting the dealer: {e}"))
            }
        }
    }

    fn register(&self, connection_id: &str, device_id: &str, request: &[u8]) -> Result<Vec<u8>> {
        let mut headers = http::HeaderMap::new();
        headers.insert("x-spotify-connection-id", http::HeaderValue::from_str(connection_id)?);
        headers.insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("application/x-protobuf"));
        headers.insert(http::header::ACCEPT, http::HeaderValue::from_static("application/x-protobuf"));
        let path = format!("/connect-state/v1/devices/{device_id}");
        expect_ok(self.spclient()?.connect_state(http::Method::PUT, &path, headers, request.to_vec())?, &path)
    }

    fn command(&self, from: &str, to: &str, body: &Value) -> Result<()> {
        let path = format!("/connect-state/v1/player/command/from/{from}/to/{to}");
        expect_ok(self.spclient()?.connect_state(http::Method::POST, &path, json_headers(), body.to_string().into_bytes())?, &path)
            .map(drop)
    }

    fn transfer(&self, from: &str, to: &str, body: &Value) -> Result<()> {
        let path = format!("/connect-state/v1/connect/transfer/from/{from}/to/{to}");
        expect_ok(self.spclient()?.connect_state(http::Method::POST, &path, json_headers(), body.to_string().into_bytes())?, &path)
            .map(drop)
    }

    fn unregister(&self, device_id: &str) -> Result<()> {
        let path = format!("/connect-state/v1/devices/{device_id}");
        expect_ok(self.spclient()?.connect_state(http::Method::DELETE, &path, http::HeaderMap::new(), Vec::new())?, &path).map(drop)
    }
}

fn json_headers() -> http::HeaderMap {
    let mut h = http::HeaderMap::new();
    h.insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("application/json"));
    h
}

fn expect_ok(res: crate::api::http::Response, path: &str) -> Result<Vec<u8>> {
    match res.status {
        200..=299 => Ok(res.body),
        429 => Err(crate::api::RateLimited { retry_after: res.retry_after.unwrap_or(Duration::from_secs(5)) }.into()),
        status => Err(anyhow!("{path}: HTTP {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_observer_is_hidden_and_cant_play() {
        let r = pb::PutStateRequest::parse_from_bytes(&observer_request_bytes()).unwrap();
        assert_eq!(r.member_type.enum_value(), Ok(pb::MemberType::CONNECT_STATE));
        assert_eq!(r.put_state_reason.enum_value(), Ok(pb::PutStateReason::NEW_DEVICE));
        let info = r.device.device_info.as_ref().unwrap();
        let caps = info.capabilities.as_ref().unwrap();
        assert!(caps.hidden && !caps.can_be_player && caps.needs_full_player_state);
        assert!(!caps.is_controllable && !caps.supports_command_request, "nothing can command it");
        assert!(!info.can_play);
        assert!(r.device.player_state.is_none());
        let id = observer_id();
        assert!(id.starts_with("hobs_") && id.len() == 40);
        assert_eq!(id, observer_id(), "stable");
    }
}
