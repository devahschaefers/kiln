//! A disk cache of what URLs answered: one file per URL, named by the SHA-1
//! of the URL, filled by a few worker threads.
//!
//! - Requests for a URL already on the way share one download; a
//!   [`Priority::Background`] one is raised to [`Priority::Now`] when someone
//!   starts waiting on it.
//! - Background work is held to `background_threads` at once and to
//!   `background_daily_bytes` a day, so what is on screen always has workers.
//! - A failed URL answers `None` at once for `retry_after`, then is tried again.
//! - Writes go to `tmp/<hash>` and are renamed into place.
//! - Over `disk_cap`, files are evicted down to 90 % of it: URLs fetched in
//!   the background and never used for `unused_grace` go first, then
//!   everything by last use (the file's mtime across restarts). When every
//!   file counts as used (the [`Layout::Flat`] cache, or one fetched only at
//!   `Now`), that is plain least-recently-used order.
//!
//! The cache holds bytes only: decoding, decoded-image memory and GPU
//! textures stay with the app. The network is a [`Fetch`] closure
//! ([`http`] over a [`crate::Client`] in the apps, a fake in tests).

use sha1::{Digest, Sha1};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

/// How often an idle worker looks at the clock (the background budget's day)
const IDLE: Duration = Duration::from_secs(5);
/// The background byte budget's period
const DAY: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// Someone is waiting (a render missed it, a cover slot is drawn empty)
    Now,
    /// Probably wanted soon; limited by `background_threads` and
    /// `background_daily_bytes`
    Background,
}

/// What a fetch returned
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetched {
    pub bytes: Vec<u8>,
    /// The body may have been cut at the client's `max_body`
    pub truncated: bool,
}

/// The network: the body of a successful response, or `None`
pub type Fetch = Arc<dyn Fn(&str) -> Option<Fetched> + Send + Sync>;

/// Called once, on a worker thread (or at once, on the caller's, for a URL
/// that failed recently): the bytes, or `None` when they couldn't be had
pub type Done = Box<dyn FnOnce(Option<&[u8]>) + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// On disk
    Cached,
    /// Queued or being fetched
    Pending,
    /// Failed within `retry_after`
    Failed,
    Unknown,
}

/// Where the files go under the cache's folder
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// `new/<hash>` (fetched in the background, not used yet) and
    /// `kept/<hash>` (used, or fetched for someone waiting). Flint's.
    Tiered,
    /// `<hash>` in the folder itself; every file counts as used. Markify's.
    Flat,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub layout: Layout,
    /// Eviction starts above this and brings it back to `disk_cap / 10 * 9`
    pub disk_cap: u64,
    /// Worker threads (requests in flight at once)
    pub threads: usize,
    /// Workers are named `<thread_name>-<n>`; also the log prefix
    pub thread_name: &'static str,
    /// Of the workers, how many may fetch in the background at once
    pub background_threads: usize,
    /// Background bytes per day; `None`: no limit
    pub background_daily_bytes: Option<u64>,
    /// Fetched in the background and never used this long: evicted first
    pub unused_grace: Duration,
    /// A failed URL answers `None` at once for this long
    pub retry_after: Duration,
    /// Whether fetched bytes may be cached; a rejected fetch counts as failed
    pub accept: fn(&Fetched) -> bool,
    /// A download that couldn't be written to disk (a full disk, `tmp/`
    /// gone): `true` counts the URL as failed for `retry_after`, as Flint
    /// always has; `false` hands the bytes over and fetches again next time,
    /// as Markify always has
    pub fail_unstored: bool,
    /// When the folder is checked against `disk_cap`
    pub evict_when: EvictWhen,
}

/// When a cache checks its folder against the cap
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvictWhen {
    /// After every job: a disk read, a failure or a stored download. Flint's.
    AfterEveryJob,
    /// Only after a download is stored, so a cache opened over its cap keeps
    /// its files until it next stores one (offline, never). Markify's.
    AfterStore,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            layout: Layout::Tiered,
            disk_cap: 512 * 1024 * 1024,
            threads: 8,
            thread_name: "url-cache",
            background_threads: 3,
            background_daily_bytes: None,
            unused_grace: Duration::from_secs(7 * 24 * 3600),
            retry_after: Duration::from_secs(60),
            accept: accept_all,
            fail_unstored: true,
            evict_when: EvictWhen::AfterEveryJob,
        }
    }
}

/// The SHA-1 of the URL in lowercase hex: its file name
pub fn hash(url: &str) -> String {
    Sha1::digest(url.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// http:// or https://, in any case
pub fn is_web(url: &str) -> bool {
    crate::client::is_web(url)
}

/// An HTML page rather than what was asked for (a captive portal, an error
/// page served with 200): after a BOM and whitespace, `<!doctype html` or
/// `<html`, in any case. SVG (`<?xml`, `<svg`) passes.
pub fn looks_like_html(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let start = bytes.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(bytes.len());
    let head = &bytes[start..bytes.len().min(start + 14)];
    let starts = |p: &[u8]| head.len() >= p.len() && head[..p.len()].eq_ignore_ascii_case(p);
    starts(b"<!doctype html") || starts(b"<html")
}

/// An `accept` hook: whole bodies that aren't HTML
pub fn complete_not_html(f: &Fetched) -> bool {
    !f.truncated && !looks_like_html(&f.bytes)
}

/// The default `accept` hook: everything
pub fn accept_all(_: &Fetched) -> bool {
    true
}

/// A [`Fetch`] over a client: a 2xx body, or `None` (an error or another
/// status). `truncated` when the body reached the client's `max_body`.
pub fn http(client: crate::Client) -> Fetch {
    Arc::new(move |url: &str| {
        let res = client.get(url, &[]).ok()?;
        if !res.is_success() {
            return None;
        }
        let truncated = res.body.len() as u64 >= client.config().max_body;
        Some(Fetched { bytes: res.body, truncated })
    })
}

struct Meta {
    size: u64,
    /// Used, or fetched for someone waiting (in `kept/` when tiered)
    kept: bool,
    /// Last use (or fetch, while unused)
    used: SystemTime,
}

struct Pending {
    priority: Priority,
    /// Each is called once when the URL lands or fails
    waiters: Vec<Done>,
}

#[derive(Default)]
struct State {
    /// Files on disk, by URL hash
    index: HashMap<String, Meta>,
    bytes: u64,
    /// By URL
    pending: HashMap<String, Pending>,
    failed: HashMap<String, Instant>,
    now_queue: VecDeque<String>,
    background_queue: VecDeque<String>,
    background_active: usize,
    /// Background bytes stored since `day_started`
    background_bytes: u64,
    day_started: Option<Instant>,
    /// The last handle was dropped: workers exit after their current job
    closed: bool,
}

struct Inner {
    dir: PathBuf,
    config: Config,
    fetch: Fetch,
    state: Mutex<State>,
    wake: Condvar,
    /// The background budget's period ([`DAY`]; shorter in tests)
    day: Duration,
}

/// The cache. Cheap to clone; the workers exit once the last clone is
/// dropped (after the fetch they're in, if any). Queued work is dropped
/// unanswered.
#[derive(Clone)]
pub struct UrlCache {
    handle: Arc<Handle>,
}

/// What the handles share (the workers hold `Inner` itself): dropping the
/// last one stops the workers
struct Handle {
    inner: Arc<Inner>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.inner.lock().closed = true;
        self.inner.wake.notify_all();
    }
}

impl UrlCache {
    /// The cache in `dir`: builds the index from the files there (their
    /// mtime is their last use) and starts the workers. Blocking; callers
    /// that care open it off the UI thread.
    pub fn open(dir: PathBuf, config: Config, fetch: Fetch) -> UrlCache {
        Self::open_with_day(dir, config, fetch, DAY)
    }

    fn open_with_day(dir: PathBuf, config: Config, fetch: Fetch, day: Duration) -> UrlCache {
        let mut state = State::default();
        match config.layout {
            Layout::Tiered => {
                for kept in [false, true] {
                    let sub = dir.join(if kept { "kept" } else { "new" });
                    let _ = std::fs::create_dir_all(&sub);
                    for entry in std::fs::read_dir(&sub).into_iter().flatten().flatten() {
                        let Ok(meta) = entry.metadata() else { continue };
                        let name = entry.file_name().to_string_lossy().into_owned();
                        let used = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                        state.bytes += meta.len();
                        state.index.insert(name, Meta { size: meta.len(), kept, used });
                    }
                }
                let _ = std::fs::create_dir_all(dir.join("tmp"));
            }
            Layout::Flat => {
                let _ = std::fs::create_dir_all(dir.join("tmp"));
                for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                    let Ok(meta) = entry.metadata() else { continue };
                    if !meta.is_file() {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let used = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    state.bytes += meta.len();
                    state.index.insert(name, Meta { size: meta.len(), kept: true, used });
                }
            }
        }
        let threads = config.threads;
        let name = config.thread_name;
        let inner = Arc::new(Inner { dir, config, fetch, state: Mutex::new(state), wake: Condvar::new(), day });
        for n in 0..threads {
            let inner = inner.clone();
            std::thread::Builder::new()
                .name(format!("{name}-{n}"))
                .spawn(move || inner.work())
                .expect("spawn a url cache worker");
        }
        UrlCache { handle: Arc::new(Handle { inner }) }
    }

    fn inner(&self) -> &Inner {
        &self.handle.inner
    }

    /// The cached bytes now, read on the calling thread. Marks the entry used
    /// (moving it to `kept/` if it was fetched ahead). A file removed under
    /// the cache drops its entry and answers `None`.
    pub fn read(&self, url: &str) -> Option<Vec<u8>> {
        self.inner().read(&hash(url), true)
    }

    pub fn status(&self, url: &str) -> Status {
        let state = self.inner().lock();
        if state.pending.contains_key(url) {
            Status::Pending
        } else if self.inner().failed_recently(&state, url) {
            Status::Failed
        } else if state.index.contains_key(&hash(url)) {
            Status::Cached
        } else {
            Status::Unknown
        }
    }

    /// When `url` last failed, however long ago. A later success doesn't
    /// clear it; only another failure moves it (Markify's prefetch relies on
    /// that).
    pub fn failed_at(&self, url: &str) -> Option<Instant> {
        self.inner().lock().failed.get(url).copied()
    }

    /// Get `url`. One that failed within `retry_after` answers `done(None)`
    /// at once. One on the way is joined (a Background one becomes Now).
    /// Anything else is queued; a worker reads it from disk if it's there,
    /// else fetches it.
    pub fn request(&self, url: &str, priority: Priority, done: Done) {
        let mut state = self.inner().lock();
        if self.inner().failed_recently(&state, url) {
            drop(state);
            done(None);
            return;
        }
        match state.pending.get_mut(url) {
            Some(p) => {
                p.waiters.push(done);
                if p.priority == Priority::Background && priority == Priority::Now {
                    p.priority = Priority::Now;
                    // Still queued: move it up (in flight: it lands soon anyway)
                    if let Some(i) = state.background_queue.iter().position(|u| u == url) {
                        state.background_queue.remove(i);
                        state.now_queue.push_back(url.to_string());
                    }
                }
            }
            None => {
                state.pending.insert(url.to_string(), Pending { priority, waiters: vec![done] });
                match priority {
                    Priority::Now => state.now_queue.push_back(url.to_string()),
                    Priority::Background => state.background_queue.push_back(url.to_string()),
                }
            }
        }
        drop(state);
        self.inner().wake.notify_all();
    }

    /// Fetch `urls` in the background, behind anything someone waits on.
    /// Non-web URLs and ones cached, on the way or failed recently are skipped.
    pub fn prefetch<I: IntoIterator<Item = S>, S: AsRef<str>>(&self, urls: I) {
        let mut state = self.inner().lock();
        let mut queued = false;
        for url in urls {
            let url = url.as_ref();
            if !is_web(url)
                || state.index.contains_key(&hash(url))
                || state.pending.contains_key(url)
                || self.inner().failed_recently(&state, url)
            {
                continue;
            }
            state.pending.insert(url.to_string(), Pending { priority: Priority::Background, waiters: Vec::new() });
            state.background_queue.push_back(url.to_string());
            queued = true;
        }
        drop(state);
        if queued {
            self.inner().wake.notify_all();
        }
    }

    /// Throw away a cached copy the app couldn't use (it doesn't decode):
    /// the file goes, and the URL counts as failed for `retry_after`
    pub fn discard(&self, url: &str) {
        let h = hash(url);
        let mut state = self.inner().lock();
        if let Some(meta) = state.index.remove(&h) {
            state.bytes -= meta.size;
            let _ = std::fs::remove_file(self.inner().path(&h, meta.kept));
        }
        state.failed.insert(url.to_string(), Instant::now());
    }

    /// Background fetches still queued
    pub fn background_queued(&self) -> usize {
        self.inner().lock().background_queue.len()
    }

    /// Bytes on disk, and files
    pub fn disk_usage(&self) -> (u64, usize) {
        let state = self.inner().lock();
        (state.bytes, state.index.len())
    }

    pub fn dir(&self) -> &Path {
        &self.inner().dir
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn failed_recently(&self, state: &State, url: &str) -> bool {
        state.failed.get(url).is_some_and(|at| at.elapsed() < self.config.retry_after)
    }

    fn path(&self, h: &str, kept: bool) -> PathBuf {
        match self.config.layout {
            Layout::Tiered => self.dir.join(if kept { "kept" } else { "new" }).join(h),
            Layout::Flat => self.dir.join(h),
        }
    }

    /// Cached bytes, marked used (and kept). A missing file drops its entry
    /// when `drop_missing`; a worker leaves it for the fetch that follows to
    /// replace.
    fn read(&self, h: &str, drop_missing: bool) -> Option<Vec<u8>> {
        let kept = self.lock().index.get(h)?.kept;
        let from = self.path(h, kept);
        let to = self.path(h, true);
        if !kept {
            let _ = std::fs::rename(&from, &to);
        }
        let bytes = std::fs::read(&to).or_else(|_| std::fs::read(&from));
        let mut state = self.lock();
        match bytes {
            Ok(bytes) => {
                if let Some(meta) = state.index.get_mut(h) {
                    meta.kept = true;
                    meta.used = SystemTime::now();
                }
                drop(state);
                let _ = std::fs::File::options().write(true).open(&to).and_then(|f| f.set_modified(SystemTime::now()));
                Some(bytes)
            }
            Err(_) => {
                if drop_missing {
                    if let Some(meta) = state.index.remove(h) {
                        state.bytes -= meta.size;
                    }
                }
                None
            }
        }
    }

    /// Into `tmp/`, then renamed into place
    fn write(&self, h: &str, bytes: &[u8], kept: bool) -> bool {
        let tmp = self.dir.join("tmp").join(h);
        std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, self.path(h, kept)).is_ok()
    }

    fn work(&self) {
        while let Some((url, priority)) = self.next_job() {
            self.run(&url, priority);
        }
    }

    /// The next URL to get, or `None` once the cache is dropped
    fn next_job(&self) -> Option<(String, Priority)> {
        let mut state = self.lock();
        loop {
            if state.closed {
                return None;
            }
            if let Some(url) = state.now_queue.pop_front() {
                return Some((url, Priority::Now));
            }
            let day = state.day_started.get_or_insert_with(Instant::now);
            if day.elapsed() > self.day {
                state.day_started = Some(Instant::now());
                state.background_bytes = 0;
            }
            let budget_left = self.config.background_daily_bytes.is_none_or(|cap| state.background_bytes < cap);
            if state.background_active < self.config.background_threads && budget_left {
                if let Some(url) = state.background_queue.pop_front() {
                    state.background_active += 1;
                    return Some((url, Priority::Background));
                }
            }
            state = self.wake.wait_timeout(state, IDLE).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    fn run(&self, url: &str, priority: Priority) {
        let h = hash(url);
        // On disk already (asked for while cached): no network
        let on_disk = self.lock().index.contains_key(&h);
        let mut bytes = if on_disk { self.read(&h, false) } else { None };
        // What a fetch stored: (size, kept), or None when it couldn't be
        let mut stored = None;
        let mut fetched = false;
        if bytes.is_none() {
            if let Some(f) = (self.fetch)(url).filter(|f| (self.config.accept)(f)) {
                // Fetched for someone waiting: used. Ahead: unused until read.
                let kept = priority == Priority::Now;
                stored = self.write(&h, &f.bytes, kept).then_some((f.bytes.len() as u64, kept));
                bytes = Some(f.bytes);
                fetched = true;
            }
        }
        log::debug!(
            "[{}] {priority:?} {} {}",
            self.config.thread_name,
            bytes.as_ref().map_or(0, |b| b.len()),
            crate::redact(url)
        );
        let mut state = self.lock();
        if priority == Priority::Background {
            state.background_active -= 1;
            state.background_bytes += stored.map_or(0, |(n, _)| n);
        }
        if let Some((size, kept)) = stored {
            if let Some(old) = state.index.insert(h, Meta { size, kept, used: SystemTime::now() }) {
                state.bytes -= old.size;
            }
            state.bytes += size;
        }
        // Nothing, or (where the app wants it) fetched but not stored: tried
        // again after retry_after
        if bytes.is_none() || (fetched && stored.is_none() && self.config.fail_unstored) {
            state.failed.insert(url.to_string(), Instant::now());
        }
        let check = match self.config.evict_when {
            EvictWhen::AfterEveryJob => true,
            EvictWhen::AfterStore => stored.is_some(),
        };
        if check && state.bytes > self.config.disk_cap {
            self.evict(&mut state);
        }
        let waiters = state.pending.remove(url).map(|p| p.waiters).unwrap_or_default();
        drop(state);
        self.wake.notify_all();
        for done in waiters {
            done(bytes.as_deref());
        }
    }

    /// Down to 90 % of the cap, in [`eviction_order`]
    fn evict(&self, state: &mut State) {
        let low = self.config.disk_cap / 10 * 9;
        let before = state.bytes;
        for h in eviction_order(&state.index, SystemTime::now(), self.config.unused_grace) {
            if state.bytes <= low {
                break;
            }
            if let Some(meta) = state.index.remove(&h) {
                let _ = std::fs::remove_file(self.path(&h, meta.kept));
                state.bytes -= meta.size;
            }
        }
        log::info!("[{}] evicted {} MB", self.config.thread_name, (before - state.bytes) / (1024 * 1024));
    }
}

/// Fetched ahead and unused past the grace first, then least recently used
/// (ties by hash). With every entry kept this is `(used, hash)`: plain LRU.
fn eviction_order(index: &HashMap<String, Meta>, now: SystemTime, grace: Duration) -> Vec<String> {
    let stale = |m: &Meta| !m.kept && now.duration_since(m.used).unwrap_or_default() > grace;
    let mut order: Vec<(bool, SystemTime, &String)> = index.iter().map(|(h, m)| (!stale(m), m.used, h)).collect();
    order.sort();
    order.into_iter().map(|(_, _, h)| h.clone()).collect()
}

#[cfg(test)]
mod tests;
