//! Running Soloist: hand it the API key, start it with a private data
//! directory and a loopback WebSocket on a free port, find the port in
//! `ws.port`, and restart it when it crashes.
//!
//! Exit codes (soloist 2.0): 0 normal, 1 general failure (bad arguments,
//! missing key, data directory in use, ...), 10 build expired. An expired
//! build or a key problem stops the supervisor until [`Supervisor::retry`].

use super::keychain::KeySource;
use super::SpeakerName;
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

/// Spotify's Developer ID team: the official builds are signed with it
pub const SPOTIFY_TEAM: &str = "2FNC3A47ZF";
/// Markify's own note of the Soloist it started, so a Soloist left behind
/// by a Markify that crashed is stopped on the next start
pub const PID_FILE: &str = "markify-soloist.pid";
/// A run this long counts as healthy: the crash count and backoff start over
const HEALTHY_RUN: Duration = Duration::from_secs(60);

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
    /// Its name in Spotify's device list, until [`Supervisor::rename`]
    pub speaker_name: SpeakerName,
    /// 0-100, Soloist's own volume when it starts
    pub initial_volume: u8,
    /// Soloist's audio cache (MB; 0 = no limit, else at least 100)
    pub cache_mb: u32,
    pub keys: Arc<dyn KeySource>,
    /// Check the binary is signed by Spotify before each start
    pub verify_signature: bool,
}

impl ProcessConfig {
    /// Markify's defaults: its own folders, the Keychain, volume 0
    pub fn markify(bin: PathBuf) -> ProcessConfig {
        ProcessConfig {
            bin,
            data_dir: super::data_dir(),
            cache_dir: super::cache_dir(),
            speaker_name: super::speaker_name(),
            initial_volume: 0,
            cache_mb: 1024,
            keys: Arc::new(super::keychain::Keychain),
            verify_signature: true,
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

/// `soloist --version`. Runs the binary, so only once its signature checks
/// out (see [`verify_signature`]).
pub fn version(bin: &Path) -> Result<Version> {
    verify_signature(bin)?;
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

/// Is `bin` Spotify's own build? `codesign` checks the signature is intact
/// and made with Spotify's Developer ID (team [`SPOTIFY_TEAM`]); about 60 ms.
pub fn verify_signature(bin: &Path) -> Result<()> {
    let requirement = format!("=anchor apple generic and certificate leaf[subject.OU] = \"{SPOTIFY_TEAM}\"");
    let out = Command::new("codesign")
        .args(["--verify", "--strict", "-R"])
        .arg(&requirement)
        .arg(bin)
        .output()
        .context("run codesign")?;
    if !out.status.success() {
        bail!(
            "{} isn't signed by Spotify (team {SPOTIFY_TEAM}): {}",
            bin.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// Make a directory only this user can read
fn private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// `provision_key`'s error when Soloist says the build has expired
const EXPIRED: &str = "expired";

/// Start `cmd`, again if the binary is busy being written (ETXTBSY): a
/// Soloist being replaced, or a thread elsewhere that forked while the file
/// was open for writing, so the child briefly holds its write handle
fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    const ETXTBSY: i32 = 26; // the same on Linux and macOS
    let mut tries = 0;
    loop {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(ETXTBSY) && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            other => return other,
        }
    }
}

/// Hand Soloist the key over stdin (`soloist setup-api-key`): it never
/// appears on a command line, in a log or in Markify's files
pub fn provision_key(bin: &Path, data_dir: &Path, key: &str) -> Result<()> {
    private_dir(data_dir)?;
    let mut cmd = Command::new(bin);
    cmd.arg("setup-api-key")
        .arg("--data-dir")
        .arg(data_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn(&mut cmd).with_context(|| format!("run {}", bin.display()))?;
    {
        let mut stdin = child.stdin.take().expect("piped");
        stdin.write_all(key.trim().as_bytes())?;
        stdin.write_all(b"\n")?;
    }
    let out = child.wait_with_output()?;
    if out.status.code() == Some(EXIT_EXPIRED) {
        bail!(EXPIRED);
    }
    if !out.status.success() {
        bail!("soloist setup-api-key failed ({}): {}", out.status, redact(&String::from_utf8_lossy(&out.stderr), key));
    }
    Ok(())
}

/// Soloist's own words, without the key should it ever repeat it
fn redact(said: &str, key: &str) -> String {
    let key = key.trim();
    let said = said.trim();
    if key.len() >= 4 {
        said.replace(key, "<api key>")
    } else {
        said.to_string()
    }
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

/// A Soloist left running on our data directory (Markify crashed or was
/// killed): stop it, or the new one can't take the directory. It's found
/// by Markify's own pid file and by Soloist's, and only stopped when its
/// command line is a soloist on this data directory.
fn stop_leftover(data_dir: &Path) {
    for file in [PID_FILE, "soloist.pid"] {
        let Ok(text) = std::fs::read_to_string(data_dir.join(file)) else { continue };
        let Ok(pid) = text.trim().parse::<u32>() else { continue };
        if pid == std::process::id() || !alive(pid) {
            continue;
        }
        let command = Command::new("ps").args(["-p", &pid.to_string(), "-o", "command="]).output();
        let command = command.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
        if !command.contains("soloist") || !command.contains(&*data_dir.to_string_lossy()) {
            continue;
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
    let _ = std::fs::remove_file(data_dir.join(PID_FILE));
}

struct State {
    health: Health,
    pid: Option<u32>,
    log: VecDeque<String>,
    expires_in_days: Option<i64>,
    /// Soloist's Spotify Connect device id, from its "ready" line
    device_id: Option<String>,
    /// This run said its login failed (see [`login_failed`])
    login_failed: bool,
    /// Bumped by retry(): start again after a stuck state
    retries: u64,
    /// restart() asked for: stop the running Soloist and start it again
    restart: bool,
    /// The name the running (or last) Soloist was started with
    speaker_name: SpeakerName,
    /// The name the next one starts with
    next_speaker_name: SpeakerName,
    /// Start Soloist again for `next_speaker_name`, if it's another one
    restart_for_name: bool,
    /// The running Soloist is being stopped for a restart, which nothing
    /// takes back any more
    stopping: bool,
}

impl State {
    /// The running Soloist is to be stopped and started again
    fn restart_due(&self) -> bool {
        self.restart || self.restart_for_name && self.next_speaker_name != self.speaker_name
    }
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
        let speaker_name = config.speaker_name.clone();
        let inner = Arc::new(Inner {
            config,
            state: Mutex::new(State {
                health: Health::Starting,
                pid: None,
                log: VecDeque::new(),
                expires_in_days: None,
                device_id: None,
                retries: 0,
                restart: false,
                login_failed: false,
                speaker_name: speaker_name.clone(),
                next_speaker_name: speaker_name,
                restart_for_name: false,
                stopping: false,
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
        // Starting again from here: a wait_ready() right after this call
        // waits for the new attempt instead of returning the old state
        if s.health.is_stuck() {
            s.health = Health::Starting;
        }
        drop(s);
        self.inner().changed.notify_all();
    }

    /// Stop the running Soloist and start it again at once, on the same
    /// data folder (so the same device id and stored sign-in). For a
    /// Soloist that runs but has dropped out of Spotify Connect: it says
    /// nothing when its connection to Spotify dies (a network change), and
    /// it has no command to register again. False when it isn't running.
    pub fn restart(&self) -> bool {
        let mut s = self.inner().lock();
        if !matches!(s.health, Health::Running { .. }) {
            return false;
        }
        s.restart = true;
        drop(s);
        self.inner().changed.notify_all();
        true
    }

    /// The name Spotify's device list has for the running Soloist
    pub fn speaker_name(&self) -> SpeakerName {
        self.inner().lock().speaker_name.clone()
    }

    /// The name it takes at its next start, if that's another one
    pub fn next_speaker_name(&self) -> Option<SpeakerName> {
        let s = self.inner().lock();
        (s.next_speaker_name != s.speaker_name).then(|| s.next_speaker_name.clone())
    }

    /// Another Soloist is about to take the running one's place
    pub fn stopping(&self) -> bool {
        let s = self.inner().lock();
        s.stopping || s.restart_due()
    }

    /// Give Soloist another name. It takes one only as it starts, so
    /// `restart_now` starts it again (on the same data folder, which holds
    /// its device id and its sign-in); else the name comes with its next
    /// start, whatever that is for. The name it has already never restarts it.
    /// The last rename counts: back to the name it has, before it was
    /// stopped for another one, leaves it running.
    pub fn rename(&self, name: SpeakerName, restart_now: bool) {
        let mut s = self.inner().lock();
        s.restart_for_name = restart_now;
        s.next_speaker_name = name;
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

    /// Soloist's Spotify Connect device id, once it has logged it (it
    /// stays the same across restarts: it lives in the data directory)
    pub fn device_id(&self) -> Option<String> {
        self.inner().lock().device_id.clone()
    }

    /// The running Soloist tried to sign in with its stored session and
    /// failed. It blames the API key, but says the same when the network
    /// was down, and it never tries again by itself.
    pub fn login_failed(&self) -> bool {
        self.inner().lock().login_failed
    }

    pub fn shutdown(&self) {
        self.inner().shutdown();
    }
}

/// Soloist's own device id, from its ready line, which looks exactly like
/// this (the owner's Mac, 2026-12-06; Kiln's copy has a made-up id in place
/// of the real one, here and in the tests):
///
/// ```text
/// 2026-12-06 00:28:24.524: ready, device_name=Markify device_id=0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0
/// ```
///
/// Nothing else counts. Soloist logs other devices' ids too (a command's
/// sender, the active device), and one of those taken as Markify's own
/// would send plays to someone else's speaker. A line in another shape is
/// logged (see [`watch_child`]) so it can be added here, and until then
/// Markify says it can't find this Mac's speaker.
///
/// A name can look like part of the line (`a=b`, `x device_id=y`), and then
/// nothing in the line says where it ends. So it's read as `speaker_name`,
/// the name Soloist was started with, followed by one id. Should Soloist
/// write the name another way (shortened, say), any name without a `=`
/// will do: that one can't hide a second field. Not when `speaker_name`
/// itself has a `=`: what looks like the id may then be part of the name.
pub fn parse_device_id(line: &str, speaker_name: &SpeakerName) -> Option<String> {
    // Trailing whitespace (a line end, a space or tab) is not the id's
    let rest = after_ready_prefix(line.trim_end())?;
    let is_id = |id: &str| {
        id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && id.chars().any(|c| c.is_ascii_alphanumeric())
    };
    let after_own_name = rest.strip_prefix(speaker_name.as_str()).and_then(|rest| rest.strip_prefix(" device_id="));
    let after_plain_name = || {
        let (name, id) = rest.rsplit_once(" device_id=")?;
        (!name.is_empty() && !name.contains('=') && !speaker_name.as_str().contains('=')).then_some(id)
    };
    after_own_name.filter(|id| is_id(id)).or_else(|| after_plain_name().filter(|id| is_id(id))).map(str::to_string)
}

/// What a ready line has from the speaker's name on
fn after_ready_prefix(line: &str) -> Option<&str> {
    let (stamp, rest) = line.split_once(": ")?;
    rest.strip_prefix("ready, device_name=").filter(|_| is_timestamp(stamp))
}

/// What follows `phrase` in `line`, where `phrase` is Soloist's own words.
/// The owner picks the speaker's name, so a name can say anything ("Den in
/// use", "My api key"): a phrase inside `speaker_name` doesn't count, nor
/// does any in the ready line, which has the name however Soloist writes it.
fn after_own_words<'a>(line: &'a str, phrase: &str, speaker_name: &str) -> Option<&'a str> {
    if after_ready_prefix(line).is_some() {
        return None;
    }
    let in_the_name = |start: usize, end: usize| {
        let earliest = end.saturating_sub(speaker_name.len());
        (earliest..=start).any(|at| line.as_bytes()[at..].starts_with(speaker_name.as_bytes()))
    };
    line.match_indices(phrase).map(|(start, _)| (start, start + phrase.len())).find(|&(start, end)| !in_the_name(start, end)).map(|(_, end)| &line[end..])
}

/// Soloist, ending with exit code 1, blames the API key in `line`. A failed
/// login blames it whatever the cause (the network down): that's not a
/// rejected key.
fn rejects_key(line: &str, speaker_name: &str) -> bool {
    !login_failed(line) && after_own_words(&line.to_ascii_lowercase(), "api key", &speaker_name.to_ascii_lowercase()).is_some()
}

/// Soloist, ending with exit code 1, says in `line` that something it needs
/// is taken (its data folder, a port)
fn finds_something_taken(line: &str, speaker_name: &str) -> bool {
    ["already", "in use"].iter().any(|phrase| after_own_words(line, phrase, speaker_name).is_some())
}

/// Soloist's line when its sign-in failed (the owner's Mac, 2026-12-15,
/// with the network down):
///
/// ```text
/// 2026-12-15 11:17:04.287: login failed: make sure the API key is valid
/// ```
fn login_failed(line: &str) -> bool {
    line.split_once(": ").is_some_and(|(stamp, rest)| is_timestamp(stamp) && rest.starts_with("login failed"))
}

/// `2026-12-06 00:28:24.524` (the fraction optional)
fn is_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| b.get(r).is_some_and(|d| d.iter().all(u8::is_ascii_digit));
    let fixed = b.len() >= 19
        && digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && b[10] == b' '
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16)
        && b[16] == b':'
        && digits(17..19);
    fixed && (b.len() == 19 || (b[19] == b'.' && b.len() > 20 && digits(20..b.len())))
}

/// A line that may be a ready line in a shape [`parse_device_id`] doesn't
/// know: worth a warning, so the shape can be added
fn looks_ready(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("ready") && (lower.contains("device_id") || lower.contains("deviceid") || lower.contains("device id"))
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

    /// Stuck: show `health` and wait for retry() or stop (true: stopping).
    /// The health and the retry count are taken under one lock, so a
    /// retry() that comes right after the owner sees the health isn't lost.
    fn stuck(&self, health: Health) -> bool {
        let mut s = self.lock();
        let seen = s.retries;
        if s.health != health {
            log::info!("[soloist] {health:?}");
            s.health = health;
            self.changed.notify_all();
        }
        while !self.stop.load(Ordering::Relaxed) && s.retries == seen {
            s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        self.stop.load(Ordering::Relaxed)
    }
}

/// How one run of the daemon ended
enum Ended {
    Stopping,
    /// Stopped for restart()
    Restart,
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
            if inner.stuck(Health::NeedsKey("no Soloist API key in the Keychain yet".into())) {
                inner.set(Health::Stopped);
                return;
            }
            continue;
        };
        if c.verify_signature {
            if let Err(e) = verify_signature(&c.bin) {
                if inner.stuck(Health::Failed(format!("{e:#}"))) {
                    inner.set(Health::Stopped);
                    return;
                }
                continue;
            }
        }
        // Before the key: a leftover holds the data directory's lock, and
        // `setup-api-key` needs it too
        stop_leftover(&c.data_dir);
        if let Err(e) = provision_key(&c.bin, &c.data_dir, &key) {
            // Only Soloist's own word: a path can say "expired" too
            let expired = e.to_string() == EXPIRED;
            let msg = format!("{e:#}");
            if inner.stuck(if expired { Health::Expired } else { Health::Failed(msg) }) {
                inner.set(Health::Stopped);
                return;
            }
            continue;
        }
        drop(key);
        let began = Instant::now();
        let ended = run_once(&inner);
        if began.elapsed() >= HEALTHY_RUN {
            // It ran fine for a while: this exit starts a fresh count
            crashes.clear();
            backoff = Duration::from_secs(1);
        }
        match ended {
            Ended::Stopping => {
                inner.set(Health::Stopped);
                return;
            }
            // Asked for: not a crash, and no wait
            Ended::Restart => {}
            Ended::Exited(code, tail) => {
                let last = tail.last().cloned().unwrap_or_default();
                let speaker_name = inner.lock().speaker_name.clone();
                let stuck = match code {
                    Some(EXIT_EXPIRED) => Some(Health::Expired),
                    Some(1) if tail.iter().any(|l| rejects_key(l, speaker_name.as_str())) => {
                        Some(Health::NeedsKey(format!("Soloist didn't accept the API key ({last})")))
                    }
                    Some(1) if tail.iter().any(|l| finds_something_taken(l, speaker_name.as_str())) => Some(Health::Failed(last.clone())),
                    _ => None,
                };
                if let Some(h) = stuck {
                    if inner.stuck(h) {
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
                    if inner.stuck(Health::Failed(format!("it keeps stopping (exit {code:?}): {last}"))) {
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
    // A restart asked for just as the last one ended on its own is done
    let speaker_name = {
        let mut s = inner.lock();
        if s.next_speaker_name != s.speaker_name {
            log::info!("[soloist] renamed: {} is {} from now on", s.speaker_name, s.next_speaker_name);
            s.speaker_name = s.next_speaker_name.clone();
            // The id should stay (it lives in the data folder), but nobody
            // has seen a renamed Soloist yet: its own ready line says
            s.device_id = None;
        }
        (s.restart, s.restart_for_name, s.stopping) = (false, false, false);
        s.login_failed = false;
        s.speaker_name.clone()
    };
    let port_file = c.data_dir.join("ws.port");
    let _ = std::fs::remove_file(&port_file);
    let _ = std::fs::remove_file(c.data_dir.join("ws.addr"));
    let mut cmd = Command::new(&c.bin);
    cmd.arg("--device-name")
        .arg(speaker_name.as_str())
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
    let mut child = match spawn(&mut cmd) {
        Ok(c) => c,
        Err(e) => return Ended::Exited(None, vec![format!("couldn't start {}: {e}", c.bin.display())]),
    };
    let pid = child.id();
    inner.lock().pid = Some(pid);
    let pid_file = c.data_dir.join(PID_FILE);
    let _ = std::fs::write(&pid_file, format!("{pid}\n"));
    let keeper = Keeper::start(pid);
    let ended = watch_child(inner, &mut child, pid, &port_file, &speaker_name);
    // Soloist has ended under Markify's own watch: the keeper's job is done
    if let Some(k) = keeper {
        k.disarm();
    }
    let _ = std::fs::remove_file(&pid_file);
    ended
}

/// Soloist's keeper, so it never outlives Markify. Soloist is Spotify's own
/// binary in its own process, and macOS doesn't stop a child when its parent
/// ends: a Markify that's killed (or crashes) never runs its quit handler.
/// The keeper is a small shell blocked reading a pipe that only Markify
/// holds; however Markify ends, the kernel closes the pipe, and the keeper
/// stops Soloist (SIGTERM, then SIGKILL). It ignores the terminal's INT and
/// HUP, which reach Soloist itself anyway.
struct Keeper {
    child: Child,
}

const KEEPER: &str = r#"trap '' INT HUP
read _
kill -TERM "$1" 2>/dev/null || exit 0
i=0
while kill -0 "$1" 2>/dev/null && [ "$i" -lt 40 ]; do sleep 0.1; i=$((i+1)); done
kill -KILL "$1" 2>/dev/null
exit 0"#;

impl Keeper {
    fn start(pid: u32) -> Option<Keeper> {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(KEEPER)
            .arg("markify-soloist-keeper")
            .arg(pid.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match spawn(&mut cmd) {
            Ok(child) => Some(Keeper { child }),
            Err(e) => {
                log::warn!("[soloist] no keeper ({e}): a Markify that's killed leaves it running until the next start");
                None
            }
        }
    }

    /// Stop the keeper without it signalling anything: killed before its
    /// pipe closes, so it never acts on a pid that's no longer Soloist's
    fn disarm(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Read Soloist's output, find its port, and wait for it to end or a stop
fn watch_child(inner: &Arc<Inner>, child: &mut Child, pid: u32, port_file: &Path, speaker_name: &SpeakerName) -> Ended {
    let tail = Arc::new(Mutex::new(Vec::<String>::new()));
    for stream in [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as _),
    ]
    .into_iter()
    .flatten()
    {
        let (weak, tail, speaker_name) = (Arc::downgrade(inner), tail.clone(), speaker_name.clone());
        std::thread::spawn(move || {
            // Not `lines()`: that ends at the first line that isn't UTF-8,
            // and Soloist prints the speaker's name, however it writes it
            for line in BufReader::new(stream).split(b'\n').map_while(|l| l.ok()) {
                let line = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(&line)).into_owned();
                log::debug!("[soloist] {line}");
                if let Some(days) = after_own_words(&line, "expires in ", speaker_name.as_str())
                    .and_then(|r| r.split_whitespace().next())
                    .and_then(|n| n.parse().ok())
                {
                    if let Some(i) = weak.upgrade() {
                        i.lock().expires_in_days = Some(days);
                    }
                }
                if login_failed(&line) {
                    log::warn!("[soloist] it couldn't sign in to Spotify: {line}");
                    if let Some(i) = weak.upgrade() {
                        i.lock().login_failed = true;
                    }
                }
                if let Some(id) = parse_device_id(&line, &speaker_name) {
                    if let Some(i) = weak.upgrade() {
                        let mut s = i.lock();
                        // The first ready line's id stays (until a new
                        // name, see `run_once`): it lives in
                        // Soloist's data folder, so a different one later is
                        // a misread, not a new id
                        match s.device_id.as_deref() {
                            None => {
                                log::info!("[soloist] its own id (ready line): {id}");
                                s.device_id = Some(id);
                            }
                            Some(had) if had != id => {
                                log::warn!("[soloist] a later ready line says device id {id}, not {had}: kept {had} ({line:?})")
                            }
                            Some(_) => {}
                        }
                    }
                } else if looks_ready(&line) {
                    log::warn!("[soloist] a ready line in a shape Markify doesn't know; its id isn't taken: {line:?}");
                } else if line.contains("device_id") {
                    // For the live check: what else Soloist says about ids
                    log::info!("[soloist] (not its own id) {line}");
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
            terminate(child);
            return Ended::Stopping;
        }
        let stopping = {
            let mut s = inner.lock();
            s.stopping = s.restart_due();
            s.stopping
        };
        if stopping {
            log::warn!("[soloist] restarting it (asked to)");
            terminate(child);
            inner.lock().pid = None;
            return Ended::Restart;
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
            if let Some(port) = std::fs::read_to_string(port_file).ok().and_then(|p| p.trim().parse::<u16>().ok()) {
                running = true;
                inner.set(Health::Running { port, pid });
            } else if started.elapsed() > PORT_WAIT {
                log::warn!("[soloist] no ws.port after {PORT_WAIT:?}; restarting it");
                terminate(child);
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
    // ureq's defaults: no timeout, and a 4xx/5xx fails the request (rather
    // than an error page landing in download.tar.gz)
    let client = kiln_net::Client::new(kiln_net::Config {
        timeout: None,
        connect_timeout: None,
        max_body: u64::MAX,
        user_agent: None,
        web_only: false,
        status_as_error: true,
    });
    let mut res =
        client.stream(super::DOWNLOAD_URL, &[]).map_err(|e| anyhow!("download {}: {e}", super::DOWNLOAD_URL))?;
    let mut file = std::fs::File::create(&tmp)?;
    std::io::copy(&mut res.reader(), &mut file)?;
    drop(file);
    let staging = dest.join("bin.new");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let ok = Command::new("tar").arg("-xzf").arg(&tmp).arg("-C").arg(&staging).status()?.success();
    let _ = std::fs::remove_file(&tmp);
    if !ok || !staging.join("soloist").is_file() {
        bail!("the download didn't contain a soloist binary");
    }
    if let Err(e) = verify_signature(&staging.join("soloist")) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&staging, &dir)?;
    Ok(dir.join("soloist"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const REAL: &str = "2026-12-06 00:28:24.524: ready, device_name=Markify device_id=0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0";

    /// What a Soloist started as "Markify" says its id is
    fn device_id_in(line: &str) -> Option<String> {
        device_id_of("Markify", line)
    }

    fn device_id_of(speaker_name: &str, line: &str) -> Option<String> {
        parse_device_id(line, &SpeakerName::new(speaker_name).unwrap())
    }

    /// The ready line as Soloist wrote it on the owner's Mac
    #[test]
    fn finds_the_device_id_in_the_ready_line() {
        assert_eq!(device_id_in(REAL).as_deref(), Some("0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0"));
        // Whatever whitespace ends the line (the tester's round four: a
        // trailing space or tab refused the real line)
        for end in ["\r", "\r\n", "\n", " ", "\t", " \t\r\n"] {
            assert_eq!(device_id_in(&format!("{REAL}{end}")).as_deref(), Some("0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0"), "{end:?}");
        }
        assert_eq!(device_id_in("2026-12-06 00:28:24: ready, device_name=Markify device_id=ABC-1").as_deref(), Some("ABC-1"));
        assert_eq!(device_id_in("2026-12-06 00:28:24.5: ready, device_name=Two Words device_id=d3adb33f").as_deref(), Some("d3adb33f"));
    }

    /// The tester's round-four table (probe5 `p1_parser_adversarial`):
    /// the real line with whatever ends it, and shapes around it. Left
    /// out, as harmless: a ready line naming another device, ids joined
    /// by `-` and a 100,000-character id (Soloist's own line, taken as
    /// written; the cluster has no such device).
    #[test]
    fn the_round_four_table() {
        const TS: &str = "2026-12-06 00:28:24.524";
        let uuid = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0";
        let phone = "phone0000000000000000000000000000000pixel";
        let taken = [
            REAL.to_string(),
            format!("{REAL}\r\n"),
            format!("{REAL} "),
            format!("{REAL}\t"),
            format!("{TS}: ready, device_name=Markify’s Mac ✓ device_id={uuid}"),
            format!("{TS}: ready, device_name=Markify\u{a0}Mac device_id={uuid}"),
            format!("{TS}: ready, device_name=Markify  device_id={uuid}"),
            format!("{TS}: ready, device_name=x: y device_id={uuid}"),
        ];
        for line in &taken {
            assert_eq!(device_id_in(line).as_deref(), Some(uuid), "{line:?}");
        }
        let refused = [
            format!("{REAL} extra=1"),
            format!("{REAL} (ok)"),
            format!("{REAL}\u{200b}"),
            format!("{REAL}\u{0}"),
            format!("  {REAL}"),
            format!("\u{feff}{REAL}"),
            format!("\u{1b}[32m{REAL}\u{1b}[0m"),
            format!("{TS}: ready, device_name=Markify device_id={phone} device_id={uuid}"),
            format!("{TS}: ready, device_name=Markify device_id={uuid} device_id={phone}"),
            format!("{TS}: ready, device_name=Markify device_id={uuid},device_id={phone}"),
            format!("{TS}: ready, device_name=Markify device_id\u{a0}={uuid}"),
            format!("{TS}: ready,\u{a0}device_name=Markify device_id={uuid}"),
            format!("{TS}: ready,  device_name=Markify device_id={uuid}"),
            format!("{TS}:  ready, device_name=Markify device_id={uuid}"),
            format!("{TS}: ready, device_name=Markify device_id=0f1e2d3c\u{2010}4b5a-4968-8776-a5b4c3d2e1f0"),
            format!("{TS}: ready, device_name=Markify device_id=0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f\u{430}"),
            format!("{TS}: ready, device_name=Markify device_id=０ｆ１e2d3c"),
            "２０２６-12-06 00:28:24.524: ready, device_name=Markify device_id=abc".into(),
            format!("2026-12-06T00:28:24.524: ready, device_name=Markify device_id={uuid}"),
            format!("2026-12-06 00:28:24.524Z: ready, device_name=Markify device_id={uuid}"),
            format!("2026-12-06 00:28:24,524: ready, device_name=Markify device_id={uuid}"),
            format!("2026-12-06 00:28:24.: ready, device_name=Markify device_id={uuid}"),
            format!("[2026-12-06 00:28:24.524]: ready, device_name=Markify device_id={uuid}"),
            format!("{TS} INFO: ready, device_name=Markify device_id={uuid}"),
            format!("{TS}: Ready, device_name=Markify device_id={uuid}"),
            format!("{TS}: ready, device_name=Markify device_id=\"{uuid}\""),
            format!("{TS}: ready, device_name=Markify device_id="),
            format!("{TS}: ready, device_name=Markify device_id=-"),
            format!("{TS}: ready, device_name= device_id={uuid}"),
            format!("{TS}: ready, device_name=a=b device_id={uuid}"),
            format!("{TS}: ready, device_name=Markify device_id {uuid}"),
            format!("{TS}: not ready, device_name=Markify device_id={phone}"),
            format!("{TS}: ready, sender device_name=Markify device_id={phone}"),
        ];
        for line in &refused {
            assert_eq!(device_id_in(line), None, "{line:?}");
        }
    }

    /// Every other shape is refused: the tester's lines from three rounds
    /// (other devices' ids, negated, prefixed keys) and plausible shapes
    /// Soloist doesn't use
    #[test]
    fn any_other_shape_is_never_soloists() {
        let phone = "phone0000000000000000000000000000000pixel";
        let uuid = "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0";
        let lines = [
            // Round one
            format!("INFO connect: command from device_id={phone}: pause"),
            "transfer requested by sender device_id: 0123abcd".into(),
            "cluster update: active device_id=speaker00000000000000000000000000kitchen".into(),
            "device_identity=x device_id=y".into(),
            "ready, sender device_id=aaa, device_id=bbb".into(),
            "ready device_id=abc:".into(),
            // Round two
            format!("ready; active_device_id={phone}"),
            format!("INFO player ready, transfer from sender_device_id={phone}"),
            format!("WARN device_id={phone} not ready"),
            "INFO waiting for device_id=speaker00000000000000000000000000kitchen to be ready".into(),
            format!("INFO already playing on device_id={phone}"),
            format!("INFO ready=false device_id={phone}"),
            format!("INFO not ready, device_id={phone}"),
            format!(r#"{{"ready":false,"device_id":"{phone}"}}"#),
            // Round three (the tester's ten)
            format!("WARN not yet ready device_id={phone}"),
            format!("INFO ready to accept a transfer from remote device_id={phone}"),
            format!("INFO ready; sender device_id={phone}"),
            format!("ready? false device_id={phone}"),
            format!("INFO failed to get ready: device_id={phone}"),
            format!("DEBUG ready check failed for device_id={phone}"),
            format!("INFO ready -> false device_id={phone}"),
            format!("INFO ready == false device_id={phone}"),
            format!("INFO player ready; cluster active device_id={phone}"),
            format!("INFO ready, Device_ID={phone}"),
            // Other shapes of Soloist's own: refused too (logged instead)
            format!("ready, device_name=Markify device_id={uuid}"),
            format!("INFO soloist: device_id={uuid}"),
            format!("INFO Registered device with device_id={uuid}"),
            format!("INFO Connected as \"Markify\" (device_id: {uuid})"),
            format!(r#"{{"level":"info","msg":"started","device_id":"{uuid}"}}"#),
            format!("INFO Ready. deviceId={uuid}"),
            format!("\u{1b}[32mINFO\u{1b}[0m ready device_id={uuid}"),
            format!("INFO Soloist is ready to play: device_id={uuid}"),
            // Near misses of the real shape
            format!("2026-12-06 00:28:24.524: ready, device_name=Markify device_id={phone} sender=x"),
            format!("2026-12-06 00:28:24.524: ready, device_name=Markify device_id={uuid}: pause"),
            format!("2026-12-06 00:28:24.524: not ready, device_name=Markify device_id={phone}"),
            format!("2026-12-06 00:28:24.524: ready, device_name=Markify sender_device_id=x device_id={phone}"),
            format!("2026-12-06 00:28:24.524: ready, device_name=Markify active_device_id={phone}"),
            format!("2026-12-06 00:28:24.524:  ready, device_name=Markify device_id={phone}"),
            format!("x 2026-12-06 00:28:24.524: ready, device_name=Markify device_id={phone}"),
            format!("2026-12-06T00:28:24.524Z: ready, device_name=Markify device_id={phone}"),
            format!("2026-12-06 00:28:24.524: ready, device_name= device_id={phone}"),
            "2026-12-06 00:28:24.524: ready, device_name=Markify device_id=".into(),
            "2026-12-06 00:28:24.524: ready, device_name=Markify device_id=-".into(),
            "2026-12-06 00:28:24.524: ready, device_name=Markify device_id=  ".into(),
            format!("2026-12-06 00:28:24.524: ready, device_name=Markify device_id={uuid} x"),
            "2026-12-06 00:28:24.524: ready, device_name=Markify".into(),
            "client expires in 42 days".into(),
        ];
        for line in &lines {
            assert_eq!(device_id_in(line), None, "{line}");
        }
        assert!(looks_ready(&format!("INFO Ready. deviceId={uuid}")), "logged, so the shape can be added");
        assert!(!looks_ready("client expires in 42 days"));
    }

    /// The app and `markify-cli` both start Soloist from here, so it's called
    /// the same whichever of them does
    #[test]
    fn markifys_soloist_has_this_computers_speaker_name() {
        assert!(ProcessConfig::markify("soloist".into()).speaker_name == crate::soloist::speaker_name());
    }

    /// Names that look like part of the line: the id is the one after the
    /// whole name, and a line that isn't of that shape is still refused
    #[test]
    fn a_name_can_look_like_a_field() {
        const TS: &str = "2026-12-06 00:28:24.524";
        let (uuid, phone) = ("0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0", "phone0000pixel");
        for name in [
            "a=b",
            "=",
            "x device_id=y",
            "device_id=phone0000pixel",
            "x device_id=phone0000pixel device_id=phone0000pixel",
            "ready, device_name=x",
            "Sam’s MacBook Markify",
            "🎧 den: =",
        ] {
            let line = |id: &str| format!("{TS}: ready, device_name={name} device_id={id}");
            assert_eq!(device_id_of(name, &line(uuid)).as_deref(), Some(uuid), "{name}");
            assert_eq!(device_id_of(name, &format!("{} device_id={phone}", line(uuid))), None, "{name}: two ids");
            assert_eq!(device_id_of(name, &format!("{}: pause", line(uuid))), None, "{name}");
            assert_eq!(device_id_of(name, &format!("{TS}: not ready, device_name={name} device_id={uuid}")), None, "{name}");
            assert_eq!(device_id_of(name, &format!("{TS}: ready, sender device_name={name} device_id={uuid}")), None, "{name}");
        }
        // Another name with a `=` in it isn't this speaker's
        assert_eq!(device_id_of("a=b", &format!("{TS}: ready, device_name=a=c device_id={phone}")), None);
        // Nor does a name that starts like this one's leave a way in
        assert_eq!(device_id_of("den", &format!("{TS}: ready, device_name=den device_id={phone} device_id={uuid}")), None);
        // An id that is part of the name, with none after it or a broken one
        for name in ["x device_id=phone0000pixel", "x device_id=phone0000pixel y"] {
            for rest in ["", " device_id=", " device_id=-", ": pause"] {
                assert_eq!(device_id_of(name, &format!("{TS}: ready, device_name={name}{rest}")), None, "{name}{rest}");
            }
            assert_eq!(device_id_of(name, &format!("{TS}: ready, device_name=x device_id=phone0000pixel")), None, "{name}: cut short");
        }
        // Written another way than it was given: any plain name will do
        assert_eq!(device_id_of("Sam’s MacBook Markify", &format!("{TS}: ready, device_name=Sam's MacBook device_id={uuid}")).as_deref(), Some(uuid));
    }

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
  # Like Soloist: the data directory's lock is taken while one runs on it
  for f in "$3/markify-soloist.pid" "$3/soloist.pid"; do
    if [ -f "$f" ] && kill -0 "$(cat "$f")" 2>/dev/null; then
      echo "Error: cannot lock data directory for API key setup: Resource temporarily unavailable" >&2
      exit 1
    fi
  done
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
            speaker_name: SpeakerName::new("Markify Test").unwrap(),
            initial_volume: 0,
            cache_mb: 100,
            keys: Arc::new(key.to_string()),
            verify_signature: false,
        }
    }

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("markify-soloist-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Its ready line first, then another device's id and a later ready
    /// line with another id: neither replaces the first
    const RUNS: &str = r#"echo "2026-12-06 00:28:24.524: ready, device_name=Markify device_id=d3adb33f" >&2
echo "INFO connect: command from device_id=phone0000pixel: pause" >&2
echo "2026-12-06 00:28:25.001: ready, device_name=Markify device_id=0ther" >&2
echo 4242 > "$DATA/ws.port"; echo 127.0.0.1 > "$DATA/ws.addr"; echo $$ > "$DATA/soloist.pid"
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
        assert_eq!(sup.device_id().as_deref(), Some("d3adb33f"), "from its first ready line, not the lines after it");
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

    /// restart(): the running Soloist is stopped and started again at
    /// once (not counted as a crash), and its id stays
    #[test]
    fn restart_starts_it_again_with_the_same_id() {
        let dir = tempdir("restart");
        let sup = Supervisor::start(config(fake(&dir, RUNS), &dir, "k"));
        let h = sup.wait_ready(Duration::from_secs(10));
        let Health::Running { pid: first, .. } = h else { panic!("{h:?} {:?}", sup.recent_log()) };
        assert!(sup.restart());
        let until = Instant::now() + Duration::from_secs(10);
        let second = loop {
            match sup.health() {
                Health::Running { pid, .. } if pid != first => break pid,
                h => assert!(Instant::now() < until, "not running again: {h:?} {:?}", sup.recent_log()),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(!alive(first), "the old one was stopped");
        assert!(alive(second));
        assert_eq!(std::fs::read_to_string(dir.join("argv")).unwrap().lines().count(), 2, "started twice");
        assert_eq!(sup.device_id().as_deref(), Some("d3adb33f"));
        sup.shutdown();
        assert!(!alive(second));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Soloist whose id would change with its name, which the real one's
    /// shouldn't: whatever it says it is after a rename is what counts
    const SAYS_ITS_NAME: &str = r#"NAME="$(tail -n 1 "$(dirname "$0")/argv" | sed 's/^--device-name //; s/ --data-dir .*//')"
echo "2026-12-06 00:28:24.524: ready, device_name=$NAME device_id=$(printf '%s' "$NAME" | cksum | cut -d' ' -f1)" >&2
echo 4242 > "$DATA/ws.port"
trap 'exit 0' TERM
while true; do sleep 0.1; done"#;

    /// Waits for a Soloist called `name` to be running with its id known
    fn running_as(sup: &Supervisor, name: &str) -> (u32, String) {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if let (Health::Running { pid, .. }, Some(id)) = (sup.health(), sup.device_id()) {
                if sup.speaker_name().as_str() == name {
                    return (pid, id);
                }
            }
            assert!(Instant::now() < until, "not running as {name}: {:?} {:?}", sup.health(), sup.recent_log());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_rename_restarts_it_only_when_asked_to() {
        let dir = tempdir("rename");
        let name = |name: &str| SpeakerName::new(name).unwrap();
        let sup = Supervisor::start(config(fake(&dir, SAYS_ITS_NAME), &dir, "k"));
        let starts = || std::fs::read_to_string(dir.join("argv")).unwrap().lines().count();
        let (first, first_id) = running_as(&sup, "Markify Test");

        sup.rename(name("Markify Test"), true);
        sup.rename(name("Sam’s den = 2"), false);
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(running_as(&sup, "Markify Test"), (first, first_id.clone()), "the same name, and one for later: left running");
        assert_eq!(starts(), 1);
        assert_eq!(sup.next_speaker_name(), Some(name("Sam’s den = 2")));

        // Restarted for another reason: it comes back with the new name
        assert!(sup.restart());
        let (second, second_id) = running_as(&sup, "Sam’s den = 2");
        assert_eq!(sup.next_speaker_name(), None, "it has it");
        assert!(second != first && second_id != first_id, "the id is read afresh");
        sup.rename(name("Den"), true);
        let (third, _) = running_as(&sup, "Den");
        assert!(third != second && !alive(second));
        assert_eq!(starts(), 3);
        sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Named back while it's already being stopped: it isn't the one that
    /// stays, and says so until the next one is started
    #[test]
    fn a_rename_taken_back_too_late_starts_another_one() {
        let dir = tempdir("rename-back-late");
        let name = |name: &str| SpeakerName::new(name).unwrap();
        let slow_to_stop = SAYS_ITS_NAME.replace("trap 'exit 0' TERM", "trap 'sleep 1; exit 0' TERM");
        let sup = Supervisor::start(config(fake(&dir, &slow_to_stop), &dir, "k"));
        let (first, _) = running_as(&sup, "Markify Test");
        assert!(!sup.stopping());
        sup.rename(name("Den"), true);
        std::thread::sleep(Duration::from_millis(500));
        sup.rename(name("Markify Test"), true);
        assert!(alive(first) && sup.stopping());
        let until = Instant::now() + Duration::from_secs(10);
        while sup.stopping() {
            assert!(Instant::now() < until, "still stopping");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!alive(first));
        assert!(running_as(&sup, "Markify Test").0 != first);
        sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Renamed and at once back: nothing to restart for. A restart asked
    /// for by something else in between still happens.
    #[test]
    fn a_rename_taken_back_restarts_nothing() {
        let dir = tempdir("rename-back");
        let name = |name: &str| SpeakerName::new(name).unwrap();
        let sup = Supervisor::start(config(fake(&dir, SAYS_ITS_NAME), &dir, "k"));
        let starts = || std::fs::read_to_string(dir.join("argv")).unwrap().lines().count();
        let (first, _) = running_as(&sup, "Markify Test");
        sup.rename(name("Den"), true);
        sup.rename(name("Markify Test"), true);
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!((running_as(&sup, "Markify Test").0, starts()), (first, 1));

        sup.rename(name("Den"), true);
        assert!(sup.restart());
        sup.rename(name("Markify Test"), true);
        let until = Instant::now() + Duration::from_secs(10);
        while starts() < 2 {
            assert!(Instant::now() < until, "the other restart was dropped too");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_ne!(running_as(&sup, "Markify Test").0, first);
        sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A failed login is noted for that run only: the next one starts clean
    #[test]
    fn a_failed_login_is_noted_until_the_next_run() {
        let dir = tempdir("login");
        let fails_once = format!(
            "if [ ! -f \"{m}\" ]; then touch \"{m}\"; echo '2026-12-15 11:17:04.287: login failed: make sure the API key is valid' >&2; fi\n{RUNS}",
            m = dir.join("failed").display()
        );
        let sup = Supervisor::start(config(fake(&dir, &fails_once), &dir, "k"));
        let h = sup.wait_ready(Duration::from_secs(10));
        let Health::Running { pid: first, .. } = h else { panic!("{h:?} {:?}", sup.recent_log()) };
        let until = Instant::now() + Duration::from_secs(5);
        while !sup.login_failed() {
            assert!(Instant::now() < until, "{:?}", sup.recent_log());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(sup.restart());
        let until = Instant::now() + Duration::from_secs(10);
        while !matches!(sup.health(), Health::Running { pid, .. } if pid != first) {
            assert!(Instant::now() < until, "{:?} {:?}", sup.health(), sup.recent_log());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!sup.login_failed());
        sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Soloist that ends after a failed login is started again: the line
    /// names the API key, but the key may be fine
    #[test]
    fn an_exit_after_a_failed_login_is_not_a_key_problem() {
        let dir = tempdir("login-exit");
        let exits_once = format!(
            "if [ ! -f \"{m}\" ]; then touch \"{m}\"; echo '2026-12-15 11:17:04.287: login failed: make sure the API key is valid' >&2; exit 1; fi\n{RUNS}",
            m = dir.join("exited").display()
        );
        let sup = Supervisor::start(config(fake(&dir, &exits_once), &dir, "k"));
        let h = sup.wait_ready(Duration::from_secs(15));
        assert!(matches!(h, Health::Running { .. }), "{h:?} {:?}", sup.recent_log());
        sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whatever the owner calls the speaker, only Soloist's own words count
    #[test]
    fn a_name_is_never_read_as_one_of_soloists_messages() {
        let ready = |name: &str| format!("2026-12-06 00:28:24.524: ready, device_name={name} device_id=d3adb33f");
        for name in ["Den in use", "Den already", "My api key", "expires in 1 days", "in use", "API key", "a", "Sam’s api key already in use"] {
            for line in [ready(name), ready("Sam's api key already in use, expires in 1 days"), format!("Warning: {name} left the network"), format!("{name}{name}")] {
                assert!(!rejects_key(&line, name), "{name}: {line}");
                assert!(!finds_something_taken(&line, name), "{name}: {line}");
                assert_eq!(after_own_words(&line, "expires in ", name), None, "{name}: {line}");
            }
        }
        // Soloist's own words still do, also next to the name or a bit of it
        for name in ["Den in use", "a", "in", "My api key", "ready", "Markify"] {
            assert!(rejects_key("Error: API key setup is incomplete.", name), "{name}");
            assert!(rejects_key(&format!("{name}: API key setup is incomplete."), name), "{name}");
            assert!(finds_something_taken("Error: address already in use", name), "{name}");
            assert!(finds_something_taken(&format!("Error: {name} is already in use"), name), "{name}");
            assert_eq!(after_own_words("client expires in 42 days", "expires in ", name), Some("42 days"), "{name}");
        }
        assert!(!rejects_key("2026-12-15 11:17:04.287: login failed: make sure the API key is valid", "Den"));
    }

    /// The same through the supervisor: a Soloist whose name says it's in
    /// use, or blames the key, and that ends soon after starting is started
    /// again; its expiry is the one it says, not the name's
    #[test]
    fn a_soloist_that_ends_early_is_started_again_whatever_its_name() {
        let names = ["Den in use", "My api key expires in 1 days"];
        let runs: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let dir = tempdir(&format!("name-says{i}"));
                let ends_once = format!(
                    "echo \"2026-12-06 00:28:24.524: ready, device_name={name} device_id=d3adb33f\" >&2\nif [ ! -f \"{m}\" ]; then touch \"{m}\"; exit 1; fi\n{RUNS}",
                    m = dir.join("ended").display()
                );
                let mut c = config(fake(&dir, &ends_once), &dir, "k");
                c.speaker_name = SpeakerName::new(name).unwrap();
                (dir, Supervisor::start(c))
            })
            .collect();
        for (dir, sup) in runs {
            let h = sup.wait_ready(Duration::from_secs(15));
            assert!(matches!(h, Health::Running { .. }), "{h:?} {:?}", sup.recent_log());
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(sup.expires_in_days(), Some(42), "{:?}", sup.recent_log());
            sup.shutdown();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Soloist's output is read to its end, and its id found, when it writes
    /// the speaker's name in bytes that aren't UTF-8: cut inside the `’`, or
    /// in another encoding
    #[test]
    fn a_name_printed_in_broken_utf8_hides_nothing() {
        for (i, printed) in [r"Sam\342\200", r"Sam\222s MacBook Markify"].iter().enumerate() {
            let dir = tempdir(&format!("name-not-utf8-{i}"));
            let ready = format!("printf '2026-12-06 00:28:24.524: ready, device_name={printed} device_id=0dd1d\\n' >&2\n{RUNS}");
            let mut c = config(fake(&dir, &ready), &dir, "k");
            c.speaker_name = SpeakerName::new("Sam’s MacBook Markify").unwrap();
            let sup = Supervisor::start(c);
            let h = sup.wait_ready(Duration::from_secs(15));
            assert!(matches!(h, Health::Running { .. }), "{h:?} {:?}", sup.recent_log());
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(sup.device_id().as_deref(), Some("0dd1d"), "{:?}", sup.recent_log());
            assert_eq!(sup.expires_in_days(), Some(42), "{:?}", sup.recent_log());
            sup.shutdown();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Nothing to restart while it isn't running
    #[test]
    fn restart_needs_it_running() {
        let dir = tempdir("restart-stuck");
        let sup = Supervisor::start(config(fake(&dir, "exit 10"), &dir, "k"));
        let h = sup.wait_ready(Duration::from_secs(10));
        assert!(h.is_stuck(), "{h:?}");
        assert!(!sup.restart());
        sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Soloist left behind by a Markify that crashed is stopped by the
    /// next start (found by Markify's pid file)
    #[test]
    fn a_soloist_left_by_a_crashed_markify_is_stopped() {
        let dir = tempdir("leftover");
        let bin = fake(&dir, "while true; do sleep 0.1; done");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        // The earlier Markify's Soloist, still running
        let mut orphan = Command::new(&bin).arg("--data-dir").arg(&data).spawn().unwrap();
        let pid = orphan.id();
        std::fs::write(data.join(PID_FILE), format!("{pid}\n")).unwrap();
        let reaper = std::thread::spawn(move || orphan.wait());
        std::fs::write(&bin, std::fs::read_to_string(&bin).unwrap().replace("while true; do sleep 0.1; done", RUNS))
            .unwrap();
        let sup = Supervisor::start(config(bin, &dir, "k"));
        let h = sup.wait_ready(Duration::from_secs(10));
        assert!(matches!(h, Health::Running { .. }), "{h:?}");
        reaper.join().unwrap().unwrap();
        assert!(!alive(pid), "the leftover was stopped");
        let Health::Running { pid: new, .. } = h else { unreachable!() };
        assert_eq!(std::fs::read_to_string(data.join(PID_FILE)).unwrap().trim(), new.to_string());
        sup.shutdown();
        assert!(!data.join(PID_FILE).exists(), "removed on a clean stop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Markify gone however it ended (its end of the pipe closed): the
    /// keeper stops Soloist
    #[test]
    fn soloist_ends_with_markify() {
        let mut soloist = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let mut keeper = Keeper::start(soloist.id()).unwrap();
        // What the kernel does to the pipe when Markify ends, even by SIGKILL
        drop(keeper.child.stdin.take());
        let until = Instant::now() + Duration::from_secs(5);
        while soloist.try_wait().unwrap().is_none() {
            assert!(Instant::now() < until, "the keeper didn't stop soloist");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(keeper.child.wait().unwrap().success());
    }

    /// Soloist ended under Markify's watch: the disarmed keeper signals nothing
    #[test]
    fn a_disarmed_keeper_signals_nothing() {
        let mut stand_in = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        Keeper::start(stand_in.id()).unwrap().disarm();
        std::thread::sleep(Duration::from_millis(300));
        assert!(stand_in.try_wait().unwrap().is_none(), "left alone");
        let _ = stand_in.kill();
        let _ = stand_in.wait();
    }

    /// A supervised Soloist has a keeper for its pid, and none after a clean stop
    #[test]
    fn a_running_soloist_has_a_keeper() {
        let dir = tempdir("keeper");
        let sup = Supervisor::start(config(fake(&dir, RUNS), &dir, "k"));
        let Health::Running { pid, .. } = sup.wait_ready(Duration::from_secs(10)) else { panic!() };
        let keepers = || {
            let out = Command::new("pgrep").args(["-f", &format!("markify-soloist-keeper {pid}$")]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).lines().count()
        };
        assert_eq!(keepers(), 1);
        sup.shutdown();
        assert_eq!(keepers(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A key that arrives later, with retry() right after "needs a key" was
    /// seen: the retry isn't lost
    #[test]
    fn a_retry_right_after_a_stuck_state_is_not_lost() {
        struct Later(Mutex<Option<String>>);
        impl KeySource for Later {
            fn key(&self) -> Option<String> {
                self.0.lock().unwrap().clone()
            }
        }
        for round in 0..10 {
            let dir = tempdir(&format!("retry{round}"));
            let keys = Arc::new(Later(Mutex::new(None)));
            let mut c = config(fake(&dir, RUNS), &dir, "");
            c.keys = keys.clone();
            let sup = Supervisor::start(c);
            let h = sup.wait_ready(Duration::from_secs(5));
            assert!(matches!(h, Health::NeedsKey(_)), "{h:?}");
            *keys.0.lock().unwrap() = Some("k".into());
            sup.retry();
            let h = sup.wait_ready(Duration::from_secs(5));
            assert!(matches!(h, Health::Running { .. }), "round {round}: {h:?}");
            sup.shutdown();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    // codesign is macOS's: elsewhere there's no signature to check
    #[cfg(target_os = "macos")]
    #[test]
    fn only_spotifys_signed_build_passes() {
        let dir = tempdir("unsigned");
        // Logs its argv and exits: if it's ever run, the test fails, not hangs
        let e = verify_signature(&fake(&dir, "exit 0")).unwrap_err().to_string();
        assert!(e.contains("isn't signed by Spotify"), "{e}");
        // Signed, but by Apple, not Spotify
        assert!(verify_signature(Path::new("/bin/ls")).is_err());
        // --version isn't run on an unsigned binary either
        assert!(version(&dir.join("soloist")).is_err());
        assert!(!dir.join("argv").exists(), "the fake was never run");
        if let Some(bin) = super::super::find_binary() {
            verify_signature(&bin).unwrap();
        }
        // The supervisor won't start an unsigned one
        let mut c = config(fake(&dir, RUNS), &dir, "k");
        c.verify_signature = true;
        let sup = Supervisor::start(c);
        let h = sup.wait_ready(Duration::from_secs(5));
        assert!(matches!(&h, Health::Failed(why) if why.contains("isn't signed by Spotify")), "{h:?}");
        assert!(!dir.join("argv").exists(), "never run");
        sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Soloist that can't be started from a folder whose name says
    /// "expired" isn't an expired build (a flaky test said so, 2026-12-06)
    #[test]
    fn only_soloist_itself_says_a_build_expired() {
        let dir = tempdir("expired-path");
        let sup = Supervisor::start(config(dir.join("expired-soloist"), &dir, "k"));
        let h = sup.wait_ready(Duration::from_secs(5));
        assert!(matches!(&h, Health::Failed(why) if why.contains("run ")), "{h:?}");
        sup.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_key_never_reaches_an_error_message() {
        assert_eq!(redact("bad key: abc123secret\n", "abc123secret"), "bad key: <api key>");
        let dir = tempdir("echo");
        let bin = dir.join("soloist");
        std::fs::write(&bin, "#!/bin/sh\nread KEY\necho \"rejected $KEY\" >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let e = provision_key(&bin, &dir.join("data"), "abc123secret").unwrap_err().to_string();
        assert!(!e.contains("abc123secret") && e.contains("<api key>"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
