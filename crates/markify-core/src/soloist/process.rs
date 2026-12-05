//! Running Soloist: hand it the API key, start it with a private data
//! directory and a loopback WebSocket on a free port, find the port in
//! `ws.port`, and restart it when it crashes.
//!
//! Exit codes (soloist 2.0): 0 normal, 1 general failure (bad arguments,
//! missing key, data directory in use, ...), 10 build expired. An expired
//! build or a key problem stops the supervisor until [`Supervisor::retry`].

use super::keychain::KeySource;
use anyhow::{anyhow, bail, Context, Result};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Soloist's exit code for an expired build
pub const EXIT_EXPIRED: i32 = 10;
/// Builds work this long after their build date
pub const LIFETIME_DAYS: i64 = 90;

const PORT_WAIT: Duration = Duration::from_secs(20);
const STOP_WAIT: Duration = Duration::from_secs(4);
const LOG_LINES: usize = 200;
/// More crashes than this within [`CRASH_WINDOW`] and it stops trying
const CRASH_LIMIT: usize = 5;
const CRASH_WINDOW: Duration = Duration::from_secs(120);

#[derive(Clone)]
pub struct ProcessConfig {
    pub bin: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub device_name: String,
    /// 0-100, Soloist's own volume when it starts
    pub initial_volume: u8,
    /// Soloist's audio cache (MB; 0 = no limit, else at least 100)
    pub cache_mb: u32,
    pub keys: Arc<dyn KeySource>,
}

impl ProcessConfig {
    /// Markify's defaults: its own folders, the Keychain, volume 0
    pub fn markify(bin: PathBuf) -> ProcessConfig {
        ProcessConfig {
            bin,
            data_dir: super::data_dir(),
            cache_dir: super::cache_dir(),
            device_name: super::DEVICE_NAME.into(),
            initial_volume: 0,
            cache_mb: 1024,
            keys: Arc::new(super::keychain::Keychain),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Health {
    Starting,
    Running {
        port: u16,
        pid: u32,
    },
    /// No key in the Keychain, or Soloist didn't accept it
    NeedsKey(String),
    /// The build is past its 90 days
    Expired,
    /// Gave up (keeps crashing, can't start)
    Failed(String),
    Stopped,
}

impl Health {
    /// Waiting for the owner (or a newer build), not for time
    pub fn is_stuck(&self) -> bool {
        matches!(self, Health::NeedsKey(_) | Health::Expired | Health::Failed(_))
    }

    /// What to tell the owner
    pub fn message(&self) -> String {
        match self {
            Health::Starting => "Soloist is starting".into(),
            Health::Running { .. } => "Soloist is running".into(),
            Health::NeedsKey(why) => format!("Set up playback: {why} (run `markify-cli playback setup`)"),
            Health::Expired => format!(
                "Soloist's build expired (builds last {LIFETIME_DAYS} days): run `markify-cli playback update`, or download the new one from {}",
                super::DOWNLOAD_PAGE
            ),
            Health::Failed(why) => format!("Soloist isn't working: {why}"),
            Health::Stopped => "Soloist is stopped".into(),
        }
    }
}

/// `soloist --version`, e.g. "soloist 2.0.0.5 build 1796407327 (20261204) (g9ed23c064a) (macos/aarch64)"
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub text: String,
    /// The build date (y, m, d)
    pub built: Option<(i32, u32, u32)>,
}

impl Version {
    pub fn parse(text: &str) -> Version {
        let built = text.split(['(', ')']).map(str::trim).find_map(|part| {
            if part.len() != 8 || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let (y, m, d) = (part[..4].parse().ok()?, part[4..6].parse().ok()?, part[6..].parse().ok()?);
            ((1..=12).contains(&m) && (1..=31).contains(&d)).then_some((y, m, d))
        });
        Version { text: text.trim().to_string(), built }
    }

    /// Days left before it expires (negative: expired that long ago)
    pub fn days_left(&self, today: (i32, u32, u32)) -> Option<i64> {
        let (y, m, d) = self.built?;
        Some(days_from_civil(y, m, d) + LIFETIME_DAYS - days_from_civil(today.0, today.1, today.2))
    }
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm)
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Today's date (UTC)
pub fn today() -> (i32, u32, u32) {
    let days =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86_400).unwrap_or(0)
            as i64;
    // Inverse of days_from_civil
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = (yoe + era * 400 + if m <= 2 { 1 } else { 0 }) as i32;
    (y, m, d)
}

pub fn version(bin: &Path) -> Result<Version> {
    let out = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("run {}", bin.display()))?;
    if out.status.code() == Some(EXIT_EXPIRED) {
        bail!("this Soloist build has expired");
    }
    Ok(Version::parse(&String::from_utf8_lossy(&out.stdout)))
}

/// Make a directory only this user can read
fn private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// Hand Soloist the key over stdin (`soloist setup-api-key`): it never
/// appears on a command line, in a log or in Markify's files
pub fn provision_key(bin: &Path, data_dir: &Path, key: &str) -> Result<()> {
    private_dir(data_dir)?;
    let mut child = Command::new(bin)
        .arg("setup-api-key")
        .arg("--data-dir")
        .arg(data_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("run {}", bin.display()))?;
    {
        let mut stdin = child.stdin.take().expect("piped");
        stdin.write_all(key.trim().as_bytes())?;
        stdin.write_all(b"\n")?;
    }
    let out = child.wait_with_output()?;
    if out.status.code() == Some(EXIT_EXPIRED) {
        bail!("expired");
    }
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        bail!("soloist setup-api-key failed ({}): {}", out.status, said.trim());
    }
    Ok(())
}

fn alive(pid: u32) -> bool {
    // Signal 0: does it exist (and is it ours to signal)?
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

fn signal(pid: u32, sig: libc::c_int) {
    unsafe {
        libc::kill(pid as libc::pid_t, sig);
    }
}

/// A Soloist left running on our data directory (Markify crashed): stop it,
/// or the new one can't take the directory
fn stop_leftover(data_dir: &Path) {
    let Ok(text) = std::fs::read_to_string(data_dir.join("soloist.pid")) else { return };
    let Ok(pid) = text.trim().parse::<u32>() else { return };
    if pid == std::process::id() || !alive(pid) {
        return;
    }
    // Only if it really is a soloist
    let comm = Command::new("ps").args(["-p", &pid.to_string(), "-o", "comm="]).output();
    let is_soloist = comm.map(|o| String::from_utf8_lossy(&o.stdout).trim().ends_with("soloist")).unwrap_or(false);
    if !is_soloist {
        return;
    }
    log::warn!("[soloist] stopping a leftover soloist (pid {pid}) on Markify's data directory");
    signal(pid, libc::SIGTERM);
    let until = Instant::now() + STOP_WAIT;
    while alive(pid) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    if alive(pid) {
        signal(pid, libc::SIGKILL);
    }
}

struct State {
    health: Health,
    pid: Option<u32>,
    log: VecDeque<String>,
    expires_in_days: Option<i64>,
    /// Bumped by retry(): start again after a stuck state
    retries: u64,
}

struct Inner {
    config: ProcessConfig,
    state: Mutex<State>,
    changed: Condvar,
    stop: AtomicBool,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// Keeps one Soloist running. Clones share it; [`Supervisor::shutdown`],
/// or dropping the last clone, stops it.
#[derive(Clone)]
pub struct Supervisor {
    handle: Arc<Handle>,
}

/// Dropping the last one stops Soloist
struct Handle {
    inner: Arc<Inner>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.inner.shutdown();
    }
}

impl Supervisor {
    pub fn start(config: ProcessConfig) -> Supervisor {
        let inner = Arc::new(Inner {
            config,
            state: Mutex::new(State {
                health: Health::Starting,
                pid: None,
                log: VecDeque::new(),
                expires_in_days: None,
                retries: 0,
            }),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
            thread: Mutex::new(None),
        });
        let thread_inner = inner.clone();
        let handle = std::thread::Builder::new()
            .name("markify-soloist".into())
            .spawn(move || supervise(thread_inner))
            .expect("spawn the Soloist supervisor");
        *inner.thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        Supervisor { handle: Arc::new(Handle { inner }) }
    }

    fn inner(&self) -> &Arc<Inner> {
        &self.handle.inner
    }

    pub fn health(&self) -> Health {
        self.inner().lock().health.clone()
    }

    pub fn port(&self) -> Option<u16> {
        match self.health() {
            Health::Running { port, .. } => Some(port),
            _ => None,
        }
    }

    /// Wait until the health isn't `last` any more (or the timeout)
    pub fn wait_change(&self, last: &Health, timeout: Duration) -> Health {
        let until = Instant::now() + timeout;
        let mut s = self.inner().lock();
        while s.health == *last && !self.inner().stop.load(Ordering::Relaxed) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            s = self.inner().changed.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        s.health.clone()
    }

    /// Wait for Running or a stuck state
    pub fn wait_ready(&self, timeout: Duration) -> Health {
        let until = Instant::now() + timeout;
        loop {
            let h = self.health();
            if matches!(h, Health::Running { .. }) || h.is_stuck() || h == Health::Stopped {
                return h;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return h;
            }
            self.wait_change(&h, left);
        }
    }

    /// Try again after the key was set up or the binary updated
    pub fn retry(&self) {
        let mut s = self.inner().lock();
        s.retries += 1;
        drop(s);
        self.inner().changed.notify_all();
    }

    /// The last lines Soloist printed (no key in them: it's never on its
    /// command line, and Soloist doesn't print it)
    pub fn recent_log(&self) -> Vec<String> {
        self.inner().lock().log.iter().cloned().collect()
    }

    /// From Soloist's startup line "client expires in N days"
    pub fn expires_in_days(&self) -> Option<i64> {
        self.inner().lock().expires_in_days
    }

    pub fn shutdown(&self) {
        self.inner().shutdown();
    }
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(&self, health: Health) {
        let mut s = self.lock();
        if s.health != health {
            log::info!("[soloist] {health:?}");
            s.health = health;
            drop(s);
            self.changed.notify_all();
        }
    }

    fn shutdown(&self) {
        if self.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        self.changed.notify_all();
        let handle = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = handle {
            if h.thread().id() != std::thread::current().id() {
                let _ = h.join();
            }
        }
    }

    /// Sleep, waking early for a stop (true: stopping)
    fn pause(&self, d: Duration) -> bool {
        let until = Instant::now() + d;
        let mut s = self.lock();
        while !self.stop.load(Ordering::Relaxed) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            s = self.changed.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        true
    }

    /// Stuck: wait for retry() or stop (true: stopping)
    fn wait_retry(&self) -> bool {
        let mut s = self.lock();
        let seen = s.retries;
        while !self.stop.load(Ordering::Relaxed) && s.retries == seen {
            s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        self.stop.load(Ordering::Relaxed)
    }
}

/// How one run of the daemon ended
enum Ended {
    Stopping,
    Exited(Option<i32>, Vec<String>),
}

fn supervise(inner: Arc<Inner>) {
    let mut crashes: VecDeque<Instant> = VecDeque::new();
    let mut backoff = Duration::from_secs(1);
    loop {
        if inner.stop.load(Ordering::Relaxed) {
            inner.set(Health::Stopped);
            return;
        }
        inner.set(Health::Starting);
        let c = inner.config.clone();
        let Some(key) = c.keys.key() else {
            inner.set(Health::NeedsKey("no Soloist API key in the Keychain yet".into()));
            if inner.wait_retry() {
                inner.set(Health::Stopped);
                return;
            }
            continue;
        };
        if let Err(e) = provision_key(&c.bin, &c.data_dir, &key) {
            let msg = format!("{e:#}");
            inner.set(if msg.contains("expired") { Health::Expired } else { Health::Failed(msg) });
            if inner.wait_retry() {
                inner.set(Health::Stopped);
                return;
            }
            continue;
        }
        drop(key);
        let ended = run_once(&inner);
        match ended {
            Ended::Stopping => {
                inner.set(Health::Stopped);
                return;
            }
            Ended::Exited(code, tail) => {
                let last = tail.last().cloned().unwrap_or_default();
                let stuck = match code {
                    Some(EXIT_EXPIRED) => Some(Health::Expired),
                    Some(1) if tail.iter().any(|l| l.to_ascii_lowercase().contains("api key")) => {
                        Some(Health::NeedsKey(format!("Soloist didn't accept the API key ({last})")))
                    }
                    Some(1) if tail.iter().any(|l| l.contains("already") || l.contains("in use")) => {
                        Some(Health::Failed(last.clone()))
                    }
                    _ => None,
                };
                if let Some(h) = stuck {
                    inner.set(h);
                    if inner.wait_retry() {
                        inner.set(Health::Stopped);
                        return;
                    }
                    crashes.clear();
                    backoff = Duration::from_secs(1);
                    continue;
                }
                // A crash: try again, slower each time, and give up when it keeps happening
                let now = Instant::now();
                crashes.push_back(now);
                while crashes.front().is_some_and(|t| now.duration_since(*t) > CRASH_WINDOW) {
                    crashes.pop_front();
                }
                log::warn!("[soloist] exited ({code:?}): {last}");
                if crashes.len() > CRASH_LIMIT {
                    inner.set(Health::Failed(format!("it keeps stopping (exit {code:?}): {last}")));
                    if inner.wait_retry() {
                        inner.set(Health::Stopped);
                        return;
                    }
                    crashes.clear();
                    backoff = Duration::from_secs(1);
                    continue;
                }
                inner.set(Health::Starting);
                if inner.pause(backoff) {
                    inner.set(Health::Stopped);
                    return;
                }
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }
}

/// Start the daemon once and wait for it to end
fn run_once(inner: &Arc<Inner>) -> Ended {
    let c = &inner.config;
    if let Err(e) = private_dir(&c.data_dir).and_then(|_| private_dir(&c.cache_dir)) {
        return Ended::Exited(None, vec![format!("{e:#}")]);
    }
    stop_leftover(&c.data_dir);
    let port_file = c.data_dir.join("ws.port");
    let _ = std::fs::remove_file(&port_file);
    let _ = std::fs::remove_file(c.data_dir.join("ws.addr"));
    let mut cmd = Command::new(&c.bin);
    cmd.arg("--device-name")
        .arg(&c.device_name)
        .arg("--data-dir")
        .arg(&c.data_dir)
        .arg("--cache-dir")
        .arg(&c.cache_dir)
        .arg("--cache-size")
        .arg(c.cache_mb.to_string())
        .arg("--initial-volume")
        .arg(c.initial_volume.min(100).to_string())
        .arg("--ws")
        .arg("127.0.0.1:0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Ended::Exited(None, vec![format!("couldn't start {}: {e}", c.bin.display())]),
    };
    let pid = child.id();
    inner.lock().pid = Some(pid);
    let tail = Arc::new(Mutex::new(Vec::<String>::new()));
    for stream in [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as _),
    ]
    .into_iter()
    .flatten()
    {
        let (weak, tail) = (Arc::downgrade(inner), tail.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(|l| l.ok()) {
                log::debug!("[soloist] {line}");
                if let Some(days) = line
                    .split("expires in ")
                    .nth(1)
                    .and_then(|r| r.split_whitespace().next())
                    .and_then(|n| n.parse().ok())
                {
                    if let Some(i) = weak.upgrade() {
                        i.lock().expires_in_days = Some(days);
                    }
                }
                if let Some(i) = weak.upgrade() {
                    let mut s = i.lock();
                    s.log.push_back(line.clone());
                    while s.log.len() > LOG_LINES {
                        s.log.pop_front();
                    }
                }
                let mut t = tail.lock().unwrap_or_else(|e| e.into_inner());
                t.push(line);
                if t.len() > 20 {
                    t.remove(0);
                }
            }
        });
    }
    // Wait for the port, the end, or a stop
    let started = Instant::now();
    let mut running = false;
    loop {
        if inner.stop.load(Ordering::Relaxed) {
            terminate(&mut child);
            return Ended::Stopping;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                // Let the readers catch the last lines
                std::thread::sleep(Duration::from_millis(100));
                let tail = tail.lock().unwrap_or_else(|e| e.into_inner()).clone();
                inner.lock().pid = None;
                return Ended::Exited(status.code(), tail);
            }
            Ok(None) => {}
            Err(e) => return Ended::Exited(None, vec![format!("{e}")]),
        }
        if !running {
            if let Some(port) = std::fs::read_to_string(&port_file).ok().and_then(|p| p.trim().parse::<u16>().ok()) {
                running = true;
                inner.set(Health::Running { port, pid });
            } else if started.elapsed() > PORT_WAIT {
                log::warn!("[soloist] no ws.port after {PORT_WAIT:?}; restarting it");
                terminate(&mut child);
                return Ended::Exited(None, vec!["Soloist didn't open its WebSocket port".into()]);
            }
        }
        std::thread::sleep(Duration::from_millis(if running { 200 } else { 50 }));
    }
}

/// SIGTERM (Soloist cleans up its runtime files), then SIGKILL
fn terminate(child: &mut Child) {
    signal(child.id(), libc::SIGTERM);
    let until = Instant::now() + STOP_WAIT;
    while Instant::now() < until {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Download the official macOS build into Markify's folder (the owner's
/// own copy; never redistributed) and return the binary's path
pub fn install_official(dest: &Path) -> Result<PathBuf> {
    let dir = dest.join("bin");
    std::fs::create_dir_all(&dir)?;
    let tmp = dest.join("download.tar.gz");
    let mut res =
        ureq::get(super::DOWNLOAD_URL).call().map_err(|e| anyhow!("download {}: {e}", super::DOWNLOAD_URL))?;
    let mut file = std::fs::File::create(&tmp)?;
    std::io::copy(&mut res.body_mut().as_reader(), &mut file)?;
    drop(file);
    let staging = dest.join("bin.new");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let ok = Command::new("tar").arg("-xzf").arg(&tmp).arg("-C").arg(&staging).status()?.success();
    let _ = std::fs::remove_file(&tmp);
    if !ok || !staging.join("soloist").is_file() {
        bail!("the download didn't contain a soloist binary");
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&staging, &dir)?;
    Ok(dir.join("soloist"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn reads_the_version_and_expiry() {
        let v = Version::parse("soloist 2.0.0.5 build 1796407327 (20261204) (g9ed23c064a) (macos/aarch64)\n");
        assert_eq!(v.built, Some((2026, 12, 4)));
        assert_eq!(v.days_left((2026, 12, 5)), Some(89));
        assert_eq!(v.days_left((2027, 3, 4)), Some(0));
        assert_eq!(v.days_left((2027, 3, 10)), Some(-6));
        assert_eq!(Version::parse("soloist dev").built, None);
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        let t = today();
        assert!(t.0 >= 2026 && (1..=12).contains(&t.1));
    }

    /// A stand-in soloist: a shell script that acts out `behaviour`
    fn fake(dir: &Path, behaviour: &str) -> PathBuf {
        let path = dir.join("soloist");
        let script = format!(
            r#"#!/bin/sh
LOG="{log}"
if [ "$1" = "setup-api-key" ]; then
  read KEY
  printf '%s' "$KEY" > "{dir}/key-received"
  echo "API key saved."
  exit 0
fi
echo "$@" >> "$LOG"
DATA=""
while [ $# -gt 0 ]; do
  case "$1" in --data-dir) DATA="$2"; shift;; esac
  shift
done
echo "client expires in 42 days"
{behaviour}
"#,
            log = dir.join("argv").display(),
            dir = dir.display(),
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn config(bin: PathBuf, dir: &Path, key: &str) -> ProcessConfig {
        ProcessConfig {
            bin,
            data_dir: dir.join("data"),
            cache_dir: dir.join("cache"),
            device_name: "Markify Test".into(),
            initial_volume: 0,
            cache_mb: 100,
            keys: Arc::new(key.to_string()),
        }
    }

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("markify-soloist-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const RUNS: &str = r#"echo 4242 > "$DATA/ws.port"; echo 127.0.0.1 > "$DATA/ws.addr"; echo $$ > "$DATA/soloist.pid"
trap 'rm -f "$DATA/ws.port" "$DATA/ws.addr"; exit 0' TERM
while true; do sleep 0.1; done"#;

    #[test]
    fn runs_with_the_key_on_stdin_and_stops_cleanly() {
        let dir = tempdir("runs");
        let sup = Supervisor::start(config(fake(&dir, RUNS), &dir, "test-key-123"));
        let h = sup.wait_ready(Duration::from_secs(10));
        let Health::Running { port, pid } = h else { panic!("{h:?} {:?}", sup.recent_log()) };
        assert_eq!(port, 4242);
        assert!(alive(pid));
        assert_eq!(std::fs::read_to_string(dir.join("key-received")).unwrap(), "test-key-123");
        let argv = std::fs::read_to_string(dir.join("argv")).unwrap();
        assert!(!argv.contains("test-key-123"), "the key is never on the command line: {argv}");
        assert!(argv.contains("--ws 127.0.0.1:0") && argv.contains("--initial-volume 0"), "{argv}");
        let mode = std::fs::metadata(dir.join("data")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "the data directory is private");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(sup.expires_in_days(), Some(42));
        sup.shutdown();
        assert_eq!(sup.health(), Health::Stopped);
        assert!(!alive(pid), "soloist was stopped");
        assert!(!dir.join("data/ws.port").exists(), "it was asked nicely (SIGTERM)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_expired_build_stops_and_says_so() {
        let dir = tempdir("expired");
        let sup = Supervisor::start(config(fake(&dir, "echo 'Error: this build has expired' >&2; exit 10"), &dir, "k"));
        assert_eq!(sup.wait_ready(Duration::from_secs(10)), Health::Expired);
        assert!(Health::Expired.message().contains("playback update"));
        // No restart loop
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(std::fs::read_to_string(dir.join("argv")).unwrap().lines().count(), 1);
        sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_key_waits_for_setup() {
        let dir = tempdir("nokey");
        let sup = Supervisor::start(config(fake(&dir, RUNS), &dir, ""));
        let h = sup.wait_ready(Duration::from_secs(5));
        assert!(matches!(h, Health::NeedsKey(_)), "{h:?}");
        assert!(h.message().contains("playback setup"));
        assert!(!dir.join("argv").exists(), "not started without a key");
        sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rejected_key_is_a_key_problem() {
        let dir = tempdir("badkey");
        let sup =
            Supervisor::start(config(fake(&dir, "echo 'Error: API key setup is incomplete.' >&2; exit 1"), &dir, "k"));
        let h = sup.wait_ready(Duration::from_secs(10));
        assert!(matches!(&h, Health::NeedsKey(why) if why.contains("API key")), "{h:?}");
        sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restarts_after_a_crash() {
        let dir = tempdir("crash");
        let crash_once = format!(
            "if [ ! -f \"{m}\" ]; then touch \"{m}\"; echo 'boom' >&2; exit 3; fi\n{RUNS}",
            m = dir.join("crashed").display()
        );
        let sup = Supervisor::start(config(fake(&dir, &crash_once), &dir, "k"));
        let h = sup.wait_ready(Duration::from_secs(15));
        assert!(matches!(h, Health::Running { .. }), "{h:?} {:?}", sup.recent_log());
        assert_eq!(std::fs::read_to_string(dir.join("argv")).unwrap().lines().count(), 2);
        sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
