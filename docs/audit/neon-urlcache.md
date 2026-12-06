# Design Analysis: `kiln_net::url_cache` (Shared URL Byte Cache)

Read-only analysis of Flint (`~/Dev/Flint`) and Markify (`~/Dev/Markify`) for unifying their URL-keyed disk byte caches (`Flint/crates/flint/src/images.rs` and `Markify/crates/markify-core/src/artwork.rs`) and deciding the boundary with decoding and Markify's GPU image store (`Markify/crates/markify/src/art.rs`). Every `file:line` below was verified by directly reading the source.

> **Factual note vs. prior summaries:** `Markify/crates/markify-core/src/artwork.rs:24` actually runs **`PARALLEL = 8`** fetcher threads (`const PARALLEL: usize = 8;`), matching Flint's `8` — not `4` as noted in earlier summaries.

---

## 1. Side-by-Side Inventory

| Concern | Flint (`crates/flint/src/images.rs` + callers) | Markify (`crates/markify-core/src/artwork.rs` + `crates/markify/src/art.rs`) |
|---|---|---|
| **Role & resource types** | Remote resources fetched for Blitz HTML mail renders: images (PNG/JPEG/GIF/WebP/SVG), remote CSS stylesheets (`<link rel=stylesheet>`), and web fonts (`flint-html/src/lib.rs:96,164-186,815-822`). | Album, artist, and playlist cover images only (`artwork.rs:1-8`, `model.rs:8-35`). `Art::url_for` (`model.rs:22-31`) picks the smallest URL `>= px` wide. |
| **Instance model & lifecycle** | Process-global `static IMAGES: OnceLock<Images>` (`images.rs:98-126`). Immortal worker threads; no shutdown or drop. | Cloneable handle `Artwork { inner: Arc<Inner> }` (`artwork.rs:98-101`) with `Artwork::open(dir, disk_cap, memory_cap, fetch)` (`:111`) plus `Artwork::global()` singleton (`:105-108`). Attempts thread exit via `Weak<Inner>` (`:128,301`), which is **broken** (see **B1**). |
| **Keys & hashing** | Lowercase 40-char hex SHA-1 of exact URL string (`images.rs:141-143`). In-memory `pending`/`failed` keyed by raw URL `String`; `index` keyed by SHA-1 hex (`:72-76`). | Identical lowercase 40-char hex SHA-1 (`artwork.rs:45-47`). `pending`/`failed` keyed by raw URL; `index` by SHA-1; `decoded` by `(String, u32)` (`:77-84`). |
| **Disk directory & layout** | `$FLINT_DB.images` if set, else `~/Library/Caches/flint/images` / `$XDG_CACHE_HOME/flint/images` (`images.rs:128-139`). **3 subdirs**: `new/<sha1>` (unused prefetches), `kept/<sha1>` (used by a render), `tmp/<sha1>` (`:103-114,145-147`). | `~/Library/Caches/markify/art` / `$XDG_CACHE_HOME/markify/art` (`artwork.rs:107`, `session.rs:50-70`). **Flat layout + tmp**: `<dir>/<sha1>` and `<dir>/tmp/<sha1>` (`:112,239,249`). |
| **Atomic writes** | Writes `dir/tmp/<sha1>`, then `fs::rename` into `kept/<sha1>` or `new/<sha1>` (`images.rs:303-306`). No cleanup on failure; no startup sweep. | Writes `dir/tmp/<sha1>`, then `fs::rename` to `dir/<sha1>` (`artwork.rs:249-251`). No cleanup on failure; no startup sweep; **fixed name collides** if `markify` and `markify-cli` run concurrently (see **B8**). |
| **Index & metadata** | In-memory `HashMap<String, Meta { size: u64, kept: bool, used: SystemTime }>` + running `bytes: u64` (`images.rs:55-61,72-73`). No persistent index file; filesystem mtime is source of truth. On hit, updates `meta.used = now`, promotes `new/ -> kept/`, and opens file write-mode to call `set_modified(now)` (`:165-177`). | In-memory `HashMap<String, Meta { size: u64, used: SystemTime }>` + running `bytes: u64` (`artwork.rs:69-78`). No persistent index file; mtime is source of truth. On hit (`inner.read`), opens file write-mode to call `set_modified(now)` and updates `meta.used` (`:241-244`). |
| **Eviction policy & budgets** | Disk cap `1 GiB` (`:40`), low-water `90%` = `900 MiB` (`CAP / 10 * 9`, `:41`). S3-FIFO-inspired 2-tier eviction (`images.rs:339-356`): sort by `(!stale, used, hash)` where `stale = !kept && age > UNUSED_GRACE (7d)` (`:43,341-344`), deleting stale unused prefetches first, then oldest `used` overall until `bytes <= LOW_WATER`. Triggered synchronously under `state` mutex after a store pushes `bytes > CAP` (`:329-331`). | Disk cap `512 MiB` (`artwork.rs:30`), low-water `90%` (`disk_cap / 10 * 9`, `:260`). Pure LRU (`artwork.rs:285-297`): sort by `(used, hash)`, delete oldest until `bytes <= low`. Triggered synchronously under `state` mutex after a store pushes `bytes > disk_cap` (`:259-261`). Decoded RAM cap: `192 MiB` RGBA LRU (`:32,265-281`), O(N) `min_by_key` eviction keeping at least 1 entry (`:274`). |
| **Startup (scan, rebuild)** | `main.rs:48` calls `images::init()`, which spawns a thread to run `images()` (`:92-96`) off the main thread. Scans `new/` then `kept/` (`:103-113`), sums `meta.len()` into `bytes`, inserts into `index`. Does **not** check `is_file()`, does **not** deduplicate if same hash exists in both `new/` and `kept/` (**B9**), does **not** sweep `tmp/`, does **not** evict if already over cap. | No startup pre-init. `Artwork::global()` initializes lazily on the **first caller's thread** — which in live runs is the GPUI main thread inside `MarkifyApp::cover()` (`app.rs:1160`, `session.rs:256`), blocking the UI frame to `read_dir` + `stat` every cover and spawn 8 threads (**B7**). Skips `!meta.is_file()` (`:116`), does **not** sweep `tmp/`, does **not** evict if already over cap. |
| **Concurrency, threads, queueing** | `PARALLEL = 8` OS threads named `mail-images-N` (`images.rs:30,117-123`). Two FIFO `VecDeque<String>` queues: `now_queue` (drained first) and `background_queue` (capped at `BACKGROUND_PARALLEL = 3` active and `BACKGROUND_PER_DAY = 500 MiB` rolling 24h window, `:32-34,77-82,272-291`). Condvar `wait_timeout(60s)` (`:289`). | `PARALLEL = 8` OS threads named `markify-art-N` (`artwork.rs:24,127-133`). Single FIFO `VecDeque<String>` (`:81,305`). No priority separation, no background cap or daily byte budget. Condvar `wait_timeout(5s)` (`:309`). |
| **In-flight dedupe** | `pending: HashMap<String, Pending { priority, waiters }>` (`images.rs:63-67,75`). Concurrent `fetch()` for an in-flight URL appends its `UnboundedSender<()>` to `waiters`; if queued at `Background`, promotes priority to `Now` and moves URL from `background_queue` to `now_queue` (`:224-233`). Inserts into `index` *before* removing `pending` under one lock (`:313-328`) — zero gap. | `pending: HashMap<String, Vec<(u32, Done)>>` (`artwork.rs:80`). Concurrent `get_url()` for the same URL appends `(px, done)` to `pending[url]` (`:164-170`); worker decodes once per distinct `px` via `by_size` map (`:336-349`). Removes `pending` *before* decoding/remembering (`:325-349`), leaving a decode-duration race (**B12**). |
| **Prefetch** | Active: `flint/src/prefetch.rs` scores inbox messages by sender open-rate on a dedicated `image-prefetch` thread (5 min min gap) and calls `images::prefetch(shown_images(&html))` (`prefetch.rs:85-95`), reading `images::background_queued()` for logging. | `Artwork::prefetch` (`artwork.rs:196-212`) is **dead code** (never called). Instead, `MarkifyApp::warm_covers` (`app.rs:1018-1030`) pre-warms artist pages by calling `self.art.fetch(art, bucket(size), Box::new(|_| {}))`, which fetches **and decodes** at normal FIFO priority into the 192 MiB RGBA cache. |
| **Failure handling & negative cache** | `failed: HashMap<String, Instant>` (`images.rs:76`), `RETRY_AFTER = 60s` (`:45`). Checked consistently in `known()` (`:193`), `fetcher()` (`:208`), `fetch()` (`:234`), and `prefetch()` (`:254`). Never pruned on success (`:314-319`, **B14**). Disk read ENOENT removes stale entry from `index` and decrements `bytes` (`:181-185`). | `failed: HashMap<String, Instant>` (`artwork.rs:82`), `RETRY_AFTER = 60s` (`:34`). Checked with `RETRY_AFTER` in `get_url()` (`:158`), but **`prefetch()` checks `failed.contains_key(url)` with NO TTL** (`:201`, **B2**). Never pruned on success (**B14**). Disk read failure falls through to network without removing phantom `index` entry (**B11**). `ArtStore` stores permanent `Entry::Failed` with no retry (`art.rs:72,109`, **B6**). |
| **Validation before caching** | **None.** Any HTTP 2xx body is cached as-is (`images.rs:358-366`), including truncated >16 MiB bodies (**B4**). Note: **cannot** require image magic bytes unconditionally because Blitz also fetches remote CSS stylesheets and fonts via `MailNet` (`flint-html/src/lib.rs:96,164-186,815-822`). | **None.** `fetch_loop` calls `inner.store(&h, &bytes)` (`artwork.rs:322`) **before** `decode(&bytes, px)` (`:341`). Captive-portal `200 OK` HTML or >8 MiB truncated bytes are written permanently to disk and poison the cover forever (**B3**). |
| **Size caps, timeouts, URL scheme checks** | `TIMEOUT = 15s` (`images.rs:36`), `MAX_IMAGE = 16 MiB` (`:38`) via `.take(MAX_IMAGE)` (silent truncation, **B4**), ureq default UA, `http_status_as_error(true)` default (`:116,359-360`). `is_web()` (`http://` / `https://`, case-insensitive, `:149-152`) checked in `fetcher()` (`:201`) and `prefetch()` (`:254`), omitted in `fetch()` (`:223`). Separate GPUI `HttpClient` in `flint/src/http.rs` (20s, 16 MiB, `http_status_as_error(false)`, spawns 1 OS thread/req, currently unused by `img()`). | `TIMEOUT = 20s` (`artwork.rs:26`), `MAX_IMAGE = 8 MiB` (`:28`) via `.take(MAX_IMAGE)` (silent truncation, **B3**), ureq default UA (`static AGENT`, `:222-223`), `http_status_as_error(true)` default (`:224-225`). **No** explicit `is_web()` scheme check anywhere (`artwork.rs:153,196,224`, **B13**). `load()` has `recv_timeout(TIMEOUT * 2)` = 40s (`:192`). |
| **Decode & memory tier** | **No decode and no memory tier in `images.rs`.** Blitz (`flint-html`) decodes raw `Vec<u8>` on its `HtmlWorker` thread and paints the whole mail body into one `vello_cpu` RGBA bitmap (`mailview.rs:200-206`), converted to straight BGRA `RenderImage` (`:162-174`). | **Two-tier decode + memory cache**: (1) `artwork.rs:51-67` decodes & center-crops/resizes (Lanczos3 if `side > px*2`, else Triangle) to `RgbaImage` on `markify-art-N` workers, cached in `192 MiB` LRU (`:84-86,265-281`). (2) `markify/src/art.rs:189-199` computes `dominant_color` and swaps RGBA→BGRA into `Arc<RenderImage>` on GPUI `background_executor` (`app.rs:1164-1175`), stored in **uncapped** `ArtStore` (`art.rs:38-39`, **B5**). |
| **How callers wait** | **Sync disk hit + futures stream:** `fetcher()` reads disk synchronously on Blitz's worker thread and records misses (`images.rs:199-214`). `fetch(urls)` returns `futures::channel::mpsc::UnboundedReceiver<()>` yielding once per URL and closing after the last (`:219-245`). `mailview.rs:273-293` batches arrivals in 120 ms windows (`select_biased!`). | **Sync RAM hit + callback (`FnOnce`):** `get()` / `get_url()` returns `Option<Arc<RgbaImage>>` immediately from RAM, else invokes `Done = Box<dyn FnOnce(Option<Arc<RgbaImage>>) + Send>` on a worker thread (`artwork.rs:37,144-174`). `app.rs:1156-1161`, `app.rs:522-526`, and `art.rs:142-154` each bridge `Done` to a `futures::channel::oneshot`. `load()` bridges `Done` to `std::sync::mpsc` (`artwork.rs:187-193`). |
| **GPUI integration** | `images.rs` has **zero** GPUI dependency. `mailview.rs:185-293` runs Blitz on `cx.background_spawn`, calls `images::fetch`, awaits `UnboundedReceiver<()>` in `cx.spawn`, marks `body.stale = true`, calls `cx.notify()`. Keeps up to `WARM_THREADS = 4` hovered threads (`:42`). | `artwork.rs` has **zero** GPUI dependency. `markify/src/art.rs` (`ArtStore`) + `app.rs:1139-1210` manage GPUI `RenderImage`, buckets `[64,128,256,512,640]`, `160 ms` fade-in (`pump_fades` 16 ms loop), `Art::Mosaic` 2×2 composition, `Art::Generated` fixtures, dominant color wash, and `dev.rs:442` waits for `art.loading() == 0` before screenshots. `markify-macos` Now Playing also calls `Artwork::global().get(..., 600, done)` (`app.rs:526`). |
| **Cancellation** | None for in-flight HTTP. When user leaves a thread (and it isn't in `warm`), `images_landed()` returns `false`, `await_images()` returns and drops `UnboundedReceiver<()>`; worker finishes caching and ignores closed channel (`images.rs:326`). | None for in-flight HTTP or decode. Rapid scrolling enqueues every visible row into FIFO `queue` and `ArtStore` `Entry::Loading`; all complete and stay cached. |
| **Tests & fakes** | **Zero unit tests** in `images.rs` (blocked by `OnceLock` singleton & hardcoded `ureq` + `cache_dir`). `prefetch.rs:124-166` tests open-chance heuristics. `flint-html/examples/corpus.rs` injects a placeholder `Fetcher`. | **4 unit tests** in `artwork.rs:355-460` (`decodes_to_a_centered_square`, `picks_by_size`, `shares_downloads_and_caches_on_disk`, `evicts_least_recently_used`) using `Artwork::open(..., fake_fetch)` and a static `FETCHES` counter. **4 unit tests** in `art.rs:201-277` (`mosaic`, `compose_mosaic` late/fail, `bucket`) using a closure `Fetch` fake. CLI benchmarks in `markify-cli/src/main.rs:257-327,361-390`. |

---

## 2. Classification: `SAME` / `SIMILAR` / `APP-SPECIFIC`

| Concern | Verdict | Justification from Code |
|---|---|---|
| **URL hashing (40-char lowercase SHA-1)** | **SAME** | Byte-for-byte identical in `flint/src/images.rs:141-143` and `markify-core/src/artwork.rs:45-47`. Must stay identical so existing on-disk caches keep working. |
| **Atomic disk writes + temp sweep** | **SAME** | Both write temp then rename (`images.rs:303-305`, `artwork.rs:248-251`) and share the same stale-tmp leak. Both should use `kiln_core::fs::write_atomic` + startup sweep of `*.tmp` and legacy `tmp/`. |
| **Startup directory scan & mtime-based index** | **SAME** | Both reconstruct `HashMap<sha1, Meta>` + `bytes: u64` from `read_dir` + `metadata().modified()` (`images.rs:103-113`, `artwork.rs:114-124`) and touch mtime on read. |
| **In-flight URL dedupe (`pending` map)** | **SAME** | Both coalesce concurrent requests for the same URL into one download and notify all waiters on completion (`images.rs:224-240,324-328`, `artwork.rs:164-170,325-350`). |
| **Negative cache (`failed` map + cooldown)** | **SAME** | Both use `HashMap<String, Instant>` with `RETRY_AFTER = 60s` (`images.rs:45,76,193`, `artwork.rs:34,82,158`). Sharing fixes Markify's `prefetch` permanent-fail bug (`artwork.rs:201`). |
| **Strict size cap (`max_body + 1`, reject truncation)** | **SAME** | Both currently silently truncate via `.take(MAX_IMAGE)` (`images.rs:364`, `artwork.rs:229`). Rejecting oversized bodies via `kiln_net::Client` (`ErrorKind::TooLarge`) fixes both. |
| **URL scheme check (`http://` / `https://`)** | **SAME** | Flint checks `is_web` (`images.rs:149-152`); Markify omitted it (`artwork.rs:224`). `kiln_net::Client` (`web_only: true`) + early check before queueing serves both. |
| **Worker pool & clean shutdown** | **SIMILAR** | Both run `8` named OS worker threads on `Mutex<State> + Condvar` (`images.rs:30,117-123`, `artwork.rs:24,127-133`). Parameterize thread count, thread name prefix, and provide a `Drop`-driven shutdown guard so testable instances exit cleanly. |
| **HTTP transport config (timeout, max_body, fake fetch)** | **SIMILAR** | Flint: `15s`, `16 MiB`; Markify: `20s`, `8 MiB`; tests inject `Fn(&str) -> Option<Vec<u8>>`. Parameterize via `kiln_net::Client` (`Config`) or injectable `FetchFn`. |
| **Disk cap & low-water fraction** | **SIMILAR** | Flint: `1 GiB` / `90%`; Markify: `512 MiB` / `90%`. Same low-water eviction loop, parameterized by `disk_cap` and `low_water_fraction`. |
| **Disk layout & eviction tiering** | **SIMILAR** | Flint uses 2 folders (`new/` + `kept/`) with 7-day unused-prefetch grace (`images.rs:103,339-356`); Markify uses 1 flat folder with pure LRU (`artwork.rs:114,285-297`). Share cleanly via `Eviction::{Lru, TwoTier { unused_grace }}`, preserving exact existing folder layouts. |
| **Priority queues & background daily byte budget** | **SIMILAR** | Flint has `Now` vs `Background` queues, `background_parallel = 3`, `background_bytes_per_day = Some(500 MiB)`, and `Background -> Now` promotion (`images.rs:32-34,226-233,272-291`). Markify has a single queue (`background_parallel = 0` or unbounded/unused today, `background_bytes_per_day = None`). One `UrlCache` handles both with ~20 extra lines when `Priority::Background` is supported. |
| **Pre-cache content validation** | **SIMILAR** | Markify caches only decodable images and must reject HTML/corrupt payloads; Flint caches images + SVG + CSS + fonts for Blitz. Share as an optional `validate: Option<ValidateFn>` hook plus `invalidate(url)` for self-healing. |
| **Caller wait/delivery style** | **SIMILAR** | Flint needs sync disk lookup (`read_cached`), non-reading completion notify (`ensure` -> `UnboundedReceiver<()>` in 8-line adapter), and `is_failed`. Markify needs worker-thread disk-or-network byte delivery (`get` -> `FnOnce(Option<Arc<[u8]>>)`). Providing `read_cached`, `get`, `ensure`, and `prefetch` covers both without pulling `futures` into `kiln-net`. |
| **Image decode, crop/resize & RGBA memory LRU** | **APP-SPECIFIC** | Only Markify decodes bytes into `px × px` `RgbaImage`s (`artwork.rs:51-67,265-281`); Flint hands raw bytes directly to Blitz (`flint-html`). Keeping `image` out of `kiln-net` keeps `kiln-net` minimal and format-agnostic. |
| **Prefetch selection policy** | **APP-SPECIFIC** | Flint's Priority-Inbox sender open-rate heuristic (`flint/src/prefetch.rs`) vs. Markify's artist-page `warm_covers` (`markify/src/app.rs:1018-1030`). |
| **`Art` URL picking, `Mosaic`, `Generated` fixtures, `ArtStore` (GPUI `RenderImage`, fade-in, dominant color)** | **APP-SPECIFIC** | Markify-only (`model.rs`, `markify/src/art.rs`, `hearth/src/art.rs`). Flint's only `RenderImage` is full-page Blitz output (`mailview.rs:70`), which has no keyed tile cache, buckets, or fade-in. |
| **Flint `flint/src/http.rs` (GPUI `HttpClient` bridge)** | **APP-SPECIFIC** | Only Flint installs a GPUI `HttpClient` (`flint/src/main.rs:53`); its body can delegate to `kiln_net::Client`, while the GPUI trait impl stays in Flint (or `kiln-ui` only if a second app needs it). |

---

## 3. Proposed API: `kiln_net::url_cache`

### 3.1 Crate Placement & Dependencies

Put this in **`kiln_net::url_cache`** (inside the existing `kiln-net` crate), **not** a separate crate:
- It directly wraps `kiln_net::Client` (reusing its timeouts, `max_body` truncation check, `web_only` guard, and `ureq` agent) and `kiln_core::fs::write_atomic`.
- Its only additional dependency is `sha1 = "0.10"` (already in both Flint and Markify's lockfiles; optionally behind a default feature `url-cache` if a future consumer wants `kiln-net` without `sha1`).
- **Zero** dependency on `gpui`, `image`, `futures`, or `tokio`.

### 3.2 Types & Signatures

```rust
// kiln_net::url_cache
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Priority of a cache request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// Needed on screen now; preempts `Background` and marks entry `kept` in `TwoTier` mode.
    Now,
    /// Speculative prefetch; capped by `background_parallel` and `background_bytes_per_day`.
    Background,
}

/// On-disk folder layout and eviction order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eviction {
    /// Flat folder (`<dir>/<sha1>`), pure LRU by mtime. (Markify)
    Lru,
    /// Two folders (`<dir>/new/<sha1>` + `<dir>/kept/<sha1>`): unused prefetches older
    /// than `unused_grace` are evicted first, then all entries by LRU mtime. (Flint)
    TwoTier { unused_grace: Duration },
}

/// Optional fetch override (default uses `kiln_net::Client::new(cfg.http)`).
/// Returning `None` records a failure cooldown (`retry_after`).
pub type FetchFn = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

/// Optional byte validator run on a worker thread before writing fetched bytes to disk.
/// Returning `false` rejects the payload (not stored; records `retry_after` cooldown).
pub type ValidateFn = Arc<dyn Fn(&[u8]) -> bool + Send + Sync>;

/// Callback receiving cached/fetched bytes on a worker thread (or synchronously on fast fail).
pub type BytesCallback = Box<dyn FnOnce(Option<Arc<[u8]>>) + Send>;

/// Callback receiving whether the URL is now cached on disk (`true`) or failed (`false`).
pub type ReadyCallback = Box<dyn FnOnce(bool) + Send>;

#[derive(Clone, Debug)]
pub struct Config {
    pub dir: PathBuf,
    pub thread_name: String,                   // default: "kiln-urlcache"
    pub parallel: usize,                       // default: 8
    pub background_parallel: usize,            // default: 3 (clamped to `parallel`)
    pub background_bytes_per_day: Option<u64>, // default: None
    pub disk_cap: u64,                         // default: 512 * 1024 * 1024 (512 MiB)
    pub low_water_fraction: f32,               // default: 0.9
    pub retry_after: Duration,                 // default: 60s
    pub eviction: Eviction,                    // default: Eviction::Lru
    pub web_only: bool,                        // default: true (reject non-http(s) before queueing)
    pub http: crate::Config,                   // default: timeout 20s, max_body 16 MiB, web_only true
}

impl Config {
    pub fn new(dir: PathBuf) -> Self { /* fills defaults above */ }
}

/// Cloneable handle to the disk-backed URL byte cache.
/// Dropping the last clone signals all worker threads to wake and exit immediately
/// (via an internal `Arc<ShutdownGuard>` separate from the workers' `Arc<Inner>`).
#[derive(Clone)]
pub struct UrlCache {
    // guard: Arc<ShutdownGuard>  (Drop sets state.closed = true; wake.notify_all())
    // inner: Arc<Inner>
}

impl UrlCache {
    /// Open cache using `kiln_net::Client` built from `cfg.http`.
    /// Synchronously scans `cfg.dir` (valid 40-char hex files only) and sweeps stale
    /// `*.tmp` / legacy `tmp/` files older than 1 hour.
    pub fn open(cfg: Config) -> Self;

    /// Open with custom `fetch` (for tests/fakes) and/or `validate` hook.
    pub fn open_with(
        cfg: Config,
        fetch: Option<FetchFn>,
        validate: Option<ValidateFn>,
    ) -> Self;

    /// Synchronous disk hit on the caller's thread.
    /// In `TwoTier` mode, promotes `new/<h>` -> `kept/<h>`. Touches mtime and `used`.
    /// If the file was deleted externally, removes it from `index` and decrements `bytes`.
    pub fn read_cached(&self, url: &str) -> Option<Vec<u8>>;

    /// True if `url` failed within `retry_after`.
    pub fn is_failed(&self, url: &str) -> bool;

    /// Ensure `url` is cached on disk at `Priority::Now` and invoke `on_ready(ok)` once.
    /// - If already on disk: calls `on_ready(true)` immediately (no disk read, lock dropped first).
    /// - If non-web or in `retry_after` cooldown: calls `on_ready(false)` immediately.
    /// - If pending at `Background`: promotes to `Now` (moves queue if not yet started;
    ///   checked again before storing so in-flight promotions land in `kept/`).
    pub fn ensure(&self, url: &str, on_ready: ReadyCallback);

    /// Fetch bytes for `url` at `Priority::Now` and deliver `Option<Arc<[u8]>>` to `on_done`.
    /// Disk reads run on a worker thread so UI callers never block on disk I/O.
    /// Shares in-flight downloads and promotes queued/in-flight `Background` items to `Now`.
    pub fn get(&self, url: &str, on_done: BytesCallback);

    /// Queue `urls` at `Priority::Background`. Skips non-web, cached, pending, or in `retry_after`.
    pub fn prefetch<'a>(&self, urls: impl IntoIterator<Item = &'a str>);

    /// Remove `url` from disk and index (decrementing `bytes`) and record a `retry_after` failure.
    /// Lets callers self-heal if bytes loaded from disk fail downstream decoding.
    pub fn invalidate(&self, url: &str);

    /// Number of URLs waiting in `background_queue`.
    pub fn background_queued(&self) -> usize;

    /// `(total_bytes_on_disk, file_count)` from the in-memory index.
    pub fn disk_usage(&self) -> (u64, usize);
}
```

### 3.3 Internal Behavioural Guarantees

1. **Clean shutdown (fixes B1):** `UrlCache` holds `guard: Arc<ShutdownGuard>` alongside `inner: Arc<Inner>`. Workers hold `Arc<Inner>` (not `Weak<Inner>`). When the last `UrlCache` clone drops, `ShutdownGuard::drop` locks `inner.state`, sets `closed = true`, and calls `wake.notify_all()`. Workers exit immediately on wakeup with zero 5s hang and zero leaked threads.
2. **Default HTTP fetcher (fixes B3, B4, B13):** Uses `kiln_net::Client::new(cfg.http)`. Only `res.is_success() && !res.truncated` (or `Ok(bytes)` from bounded `max_body + 1` read) is accepted; non-2xx, transport errors, and oversized bodies return `None` and enter `retry_after` cooldown.
3. **Effective priority on store (fixes B10):** Before storing a downloaded file in `TwoTier` mode, the worker checks `state.pending.get(&url).map(|p| p.priority).unwrap_or(priority)`. If promoted to `Now` while in flight, it writes to `kept/` and does not charge `background_bytes`.
4. **Atomic writes & safe temp sweep (fixes B8):** Stores via `kiln_core::fs::write_atomic(&dest, &bytes)` (unique `<name>.<pid>.<seq>.tmp` in the target directory, removed on error). Startup scan only indexes 40-char lowercase hex regular files, deduplicates `new/` vs `kept/` (keeping `kept/`, deleting duplicate `new/` file — fixes **B9**), and sweeps `*.tmp` and legacy `tmp/*` entries whose mtime is older than 1 hour (safe when `markify` and `markify-cli` run concurrently).
5. **No callback under lock:** All synchronous fast-path callbacks (`ensure`, `get`) and worker-thread waiter callbacks execute strictly *after* dropping `state` mutex. On successful store, `state.failed.remove(&url)` runs (**B14**).

### 3.4 What Each App Overrides

| Field | Default | Flint (`flint/src/images.rs`) | Markify (`markify-core/src/artwork.rs`) |
|---|---|---|---|
| `dir` | (required) | `$FLINT_DB.images` or `kiln_core::dirs` `flint/images` | `kiln_core::dirs` `markify/art` |
| `thread_name` | `"kiln-urlcache"` | `"mail-images"` | `"markify-art"` |
| `parallel` | `8` | `8` (default) | `8` (default) |
| `background_parallel` | `3` | `3` (default) | `3` (default; unused until prefetch wired) |
| `background_bytes_per_day` | `None` | `Some(500 * 1024 * 1024)` | `None` (default) |
| `disk_cap` | `512 MiB` | `1024 * 1024 * 1024` (1 GiB) | `512 * 1024 * 1024` (default) |
| `low_water_fraction` | `0.9` | `0.9` (default) | `0.9` (default) |
| `retry_after` | `60s` | `60s` (default) | `60s` (default) |
| `eviction` | `Eviction::Lru` | `Eviction::TwoTier { unused_grace: 7d }` | `Eviction::Lru` (default) |
| `web_only` | `true` | `true` (default) | `false` during parity step, then `true` in FIX step |
| `http.timeout` | `20s` | `15s` | `20s` (default) |
| `http.max_body` | `16 MiB` | `16 MiB` (default) | `8 MiB` |
| `validate` | `None` | `None` (must allow CSS/SVG/fonts for Blitz) | `None` in parity step; `Some(|b| image::guess_format(b).is_ok())` + `invalidate()` on decode fail in FIX step |

**Thin app adapters:**
- **Flint (`flint/src/images.rs`, ~60 lines instead of 366):** Keeps `init()` (spawning background `OnceLock` init), `fetcher(misses)` (calling `cache.read_cached` + `cache.is_failed`), `fetch(urls) -> UnboundedReceiver<()>` (8 lines over `cache.ensure`), `prefetch(urls)` (forwards to `cache.prefetch`), and `background_queued()`.
- **Markify (`markify-core/src/artwork.rs`, ~140 lines instead of 460):** Holds `cache: UrlCache` + `mem: Arc<Mutex<MemState>>` (`decoded` 192 MiB LRU + per-URL `pending: HashMap<String, Vec<(u32, Done)>>`). `get_url` checks `decoded` and `pending` under **one** lock (fixing **B12a**), registers one `cache.get(url, ...)` per URL, decodes once per distinct `px` on the `UrlCache` worker thread, calls `cache.invalidate(url)` if decode fails on cached bytes, and invokes all `(px, Done)` waiters.

### 3.5 Where Decoding and the GPU Texture Store Belong (and `markify#5`)

1. **Image decoding (`decode`, square crop, Lanczos3/Triangle resize, 192 MiB `RgbaImage` LRU) → Per-app (`markify-core::artwork`).**
   - Flint never decodes cached URLs into `RgbaImage`; Blitz decodes PNG/JPEG/GIF/WebP/SVG and CSS/fonts directly from raw bytes.
   - Markify's `markify-cli` and `markify-macos` Now Playing (`app.rs:524`) also consume `Arc<RgbaImage>` directly without GPUI, so the decoded RGBA layer belongs in `markify-core`, not `kiln-net` and not `markify` UI.
   - Validation without double-decode: `validate` uses `image::guess_format(bytes).is_ok()` (nanosecond magic-byte check rejecting captive-portal HTML/JSON before writing to disk) combined with `kiln_net::Client`'s truncation rejection and `cache.invalidate(url)` whenever `decode()` returns `None` (which also self-heals already-poisoned files on users' disks).

2. **GPU texture store (`markify/src/art.rs::ArtStore`) and `markify#5` eviction → Per-app (`markify/src/art.rs`), NOT `kiln_net::url_cache` and NOT `kiln-ui` yet.**
   - `kiln-net` has no GPUI dependency; GPUI GPU texture eviction **requires `window.drop_image(img)`** (dropping `Arc<RenderImage>` alone leaves the texture pinned in GPUI's `SpriteAtlas`, as Markify already learned in `markify/src/views/lyrics.rs:1283-1286`).
   - Flint has no keyed GPU tile cache: its `RenderImage`s are whole-message Blitz renders attached to `HtmlBody` (`mailview.rs:70`), bounded by the open thread + `WARM_THREADS = 4`.
   - Therefore `markify#5` should be fixed directly in `markify/src/art.rs`: track an LRU `clock` and `bytes` (`px * px * 4`) on `Entry::Ready`, cap at e.g. `128–192 MiB` (leaving `Entry::Loading` and currently-fading entries un-evicted), collect evicted `Arc<RenderImage>`s in a `Vec`, and call `window.drop_image(img)` during render (when `&mut Window` is available). In the same pass, change `Entry::Failed` to `Entry::Failed(Instant)` with a 60s TTL (fixing **B6**). Only lift a generic `kiln_ui::image_store::ImageStore<K>` if a second GPUI app needs a keyed `RenderImage` cache.

---

## 4. Migration Plan (Behaviour-Identical Steps + Labelled FIX Steps)

Each non-FIX step keeps external behaviour, on-disk cache compatibility, tests, and renders identical.

1. **Add `kiln_net::url_cache` module & unit tests (no app changes yet).**
   - Implement `UrlCache`, `Config`, `Eviction::{Lru, TwoTier}`, `Priority`, `ShutdownGuard`, `write_atomic` integration, and startup scan/sweep.
   - Port and expand Markify's 4 unit tests (`artwork.rs:395-460`) plus new tests for `TwoTier` grace-period eviction, `Background -> Now` promotion (queued and in-flight), daily background byte budget, `retry_after` expiry, `invalidate()`, `ShutdownGuard` thread exit, and `validate` rejection.
   - *Risk:* None to apps yet. Pin `sha1 = "0.10"` (matching both repos' lockfiles, no `workspace = true`).

2. **Migrate Markify `markify-core/src/artwork.rs` onto `kiln_net::url_cache` (behaviour-identical).**
   - Keep `Eviction::Lru`, `disk_cap = 512 MiB`, `parallel = 8`, `timeout = 20s`, `max_body = 8 MiB`, `web_only = false` (parity), `validate = None` (parity), and keep `Artwork`'s `decode` + `192 MiB` RGBA LRU + public API (`global`, `open`, `get`, `get_url`, `cached`, `load`, `prefetch`, `disk_usage`, `fetch_http`).
   - *Risks:*
     - **Existing disk caches (`~/Library/Caches/markify/art/<sha1>`):** `Eviction::Lru` reads the exact same flat `<dir>/<sha1>` files with the exact same SHA-1 hex names. Existing caches keep working with zero re-downloads.
     - **Truncation boundary:** `kiln_net::Client` rejects `> 8 MiB` instead of silently truncating; covers are well under 8 MiB, and rejecting >8 MiB only prevents corrupt files.
     - **Temp file naming:** `write_atomic` creates `<sha1>.<pid>.<seq>.tmp` in `art/`; verify startup scan ignores `*.tmp` and `artwork::tests::evicts_least_recently_used` (`disk_usage().1`) never counts temp files.
     - **Callback thread & timing:** `get_url` still returns synchronously from RAM (`decoded`) and delivers disk/network hits on `markify-art-N` threads, so `markify-cli` and `ArtStore` fade-in threshold (`60 ms`, `app.rs:1180`) behave identically.
     - **Shutdown fix comes along for free (B1):** `ShutdownGuard` makes test threads exit cleanly on `Artwork` drop; verify `artwork.rs` tests pass cleanly under repeated runs.

3. **Migrate Flint `crates/flint/src/images.rs` onto `kiln_net::url_cache` (behaviour-identical).**
   - Configure `Eviction::TwoTier { unused_grace: 7d }`, `disk_cap = 1 GiB`, `parallel = 8`, `background_parallel = 3`, `background_bytes_per_day = Some(500 MiB)`, `timeout = 15s`, `max_body = 16 MiB`, `web_only = true`, `validate = None`.
   - Keep `images::init()`, `fetcher()`, `fetch()`, `prefetch()`, `background_queued()` signatures unchanged.
   - *Risks:*
     - **Existing disk caches (`~/Library/Caches/flint/images/{new,kept}/<sha1>`):** `Eviction::TwoTier` uses the exact same `new/` and `kept/` subdirectories and SHA-1 hex filenames. Existing caches stay valid.
     - **Eviction-order parity:** Verify `TwoTier` sort key `(!stale, used, hash)` matches `images.rs:341-344` identically (`!kept && now.duration_since(used) > 7d` evicted first, then oldest `used`).
     - **Stream closing semantics:** `mailview.rs:277-292` depends on `UnboundedReceiver<()>` yielding once per URL and closing after the last URL finishes; unit-test the 8-line `images::fetch` adapter (including empty input, already-cached URLs, and failing URLs).
     - **Non-image Blitz assets:** Verify `validate` is `None` so remote CSS stylesheets and fonts continue caching cleanly.
     - **Thread count & names:** Keep `parallel = 8`, `background_parallel = 3`, `thread_name = "mail-images"`.

4. **FIX-1 (Markify): Reject non-image/HTML payloads and self-heal poisoned disk entries (fixes B3, B13).**
   - Enable `web_only: true` and `validate: Some(Arc::new(|b| image::guess_format(b).is_ok()))` in `Artwork`.
   - In `Artwork`'s decode callback, if `decode(&bytes, px)` returns `None` for bytes read from `UrlCache`, call `cache.invalidate(&url)` so previously-poisoned HTML or truncated files already on users' disks are deleted and re-fetched after 60s.
   - *Risk:* If Spotify ever serves an image format unsupported by Markify's `image` features (currently `png` + `jpeg`, `Markify/Cargo.toml:14`; e.g., WebP), `guess_format` / `decode` already failed before — `invalidate` just avoids keeping un-decodable bytes on disk.

5. **FIX-2 (Markify): Pre-initialize `Artwork` off the UI thread (fixes B7).**
   - Add `Artwork::init()` (spawning a thread calling `Artwork::global()`, matching Flint's `images::init()`) and call it at live startup in `markify/src/session.rs` (only in `live()`, so fixture/shot runs never touch the user's real cache dir).
   - *Risk:* Low; if first cover renders before scan finishes, `OnceLock` waits just as today, and never later.

6. **FIX-3 (Markify): Bound `ArtStore` GPU texture cache (`markify#5`) and expire `Entry::Failed` (fixes B5, B6).**
   - Add LRU byte cap (`128–192 MiB` BGRA) to `markify/src/art.rs::ArtStore` + drain evicted `Arc<RenderImage>`s through `window.drop_image(img)` during render.
   - Change `Entry::Failed` → `Entry::Failed(Instant)` expiring after `60s` so covers recover after offline blips.
   - *Risk:* Evicting a visible cover would cause re-upload flicker; guard by updating LRU `clock` on every `lookup()` hit and never evicting entries touched in the current frame or actively fading.

7. **FIX-4 (Already resolved automatically by `UrlCache`):**
   - **B1** (8-thread `Arc` leak on drop) — fixed in Step 2 via `ShutdownGuard`.
   - **B2** (`Artwork::prefetch` permanent failure) — fixed in Step 2 via unified `retry_after` check.
   - **B4** (Flint >16 MiB silent truncation) — fixed in Step 3 via `kiln_net::Client` bounded read.
   - **B8** (fixed `tmp/<hash>` collision & leaked temp files) — fixed in Steps 2–3 via `write_atomic` + 1h startup sweep.
   - **B9** (Flint `new/`+`kept/` startup double-count & non-file indexing) — fixed in Step 3 via hex filter & dedupe.
   - **B10** (Flint in-flight `Background -> Now` stale priority) — fixed in Step 3 via re-reading `pending[url].priority` before store.
   - **B11** (Markify deleted-file phantom index entry) — fixed in Step 2 via removing from `index` on ENOENT.
   - **B12** (Markify `cached`/`pending` lock-gap duplicate decodes) — fixed in Step 2 via single-lock check in `Artwork::get_url`.
   - **B14** (monotonic `failed` map growth) — fixed in Steps 2–3 via `failed.remove(&url)` on success.
   - **B15** (Flint `meta.kept = true` after failed rename) — fixed in Step 3 by only setting `kept = true` when rename succeeds (or reading from `to` succeeds).

---

## 5. Bugs Found

All bugs below were **verified directly by reading the cited source lines**.

| ID | Location (`file:line`) | Status | Concrete Failure Scenario |
|---|---|---|---|
| **B1** | `Markify/crates/markify-core/src/artwork.rs:300-317` | **Verified** | Caller creates `Artwork::open(...)` (e.g. `markify-cli artist-covers` or unit tests) and drops it. Each of the 8 `markify-art-N` threads holds a strong `Arc<Inner>` across its 5s `wait_timeout`. When thread 0 times out and drops its `Arc`, strong count drops 8→7; the next line (`inner.upgrade()` at `:301`) immediately succeeds because threads 1–7 still hold `Arc`s. All 8 OS threads and up to 192 MB of decoded `RgbaImage`s leak for the life of the process. |
| **B2** | `Markify/crates/markify-core/src/artwork.rs:201` | **Verified** | A cover fails once during a brief offline blip (`state.failed.insert(url, now)` at `:329`). Later when online (>60s), `Artwork::prefetch` checks `state.failed.contains_key(url)` without checking `RETRY_AFTER` (unlike `get_url` at `:158`), permanently suppressing that URL for the process lifetime. (Compounded by `failed` never being cleared on success.) |
| **B3** | `Markify/crates/markify-core/src/artwork.rs:229, 321-323` | **Verified** | A hotel/airport captive portal returns `200 OK` HTML for a Spotify cover URL, or a >8 MiB image is silently truncated by `.take(MAX_IMAGE)` (`:229`). `fetch_loop` persists the bytes to `art/<sha1>` (`:322`) **before** `decode()` (`:341`). `decode()` returns `None`, `failed` is not even recorded, and every future request (including across app restarts) hits the poisoned disk file and fails forever until LRU eviction. |
| **B4** | `Flint/crates/flint/src/images.rs:364` (also `Flint/crates/flint/src/http.rs:45`) | **Verified** | A mail image larger than 16 MiB is silently truncated at `16 * 1024 * 1024` bytes by `.take(MAX_IMAGE).read_to_end(...)` and written permanently into `flint/images/kept/<sha1>` (or `new/<sha1>`), rendering as corrupt/broken forever until evicted. |
| **B5** | `Markify/crates/markify/src/art.rs:38-39, 103-112` (`markify#5`) | **Verified** | Scrolling a large library inserts `(Art, bucket)` `RenderImage`s into `ArtStore.entries` and `ArtStore.colors` with no cap, no eviction, and no `window.drop_image(...)`. Both CPU BGRA buffers and GPUI `SpriteAtlas` GPU textures grow unboundedly until quit, duplicating `artwork.rs`'s 192 MB RGBA cache. |
| **B6** | `Markify/crates/markify/src/art.rs:72, 109` | **Verified** | User opens Markify while offline or during a brief Wi-Fi drop. Covers fail and `ArtStore::finish` (`:109`) records `Entry::Failed` with no timestamp. After reconnecting and waiting >60s, `ArtStore::lookup` (`:72`) still returns `(Cover::Missing, false)` forever — never asking `Artwork` again, leaving covers permanently blank until restart. |
| **B7** | `Markify/crates/markify-core/src/artwork.rs:105-124`, `markify/src/session.rs:256`, `markify/src/app.rs:1160` | **Verified** | On live startup, `Artwork::global()` is never initialized in the background. The first `MarkifyApp::cover()` call during GPUI `render()` synchronously runs `read_dir` + `metadata()` across thousands of cover files in `~/Library/Caches/markify/art` and spawns 8 OS threads directly on the UI main thread, stalling the first frame. |
| **B8** | `Markify/crates/markify-core/src/artwork.rs:248-252`, `Flint/crates/flint/src/images.rs:303-305` | **Verified** | Both caches write to a fixed `dir/tmp/<sha1>` path, never remove it on error, and never sweep `tmp/` on startup, leaking untracked bytes after crashes/disk-full errors. In Markify (no single-instance lock, and `markify-cli` shares the same `art/` dir), concurrent downloads of the same URL from two processes race on `tmp/<sha1>`, risking torn writes renamed into `art/<sha1>`. |
| **B9** | `Flint/crates/flint/src/images.rs:103-113` | **Verified** | Startup scans `new/` then `kept/` and adds `state.bytes += meta.len()` before `state.index.insert(name, ...)`. If the same hash exists in both folders, `kept/` overwrites `new/` in `index` without subtracting the old size — permanently inflating `state.bytes` and orphaning `new/<sha1>` on disk. Also omits `meta.is_file()` check (unlike `artwork.rs:116`). |
| **B10** | `Flint/crates/flint/src/images.rs:226-233, 302, 309-312` | **Verified** | A URL popped from `background_queue` is mid-download when the user opens that mail. `images::fetch` upgrades `state.pending[url].priority` to `Now` (`:227`), but `fetch_loop` still uses its stale local `priority == Background` at `:302` and `:309-311`, writing the viewed image into `new/` (`kept = false`) and charging it against the 500 MiB/day background cap. |
| **B11** | `Markify/crates/markify-core/src/artwork.rs:238-246, 319-324` | **Verified** | If a cached cover file is deleted externally while Markify is running, `inner.read(&h)` returns `None` without removing `h` from `state.index` or subtracting `meta.size` from `state.bytes`. If the fallback network fetch fails (e.g. offline), `h` stays in `state.index` as a phantom entry and `state.bytes` stays permanently inflated. |
| **B12** | `Markify/crates/markify-core/src/artwork.rs:154-170, 325-349` | **Verified** | Two lock-gap races: (a) `get_url` drops the lock between `self.cached()` (`:154`) and `self.lock()` (`:157`), so a worker completing in between causes `get_url` to re-queue an already-decoded URL; (b) `fetch_loop` removes `url` from `pending` (`:325`) *before* decoding (`:341`) and `remember()` (`:343`), so concurrent callers arriving during the 10–30 ms decode trigger duplicate disk reads and Lanczos3 resizes on a second worker. |
| **B13** | `Markify/crates/markify-core/src/artwork.rs:153, 196, 224` & `Flint/crates/flint/src/images.rs:223` | **Verified** | Markify never validates `http://`/`https://` before hashing, queueing, and waking a worker thread (non-web URLs fail at `ureq` time and pollute `failed`). Flint's `images::fetch()` omits `is_web()` (currently masked because `fetcher()` and `prefetch()` check it). |
| **B14** | `Flint/crates/flint/src/images.rs:314-322` & `Markify/crates/markify-core/src/artwork.rs:329-350` | **Verified** | Neither cache removes `url` from `state.failed` after a subsequent successful fetch or prunes expired failure entries; `failed` grows monotonically over a long session (and in Markify directly triggers **B2** after eviction). |
| **B15** | `Flint/crates/flint/src/images.rs:165-177` | **Verified** | In `Images::read`, if `fs::rename(new/<h>, kept/<h>)` fails but the fallback `fs::read(&from)` succeeds (`:168`), line `:173` still sets `meta.kept = true`. Subsequent reads check only `kept/<h>`, hit ENOENT, delete the index entry, re-fetch, and orphan `new/<h>`. |
