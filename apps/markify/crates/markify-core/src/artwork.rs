//! Cover art: picked at the right size, downloaded once, kept on disk, and
//! handed to the UI decoded at display size.
//!
//! The bytes live in a [`kiln_net::url_cache`] (the same cache as Flint's
//! mail images): one file per image in `~/Library/Caches/markify/art`, named
//! by a hash of its URL; a few fetcher threads; requests for the same URL
//! share one download; least recently used files go first when the folder
//! passes its cap. Decoded images are kept in memory too (by URL and size),
//! under their own cap; that part is Markify's.
//!
//! The UI asks with [`Artwork::get`], which answers from memory at once or
//! starts the work and calls back when the image is ready. It never waits on
//! the network.

use crate::model::Art;
use image::{imageops, RgbaImage};
use kiln_net::url_cache::{self, Fetched, Layout, Priority, Status, UrlCache};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

#[cfg(test)]
use kiln_net::url_cache::hash;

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

/// The picture in a music file's tags, at `px`×`px` (reads the file: not
/// on the UI's thread)
pub fn in_file(path: &std::path::Path, px: u32) -> Option<RgbaImage> {
    let picture = markify_local_files::audio_file::embedded_picture(path).inspect_err(|e| log::debug!("[local] no picture: {e:#}")).ok()??;
    decode(&picture, px)
}

/// The side of a cover the owner picks for a playlist, at most
const COVER_SIDE: u32 = 640;
/// Its JPEG, at most: what Spotify documents for playlist covers (256 KB,
/// counted in base64)
const COVER_BYTES: usize = 256 * 1024 / 4 * 3;

/// An image file as a playlist's cover: turned the way its EXIF says, its
/// centre square, at most 640 px a side, as a JPEG Spotify will take
pub fn cover_jpeg(file: &[u8]) -> anyhow::Result<Vec<u8>> {
    use image::ImageDecoder;
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(file)).with_guessed_format()?.into_decoder()?;
    let turn = decoder.orientation()?;
    let mut img = image::DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(turn);
    let side = img.width().min(img.height());
    anyhow::ensure!(side > 0, "the image is empty");
    let square = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side);
    let square = if side > COVER_SIDE { square.resize_exact(COVER_SIDE, COVER_SIDE, imageops::FilterType::Lanczos3) } else { square };
    // A see-through picture on white, not on whatever its hidden pixels hold
    let mut flat = image::RgbaImage::from_pixel(square.width(), square.height(), image::Rgba([255; 4]));
    imageops::overlay(&mut flat, &square.to_rgba8(), 0, 0);
    let rgb = image::DynamicImage::ImageRgba8(flat).to_rgb8();
    let mut out = Vec::new();
    for quality in [90, 80, 65, 45, 25, 10] {
        out.clear();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(&rgb)?;
        if out.len() <= COVER_BYTES {
            break;
        }
    }
    Ok(out)
}

/// Decoded images, by (URL, size), with a use counter for LRU
#[derive(Default)]
struct Memory {
    decoded: HashMap<(String, u32), (Arc<RgbaImage>, u64)>,
    decoded_bytes: usize,
    clock: u64,
}

/// URL → callers waiting for it (each with the size they want)
type Waiting = HashMap<String, Vec<(u32, Done)>>;

struct Inner {
    /// The bytes, on disk
    cache: UrlCache,
    memory: Mutex<Memory>,
    waiting: Mutex<Waiting>,
    memory_cap: usize,
    /// Bumped by [`Artwork::forget`]: a download from before it isn't kept
    epoch: Arc<AtomicU64>,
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
        let config = url_cache::Config {
            // Files straight in `art/`, as before (and as other builds sharing the folder expect)
            layout: Layout::Flat,
            disk_cap,
            threads: PARALLEL,
            thread_name: "markify-art",
            retry_after: RETRY_AFTER,
            // A cover that couldn't be written is shown and fetched again next time
            fail_unstored: false,
            // The folder is trimmed only after a cover is stored
            evict_when: url_cache::EvictWhen::AfterStore,
            ..url_cache::Config::default()
        };
        let epoch = Arc::new(AtomicU64::new(0));
        let current = epoch.clone();
        let fetch = Arc::new(move |url: &str| {
            let asked = current.load(Ordering::SeqCst);
            let bytes = fetch(url).filter(|_| current.load(Ordering::SeqCst) == asked)?;
            Some(Fetched { bytes, truncated: false })
        });
        let cache = UrlCache::open(dir.clone(), config, fetch);
        let (bytes, covers) = cache.disk_usage();
        log::info!("[art] {} covers, {} MB in {}", covers, bytes / (1024 * 1024), dir.display());
        let inner = Inner { cache, memory: Mutex::default(), waiting: Mutex::default(), memory_cap, epoch };
        Artwork { inner: Arc::new(inner) }
    }

    fn lock(&self) -> MutexGuard<'_, Memory> {
        self.inner.lock()
    }

    /// The image for `art` at `px`×`px`, if it's decoded already; otherwise
    /// start getting it and call `done` when it's ready (on a fetcher
    /// thread). Generated fixture art and missing art answer `None`.
    pub fn get(&self, art: &Art, px: u32, done: Done) -> Option<Arc<RgbaImage>> {
        if let Art::InFile(path) = art {
            let path = path.clone();
            // Quick enough for a thread of its own; the UI keeps the result
            std::thread::spawn(move || done(in_file(&path, px).map(Arc::new)));
            return None;
        }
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
        if self.inner.cache.status(url) == Status::Failed {
            done(None);
            return None;
        }
        // Ask for it once; everyone after joins the same download
        let first = {
            let mut waiting = self.inner.waiting.lock().unwrap_or_else(|e| e.into_inner());
            match waiting.get_mut(url) {
                Some(waiters) => {
                    waiters.push((px, done));
                    false
                }
                None => {
                    waiting.insert(url.to_string(), vec![(px, done)]);
                    true
                }
            }
        };
        if first {
            let inner = self.inner.clone();
            let owned = url.to_string();
            self.inner.cache.request(url, Priority::Now, Box::new(move |bytes| inner.deliver(&owned, bytes)));
        }
        None
    }

    /// Decoded already, at this size
    pub fn cached(&self, url: &str, px: u32) -> Option<Arc<RgbaImage>> {
        let mut memory = self.lock();
        memory.clock += 1;
        let clock = memory.clock;
        let entry = memory.decoded.get_mut(&(url.to_string(), px))?;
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
        let cache = &self.inner.cache;
        for url in urls {
            // Skipped as before: on disk, on the way, or failed (however long ago)
            if cache.status(url) != Status::Unknown || cache.failed_at(url).is_some() {
                continue;
            }
            cache.request(url, Priority::Now, Box::new(|_| {}));
        }
    }

    /// Delete every cover, on disk and in memory (sign-out). Downloads on
    /// their way aren't kept. The cache works on, from empty: a file that's
    /// gone is fetched again.
    pub fn forget(&self) {
        self.inner.epoch.fetch_add(1, Ordering::SeqCst);
        for entry in std::fs::read_dir(self.inner.cache.dir()).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|t| t.is_file()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let mut memory = self.lock();
        memory.decoded.clear();
        memory.decoded_bytes = 0;
    }

    /// Bytes on disk, and images in the cache folder
    pub fn disk_usage(&self) -> (u64, usize) {
        self.inner.cache.disk_usage()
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
    fn lock(&self) -> MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The bytes for `url` are here (or couldn't be had): decode them for
    /// everyone waiting, once per size asked for
    fn deliver(&self, url: &str, bytes: Option<&[u8]>) {
        let waiters = self.waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(url).unwrap_or_default();
        match bytes {
            None => {
                log::debug!("[art] couldn't get {url}");
                for (_, done) in waiters {
                    done(None);
                }
            }
            Some(bytes) => {
                let mut by_size: HashMap<u32, Option<Arc<RgbaImage>>> = HashMap::new();
                for (px, done) in waiters {
                    let img = by_size
                        .entry(px)
                        .or_insert_with(|| {
                            let img = decode(bytes, px).map(Arc::new);
                            if let Some(img) = &img {
                                self.remember(url, px, img.clone());
                            }
                            img
                        })
                        .clone();
                    done(img);
                }
            }
        }
    }

    fn remember(&self, url: &str, px: u32, img: Arc<RgbaImage>) {
        let mut memory = self.lock();
        memory.clock += 1;
        let clock = memory.clock;
        let size = img.as_raw().len();
        if let Some(old) = memory.decoded.insert((url.to_string(), px), (img, clock)) {
            memory.decoded_bytes -= old.0.as_raw().len();
        }
        memory.decoded_bytes += size;
        while memory.decoded_bytes > self.memory_cap && memory.decoded.len() > 1 {
            let oldest = memory.decoded.iter().min_by_key(|(_, v)| v.1).map(|(k, _)| k.clone());
            let Some(k) = oldest else { break };
            if let Some(v) = memory.decoded.remove(&k) {
                memory.decoded_bytes -= v.0.as_raw().len();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picked_cover_is_a_square_jpeg_of_its_middle() {
        // 1200×600: red, green, blue thirds. The middle square is mostly green
        let wide = RgbaImage::from_fn(1200, 600, |x, _| match x {
            0..400 => image::Rgba([255, 0, 0, 255]),
            400..800 => image::Rgba([0, 255, 0, 255]),
            _ => image::Rgba([0, 0, 255, 255]),
        });
        let mut png = Vec::new();
        wide.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let jpeg = cover_jpeg(&png).unwrap();
        assert!(jpeg.starts_with(&[0xff, 0xd8, 0xff]) && jpeg.len() <= COVER_BYTES);
        let img = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (600, 600));
        assert!(img.get_pixel(300, 300).0[1] > 200 && img.get_pixel(5, 300).0[0] > 200 && img.get_pixel(595, 300).0[2] > 200);
        // Noise is the worst case for size
        let mut seed = 7u32;
        let noise = RgbaImage::from_fn(900, 1400, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgba([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8, 255])
        });
        let mut png = Vec::new();
        noise.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let jpeg = cover_jpeg(&png).unwrap();
        assert!(jpeg.len() <= COVER_BYTES, "{} bytes", jpeg.len());
        assert_eq!(image::load_from_memory(&jpeg).unwrap().to_rgb8().dimensions(), (640, 640));
        assert!(cover_jpeg(b"not an image").is_err());
    }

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
    fn forgetting_deletes_the_files_and_drops_downloads_on_their_way() {
        let dir = temp_dir("forget");
        let art = Artwork::open(dir.clone(), 1 << 20, 1 << 20, fake_fetch);
        let files = || std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.path().is_file()).count();
        assert!(art.load("https://f.example/kept", 32).is_some());
        assert_eq!(files(), 1);
        // On its way (30 ms) while the owner signs out
        let (tx, rx) = std::sync::mpsc::channel();
        art.get_url("https://f.example/late", 32, Box::new(move |img| tx.send(img.is_some()).unwrap()));
        std::thread::sleep(Duration::from_millis(10));
        art.forget();
        assert!(!rx.recv_timeout(Duration::from_secs(5)).unwrap(), "dropped, not kept");
        assert_eq!(files(), 0);
        assert!(art.cached("https://f.example/kept", 32).is_none());
        // And it works on: a cover asked for again is fetched again
        assert!(art.load("https://f.example/kept", 32).is_some());
        assert_eq!(files(), 1);
        let _ = std::fs::remove_dir_all(&dir);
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
