//! Remote images in mail bodies: a disk cache and the fetchers that fill it.
//!
//! The renderer never waits on the network. A render answers each image from
//! the cache, or with nothing (the image takes its size from its attributes
//! and CSS), and records what it missed; those are fetched at once (`Now`) and
//! the body renders again as they land. Mail the reader will probably open is
//! fetched ahead in the background (`Background`, see `crate::prefetch`) so
//! that it is already here.
//!
//! The cache is a [`kiln_net::url_cache`] (shared with Markify's cover art).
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
use futures::channel::mpsc::{unbounded, UnboundedReceiver};
use kiln_net::url_cache::{self, is_web, Layout, Priority, Status, UrlCache};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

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
/// Disk cap (eviction brings it back down to 90 %)
const CAP: u64 = 1024 * 1024 * 1024;
/// Images fetched ahead and never used are first to go after this long
const UNUSED_GRACE: Duration = Duration::from_secs(7 * 24 * 3600);
/// A failed image is tried again after this long (offline, a server hiccup)
const RETRY_AFTER: Duration = Duration::from_secs(60);

/// Load the cache's index off the main thread before the first render needs it
pub fn init() {
    std::thread::spawn(|| {
        images();
    });
}

fn images() -> &'static UrlCache {
    static IMAGES: OnceLock<UrlCache> = OnceLock::new();
    IMAGES.get_or_init(|| {
        let dir = cache_dir();
        let client = kiln_net::Client::new(kiln_net::Config {
            timeout: Some(TIMEOUT),
            connect_timeout: None,
            max_body: MAX_IMAGE,
            user_agent: None,
            web_only: false,
            // A 4xx/5xx fails the request, as ureq does by default
            status_as_error: true,
        });
        let config = url_cache::Config {
            layout: Layout::Tiered,
            disk_cap: CAP,
            threads: PARALLEL,
            thread_name: "mail-images",
            background_threads: BACKGROUND_PARALLEL,
            background_daily_bytes: Some(BACKGROUND_PER_DAY),
            unused_grace: UNUSED_GRACE,
            retry_after: RETRY_AFTER,
            // Everything a 2xx answered: the cache serves CSS and fonts to Blitz too
            accept: url_cache::accept_all,
            // An image that couldn't be written waits out the retry window
            fail_unstored: true,
            // The folder is checked after every fetch, failed ones too
            evict_when: url_cache::EvictWhen::AfterEveryJob,
        };
        let cache = UrlCache::open(dir.clone(), config, url_cache::http(client));
        let (bytes, images) = cache.disk_usage();
        log::info!("[images] cache: {} images, {} MB in {}", images, bytes / (1024 * 1024), dir.display());
        cache
    })
}

fn cache_dir() -> PathBuf {
    match flint_core::DIRS.profile() {
        Some(db) => db.with_extension("images"),
        None => flint_core::DIRS.cache_dir().join("images"),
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
        if images.status(url) == Status::Failed {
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
    for url in urls {
        match images.status(&url) {
            // Landed or failed since the render asked
            Status::Cached | Status::Failed => {
                let _ = tx.unbounded_send(());
            }
            Status::Pending | Status::Unknown => {
                let tx = tx.clone();
                images.request(
                    &url,
                    Priority::Now,
                    Box::new(move |_| {
                        let _ = tx.unbounded_send(());
                    }),
                );
            }
        }
    }
    rx
}

/// Fetch `urls` in the background, behind anything a render is waiting on.
/// Ones already cached, on the way or recently failed are skipped.
pub fn prefetch(urls: impl IntoIterator<Item = String>) {
    images().prefetch(urls);
}

/// Background fetches still queued
pub fn background_queued() -> usize {
    images().background_queued()
}
