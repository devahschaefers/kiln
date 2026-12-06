//! Remote images in mail bodies: a disk cache and the fetchers that fill it.
//!
//! The renderer never waits on the network. A render answers each image from
//! the cache, or with nothing (the image takes its size from its attributes
//! and CSS), and records what it missed; those are fetched at once (`Now`) and
//! the body renders again as they land. Mail the reader will probably open is
//! fetched ahead in the background (`Background`, see `crate::prefetch`) so
//! that it is already here.
//!
//! On disk, one file per image, named by a hash of its URL, in one of two
//! folders: `new/` holds images fetched ahead that no render has used yet,
//! `kept/` images a render has used. Over the size cap, images fetched ahead
//! and still unused after a week go first, then everything by last use. This
//! is S3-FIFO's idea (SOSP '23) shaped by the prefetch window: most prefetched
//! images are never looked at, so they must not push out the ones that were.
//!
//! The folder is `~/Library/Caches/flint/images` (`~/.cache/flint/images`
//! elsewhere), or next to `$FLINT_DB` when that is set.

use flint_html::Fetcher;
use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// Requests in flight at once
const PARALLEL: usize = 8;
/// Of those, background ones (the rest stay free for what is on screen)
const BACKGROUND_PARALLEL: usize = 3;
/// Background bytes per day, so a burst of image-heavy mail can't run away
const BACKGROUND_PER_DAY: u64 = 500 * 1024 * 1024;
/// One image's whole request
const TIMEOUT: Duration = Duration::from_secs(15);
/// Images larger than this are not worth a mail view
const MAX_IMAGE: u64 = 16 * 1024 * 1024;
/// Disk cap, and what eviction brings it back down to
const CAP: u64 = 1024 * 1024 * 1024;
const LOW_WATER: u64 = CAP / 10 * 9;
/// Images fetched ahead and never used are first to go after this long
const UNUSED_GRACE: Duration = Duration::from_secs(7 * 24 * 3600);
/// A failed image is tried again after this long (offline, a server hiccup)
const RETRY_AFTER: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Priority {
    /// A render is missing it
    Now,
    /// Mail the reader will probably open
    Background,
}

struct Meta {
    size: u64,
    /// In `kept/`: a render has used it
    kept: bool,
    /// Last use (or fetch, while unused)
    used: SystemTime,
}

struct Pending {
    priority: Priority,
    /// Each hears once when the image lands or fails
    waiters: Vec<UnboundedSender<()>>,
}

#[derive(Default)]
struct State {
    /// By URL hash
    index: HashMap<String, Meta>,
    bytes: u64,
    /// By URL
    pending: HashMap<String, Pending>,
    failed: HashMap<String, Instant>,
    now_queue: VecDeque<String>,
    background_queue: VecDeque<String>,
    background_active: usize,
    /// Background bytes fetched since `day_started`
    background_bytes: u64,
    day_started: Option<Instant>,
}

struct Images {
    dir: PathBuf,
    state: Mutex<State>,
    wake: Condvar,
}

/// Load the cache's index off the main thread before the first render needs it
pub fn init() {
    std::thread::spawn(|| {
        images();
    });
}

fn images() -> &'static Images {
    static IMAGES: OnceLock<Images> = OnceLock::new();
    IMAGES.get_or_init(|| {
        let dir = cache_dir();
        let mut state = State::default();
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
        log::info!("[images] cache: {} images, {} MB in {}", state.index.len(), state.bytes / (1024 * 1024), dir.display());
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).build().into();
        for n in 0..PARALLEL {
            let agent = agent.clone();
            std::thread::Builder::new()
                .name(format!("mail-images-{n}"))
                .spawn(move || fetch_loop(agent))
                .expect("spawn mail image fetcher");
        }
        Images { dir, state: Mutex::new(state), wake: Condvar::new() }
    })
}

fn cache_dir() -> PathBuf {
    if let Some(db) = std::env::var_os("FLINT_DB").filter(|p| !p.is_empty()) {
        return PathBuf::from(db).with_extension("images");
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let caches = if cfg!(target_os = "macos") {
        home.join("Library/Caches")
    } else {
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".cache"))
    };
    caches.join("flint/images")
}

fn hash(url: &str) -> String {
    Sha1::digest(url.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn path(dir: &Path, hash: &str, kept: bool) -> PathBuf {
    dir.join(if kept { "kept" } else { "new" }).join(hash)
}

fn is_web(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

impl Images {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Cached bytes, marked used (and kept, if it was fetched ahead)
    fn read(&self, url: &str) -> Option<Vec<u8>> {
        let h = hash(url);
        let kept = self.lock().index.get(&h)?.kept;
        let from = path(&self.dir, &h, kept);
        let to = path(&self.dir, &h, true);
        if !kept {
            let _ = std::fs::rename(&from, &to);
        }
        let bytes = std::fs::read(&to).or_else(|_| std::fs::read(&from));
        let mut state = self.lock();
        match bytes {
            Ok(bytes) => {
                if let Some(meta) = state.index.get_mut(&h) {
                    meta.kept = true;
                    meta.used = SystemTime::now();
                }
                drop(state);
                let _ = std::fs::File::options().write(true).open(&to).and_then(|f| f.set_modified(SystemTime::now()));
                Some(bytes)
            }
            // Removed under us: fetch it again
            Err(_) => {
                if let Some(meta) = state.index.remove(&h) {
                    state.bytes -= meta.size;
                }
                None
            }
        }
    }

    fn known(state: &State, url: &str) -> bool {
        state.index.contains_key(&hash(url))
            || state.pending.contains_key(url)
            || state.failed.get(url).is_some_and(|at| at.elapsed() < RETRY_AFTER)
    }
}

/// What a render fetches with: cached bytes, or nothing now (the URL is
/// added to `misses` for [`fetch`])
pub fn fetcher(misses: Arc<Mutex<HashSet<String>>>) -> Fetcher {
    Arc::new(move |url: &str| {
        if !is_web(url) {
            return None;
        }
        let images = images();
        if let Some(bytes) = images.read(url) {
            return Some(bytes);
        }
        if images.lock().failed.get(url).is_some_and(|at| at.elapsed() < RETRY_AFTER) {
            return None;
        }
        misses.lock().unwrap().insert(url.to_string());
        None
    })
}

/// Fetch `urls` now (ones already on the way are shared, and hurried along
/// if they were queued in the background). The receiver hears once per URL
/// as each lands or fails, and closes after the last.
pub fn fetch(urls: impl IntoIterator<Item = String>) -> UnboundedReceiver<()> {
    let (tx, rx) = unbounded();
    let images = images();
    let mut state = images.lock();
    for url in urls {
        if let Some(p) = state.pending.get_mut(&url) {
            p.waiters.push(tx.clone());
            if p.priority == Priority::Background {
                p.priority = Priority::Now;
                // Still queued: move it up (in flight: it lands soon anyway)
                if let Some(i) = state.background_queue.iter().position(|u| u == &url) {
                    state.background_queue.remove(i);
                    state.now_queue.push_back(url);
                }
            }
        } else if Images::known(&state, &url) {
            // Landed or failed since the render asked
            let _ = tx.unbounded_send(());
        } else {
            state.pending.insert(url.clone(), Pending { priority: Priority::Now, waiters: vec![tx.clone()] });
            state.now_queue.push_back(url);
        }
    }
    drop(state);
    images.wake.notify_all();
    rx
}

/// Fetch `urls` in the background, behind anything a render is waiting on.
/// Ones already cached, on the way or recently failed are skipped.
pub fn prefetch(urls: impl IntoIterator<Item = String>) {
    let images = images();
    let mut state = images.lock();
    let mut queued = false;
    for url in urls {
        if !is_web(&url) || Images::known(&state, &url) {
            continue;
        }
        state.pending.insert(url.clone(), Pending { priority: Priority::Background, waiters: Vec::new() });
        state.background_queue.push_back(url);
        queued = true;
    }
    drop(state);
    if queued {
        images.wake.notify_all();
    }
}

/// Background fetches still queued
pub fn background_queued() -> usize {
    images().lock().background_queue.len()
}

fn next_job(images: &Images) -> (String, Priority) {
    let mut state = images.lock();
    loop {
        if let Some(url) = state.now_queue.pop_front() {
            return (url, Priority::Now);
        }
        let day = state.day_started.get_or_insert_with(Instant::now);
        if day.elapsed() > Duration::from_secs(24 * 3600) {
            state.day_started = Some(Instant::now());
            state.background_bytes = 0;
        }
        if state.background_active < BACKGROUND_PARALLEL && state.background_bytes < BACKGROUND_PER_DAY {
            if let Some(url) = state.background_queue.pop_front() {
                state.background_active += 1;
                return (url, Priority::Background);
            }
        }
        state = images.wake.wait_timeout(state, Duration::from_secs(60)).unwrap_or_else(|e| e.into_inner()).0;
    }
}

fn fetch_loop(agent: ureq::Agent) {
    let images = images();
    loop {
        let (url, priority) = next_job(images);
        let bytes = get(&agent, &url);
        log::debug!("[images] {priority:?} {} {url}", bytes.as_ref().map(|b| b.len()).unwrap_or(0));
        let h = hash(&url);
        let stored = bytes.and_then(|bytes| {
            // Fetched for a render: it is used. Ahead: unused until shown.
            let kept = priority == Priority::Now;
            let tmp = images.dir.join("tmp").join(&h);
            std::fs::write(&tmp, &bytes).ok()?;
            std::fs::rename(&tmp, path(&images.dir, &h, kept)).ok()?;
            Some((bytes.len() as u64, kept))
        });
        let mut state = images.lock();
        if priority == Priority::Background {
            state.background_active -= 1;
            state.background_bytes += stored.map(|(n, _)| n).unwrap_or(0);
        }
        match stored {
            Some((size, kept)) => {
                if let Some(old) = state.index.insert(h, Meta { size, kept, used: SystemTime::now() }) {
                    state.bytes -= old.size;
                }
                state.bytes += size;
            }
            None => {
                state.failed.insert(url.clone(), Instant::now());
            }
        }
        if let Some(p) = state.pending.remove(&url) {
            for w in p.waiters {
                let _ = w.unbounded_send(());
            }
        }
        if state.bytes > CAP {
            evict(&images.dir, &mut state);
        }
        drop(state);
        images.wake.notify_all();
    }
}

/// Down to [`LOW_WATER`]: unused prefetches past their grace first, then
/// least recently used
fn evict(dir: &Path, state: &mut State) {
    let now = SystemTime::now();
    let stale = |m: &Meta| !m.kept && now.duration_since(m.used).unwrap_or_default() > UNUSED_GRACE;
    let mut order: Vec<(bool, SystemTime, String)> =
        state.index.iter().map(|(h, m)| (!stale(m), m.used, h.clone())).collect();
    order.sort();
    let before = state.bytes;
    for (_, _, h) in order {
        if state.bytes <= LOW_WATER {
            break;
        }
        if let Some(meta) = state.index.remove(&h) {
            let _ = std::fs::remove_file(path(dir, &h, meta.kept));
            state.bytes -= meta.size;
        }
    }
    log::info!("[images] evicted {} MB", (before - state.bytes) / (1024 * 1024));
}

fn get(agent: &ureq::Agent, url: &str) -> Option<Vec<u8>> {
    let mut res = agent.get(url).call().ok()?;
    if !res.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    res.body_mut().as_reader().take(MAX_IMAGE).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}
