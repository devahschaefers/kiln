# kiln-net shared URL byte cache: design analysis (Opus)

Sources read in full: `Flint/crates/flint/src/images.rs` (366 lines, HEAD 616bd22), `Markify/crates/markify-core/src/artwork.rs` (460 lines, HEAD ee8c109), `Markify/crates/markify/src/art.rs` (277 lines). Callers read: Flint `main.rs:48`, `prefetch.rs:42-95`, `views/mailview.rs:162-173,184-300,393-445`, `http.rs`; Markify `session.rs:256`, `app.rs:513-538,1136-1190`, `markify-cli/src/main.rs:257-325,360-395`, `markify-core/src/session.rs:64-70`. Also read gpui-pre 0.3.11 (`window.rs:5401-5412`, `app.rs:3218-3234`), which gpui-kit 0.9.0 uses as `gpui`. I did not build, run or test anything.

Paths below are relative to `~/Dev/Flint` (F) and `~/Dev/Markify` (M).

## 0. Corrections to the brief and to earlier analyses

- **Markify runs 8 fetcher threads, not 4.** `M artwork.rs:24` reads `const PARALLEL: usize = 8;` and `:127` spawns `0..PARALLEL`. The brief and opus-nonui.md:35 say 4. neon-net.md:17 has it right.
- **Markify mostly recovers from a cache file that was deleted under it.** opus-nonui.md and neon-nonui.md:107/424 say artwork.rs "fails to remove deleted files from index/bytes". In fact `fetch_loop` falls back to the network (`:320 .or_else(|| fetch …)`), and `store` then replaces the stale `Meta` (`:254-257` subtracts the old size). A phantom entry stays only when that refetch also fails. In that case its bytes keep counting against the cap until eviction's `remove_file` fails silently (`:292-294`). This is low severity (bug M7 below).
- **`Artwork::prefetch` has no callers.** I grepped every `prefetch(` in `M crates/`. The only hits are artwork.rs itself and Markify's unrelated artist-page prefetch (`app.rs:968-973`). Its permanent-failure bug (`:201`) is real but cannot fire today.
- Every image in Markify is fetched at the same priority, `Now`. It has no background traffic, which matters for eviction (§3.4).

## 1. Side-by-side inventory

| Concern | Flint `images.rs` | Markify `artwork.rs` (+ `art.rs`) | Class |
|---|---|---|---|
| **Key / hash** | `hash(url)`: SHA-1 of the raw URL bytes, lowercase hex (`:141-143`) | Identical function (`:45-47`) | **SAME** |
| **Dir** | `$FLINT_DB` with extension `.images`, else `~/Library/Caches/flint/images` or XDG (`:128-139`) | `session::cache_dir()/art` = `~/Library/Caches/markify/art` or XDG (`artwork.rs:107`, `session.rs:64-70`) | SIMILAR (caller passes `dir`) |
| **Disk layout** | `new/<hash>` (fetched ahead, unused), `kept/<hash>` (a render used it), `tmp/<hash>` (`:10-16,103-114,145-147`) | Flat `<hash>`, plus `tmp/<hash>` (`:112,239,249-250`) | SIMILAR (flat = "everything kept", §3.4) |
| **Index** | In-memory `HashMap<hash, Meta{size, kept, used: SystemTime}>` plus total `bytes` (`:55-61,70-73`). `used` comes from file mtime at load (`:109`) and is set to `now` on use (`:174`), and mtime is touched (`:177`) | `HashMap<hash, Meta{size, used}>` plus `bytes`, with the same mtime convention (`:69-78,123,241-244`) | **SAME** except the `kept` bit |
| **Startup** | Scans `new/` and `kept/` and counts every entry, without an `is_file` check (`:103-113`). Lazy `OnceLock`; `init()` warms it on a spare thread at app start (`:91-96`, `main.rs:48`) | Scans the root, skipping non-files, so `tmp/` is skipped (`:114-124`). Synchronous inside `open`; `global()` is lazy (`:105-108`) and is **first touched from the UI thread** (bug M5) | SIMILAR |
| **Stale tmp** | Never swept | Never swept | SAME (gap in both) |
| **Eviction** | Runs when `bytes > CAP` after each store, down to `LOW_WATER = CAP/10*9`. Sort key `(!stale, used, hash)`, where stale = `!kept && unused > 7 d` (`:329-356`) | Runs when `bytes > disk_cap` inside `store`, down to `disk_cap/10*9`. Sort key `(used, hash)` (`:259-261,285-297`) | **SIMILAR**: Markify's order equals Flint's whenever every entry is kept (§3.4) |
| **Budgets** | 1 GiB disk; 500 MiB/day of background bytes (`:34,40`) | 512 MiB disk, 192 MiB decoded RGBA in memory (`:30-32`) | SIMILAR (params) |
| **Threads** | 8 named `mail-images-N`, immortal, sharing one `ureq::Agent`. Idle wait is 60 s (`:117-123,289`) | 8 named `markify-art-N`, holding a `Weak<Inner>` and exiting about 5 s after the cache is dropped (`:127-133,299-315`) | SIMILAR |
| **Queueing / priorities** | `now_queue` runs first. `background_queue` is limited to 3 at once and to the daily byte budget (`:272-291`) | One FIFO `queue` (`:81,168,305`) | SIMILAR (Markify = Now only) |
| **In-flight dedupe** | `pending: HashMap<url, Pending{priority, waiters}>`. `fetch` joins an in-flight request and **upgrades** Background to Now, moving the job if it is still queued (`:224-233`) | `pending: HashMap<url, Vec<(px, Done)>>`, joined in `get_url` (`:164-170`) | **SAME** core, plus Flint's upgrade |
| **Prefetch** | `prefetch(urls)` checks `is_web` and skips URLs that are known (cached, pending or recently failed) (`:249-265`). Used by `prefetch.rs:93` | `prefetch(urls)`: no `is_web` check, and it skips **any** URL in `failed` (`:196-212`). Dead code | SIMILAR (Markify's copy is buggy, M2) |
| **Negative cache** | `failed: HashMap<url, Instant>` with `RETRY_AFTER = 60 s`, checked in `known` (`:190-194`) and `fetcher` (`:208`). Never pruned | Same map and 60 s, checked in `get_url` (`:158`). `prefetch` ignores the age (`:201`). Never pruned | **SAME** (fix Markify's prefetch) |
| **Permanent failures** | None. 404/410 also retry after 60 s | Same. In `art.rs`, though, `Entry::Failed` **is** permanent for the session (`art.rs:33,72,109`, bug M4) | SAME in the cache |
| **Validation before caching** | None. Checks only `status.is_success()` (`:360`). HTML from a captive portal and truncated bodies are cached (bug F1) | None. Bytes are stored (`:322`) **before** `decode` (`:341`). A disk entry that fails to decode is never refetched (bug M1) | **SAME gap** |
| **Size cap** | 16 MiB through `.take(MAX_IMAGE)`, which **truncates silently** (`:38,364`) | 8 MiB, with the same silent truncation (`:28,229`) | SIMILAR (param; truncation is a shared bug) |
| **Timeout** | `timeout_global(15 s)` (`:36,116`) | `timeout_global(20 s)` (`:26,223`); `load()` waits `2×` that (`:192`) | SIMILAR (param) |
| **Status / redirects / UA** | ureq defaults: status-as-error, redirects followed, default UA. `call().ok()?` followed by a redundant `is_success` (`:359-362`) | Identical (`:224-227`) | **SAME** |
| **Scheme check** | `is_web` in `fetcher` and `prefetch` (`:149-152,201,254`). `fetch()` relies on `fetcher` having filtered | None. ureq rejects other schemes at `call()`, so the URL just lands in `failed` | SIMILAR (make it uniform) |
| **Read path** | `read(url)` runs **synchronously on the caller's thread** (Blitz render worker). It renames `new/` to `kept/`, reads the file and touches mtime. If the file is missing it drops the index entry (`:160-188`) | Disk hits go **through the fetch queue**: a worker sees `known`, reads, and falls back to the network (`:319-324`). The caller never does IO | SIMILAR, with a real behaviour difference (bug M3) |
| **Write path** | `tmp/<hash>` then rename into `kept/` or `new/`, with `kept = priority == Now` taken from the **local** priority (`:300-307`) | `tmp/<hash>` then rename into the root (`:248-252`). A failed store still hands the bytes to waiters (`:322` ignores the bool) | SIMILAR |
| **Store failure** | Treated as a fetch failure, which puts the URL on the 60 s cooldown (`:300-322`) | Waiters still get the bytes; nothing is marked failed | differs (§4 step 2 risk) |
| **Decode** | None in the cache. Blitz decodes the raw bytes during the HTML render (`flint_html::Fetcher = Fn(&str)->Option<Vec<u8>>`, `flint-html/lib.rs:60`) | `decode(bytes, px)`: centre crop to a square, Lanczos3 when shrinking more than 2×, else Triangle (`:51-67`). Runs **on the fetcher thread**, once per distinct `px` among the waiters (`:335-349`) | **APP** |
| **Memory tier** | None (the rendered mail body is the only bitmap) | `decoded: HashMap<(url, px), (Arc<RgbaImage>, clock)>` with a 192 MiB byte cap. LRU by an O(n) min scan (`:84-86,177-184,265-281`) | **APP** |
| **How callers wait** | `fetch(urls) -> UnboundedReceiver<()>` sends one `()` per URL and closes after the last (`:219-245`). mailview batches arrivals for 120 ms and re-renders (`mailview.rs:270-293`) | `Done = Box<dyn FnOnce(Option<Arc<RgbaImage>>) + Send>`, called on a fetcher thread or inline (`:37,144-174`). The app wraps it in a oneshot (`app.rs:1155-1160`, `:521-527`). `load()` blocks (`:187-193`) | SIMILAR: a callback is the common shape |
| **GPUI integration** | None in the cache. mailview turns the render into a `RenderImage` (`mailview.rs:162-173`) | `art.rs` `ArtStore`: `(Art, bucket)` maps to `Loading`, `Ready(RenderImage, arrived)` or `Failed`. Buckets 64/128/256/512/640, 160 ms fade, RGBA→BGRA, dominant colour. No eviction (markify#5) | **APP** |
| **Cancellation** | None. Queued work runs even after the mail closes | None. Covers scrolled past stay queued in FIFO order | SAME gap (not needed now) |
| **Tests / fakes** | **None** in images.rs | A `fn(&str)->Option<Vec<u8>>` seam, `fake_fetch` with per-URL counts, and 2 cache tests: dedupe plus disk reuse plus a failure, and LRU eviction (`:355-459`). art.rs has a fake `Fetch` and mosaic tests | SIMILAR: the shared crate takes Markify's seam |
| **Instance model** | Process-global `OnceLock<Images>` (`:98-126`) | `Artwork` is a cloneable `Arc<Inner>`, plus a `global()` | SIMILAR (shared = instance; Flint wraps it in a static) |
| **Extra API** | `background_queued()` (`:268-270`, `prefetch.rs:85,95`) | `disk_usage()` (CLI `main.rs:270,277`), `cached()`, `load()`, `pick()` | Flint/Markify-only, but trivial to share |

## 2. Classification summary

- **SAME** (move as is): SHA-1 hex naming; the mtime-as-last-use index; scan on open; tmp-then-rename writes; pending-map dedupe; the 60 s negative cache; the 90 % low-water mark; ureq request semantics; how a waiter is notified once per URL.
- **SIMILAR** (one parameter): disk cap; thread count and name; background parallelism and daily budget (Markify: none); timeout and body cap (these belong to `kiln_net::Client`); layout (flat vs `new/` and `kept/`), which folds into one tiered layout (§3.4); eviction, which folds into one policy; the read path (sync `read` for Flint, worker-side disk read for Markify, both offered); instance vs global.
- **APP-SPECIFIC**: decoding (Blitz vs `image` square crop); the decoded memory tier (Markify); `pick`/`Art`; the mosaic; ArtStore (GPU textures, fade, colour); Flint's prefetch scoring (`prefetch.rs`) and its `flint_html::Fetcher` adapter; mailview's 120 ms batching; Flint's GPUI `HttpClient` hook (`http.rs`, a separate uncached path).

## 3. Proposed API: `kiln_net::url_cache`

### 3.1 Where it lives

Put it in a `kiln-net` module behind a default-on feature `url-cache`. It adds only `sha1` to the dependencies; `kiln-core` (for `fs::write_atomic`, `fs::sweep_stale_tmp`) is already there. Leave out GPUI, `image`, futures and tokio. A separate crate would buy nothing: the cache's only network dependency is `kiln_net::Client`, and both apps already depend on kiln-net.

Decoding, the decoded-image memory tier and the GPU texture store stay **per app**:
- Flint never decodes in the cache: Blitz needs the raw bytes. Flint has no memory tier.
- Markify's `decode` and its `(url, px)` LRU stay in `markify-core::artwork`, as a thin layer over `UrlCache`.
- `ArtStore` (GPU `RenderImage`s) stays in `markify/src/art.rs`. The **markify#5 eviction does not belong in kiln-net**: it needs GPUI (`cx.drop_image`) and frame timing (§3.6). Move it into kiln-ui only when a second app needs a texture LRU. Flint's mail bodies are one replaced image per body, a different pattern, though they share the `drop_image` gap (bug F5).

### 3.2 Types and signatures

```rust
// kiln_net::url_cache
use std::{path::PathBuf, sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// Someone is waiting (a render missed it, a cover slot is drawn empty)
    Now,
    /// Probably wanted soon; limited by `background_threads` and `background_daily_bytes`
    Background,
}

/// What a fetch returned
pub struct Fetched {
    pub bytes: Vec<u8>,
    /// The body passed the client's max_body (bytes are cut there)
    pub truncated: bool,
}

/// The network seam (tests pass a closure; apps pass `url_cache::http(client)`)
pub type Fetch = Arc<dyn Fn(&str) -> Result<Fetched, crate::Error> + Send + Sync>;

/// Called once, on a cache thread (or inline for an immediate answer):
/// the bytes, or None when they couldn't be had
pub type Done = Box<dyn FnOnce(Option<&[u8]>) + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status { Cached, Pending, Failed /* within retry_after */, Unknown }

#[derive(Clone)]
pub struct Config {
    pub disk_cap: u64,                       // default 512 MiB; eviction brings it to disk_cap/10*9
    pub threads: usize,                      // default 8
    pub thread_name: &'static str,           // default "url-cache"  ("mail-images", "markify-art")
    pub background_threads: usize,           // default 3
    pub background_daily_bytes: Option<u64>, // default None (Flint: Some(500 MiB))
    pub unused_grace: Duration,              // default 7 days (prefetched and never read: evicted first after this)
    pub retry_after: Duration,               // default 60 s
    pub accept: fn(&Fetched) -> bool,        // default `complete_not_html`
}
impl Default for Config { /* values above */ }

pub struct UrlCache { inner: Arc<Inner> }   // Clone; workers hold Weak<Inner>

impl UrlCache {
    /// Scan `dir` (new/, kept/, plus legacy flat <40-hex> files, which are moved into kept/),
    /// sweep tmp/ files older than 1 h, start `threads` workers. Blocking (callers that
    /// care run it off the UI thread, as Flint's init() does).
    pub fn open(dir: PathBuf, config: Config, fetch: Fetch) -> UrlCache;

    /// Cached bytes now, read on the calling thread; marks the entry used (and kept).
    /// A file removed under the cache drops its index entry and answers None.
    pub fn read(&self, url: &str) -> Option<Vec<u8>>;

    pub fn status(&self, url: &str) -> Status;

    /// Get `url`: joins a request in flight (raising Background to Now), answers
    /// `done(None)` at once for a non-web URL or one that failed within retry_after,
    /// else queues it. A queued URL already on disk is read by a worker (no network).
    pub fn request(&self, url: &str, priority: Priority, done: Done);

    /// Queue at Background: skips non-web, cached, pending and recently failed URLs
    pub fn prefetch<I: IntoIterator<Item = S>, S: AsRef<str>>(&self, urls: I);

    /// Throw away a cached copy the app couldn't use (e.g. it doesn't decode):
    /// file and index entry go, and the URL counts as failed for retry_after
    pub fn discard(&self, url: &str);

    pub fn background_queued(&self) -> usize;
    pub fn disk_usage(&self) -> (u64, usize);
}

/// The seam over kiln_net::Client: http(s) only, non-2xx -> Err, `truncated` from the Response
pub fn http(client: crate::Client) -> Fetch;

pub fn is_web(url: &str) -> bool;              // moved from images.rs:149-152
pub fn looks_like_html(bytes: &[u8]) -> bool;  // after BOM/whitespace: "<!doctype html" or "<html" (ASCII case-insensitive); SVG's "<?xml"/"<svg" pass
pub fn complete_not_html(f: &Fetched) -> bool { !f.truncated && !looks_like_html(&f.bytes) }
pub fn accept_all(_: &Fetched) -> bool { true } // for the behaviour-identical adoption steps
```

`Done` takes `Option<&[u8]>`, not `Arc<[u8]>`. The worker calls each waiter in turn with a borrow, so nothing is cloned and no `Arc` appears in the API. Markify's "decode once per size" still holds: two waiters at the same `px` run one after the other on the same worker, and the second finds the first's image in Markify's `(url, px)` memory cache.

### 3.3 What each app passes

| | Flint | Markify |
|---|---|---|
| `dir` | `cache_dir()` as today (`images.rs:128-139`) | `session::cache_dir().join("art")` |
| `disk_cap` | 1 GiB | 512 MiB (`Artwork::open` keeps its parameter, so the CLI's `1 << 30` still works) |
| `threads` / `thread_name` | 8 / `"mail-images"` | 8 / `"markify-art"` |
| `background_threads` / `background_daily_bytes` | 3 / `Some(500 MiB)` | default / `None` (unused) |
| `unused_grace`, `retry_after` | 7 d, 60 s | defaults (no effect without Background) |
| `accept` | `accept_all`, then `complete_not_html` (FIX-1) | `accept_all`, then a Markify fn: `complete_not_html && image::guess_format(bytes).is_ok()` (FIX-1) |
| `fetch` | `http(Client{timeout:15 s, max_body:16 MiB})` | `http(Client{timeout:20 s, max_body:8 MiB})`; tests pass `Arc::new(fake_fetch)` wrapped |
| Instance | `static CACHE: OnceLock<UrlCache>`; `init()` keeps warming it on a spare thread | `Artwork { cache: UrlCache, memory: Arc<Mutex<Decoded>> }` |

Flint's wrappers keep their signatures:
- `fetcher(misses)` calls `is_web`, then `cache.read(url)`, then `status == Failed`, then records the miss.
- `fetch(urls)`: for each URL, if `status` is `Cached` or `Failed`, send `()` now. Otherwise call `request(url, Now, Box::new(move |_| tx.send(())))`.
- `prefetch(urls)` calls `cache.prefetch`.
- `background_queued()` passes through.

Markify's `get_url(url, px, done)` checks `cached(url, px)` first. Otherwise it calls `cache.request(url, Now, cb)`, where `cb` checks memory, then decodes and remembers, then calls `done`. If decoding fails it calls `cache.discard(url)` (FIX-1).

### 3.4 Eviction: one policy, no enum

Flint's sort key is `(!stale, used, hash)` with `stale = !kept && age(used) > unused_grace` (`images.rs:341-344`). Markify writes every file as kept: its `get` is `Now`, and Flint stores `Now` fetches in `kept/` (`:302`). In Markify, `!stale` is therefore always `true`, and the order is `(used, hash)`, which is exactly Markify's `(used, hash)` (`artwork.rs:286-287`). One policy reproduces both. neon-net's `EvictionPolicy::{Lru, TwoTier}` enum and opus-nonui's `Eviction` enum are not needed.

The layout follows the same reasoning: tiered (`new/`, `kept/`, `tmp/`) for both. On open, legacy flat files in the root whose names are 40 hex characters move into `kept/`. `rename` keeps mtime, so LRU order survives. This is a no-op for Flint, whose root holds only directories.

### 3.5 Deliberately left out (neither app needs it now)

- Cancellation tokens.
- Per-status cooldowns (404 permanent).
- ETag/If-Modified-Since revalidation.
- Content-type checks: byte sniffing covers the captive-portal case without widening `Client::Response`.
- A shared decoded-image LRU.
- Async/future helpers.
- Sharing one cache dir between apps.
- A metered-network pause (Flint TODO.md:39; add later as `pause_background(bool)`).

### 3.6 ArtStore eviction (markify#5), in Markify

ArtStore needs two changes:
- `Entry::Ready` gets a `last_drawn: u64` frame counter, set in `lookup`/`peek`. With a byte cap, for example 128 MiB of BGRA (`w*h*4`), the entries least recently drawn are evicted, but never one drawn in the current or previous frame.
- `Entry::Failed(Instant)` expires after 60 s, so that `lookup` starts a new load (bug M4).

**On eviction, call `cx.drop_image(image, Some(window))`** (gpui-pre `app.rs:3224`). In gpui-pre 0.3.11, `RenderImage` has no `Drop` impl, and the only path that removes a texture from the sprite atlas is `Window::drop_image` (`window.rs:5402-5411`; the only `sprite_atlas.remove` call in `src/`). Removing the map entry alone frees the CPU-side BGRA but leaves the GPU texture resident. Markify already does this for the lyrics backdrop (`views/lyrics.rs:1281-1286`). An evicted cover reloads from the 192 MiB decoded tier or from disk.

## 4. Migration plan

Prerequisite: `kiln_net::Client` exposes `Response{status, body, truncated}` with the body cut at `max_body` (opus-net §4.1). The `Fetch` seam is a closure, so steps 1 to 3 can also run before the apps' ureq agents move. Each step is one commit on its own branch, with tests and clippy passing for both apps.

**Step 1: add `kiln_net::url_cache` with tests and no adopters.**
- Port Markify's two tests (`artwork.rs:413-459`).
- Add tests for:
  - joining in flight, and the Background→Now upgrade, including the move from queue to queue;
  - the background slot limit and the daily budget, with a `ManualClock` or an injectable `Instant` source;
  - unused-grace eviction order;
  - eviction ordered by `used` alone when everything is kept;
  - the cooldown in `request`, `prefetch` and `status`;
  - `read` after a file was deleted externally;
  - legacy flat files moved into `kept/`;
  - `accept` rejecting a fetch, which cools the URL down and stores nothing;
  - `discard`;
  - workers exiting on drop.
- Risk: none to the apps.

**Step 2: Markify adopts it, behaviour-identical** (`accept_all`).
- `Artwork` keeps its public API (`open`, `global`, `get`, `get_url`, `cached`, `load`, `prefetch`, `disk_usage`, `fetch_http`, `decode`, `pick`, `Done`). CLI and app don't change.
- Risks:
  - *Disk layout*: `art/<hash>` moves to `art/kept/<hash>` on first open. These are renames on one volume with mtime kept, so LRU order survives. Rolling back to an older binary is safe but wasteful: it sees an empty root and re-downloads, and its eviction skips directories, so up to 512 MiB sits invisible in `kept/` until a new binary runs. Tests that check `dir.join(hash(..))` (`artwork.rs:454-455`) must use `kept/`.
  - *Store failure (disk full)*: Markify today hands over the bytes and does not mark the URL failed. The shared cache hands over the bytes and **does** mark it failed, which Flint's re-render loop needs (otherwise every render refetches). The only visible change: in Markify, another size of the same cover asked for within 60 s of a failed disk write gets `None`. That needs a full disk; document it.
  - *Decode-once-per-size* now depends on the memory tier (see `Done` in §3.2). With a tiny `memory_cap` (only in tests), a second same-size waiter could decode again. The CPU cost is negligible and the results are identical.
  - *Thread count and timing*: 8 workers with a 5 s idle wait, as today.
  - *Scheme*: a non-web URL now answers `done(None)` inline instead of failing in ureq on a worker. The outcome is the same. Spotify URLs are all https.
  - Two processes (CLI and app) share `art/` today. With the new layout both must run the new binary, or the old one re-downloads into the root.

**Step 3: Flint adopts it, behaviour-identical** (`accept_all`, same tiered layout, so no files move).
- `images.rs` shrinks to the wrappers in §3.3 plus `cache_dir()`.
- Risks:
  - *Atomicity*: `fetch(urls)` used to take one lock for the whole batch. It now takes one per URL through `status` and `request`. Interleaving only changes whether a URL that just landed is answered immediately or after a worker reads it from disk, and the receiver still gets one `()` per URL.
  - *Idle wake*: 60 s becomes 5 s. Only the daily-budget reset check runs more often; behaviour is the same.
  - *Lazy init*: keep the `OnceLock` plus `init()` so the first render does not scan. `fetcher` is called on the render worker, as today.
  - *Read path*: Flint's synchronous `read` moves over verbatim. That includes the delete-under-us handling (`:180-186`) and the promotion from `new/` to `kept/`.
  - *Thread names*: `mail-images-N` is preserved through `thread_name`.

**FIX-1: validate before caching (both).**
- `accept = complete_not_html` (Flint); `complete_not_html && image::guess_format().is_ok()` (Markify). Markify also calls `discard(url)` when bytes from the cache fail to decode, which heals covers already poisoned on users' disks (M1).
- Flint cannot see decode failures, because Blitz swallows them. Its existing poisoned files leave only through LRU. An optional one-time sweep reads the first 512 bytes of each file on the init thread and discards HTML.
- Risk: a server that sends an image with an HTML preamble becomes a cached failure. That is unlikely; such a file is not an image anyway.

**FIX-2: Markify prefetch respects the cooldown (M2).** The shared `prefetch` already does this. It has no effect until someone calls it (dead code).

**FIX-3: an in-flight Background→Now upgrade lands in `kept/` (F2).** The worker reads `pending[url].priority` under the lock when the fetch completes and picks the folder from that.

**FIX-4: disk hits jump the network queue (M3).** `request` on a cached URL pushes to the front of `now_queue`, or a separate `disk_queue` that workers drain first. Timing changes: cached covers appear sooner while the network is slow.

**FIX-5: unique temp names and a stale tmp sweep (both, F4/M6).**
- Use `kiln_core::fs::write_atomic` with a unique temp name, so two processes writing the same hash can't collide.
- At open, `sweep_stale_tmp(tmp/, 1 h)`.
- Do not sweep everything in `tmp/` on open: Markify has no single-instance lock, so the CLI and the app can write there at the same time.

**FIX-6: no file IO under the cache lock (both, F3/M5b).**
- `evict` picks its victims under the lock and unlinks them after releasing it.
- Flint's `read`/`evict` race (F3) is fixed by marking `kept` in the index before the rename, under the lock.
- Timing changes; eviction order stays the same.

**FIX-7: Markify opens its cache off the UI thread (M5).** `session.rs` warms `Artwork::global()` on a spare thread at start, like Flint's `init()`.

**FIX-8: prune `failed` entries older than `retry_after`** when inserting a new one. Both maps grow forever today, though slowly.

**FIX-9 (Markify app, not kiln-net): markify#5 plus `Entry::Failed` expiry**, as in §3.6, with `drop_image`. Risks: evicting a cover still on screen makes it blink, which the "not drawn in the last 2 frames" rule prevents. `fading()` and `loading()` iterate `entries`, which stays bounded.

## 5. Bugs

✅ = verified by close reading of the code; ◐ = plausible, needs a measurement or a run.

| # | Where | Bug and failure scenario | |
|---|---|---|---|
| M1 | `M artwork.rs:320-324,334-349` | **Bad bytes cached forever.** A captive portal answers `200 text/html` for a cover URL, or a cover is over 8 MiB and gets truncated (`:229`). `fetch_loop` calls `store` before `decode`. The next `get_url` finds the file (`known`), reads it, `decode` fails, and `done(None)` is called. The URL is **not** added to `failed` and the file is never removed, so every later ask repeats a disk read and a failed decode, and never refetches. Combined with M4, the slot stays blank for the session, and the cover stays broken on later launches until LRU evicts it. Reading it touches `used`, so a cover in heavy use is the least likely to be evicted. | ✅ |
| F1 | `F images.rs:300-307,358-366` | **Flint caches HTML and truncated bodies too.** A mail opened behind a captive portal stores the portal's HTML in `kept/<hash>`. Blitz fails to decode it on every render, and the URL counts as cached, so it is never refetched until LRU eviction. An image over 16 MiB is stored cut. | ✅ |
| M2 | `M artwork.rs:201` | `prefetch` skips any URL in `failed`, ignoring `RETRY_AFTER`. A cover that failed once during an offline blip would never be prefetched again in that process. **Latent**: there are no callers. | ✅ |
| M3 | `M artwork.rs:164-172,305,319-320` | **Cover art already on disk waits behind network fetches.** A disk read is a queue job like any download. On a slow or captive network, opening an artist page with about 40 uncached covers occupies all 8 workers for up to 20 s each. Covers already on disk wait in the same FIFO, so they can stay blank for 20–100 s. Flint does its disk reads synchronously (`images.rs:205`). | ✅ (by reading; delay depends on the network) |
| M4 | `M art.rs:33,72,109` | `Entry::Failed` is permanent. A cover that fails while offline, or because the artwork cache's 60 s cooldown answered `None` at once (`artwork.rs:158-161`, via `app.rs:1155-1160`), shows as missing for the rest of the session, even after the network returns. | ✅ |
| M5 | `M artwork.rs:105-108,114-124`; `session.rs:256`; `app.rs:1138-1160` | The first `Artwork::global()` call scans the whole `art/` directory (one `stat` per file; at about 50 KB per cover, a full 512 MiB cache holds about 10k files) **on the UI thread**. `cover()` runs during render and calls the `Fetch` closure, which calls `global()`. The first frame that shows a cover can stall for the length of the scan. | ◐ (size of the stall not measured) |
| M5b | `M artwork.rs:248-262,285-297`, `177-184` | `evict_disk` unlinks about 51 MiB of files (hundreds to thousands of `remove_file` calls) **while holding the state lock**. `cached()` and `get_url()` take that lock **on the UI thread** (`app.rs:1155-1160`, via `ArtStore` lookups), so a store that crosses the cap can stall a frame. Flint has the same pattern (`images.rs:329-331`). The lock is taken on the main thread by `images::fetch` (`mailview.rs:276`, in `cx.spawn`) and on render workers by `fetcher`. | ◐ |
| F2 | `F images.rs:224-233,296,302` | A URL popped from `background_queue` and then requested by a render gets its `pending.priority` raised to `Now`. The worker still uses its local `priority = Background`, so the file lands in `new/`, and the slot and budget count it as background. The next `read()` promotes it (`:165-166`), so the effect is small. | ✅ |
| F3 | `F images.rs:162-177` vs `:329-354` | **Race between `read` and `evict`.** `read` takes `kept=false` under the lock, releases it, and renames `new/h` to `kept/h`. Meanwhile a worker, holding the lock, evicts `h` with `meta.kept == false`: `remove_file(new/h)` fails because the file has moved, and the index entry and its bytes are dropped. `kept/h` is now an orphan, uncounted and never evicted until the next launch's scan, or until the same URL is fetched again and overwrites it. Bounded, but it leaks disk past the cap within a session. | ✅ |
| F4/M6 | `F images.rs:114,303`; `M artwork.rs:112,249` | `tmp/<hash>` files left by a crash between write and rename are never removed or counted. The fixed per-hash temp name lets two processes (Markify CLI and app share `art/`) write the same temp file at once, so one renames the other's half-written file. | ✅ |
| M7 | `M artwork.rs:238-246,320-324` | A file deleted externally while its refetch also fails leaves a phantom index entry: its size keeps counting toward the cap, so eviction runs early, until eviction's silent `remove_file` drops it. Low severity. | ✅ |
| B1 | `F images.rs:76`; `M artwork.rs:82` | `failed` is never pruned. It grows by one entry per distinct failing URL for the life of the process. That is small, but mail tracker pixels make it unbounded in principle. | ✅ |
| M8 | `M art.rs:37-41,74,111` (markify#5) | `ArtStore.entries` and `colors` are never evicted. Every cover at every bucket stays as a CPU BGRA `RenderImage` **and** as a GPU sprite-atlas texture: gpui-pre 0.3.11 has no `Drop` for `RenderImage`, and only `Window::drop_image` removes an atlas entry. Browsing a large library grows both without bound. Fixing the map alone would not free GPU memory. | ✅ |
| F5 | `F views/mailview.rs:162-173,219,445` (adjacent, outside the URL cache) | Each mail-body re-render (resize, zoom, images landing; `images_landed` at `:255-266` re-renders per 120 ms batch) creates a new `RenderImage` and replaces `body.image`. Flint never calls `drop_image` (no hits in `F crates/`), so every superseded body texture stays in the atlas. A 1600×6000 px body is about 38 MB, and a message whose images land over 5 batches leaves 5 of them. | ◐ (atlas behaviour confirmed by reading gpui-pre; growth not measured) |
| M9 | `M art.rs:180-185`; `app.rs:1166-1167` | `fitted()` clones the full RGBA buffer even when it is already `px×px`, which is the normal case, since `Artwork` decodes at `px`. One extra copy per cover load. Performance only. | ✅ |
| F6 | `F http.rs:34-51` (adjacent) | GPUI's `HttpClient` hook spawns one OS thread per image request, has no cache and no limit, and silently truncates at 16 MiB. It is a third image path that the shared cache could serve later. Not needed now. | ✅ |

Not bugs, checked:
- Flint's `fetch()` does not check `is_web`, but only `fetcher`-filtered URLs reach it.
- Flint's lazy `OnceLock` init spawns workers inside `get_or_init`; they block in `images()` until it finishes. No deadlock.
- Markify's `fetch_loop` holds a strong `Arc` during a fetch, so drop is delayed by at most one fetch plus 5 s, as designed.
