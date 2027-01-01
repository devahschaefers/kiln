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
use std::sync::atomic::{AtomicU64, Ordering};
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
    /// Ends the session for good, even while it's still logging in
    pub closer: Closer,
}

/// Ends a [`Session`] for good (sign-out). Kept apart from the session so a
/// first login still on its way can be ended too: librespot writes the
/// credentials file at the end of a login, and one that finished after the
/// file was deleted would put it back. A login that sees this closed is
/// dropped where it stands.
#[derive(Clone, Debug)]
pub struct Closer(Arc<tokio::sync::watch::Sender<bool>>);

impl Default for Closer {
    fn default() -> Self {
        Closer(Arc::new(tokio::sync::watch::channel(false).0))
    }
}

impl Closer {
    pub fn close(&self) {
        self.0.send_replace(true);
    }

    pub fn is_closed(&self) -> bool {
        *self.0.borrow()
    }

    /// `work`, or an error as soon as this is closed (`work` is dropped)
    pub(crate) async fn unless_closed<T>(&self, work: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        let mut closed = self.0.subscribe();
        tokio::select! {
            biased;
            _ = closed.wait_for(|c| *c) => Err(anyhow!("the session was shut down")),
            done = work => done,
        }
    }
}

impl Default for SessionConfig {
    fn default() -> Self {
        SessionConfig {
            credentials_dir: support_dir(),
            audio_cache_dir: Some(cache_dir().join("audio")),
            audio_cache_limit: 1024 * 1024 * 1024,
            closer: Closer::default(),
        }
    }
}

/// Markify's folders: `markify` for data and caches, `Markify` for logs
pub const DIRS: kiln_core::dirs::AppDirs = kiln_core::dirs::AppDirs::new("markify").logs_name("Markify");

/// `~/Library/Application Support/markify` (`~/.config/markify` elsewhere)
pub fn support_dir() -> PathBuf {
    DIRS.data_dir()
}

/// `~/Library/Caches/markify` (`~/.cache/markify` elsewhere)
pub fn cache_dir() -> PathBuf {
    DIRS.cache_dir()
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
        let session = handle.block_on(config.closer.unless_closed(login(&config)))?;
        let inner = Arc::new(Inner {
            runtime: Some(runtime),
            handle,
            config,
            current: Mutex::new(session),
            generation: AtomicU64::new(0),
            connecting: Mutex::new(()),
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
        if self.inner.config.closer.is_closed() {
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

    /// Log out of the access point and never connect again. Once this
    /// returns, no login is running and none can start, so nothing writes
    /// the credentials file any more.
    pub fn shutdown(&self) {
        self.inner.config.closer.close();
        // A reconnect on its way gives up now; wait until it has
        let _guard = self.inner.connecting.lock().unwrap_or_else(|e| e.into_inner());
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
    let session = inner.handle.block_on(inner.config.closer.unless_closed(login(&inner.config)))?;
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
        if inner.config.closer.is_closed() {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    /// A login that ends by writing the credentials file, as librespot's does
    async fn slow_login(file: PathBuf) -> Result<()> {
        tokio::time::sleep(Duration::from_millis(150)).await;
        std::fs::write(file, "{}")?;
        Ok(())
    }

    #[test]
    fn a_login_on_its_way_at_sign_out_never_writes_the_credentials() {
        let file = std::env::temp_dir().join(format!("markify-closer-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let closer = Closer::default();
        let other = closer.clone();
        let started = Instant::now();
        let ended = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            other.close();
        });
        let e = block_on(closer.unless_closed(slow_login(file.clone()))).unwrap_err();
        assert!(e.to_string().contains("shut down"));
        assert!(started.elapsed() < Duration::from_millis(140), "given up at once, not after the login");
        ended.join().unwrap();
        // Nor does one that starts later
        assert!(block_on(closer.unless_closed(slow_login(file.clone()))).is_err());
        std::thread::sleep(Duration::from_millis(200));
        assert!(!file.exists());
        // An open one lets the login through
        block_on(Closer::default().unless_closed(slow_login(file.clone()))).unwrap();
        assert!(file.exists());
        let _ = std::fs::remove_file(&file);
    }
}
