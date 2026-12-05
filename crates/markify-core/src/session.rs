//! The librespot session: logged in from the cached credentials, and kept
//! connected.
//!
//! The credentials live in librespot's credentials cache,
//! `~/Library/Application Support/markify/credentials.json` (made by
//! `librespot --enable-oauth --system-cache <that dir>`, or later by the
//! app's own OAuth flow). They are read by librespot and never printed,
//! logged or copied anywhere else.
//!
//! [`Session`] owns a small tokio runtime that librespot runs on, and a
//! supervisor thread that notices when the connection to Spotify's access
//! point drops and logs in again with backoff. Each reconnect bumps
//! [`Session::generation`], so holders of the old librespot session (the
//! player) know to switch to the new one.
//!
//! Connecting a session doesn't make Markify a Spotify Connect device and
//! doesn't touch the owner's playback on their other devices.

use crate::model::User;
use anyhow::{anyhow, Context, Result};
use librespot_core::authentication::Credentials;
use librespot_core::cache::Cache;
use librespot_core::config::SessionConfig as LibrespotConfig;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// Where things live on disk
#[derive(Clone, Debug)]
pub struct SessionConfig {
    /// librespot's credentials cache (`credentials.json`, `volume`)
    pub credentials_dir: PathBuf,
    /// librespot's own audio cache (the encrypted files as downloaded), or none
    pub audio_cache_dir: Option<PathBuf>,
    /// Cap on the audio cache, in bytes
    pub audio_cache_limit: u64,
}

impl Default for SessionConfig {
    fn default() -> Self {
        SessionConfig {
            credentials_dir: support_dir(),
            audio_cache_dir: Some(cache_dir().join("audio")),
            audio_cache_limit: 1024 * 1024 * 1024,
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// `~/Library/Application Support/markify` (`~/.config/markify` elsewhere)
pub fn support_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        home().join("Library/Application Support/markify")
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("markify")
    }
}

/// `~/Library/Caches/markify` (`~/.cache/markify` elsewhere)
pub fn cache_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        home().join("Library/Caches/markify")
    } else {
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".cache")).join("markify")
    }
}

/// How long a login waits for the account's attributes
const ATTRIBUTES_WAIT: Duration = Duration::from_secs(3);
/// How long the supervisor waits between checks of the connection
const CHECK_EVERY: Duration = Duration::from_secs(1);
/// Reconnect backoff: first wait, and the most it grows to
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(60);

/// A logged-in Spotify session. Cheap to clone; every clone is the same
/// session.
#[derive(Clone)]
pub struct Session {
    inner: Arc<Inner>,
}

struct Inner {
    /// Taken out (and shut down in the background) on drop
    runtime: Option<tokio::runtime::Runtime>,
    handle: tokio::runtime::Handle,
    config: SessionConfig,
    current: Mutex<librespot_core::Session>,
    /// Bumped on every successful reconnect
    generation: AtomicU64,
    /// Held while (re)connecting so only one login runs at a time
    connecting: Mutex<()>,
    closed: AtomicBool,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Ok(s) = self.current.get_mut() {
            if !s.is_invalid() {
                s.shutdown();
            }
        }
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }
}

impl Session {
    /// Log in with the cached credentials in [`support_dir`]
    pub fn connect_default() -> Result<Session> {
        Session::connect(SessionConfig::default())
    }

    /// Log in with the cached credentials in `config.credentials_dir`
    pub fn connect(config: SessionConfig) -> Result<Session> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("markify-net")
            .enable_all()
            .build()
            .context("starting the network runtime")?;
        let handle = runtime.handle().clone();
        let session = handle.block_on(login(&config))?;
        let inner = Arc::new(Inner {
            runtime: Some(runtime),
            handle,
            config,
            current: Mutex::new(session),
            generation: AtomicU64::new(0),
            connecting: Mutex::new(()),
            closed: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("markify-session".into())
            .spawn(move || supervise(weak))
            .context("starting the session supervisor")?;
        Ok(Session { inner })
    }

    /// The librespot session as it is now (it is replaced on reconnect)
    pub fn librespot(&self) -> librespot_core::Session {
        self.inner.current.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Bumped each time the session reconnects
    pub fn generation(&self) -> u64 {
        self.inner.generation.load(Ordering::Acquire)
    }

    pub fn is_connected(&self) -> bool {
        !self.librespot().is_invalid()
    }

    /// Reconnect now if the connection has dropped (blocks while logging in)
    pub fn ensure_connected(&self) -> Result<()> {
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(anyhow!("the session was shut down"));
        }
        if self.is_connected() {
            return Ok(());
        }
        reconnect(&self.inner)
    }

    /// Run a future on the session's runtime and wait for it. Don't call
    /// from inside that runtime.
    pub fn block_on<F: std::future::Future>(&self, future: F) -> F::Output {
        self.inner.handle.block_on(future)
    }

    pub fn handle(&self) -> &tokio::runtime::Handle {
        &self.inner.handle
    }

    /// The account's username (Spotify's id for it)
    pub fn username(&self) -> String {
        self.librespot().username()
    }

    /// What the access point says about the account. `name` is the username
    /// here; the Web API's `/me` has the display name.
    pub fn user(&self) -> User {
        let s = self.librespot();
        let country = s.country();
        User {
            id: s.username(),
            name: s.username(),
            country: (!country.is_empty()).then_some(country),
            product: s.get_user_attribute("type"),
        }
    }

    /// True for a Premium account (librespot can only stream with Premium)
    pub fn is_premium(&self) -> bool {
        self.librespot().get_user_attribute("type").as_deref() == Some("premium")
    }

    /// Log out of the access point and stop reconnecting
    pub fn shutdown(&self) {
        self.inner.closed.store(true, Ordering::Release);
        let s = self.librespot();
        if !s.is_invalid() {
            s.shutdown();
        }
    }
}

fn librespot_config() -> LibrespotConfig {
    // A stable device id (librespot derives its own from the device name
    // the same way), so Spotify sees one Markify rather than a new device
    // on every launch
    use sha1::{Digest, Sha1};
    let device_id = Sha1::digest(b"Markify").iter().map(|b| format!("{b:02x}")).collect();
    LibrespotConfig { device_id, ..Default::default() }
}

async fn login(config: &SessionConfig) -> Result<librespot_core::Session> {
    let cache = Cache::new(
        Some(config.credentials_dir.as_path()),
        Some(config.credentials_dir.as_path()),
        config.audio_cache_dir.as_deref(),
        config.audio_cache_dir.as_ref().map(|_| config.audio_cache_limit),
    )
    .map_err(|e| anyhow!("opening librespot's cache: {e}"))?;
    let credentials: Credentials = cache.credentials().ok_or_else(|| {
        anyhow!(
            "no cached Spotify credentials in {} (log in once with `librespot --enable-oauth --system-cache <that dir>`)",
            config.credentials_dir.display()
        )
    })?;
    let session = librespot_core::Session::new(librespot_config(), Some(cache));
    // `true`: if Spotify hands back refreshed credentials, librespot keeps
    // them in the same cache file (as its own CLI does)
    session.connect(credentials, true).await.map_err(|e| anyhow!("logging in to Spotify: {e}"))?;
    // The account's attributes (product, country) arrive in their own
    // packets just after login: wait briefly so callers see them
    let deadline = tokio::time::Instant::now() + ATTRIBUTES_WAIT;
    while (session.get_user_attribute("type").is_none() || session.country().is_empty())
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    log::info!("[session] connected");
    Ok(session)
}

fn reconnect(inner: &Inner) -> Result<()> {
    let _guard = inner.connecting.lock().unwrap_or_else(|e| e.into_inner());
    // Someone else may have reconnected while we waited
    if !inner.current.lock().unwrap_or_else(|e| e.into_inner()).is_invalid() {
        return Ok(());
    }
    let session = inner.handle.block_on(login(&inner.config))?;
    *inner.current.lock().unwrap_or_else(|e| e.into_inner()) = session;
    let generation = inner.generation.fetch_add(1, Ordering::AcqRel) + 1;
    log::info!("[session] reconnected (generation {generation})");
    Ok(())
}

/// Watch the connection; when it drops, log in again with backoff. Ends
/// when the session is shut down or dropped.
fn supervise(inner: Weak<Inner>) {
    let mut backoff = BACKOFF_MIN;
    let mut next_try = Instant::now();
    loop {
        std::thread::sleep(CHECK_EVERY);
        let Some(inner) = inner.upgrade() else { return };
        if inner.closed.load(Ordering::Acquire) {
            return;
        }
        let dropped = inner.current.lock().unwrap_or_else(|e| e.into_inner()).is_invalid();
        if !dropped {
            backoff = BACKOFF_MIN;
            continue;
        }
        if Instant::now() < next_try {
            continue;
        }
        log::warn!("[session] connection dropped; reconnecting");
        match reconnect(&inner) {
            Ok(()) => backoff = BACKOFF_MIN,
            Err(e) => {
                log::warn!("[session] reconnect failed ({e:#}); next try in {}s", backoff.as_secs());
                next_try = Instant::now() + backoff;
                backoff = (backoff * 2).min(BACKOFF_MAX);
            }
        }
    }
}
