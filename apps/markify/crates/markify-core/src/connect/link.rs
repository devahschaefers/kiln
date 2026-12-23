//! The wire under [`super::Connect`], behind a trait so tests and fixture
//! runs use [`super::fake::FakeSpotify`] and never talk to Spotify.
//!
//! [`LiveLink`] is the real one: librespot-core's dealer for pushes and
//! Markify's spclient for the writes (register, command, transfer, volume).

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
    /// `PUT /connect-state/v1/connect/volume/from/{from}/to/{to}`, 0..=65535
    fn set_volume(&self, from: &str, to: &str, volume: u16) -> Result<()>;
    /// `DELETE /connect-state/v1/devices/{device_id}`
    fn unregister(&self, device_id: &str) -> Result<()>;
    /// The signed-in account's username, for contexts spelled with it
    /// (Liked Songs is `spotify:user:<username>:collection`)
    fn username(&self) -> Option<String> {
        None
    }
}

/// A hidden observer's device id: `hobs_` and 35 hex digits (40 in all,
/// the length of a Connect device id), from `seed`
pub fn observer_id_from(seed: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    let hex: String = Sha1::digest(seed).iter().map(|b| format!("{b:02x}")).collect();
    format!("hobs_{}", &hex[..35])
}

/// The fixed id fixture runs and tests use (never the live app's or CLI's)
pub fn observer_id() -> String {
    observer_id_from(b"Markify controller")
}

/// Which program registers the controller: each has its own id, so one
/// quitting (its DELETE) never takes the other's controller off the account
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    App,
    Cli,
}

/// This install's controller id for `role`, kept in `dir` (the app's data
/// folder) and made once, at random, as Spotify's own clients keep one
/// stable id per install. Spotify then sees one controller per program,
/// not a new one per launch.
///
/// Two launches at once agree on one id (the file appears whole, or not at
/// all). A file that can't be read (no permission, a folder in its place)
/// is left as it is: this run uses an id kept in memory, the same for the
/// whole run, and says so in the log.
pub fn install_observer_id(dir: &std::path::Path, role: Role) -> String {
    let file = dir.join(match role {
        Role::App => "connect-controller-id",
        Role::Cli => "connect-controller-id-cli",
    });
    let valid = |s: &str| s.len() == 40 && s.starts_with("hobs_") && s[5..].chars().all(|c| c.is_ascii_hexdigit());
    let read = |file: &std::path::Path| std::fs::read(file).map(|b| String::from_utf8_lossy(&b).trim().to_string());
    let fresh = || observer_id_from(format!("{:?}-{}-{}-{}", std::time::SystemTime::now(), std::process::id(), super::command::command_id(), file.display()).as_bytes());
    let damaged = match read(&file) {
        Ok(id) if valid(&id) => return id,
        // Not an id: replaced below
        Ok(_) => true,
        // Unreadable, or not a file: leave it, and use one for this run
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return in_memory(role, &file, &e.to_string(), fresh),
        Err(_) => false,
    };
    let id = fresh();
    let tmp = file.with_extension(format!("tmp-{}-{}", std::process::id(), super::command::command_id()));
    let made = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&tmp, format!("{id}\n")));
    if let Err(e) = made {
        return in_memory(role, &file, &e.to_string(), || id.clone());
    }
    // A link appears whole and fails if another launch got there first;
    // a damaged file is replaced
    let placed = if damaged { std::fs::rename(&tmp, &file) } else { std::fs::hard_link(&tmp, &file).or_else(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => Err(e),
        _ => std::fs::rename(&tmp, &file),
    }) };
    let _ = std::fs::remove_file(&tmp);
    match placed {
        Ok(()) => id,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match read(&file) {
            Ok(theirs) if valid(&theirs) => theirs,
            _ => in_memory(role, &file, "another launch's id couldn't be read", || id.clone()),
        },
        Err(e) => in_memory(role, &file, &e.to_string(), || id.clone()),
    }
}

/// An id for this run only, when the file can't hold one
fn in_memory(role: Role, file: &std::path::Path, why: &str, make: impl FnOnce() -> String) -> String {
    static IDS: std::sync::Mutex<Vec<(Role, String)>> = std::sync::Mutex::new(Vec::new());
    let mut ids = IDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, id)) = ids.iter().find(|(r, _)| *r == role) {
        return id.clone();
    }
    let id = make();
    log::error!("[connect] can't keep the controller id in {} ({why}); using {id} for this run only", file.display());
    ids.push((role, id.clone()));
    id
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

    fn set_volume(&self, from: &str, to: &str, volume: u16) -> Result<()> {
        let (path, body) = volume_request(from, to, volume);
        expect_ok(self.spclient()?.connect_state(http::Method::PUT, &path, json_headers(), body.to_string().into_bytes())?, &path)
            .map(drop)
    }

    fn unregister(&self, device_id: &str) -> Result<()> {
        let path = format!("/connect-state/v1/devices/{device_id}");
        expect_ok(self.spclient()?.connect_state(http::Method::DELETE, &path, http::HeaderMap::new(), Vec::new())?, &path).map(drop)
    }
}

/// Another device's volume, as the path and JSON body of a PUT: the shape
/// Spotify's web player is understood to send. Not yet tried against
/// Spotify by Markify (see ISSUES.md).
pub fn volume_request(from: &str, to: &str, volume: u16) -> (String, Value) {
    (format!("/connect-state/v1/connect/volume/from/{from}/to/{to}"), serde_json::json!({ "volume": volume }))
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
        status => Err(Refused { status, path: path.to_string() }.into()),
    }
}

/// Spotify answered a write with an HTTP status that isn't success
#[derive(Debug)]
pub struct Refused {
    pub status: u16,
    pub path: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: HTTP {}", self.path, self.status)
    }
}

impl std::error::Error for Refused {}

/// Spotify itself answered (a 4xx, a 429): the network is there, whatever
/// it said. Anything else (no answer, a 5xx) may be the network.
pub fn answered(e: &anyhow::Error) -> bool {
    e.downcast_ref::<crate::api::RateLimited>().is_some() || e.downcast_ref::<Refused>().is_some_and(|r| (400..500).contains(&r.status))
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

    #[test]
    fn a_volume_request_names_both_devices() {
        let (path, body) = volume_request("hobs_me", "phone", 32_768);
        assert_eq!(path, "/connect-state/v1/connect/volume/from/hobs_me/to/phone");
        assert_eq!(body.to_string(), r#"{"volume":32768}"#);
    }

    #[test]
    fn the_app_and_the_cli_each_keep_their_own_id() {
        let dir = std::env::temp_dir().join(format!("markify-observer-{}-{}", std::process::id(), super::super::command::command_id()));
        let app = install_observer_id(&dir, Role::App);
        let cli = install_observer_id(&dir, Role::Cli);
        assert_ne!(app, cli);
        assert_ne!(app, observer_id(), "not the fixtures' id");
        for id in [&app, &cli] {
            assert!(id.starts_with("hobs_") && id.len() == 40 && id[5..].chars().all(|c| c.is_ascii_hexdigit()));
        }
        assert_eq!(install_observer_id(&dir, Role::App), app, "kept across launches");
        assert_eq!(install_observer_id(&dir, Role::Cli), cli);
        // Another install (another folder) has another id
        let other = dir.join("other");
        assert_ne!(install_observer_id(&other, Role::App), app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The tester's file troubles (2026-12-06): a damaged file is replaced
    /// once; one that can't be read, or a folder in its place, is left
    /// alone and the run keeps one id; two launches at once agree
    #[test]
    fn the_controller_id_survives_file_trouble() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("markify-ids-{}-{}", std::process::id(), super::super::command::command_id()));
        let valid = |s: &str| s.len() == 40 && s.starts_with("hobs_") && s[5..].chars().all(|c| c.is_ascii_hexdigit());
        let file = |d: &std::path::Path| d.join("connect-controller-id");
        // Damaged: replaced, then kept
        let d = base.join("corrupt");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(file(&d), b"\xff\xfe garbage\n").unwrap();
        let a = install_observer_id(&d, Role::App);
        assert!(valid(&a));
        assert_eq!(install_observer_id(&d, Role::App), a);
        // Line ends and spaces around a good id
        let d = base.join("crlf");
        std::fs::create_dir_all(&d).unwrap();
        let id = observer_id_from(b"x");
        std::fs::write(file(&d), format!("  {id}\r\n")).unwrap();
        assert_eq!(install_observer_id(&d, Role::App), id);
        // A folder where the file goes: left alone, one id for the run
        let d = base.join("isdir");
        std::fs::create_dir_all(file(&d)).unwrap();
        let a = install_observer_id(&d, Role::App);
        assert!(valid(&a));
        assert_eq!(install_observer_id(&d, Role::App), a, "the same for the whole run");
        assert!(file(&d).is_dir(), "left as it is");
        // Can't be read, in a read-only folder: left alone too
        let d = base.join("noperm");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(file(&d), format!("{id}\n")).unwrap();
        std::fs::set_permissions(file(&d), std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o500)).unwrap();
        let b = install_observer_id(&d, Role::App);
        assert!(valid(&b));
        assert_eq!(install_observer_id(&d, Role::App), b);
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(file(&d), std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read_to_string(file(&d)).unwrap().trim(), id, "untouched");
        // Two launches at once
        for _ in 0..20 {
            let d = base.join(format!("race-{}", super::super::command::command_id()));
            let (d1, d2) = (d.clone(), d.clone());
            let h1 = std::thread::spawn(move || install_observer_id(&d1, Role::Cli));
            let h2 = std::thread::spawn(move || install_observer_id(&d2, Role::Cli));
            let (x, y) = (h1.join().unwrap(), h2.join().unwrap());
            assert_eq!(x, y, "one id");
            assert_eq!(std::fs::read_to_string(file(&d).with_file_name("connect-controller-id-cli")).unwrap().trim(), x);
            let leftovers = std::fs::read_dir(&d).unwrap().count();
            assert_eq!(leftovers, 1, "no temporary files left");
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
