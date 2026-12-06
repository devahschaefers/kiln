//! Cover art: picked at the right size, downloaded once, kept on disk, and
//! handed to the UI decoded at display size.
//!
//! The same shape as Flint's `images.rs`: one file per image in
//! `~/Library/Caches/markify/art`, named by a hash of its URL; a few fetcher
//! threads; requests for the same URL share one download; least recently
//! used files go first when the folder passes its cap. Decoded images are
//! kept in memory too (by URL and size), under their own cap.
//!
//! The UI asks with [`Artwork::get`], which answers from memory at once or
//! starts the work and calls back when the image is ready. It never waits on
//! the network.

use crate::model::Art;
use image::{imageops, RgbaImage};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// Downloads in flight at once
const PARALLEL: usize = 8;
/// One image's whole request
const TIMEOUT: Duration = Duration::from_secs(20);
/// Covers are well under this
const MAX_IMAGE: u64 = 8 * 1024 * 1024;
/// Disk cap, and what eviction brings it back down to
pub const DISK_CAP: u64 = 512 * 1024 * 1024;
/// Decoded images kept in memory (bytes of RGBA)
pub const MEMORY_CAP: usize = 192 * 1024 * 1024;
/// A failed URL is tried again after this long
const RETRY_AFTER: Duration = Duration::from_secs(60);

/// Called once with the decoded image, or `None` when it couldn't be had
pub type Done = Box<dyn FnOnce(Option<Arc<RgbaImage>>) + Send>;

/// The URL to fetch for art shown `px` pixels wide (already scaled for the
/// display): the smallest one at least that wide
pub fn pick(art: &Art, px: u32) -> Option<&str> {
    art.url_for(px)
}

fn hash(url: &str) -> String {
    Sha1::digest(url.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Decode and fit into a `px`×`px` square: scaled to cover it and centered
/// (covers are square already; artist pictures sometimes aren't)
pub fn decode(bytes: &[u8], px: u32) -> Option<RgbaImage> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 || px == 0 {
        return None;
    }
    let side = w.min(h);
    let square =
        if w != h { imageops::crop_imm(&img, (w - side) / 2, (h - side) / 2, side, side).to_image() } else { img };
    if side == px {
        return Some(square);
    }
    // Lanczos when shrinking a lot looks best for covers; triangle is plenty
    // for small changes and much cheaper
    let filter = if side > px * 2 { imageops::FilterType::Lanczos3 } else { imageops::FilterType::Triangle };
    Some(imageops::resize(&square, px, px, filter))
}

struct Meta {
    size: u64,
    used: SystemTime,
}

#[derive(Default)]
struct State {
    /// Files on disk, by URL hash
    index: HashMap<String, Meta>,
    bytes: u64,
    /// URL → callers waiting for it (each with the size they want)
    pending: HashMap<String, Vec<(u32, Done)>>,
    queue: VecDeque<String>,
    failed: HashMap<String, Instant>,
    /// Decoded, by (URL, size), with a use counter for LRU
    decoded: HashMap<(String, u32), (Arc<RgbaImage>, u64)>,
    decoded_bytes: usize,
    clock: u64,
}

struct Inner {
    dir: PathBuf,
    state: Mutex<State>,
    wake: Condvar,
    disk_cap: u64,
    memory_cap: usize,
}

/// The artwork cache. Cheap to clone.
#[derive(Clone)]
pub struct Artwork {
    inner: Arc<Inner>,
}

impl Artwork {
    /// The app's cache in `~/Library/Caches/markify/art`
    pub fn global() -> &'static Artwork {
        static ART: OnceLock<Artwork> = OnceLock::new();
        ART.get_or_init(|| Artwork::open(crate::session::cache_dir().join("art"), DISK_CAP, MEMORY_CAP, fetch_http))
    }

    /// A cache in `dir`, filling it with `fetch` (tests pass their own)
    pub fn open(dir: PathBuf, disk_cap: u64, memory_cap: usize, fetch: fn(&str) -> Option<Vec<u8>>) -> Artwork {
        let _ = std::fs::create_dir_all(dir.join("tmp"));
        let mut state = State::default();
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            state.bytes += meta.len();
            state
                .index
                .insert(name, Meta { size: meta.len(), used: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH) });
        }
        log::info!("[art] {} covers, {} MB in {}", state.index.len(), state.bytes / (1024 * 1024), dir.display());
        let inner = Arc::new(Inner { dir, state: Mutex::new(state), wake: Condvar::new(), disk_cap, memory_cap });
        for n in 0..PARALLEL {
            let weak = Arc::downgrade(&inner);
            std::thread::Builder::new()
                .name(format!("markify-art-{n}"))
                .spawn(move || fetch_loop(weak, fetch))
                .expect("spawn an artwork fetcher");
        }
        Artwork { inner }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The image for `art` at `px`×`px`, if it's decoded already; otherwise
    /// start getting it and call `done` when it's ready (on a fetcher
    /// thread). Generated fixture art and missing art answer `None`.
    pub fn get(&self, art: &Art, px: u32, done: Done) -> Option<Arc<RgbaImage>> {
        let Some(url) = pick(art, px).map(str::to_string) else {
            done(None);
            return None;
        };
        self.get_url(&url, px, done)
    }

    /// As [`Artwork::get`], for a URL
    pub fn get_url(&self, url: &str, px: u32, done: Done) -> Option<Arc<RgbaImage>> {
        if let Some(img) = self.cached(url, px) {
            return Some(img);
        }
        let mut state = self.lock();
        if state.failed.get(url).is_some_and(|at| at.elapsed() < RETRY_AFTER) {
            drop(state);
            done(None);
            return None;
        }
        // Ask for it once; everyone after joins the same download
        match state.pending.get_mut(url) {
            Some(waiters) => waiters.push((px, done)),
            None => {
                state.pending.insert(url.to_string(), vec![(px, done)]);
                state.queue.push_back(url.to_string());
            }
        }
        drop(state);
        self.inner.wake.notify_one();
        None
    }

    /// Decoded already, at this size
    pub fn cached(&self, url: &str, px: u32) -> Option<Arc<RgbaImage>> {
        let mut state = self.lock();
        state.clock += 1;
        let clock = state.clock;
        let entry = state.decoded.get_mut(&(url.to_string(), px))?;
        entry.1 = clock;
        Some(entry.0.clone())
    }

    /// Blocking: the image at `px`, fetched and decoded now if needed
    pub fn load(&self, url: &str, px: u32) -> Option<Arc<RgbaImage>> {
        let (tx, rx) = std::sync::mpsc::channel();
        if let Some(img) = self.get_url(url, px, Box::new(move |img| drop(tx.send(img)))) {
            return Some(img);
        }
        rx.recv_timeout(TIMEOUT * 2).ok().flatten()
    }

    /// Fetch ahead (no decode): covers the UI will probably show next
    pub fn prefetch<'a>(&self, urls: impl IntoIterator<Item = &'a str>) {
        let mut state = self.lock();
        let mut queued = false;
        for url in urls {
            let h = hash(url);
            if state.index.contains_key(&h) || state.pending.contains_key(url) || state.failed.contains_key(url) {
                continue;
            }
            state.pending.insert(url.to_string(), Vec::new());
            state.queue.push_back(url.to_string());
            queued = true;
        }
        drop(state);
        if queued {
            self.inner.wake.notify_all();
        }
    }

    /// Bytes on disk, and images in the cache folder
    pub fn disk_usage(&self) -> (u64, usize) {
        let s = self.lock();
        (s.bytes, s.index.len())
    }
}

pub fn fetch_http(url: &str) -> Option<Vec<u8>> {
    static CLIENT: OnceLock<kiln_net::Client> = OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        kiln_net::Client::new(kiln_net::Config {
            timeout: Some(TIMEOUT),
            connect_timeout: None,
            max_body: MAX_IMAGE,
            user_agent: None,
            web_only: false,
            // A 4xx/5xx fails the request, as ureq does by default
            status_as_error: true,
        })
    });
    let res = client.get(url, &[]).ok()?;
    if !res.is_success() {
        return None;
    }
    Some(res.body)
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read(&self, h: &str) -> Option<Vec<u8>> {
        let path = self.dir.join(h);
        let bytes = std::fs::read(&path).ok()?;
        let _ = std::fs::File::options().write(true).open(&path).and_then(|f| f.set_modified(SystemTime::now()));
        if let Some(m) = self.lock().index.get_mut(h) {
            m.used = SystemTime::now();
        }
        Some(bytes)
    }

    fn store(&self, h: &str, bytes: &[u8]) -> bool {
        let tmp = self.dir.join("tmp").join(h);
        if std::fs::write(&tmp, bytes).is_err() || std::fs::rename(&tmp, self.dir.join(h)).is_err() {
            return false;
        }
        let mut state = self.lock();
        if let Some(old) = state.index.insert(h.to_string(), Meta { size: bytes.len() as u64, used: SystemTime::now() })
        {
            state.bytes -= old.size;
        }
        state.bytes += bytes.len() as u64;
        if state.bytes > self.disk_cap {
            evict_disk(&self.dir, &mut state, self.disk_cap / 10 * 9);
        }
        true
    }

    fn remember(&self, url: &str, px: u32, img: Arc<RgbaImage>) {
        let mut state = self.lock();
        state.clock += 1;
        let clock = state.clock;
        let size = img.as_raw().len();
        if let Some(old) = state.decoded.insert((url.to_string(), px), (img, clock)) {
            state.decoded_bytes -= old.0.as_raw().len();
        }
        state.decoded_bytes += size;
        while state.decoded_bytes > self.memory_cap && state.decoded.len() > 1 {
            let oldest = state.decoded.iter().min_by_key(|(_, v)| v.1).map(|(k, _)| k.clone());
            let Some(k) = oldest else { break };
            if let Some(v) = state.decoded.remove(&k) {
                state.decoded_bytes -= v.0.as_raw().len();
            }
        }
    }
}

/// Least recently used first, down to `low`
fn evict_disk(dir: &Path, state: &mut State, low: u64) {
    let mut order: Vec<(SystemTime, String)> = state.index.iter().map(|(h, m)| (m.used, h.clone())).collect();
    order.sort();
    for (_, h) in order {
        if state.bytes <= low {
            break;
        }
        if let Some(meta) = state.index.remove(&h) {
            let _ = std::fs::remove_file(dir.join(&h));
            state.bytes -= meta.size;
        }
    }
}

fn fetch_loop(inner: std::sync::Weak<Inner>, fetch: fn(&str) -> Option<Vec<u8>>) {
    loop {
        let Some(inner) = inner.upgrade() else { return };
        let url = {
            let mut state = inner.lock();
            loop {
                if let Some(url) = state.queue.pop_front() {
                    break Some(url);
                }
                let (s, timeout) =
                    inner.wake.wait_timeout(state, Duration::from_secs(5)).unwrap_or_else(|e| e.into_inner());
                state = s;
                if timeout.timed_out() && state.queue.is_empty() {
                    break None;
                }
            }
        };
        // Let go of the cache between waits so it can be dropped
        let Some(url) = url else { continue };
        let h = hash(&url);
        let known = inner.lock().index.contains_key(&h);
        let bytes = if known { inner.read(&h) } else { None }.or_else(|| {
            let bytes = fetch(&url)?;
            inner.store(&h, &bytes);
            Some(bytes)
        });
        let waiters = inner.lock().pending.remove(&url).unwrap_or_default();
        match bytes {
            None => {
                log::debug!("[art] couldn't get {url}");
                inner.lock().failed.insert(url.clone(), Instant::now());
                for (_, done) in waiters {
                    done(None);
                }
            }
            Some(bytes) => {
                // Decode once per size asked for
                let mut by_size: HashMap<u32, Option<Arc<RgbaImage>>> = HashMap::new();
                for (px, done) in waiters {
                    let img = by_size
                        .entry(px)
                        .or_insert_with(|| {
                            let img = decode(&bytes, px).map(Arc::new);
                            if let Some(img) = &img {
                                inner.remember(&url, px, img.clone());
                            }
                            img
                        })
                        .clone();
                    done(img);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Downloads per URL (tests run in parallel, so count per URL)
    static FETCHES: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

    fn fetches(url: &str) -> usize {
        FETCHES.lock().unwrap().as_ref().and_then(|m| m.get(url).copied()).unwrap_or(0)
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = RgbaImage::from_fn(w, h, |x, _| {
            if x < w / 2 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn fake_fetch(url: &str) -> Option<Vec<u8>> {
        *FETCHES.lock().unwrap().get_or_insert_with(HashMap::new).entry(url.to_string()).or_default() += 1;
        std::thread::sleep(Duration::from_millis(30));
        match url {
            u if u.ends_with("/missing") => None,
            u if u.ends_with("/wide") => Some(png(200, 100)),
            _ => Some(png(64, 64)),
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("markify-art-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn decodes_to_a_centered_square() {
        let img = decode(&png(200, 100), 50).unwrap();
        assert_eq!(img.dimensions(), (50, 50));
        // The middle of a 2:1 image is half red, half blue
        assert!(img.get_pixel(5, 25)[0] > 200 && img.get_pixel(45, 25)[2] > 200);
        assert!(decode(b"not an image", 10).is_none());
    }

    #[test]
    fn picks_by_size() {
        let art = Art::Urls(vec![("a/640".into(), 640), ("a/300".into(), 300), ("a/64".into(), 64)]);
        assert_eq!(pick(&art, 80), Some("a/300"));
        assert_eq!(pick(&art, 112), Some("a/300"));
        assert_eq!(pick(&art, 400), Some("a/640"));
        assert_eq!(pick(&Art::Generated(3), 80), None);
    }

    #[test]
    fn shares_downloads_and_caches_on_disk() {
        let dir = temp_dir("dedupe");
        let art = Artwork::open(dir.clone(), DISK_CAP, MEMORY_CAP, fake_fetch);
        let (tx, rx) = std::sync::mpsc::channel();
        for px in [40, 40, 80] {
            let tx = tx.clone();
            assert!(art
                .get_url("https://x.test/one", px, Box::new(move |img| tx.send(img.map(|i| i.width())).unwrap()))
                .is_none());
        }
        let mut sizes: Vec<u32> = (0..3).map(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap()).collect();
        sizes.sort();
        assert_eq!(sizes, vec![40, 40, 80]);
        assert_eq!(fetches("https://x.test/one"), 1, "one download for three asks");
        // From memory now
        assert!(art.cached("https://x.test/one", 40).is_some());
        // A fresh cache over the same folder reads it from disk, no download
        let again = Artwork::open(dir.clone(), DISK_CAP, MEMORY_CAP, fake_fetch);
        assert_eq!(again.load("https://x.test/one", 32).unwrap().width(), 32);
        assert_eq!(fetches("https://x.test/one"), 1, "read from disk");
        assert_eq!(again.disk_usage().1, 1);
        // Failures answer None and aren't retried at once
        assert!(again.load("https://x.test/missing", 32).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn evicts_least_recently_used() {
        let dir = temp_dir("evict");
        let one = png(64, 64).len() as u64;
        // Room for about two images
        let art = Artwork::open(dir.clone(), one * 2 + one / 2, 64 * 64 * 4 * 2, fake_fetch);
        for n in 0..5 {
            assert!(art.load(&format!("https://x.test/e{n}"), 64).is_some());
            std::thread::sleep(Duration::from_millis(20));
        }
        let (bytes, files) = art.disk_usage();
        assert!(bytes <= one * 2 + one / 2, "{bytes} over the cap");
        assert!(files <= 2);
        // The newest is still there; the oldest went
        assert!(dir.join(hash("https://x.test/e4")).exists());
        assert!(!dir.join(hash("https://x.test/e0")).exists());
        // Memory holds at most two decoded
        assert!(art.lock().decoded.len() <= 2);
        let _ = std::fs::remove_dir_all(dir);
    }
}
