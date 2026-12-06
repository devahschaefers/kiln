NON-UI AUDIT: Flint (main @616bd22 plus the unmerged `signing` branch) and Markify (main). Read only: no files changed, nothing built or run. Every line number below was read from the file.

### App data / cache / log directories
Verdict: SHARED
Flint: crates/flint-core/src/lib.rs:63-74 — `Store::default_path`: `$FLINT_DB`, else `~/Library/Application Support/flint/mail.db` (XDG_CONFIG_HOME on Linux)
Flint: crates/flint-core/src/attachments.rs:22-37 — attachment cache: `$FLINT_DB.attachments`, else `~/Library/Caches/flint/attachments` (XDG_CACHE_HOME)
Flint: crates/flint/src/images.rs:128-139 — image cache: `$FLINT_DB.images`, else `Caches/flint/images`. The HOME/XDG logic is pasted in again here.
Flint: crates/flint/src/applog.rs:18-28 — log path: `$FLINT_DB.log`, else `~/Library/Logs/Flint/flint.log`
Markify: crates/markify-core/src/session.rs:50-70 — `support_dir()` / `cache_dir()`, the same macOS/XDG split as Flint
Markify: crates/markify-lyrics/src/source.rs:636-644 — its own copy of the cache-dir logic. Returns `Option` when HOME is unset, where every other copy falls back to "."
Markify: crates/markify/src/main.rs:95-101 — `~/Library/Logs/Markify`
Differences: Flint has one profile root override (`FLINT_DB`) that moves the store, image cache, attachment cache and log together. Markify has no global override, only per-file ones (`MARKIFY_RECENTS_FILE`, recents.rs:227-237; a temp mirror for fixtures, session.rs:153-162), so a live agent run writes the real art and lyrics caches. Path casing differs: lowercase `flint`/`markify` for data and caches, Title case for Logs. There are six hand-written copies of the HOME/XDG lookup.
Extraction: a new crate `appkit-core` (no GPUI), module `dirs`. `pub struct AppDirs { data: PathBuf, cache: PathBuf, logs: PathBuf }`; `impl AppDirs { pub fn new(app: &str, logs_name: &str) -> Self; pub fn with_profile_env(self, var: &str) -> Self /* FLINT_DB-style relocate */; pub fn data(&self, f: &str) -> PathBuf; pub fn cache(&self, sub: &str) -> PathBuf; pub fn log_file(&self) -> PathBuf }`. Each app keeps its file names and its override variable. Blocker: Flint's relocate rule (`db.with_extension("images")`) is shaped by the DB path, so the profile hook needs a "sibling of file X" mode.
Risk/effort: S. Pure std, and both apps already agree on the layout.

### Atomic file writes (temp file + rename)
Verdict: SHARED
Flint: crates/flint/src/images.rs:300-307 — writes `tmp/<hash>`, then renames into `new/` or `kept/`
Flint: crates/flint-core/src/attachments.rs:250-261 — `write_file`: `.partial-<uuid>` in the target folder, quarantine, rename, remove the temp file on failure
Markify: crates/markify-core/src/artwork.rs:248-263 — `tmp/<hash>`, then rename
Markify: crates/markify-core/src/api/covers.rs:96-116 — `<name>.<pid>.<seq>.tmp`, then rename (comment: "so two writers never share a half-written file")
Markify: crates/markify/src/recents.rs:206-216 — `write()`, the same pid+seq scheme copied again
Markify: crates/markify-lyrics/src/source.rs:695-711 — `path.with_extension("json.tmp")`. The temp name is fixed per track, so two writers can collide.
Markify: crates/markify-core/src/api/pathfinder.rs:193 — plain `std::fs::write`, not atomic
Differences: five temp-naming schemes (hash, uuid, pid+seq twice, fixed). Only the lyrics cache removes stale temp files (source.rs:577-581, STALE_TMP 1 h). Flint images, Markify artwork and Flint attachment `.partial-*` files left by a crash are never cleaned up. Only recents.rs:284 and :329-345 guard against an older save finishing after a newer one (the WRITTEN sequence number).
Extraction: `appkit-core::fs`: `pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()>` (unique temp name next to the target, fsync optional, removes the temp file on error); `pub fn sweep_stale_tmp(dir: &Path, older_than: Duration)`; `pub fn unique_path(dir, name)` (moved from Flint attachments.rs:169). Flint keeps `quarantine()` as a post-write hook. Nothing blocks this.
Risk/effort: S.

### Disk-backed URL image cache (fetch pool, dedupe, LRU eviction)
Verdict: SIMILAR-BUT-DIFFERENT (converged by copying: artwork.rs:4 says "The same shape as Flint's `images.rs`")
Flint: crates/flint/src/images.rs:29-45 — constants: 8 threads (3 for background), 500 MB/day background budget, 15 s timeout, 16 MB max image, 1 GB cap, 90% low water, 7-day grace for unused prefetches, 60 s retry
Flint: crates/flint/src/images.rs:91-126 — process-global `OnceLock`; the index is loaded off the main thread by `init()`; fetcher threads are named `mail-images-N`
Flint: crates/flint/src/images.rs:199-265 — `fetcher()` (synchronous lookup for the renderer; records misses), `fetch()` (Now priority, promotes queued background items, returns an `UnboundedReceiver<()>`), `prefetch()` (Background priority)
Flint: crates/flint/src/images.rs:272-356 — two queues, a daily byte budget, and S3-FIFO-style eviction (`new/` vs `kept/`, stale unused files first, then LRU)
Markify: crates/markify-core/src/artwork.rs:23-34 — constants: 4 threads, 20 s timeout, 8 MB max, 512 MB disk cap, 192 MB memory cap for decoded images, 60 s retry
Markify: crates/markify-core/src/artwork.rs:97-135 — `Artwork` (an `Arc<Inner>`, cloneable) with `open(dir, caps, fetch: fn(&str)->Option<Vec<u8>>)`, so tests inject a fake fetch; fetcher threads hold a `Weak` and exit when the cache is dropped
Markify: crates/markify-core/src/artwork.rs:144-212, 265-353 — `get()` with a `Done` callback, decode once per requested size (centre crop, Lanczos/Triangle), an LRU memory cache of decoded images, one flat LRU on disk
Differences: global static vs an injectable handle. Flint returns raw bytes (Blitz decodes them); Markify decodes to `RgbaImage` at a pixel size. Flint signals with a futures channel; Markify uses `FnOnce` callbacks. Flint has priorities and a byte budget; Markify has one FIFO queue. Markify's `prefetch()` (artwork.rs:196-212) is never called anywhere (dead code). It also skips a failed URL for the life of the process (`failed.contains_key`, with no `RETRY_AFTER` check, unlike Flint's `known()` at images.rs:190-194), and it accepts non-http schemes, where Flint checks `is_web`. Flint's lookup when a file was removed out from under it (images.rs:180-186) has no equivalent in Markify; Markify falls back to the network on a failed disk read (artwork.rs:320-324).
Extraction: crate `appkit-net` (no GPUI), module `url_cache`. `pub struct UrlCache` with `UrlCache::open(Config { dir, disk_cap, low_water, threads, background_threads, background_daily_bytes: Option<u64>, timeout, max_bytes, retry_after, fetch: Arc<dyn Fn(&str)->Option<Vec<u8>>+Send+Sync>, eviction: Eviction::{Lru, PrefetchAware{unused_grace}} })`; `fn bytes_now(&self, url) -> Option<Vec<u8>>`; `fn fetch(&self, urls, Priority) -> Receiver<()>`; `fn prefetch(&self, urls)`; `fn get_with(&self, url, on_ready: Box<dyn FnOnce(Option<Arc<[u8]>>)+Send>)`. Decoding at a size (Markify's `decode`, `remember`) becomes a separate layer, `DecodedCache<K>`, with a byte cap. Flint keeps its prefetch policy (prefetch.rs) and the Blitz `Fetcher` adapter; Markify keeps `Art`/URL picking. Blockers: Flint's global `images()` singleton and the `flint_html::Fetcher` signature; Markify's callback shape.
Risk/effort: L. Highest-value extraction. Needs a careful merge of two eviction policies plus tests (Markify already has good ones at artwork.rs:395-459).

### In-memory decoded-image store for views
Verdict: FUTURE-REUSABLE (Markify only)
Flint: none (remote images go into Blitz as bytes)
Markify: crates/markify/src/art.rs:29-113 — `ArtStore`: (Art, size bucket) → Loading/Ready(RenderImage, arrival time)/Failed, with fade-in timing and a dominant colour per cover
Markify: crates/markify/src/art.rs:49-53, 188-199 — size buckets (64/128/256/512/640); RGBA→BGRA swap into `RenderImage`
Differences: n/a. Defect: `entries` is never evicted (no remove anywhere in art.rs), so every cover at every bucket stays resident as a BGRA `RenderImage` on top of artwork.rs's capped 192 MB `RgbaImage` cache.
Extraction: `appkit-gpui::image_store` (GPUI-dependent): `ImageStore<K: Hash+Eq+Clone>` with `lookup(&mut self, key, size_px) -> (Slot, bool /*start load*/)`, `finish(key, px, Option<Arc<RenderImage>>, fade)`, `fading()`, a byte cap with LRU. Keep `Cover`/the tint in hearth/the app. Blocker: it is keyed on `markify_core::Art`, which is easy to make generic.
Risk/effort: S/M.

### Small TTL disk caches (JSON) and directory pruning
Verdict: FUTURE-REUSABLE (Markify only)
Flint: none
Markify: crates/markify-core/src/api/covers.rs:25, 60-116 — `CoverCache`: one JSON map with a 24 h TTL, loaded lazily, filtered on put, written atomically
Markify: crates/markify-core/src/api/pathfinder.rs:146-198 — GraphQL hash list in `pathfinder.json`, refreshed at most every 10 min; non-atomic write at :193
Markify: crates/markify-lyrics/src/source.rs:505-534, 562-622, 626-735 — `Cached<S>`: one JSON file per key with a version, 1-day TTL for misses and 30 days for hits, file and byte limits, background `prune()` on first use and every 64 writes
Differences: three formats, three TTL clocks (seconds since epoch inside the file vs mtime), and only lyrics has size limits and pruning.
Extraction: `appkit-core::kv_cache`: `pub struct JsonDirCache<V> { dir, version, ttl: fn(&V)->Duration, limits }` with `get(&self, key) -> Option<V>`, `put(&self, key, &V)`, and `pub fn prune(dir, now, limits) -> Pruned`, lifted from lyrics. Also `JsonMapCache<V>` for the single-file covers/pathfinder case. Nothing blocks it: `prune` is already free-standing.
Risk/effort: S.

### Blocking HTTP transport wrappers and Retry-After parsing
Verdict: SIMILAR-BUT-DIFFERENT
Flint: crates/flint/src/http.rs:8-52 — GPUI `HttpClient` hook over ureq; one OS thread per request; 20 s timeout; 16 MB cap; http(s) only
Flint: crates/flint/src/images.rs:116, 358-366 — a separate ureq agent (15 s) for the image cache
Flint: crates/flint-core/src/lib.rs:219-224 — reqwest (async, rustls) for Gmail: UA `flint/<ver>`, 20 s connect / 120 s total
Markify: crates/markify-core/src/api/http.rs:9-79 — `Http` trait (GET + bearer), `Ureq` (30 s, 32 MB, UA `Markify/<ver>`, `http_status_as_error(false)`), Retry-After parsed at :60-65, `redact()` drops the query string from logged URLs
Markify: crates/markify-lyrics/src/source.rs:120-185 — a second `Http` trait and `Ureq` (5 s connect / 12 s total, 1 MB+1 read, Retry-After as `u64` at :180)
Markify: crates/markify-core/src/api/spclient.rs:104-116 — a third Retry-After parse (librespot's hyper client)
Markify: crates/markify-core/src/artwork.rs:221-231 — a fourth ureq agent
Differences: two `Http` traits inside Markify alone, with different `Response` shapes (`Option<Duration>` vs `Option<u64>`). All three Retry-After parsers accept seconds only, never the HTTP-date form. Timeouts and caps differ per use, and the UA is set in some places and not others.
Extraction: `appkit-net::http`: `pub struct Response { status: u16, retry_after: Option<Duration>, body: Vec<u8> }`; `pub trait Http: Send+Sync { fn get(&self, url:&str, headers:&[(&str,&str)]) -> anyhow::Result<Response>; }`; `pub struct Ureq::builder().timeout(..).connect_timeout(..).max_body(..).user_agent(..)`; `pub fn parse_retry_after(&HeaderValue, now) -> Option<Duration>` (seconds and HTTP-date); `pub fn redact(url) -> &str`; `pub struct GpuiHttpBridge` (Flint's http.rs, generic). Flint's reqwest/tokio Gmail client stays in flint-core. Blocker: the `bearer` parameter in Markify core's trait; fold it into the headers.
Risk/effort: S/M.

### Retry / backoff / rate-limit policy
Verdict: SIMILAR-BUT-DIFFERENT
Flint: crates/flint-core/src/google/gmail.rs:141, 189-226 — async: 401 refreshes the token once; 429/500/502/503 retried 3 times at 1/2/4 s; Retry-After ignored
Flint: crates/flint-core/src/outbox.rs:29-49 — durable op backoff: 5 s·2^n capped at 5 min, attempts stored in SQLite; transient = status 0, 429 or ≥500
Markify: crates/markify-core/src/api/spclient.rs:118-154 — `next_step()`, a pure, unit-tested decision function: 4 attempts, 500 ms<<n, Retry-After honoured up to MAX_WAIT 30 s, longer waits become the typed `RateLimited`
Markify: crates/markify-core/src/api/pathfinder.rs:243-252 — its own ad-hoc 429/5xx loop (default 5 s, at most 4 tries)
Markify: crates/markify-library/src/source.rs:14-60 and sync.rs:79-80, 101-102, 444-489 — `SourceError::{RateLimited, Network,…}.is_transient()`, `max_retries` 5, wait capped at 60 s, cancellable sleep
Markify: crates/markify-lyrics/src/source.rs:315-331 — LRCLIB `wait_until` gate: honours Retry-After (default 60 s, clamped 1..3600) and fails fast instead of sleeping
Differences: five policies in total, with different async/sync, error typing (Gmail status codes, anyhow downcasts, typed enums) and caps. Only Markify honours Retry-After; Flint's 429 retry ignores it.
Extraction: `appkit-net::retry`: `pub enum Step { Done, Retry(Duration), GiveUp(Reason) }`; `pub struct Policy { attempts: u32, base: Duration, max_wait: Duration, honor_retry_after: bool }`; `impl Policy { pub fn next(&self, outcome: Outcome /*Status(u16)|Network*/, retry_after: Option<Duration>, attempt: u32) -> Step }`; `pub struct Gate` (LRCLIB-style "not before"). Each app keeps its own error mapping. Flint's outbox persisted backoff stays in flint-core.
Risk/effort: S. It is a pure function, and spclient's `next_step` plus its tests are the seed.

### Error → user-facing problem classification
Verdict: SIMILAR-BUT-DIFFERENT
Flint: crates/flint-core/src/attachments.rs:274-292 — `error_text`: downcasts `GmailError.status`; 0 = offline, 401/403 = sign in again, 404/410 = gone
Markify: crates/markify/src/session.rs:381-489 — `Problem::{Offline, SignedOut, RateLimited(secs), Other}` from lowercased message substrings ("429", "dns", "timed out"…), with titles, details and `retry_in()` (15 s offline, 30 s rate limit)
Differences: Flint matches typed status codes; Markify matches strings in English messages. Copy and policy are app-specific.
Extraction: share only the enum shape: `appkit-core::problem::{Problem, retry_in}` built from a `Classify` trait each app implements. Wording stays local.
Risk/effort: S, but low value. Optional.

### Logging setup and log rotation
Verdict: SHARED
Flint: crates/flint/src/applog.rs:10-39 — when stderr is not a TTY and the exe path contains `.app/Contents/MacOS/`: rename to `flint.previous.log`, then `dup2` the file over fd 1 and 2, so panics are captured too
Flint: crates/flint/src/main.rs:25-27 — env_logger, default `info`
Markify: crates/markify/src/main.rs:77-101 — when `is_installed_app` (excludes `target/`) and stderr is not a TTY: `markify.previous.log` rotation, `env_logger::Target::Pipe(file)`; filter `info,librespot=warn[,soloist=debug]`
Markify: crates/markify-core/src/live_player.rs:71-77 — `is_installed_app`
Differences: Markify only redirects env_logger, so in the Finder-launched app panic messages (written to stderr) are lost. Flint's `dup2` keeps them. "Bundled" means different things: Flint's check also matches `target/release/Flint.app`; Markify's excludes `target`. Flint honours the `FLINT_DB` profile for the log path. Flint is macOS-only (`cfg`); Markify's code is not gated.
Extraction: `appkit-core::log`: `pub fn init(cfg: LogConfig { dirs: &AppDirs, file_stem: &str, default_filter: &str, installed_filter: Option<&str>, capture_stderr: bool })` (rotation plus dup2 on unix) and `pub fn is_installed_app(exe: &Path) -> bool`. Nothing blocks it.
Risk/effort: S.

### Single-instance lock
Verdict: FUTURE-REUSABLE (Flint has it; Markify needs it)
Flint: crates/flint/src/single.rs:7-15 — `File::try_lock` on `<db>.gpui.lock`, held for the life of the process
Flint: crates/flint/src/main.rs:29-36 — refuses to start a second copy
Markify: none. script/app:144-149 only warns that a terminal-started copy "would be a second player on the same account", and two instances would both sync into one `library.sqlite3`.
Differences: n/a
Extraction: `appkit-core::single::{acquire(lock_path:&Path, app_name:&str) -> Result<InstanceLock,String>}`. Nothing blocks it. A later version could add "activate the running instance".
Risk/effort: S.

### GPUI background-task helpers: bg/run, change-channel coalescing, debounce, stale-result guards
Verdict: SHARED (patterns copied from Flint into Markify)
Flint: crates/flint/src/app.rs:305-315 — engine change channel: `while next().await { while try_recv().is_ok() {} … }`
Flint: crates/flint/src/app.rs:384-418 — `bg(work, done)` (background_spawn, then update) and `run(what, work)` (fire and forget, log errors)
Flint: crates/flint/src/views/search.rs:19, 56-59 — search debounce (120 ms) via the `_debounce: Option<Task>` field
Flint: crates/flint/src/app.rs:1359-1367 — zoom save debounced 400 ms
Flint: crates/flint/src/app.rs:535-547 plus the `reloading`/`reload_again` flags — coalesced reload with a `list_seq` stale guard
Markify: crates/markify/src/app.rs:298-307 — the same change-channel coalescing, for player events
Markify: crates/markify/src/app.rs:139-142 — search debounce (150 ms), the same `_debounce`/`seq`/`loading` SearchState fields as Flint
Markify: crates/markify/src/views/palette.rs:68, 178-180 — 120 ms "settle" debounce
Markify: crates/markify/src/views/lyrics.rs:101, 863-920 — 0.6 s settle, `load_seq` guard, retry schedule
Markify: crates/markify/src/app.rs:567-712 — `library.seq` stale guard plus a countdown retry loop
Differences: Flint detaches tasks or keeps them in fields. Markify has a `_tasks: Vec<Task<()>>` (app.rs:276) that is pushed at :588, :669, :693 and :826 and never pruned (grows without bound), while `push_task` (:1200-1202) just detaches. Debounce constants differ (120/150/400/600 ms). Neither app coalesces in-flight loads the same way (Flint has `reload_again`; Markify has none).
Extraction: `appkit-gpui::tasks`: `pub struct Debounce { task: Option<Task<()>> }` with `fn run<T: 'static>(&mut self, cx: &mut Context<T>, delay: Duration, f: impl FnOnce(&mut T, &mut Context<T>) + 'static)`; `pub struct Latest(u64)` with `fn next(&mut self) -> Ticket` / `fn is_current(&self, Ticket) -> bool`; `pub fn bg<T, R>(cx, work, done)`; `pub fn pump_coalesced<T>(cx, rx: UnboundedReceiver<()>, on: impl Fn(&mut T, &mut Context<T>))`; `pub struct Coalesced` (running plus again flags). Blocker: GPUI-version coupling only.
Risk/effort: S. High day-to-day value.

### Background jobs and periodic sync loops
Verdict: SIMILAR-BUT-DIFFERENT
Flint: crates/flint-core/src/sync.rs:38, 714-717 — tokio `interval` 60 s delta inside the engine runtime (4 workers, lib.rs:211-216)
Flint: crates/flint/src/prefetch.rs:33-78 — a dedicated thread woken by a Condvar `poke()`, minimum 5 min between passes
Flint: crates/flint/src/views/settings.rs:88-107 — polls `sync_status` every 3 s while Settings is open
Markify: crates/markify/src/mirror/app_side.rs:30-92 — `start_sync_from`: an OS thread with its own connection, `AtomicBool` cancel, `std::mpsc` progress events
Markify: crates/markify/src/app.rs:1301-1405 — UI polls `events.try_recv()` every 100 ms; reschedules every 15 min (SYNC_EVERY) through a GPUI timer; `stop_sync` busy-waits up to 2 s in 20 ms sleeps on the main thread at quit
Markify: crates/markify-core/src/session.rs:266-295 — supervisor thread: checks every 1 s, reconnects with 1..60 s backoff, generation counter
Differences: tokio in the core vs OS threads plus UI timers. Flint pushes changes over a futures channel; Markify polls a std channel. Cancellation is a dropped runtime in Flint and an AtomicBool in Markify.
Extraction: `appkit-core::job`: `pub struct Job<P, R> { cancel: CancelToken, events: futures::channel::mpsc::UnboundedReceiver<JobEvent<P,R>>, thread }`; `pub fn spawn_job<P,R>(name, f: impl FnOnce(&CancelToken, &dyn Fn(P)) -> R) -> Job<P,R>`; `pub struct Trigger` (Flint's poke/condvar with a minimum gap); `pub fn periodic(cx, every, f)` in appkit-gpui. Sync engines stay app-specific.
Risk/effort: M.

### Throttled "store changed" notifier
Verdict: FUTURE-REUSABLE (Flint only)
Flint: crates/flint-core/src/notify.rs:9-78 — trailing-edge 800 ms throttle for sync traffic; immediate pings cancel the pending one (generation counter); tokio-based; tested at :85-103
Markify: none (Markify's player pings unthrottled; app.rs:298-307 coalesces on the UI side)
Differences: n/a
Extraction: `appkit-core::notify::Throttle::new(cb, window, spawner)` with `ping(immediate: bool)`. Blocker: the tokio `Handle`; abstract it behind a spawn-after closure.
Risk/effort: S.

### Lazily connected shared resource
Verdict: FUTURE-REUSABLE (Markify only)
Flint: none (Engine starts eagerly in main.rs:45-47)
Markify: crates/markify/src/session.rs:499-522 — `Shared<T>`: made on first `get()`, failures not cached, mutex held while connecting
Markify: crates/markify/src/session.rs:532-610 — `LazyBackend` (domain-specific)
Differences: n/a
Extraction: `appkit-core::lazy::Retrying<T>` (that's `Shared<T>`). It is about 20 lines; there is little point extracting it until a second user exists.
Risk/effort: S.

### SQLite setup, WAL, migrations, schema versioning
Verdict: SIMILAR-BUT-DIFFERENT
Flint: crates/flint-core/src/db/mod.rs:205-219 — `SCHEMA_VERSION` 6 via `PRAGMA user_version`, a minimum SQLite of 3.43 (FTS5 contentless delete), vacuum thresholds, 4 idle readers, 5 s busy timeout
Flint: crates/flint-core/src/db/mod.rs:460-464 — `configure`: busy_timeout and foreign_keys
Flint: crates/flint-core/src/db/mod.rs:477-543 — open: WAL, `journal_size_limit` 64 MB, refuses a newer store, Rust migration functions in one transaction with foreign keys off plus an orphan check, conditional VACUUM
Flint: crates/flint-core/src/db/mod.rs:550-588 — one `Mutex<Connection>` writer plus a pooled `query_only` reader set; `write`, `write_tx`, `read`
Markify: crates/markify-library/src/db.rs:209-212 — `MIGRATIONS: &[(i64, &str)]` SQL batches recorded in a `schema_migrations` table (version 2)
Markify: crates/markify-library/src/db.rs:220-268 — `enable_wal` with a BUSY retry loop (multiple openers), synchronous=NORMAL, `wal_autocheckpoint` 8000, `journal_size_limit` 64 MB, temp_store MEMORY, cache_size, statement cache 128
Markify: crates/markify-library/src/db.rs:291-323 — migrate under `BEGIN IMMEDIATE`, re-reading the version so concurrent openers are safe; refuses a newer schema (`SchemaTooNew`)
Markify: crates/markify-library/src/lib.rs:65-84 — `Library` owns one `Connection` ("one per thread"); the UI wraps it in a `Mutex` (mirror/app_side.rs:114-129)
Differences: version marker (`user_version` vs a table); migration form (Rust functions vs SQL strings); pragmas (only Markify sets synchronous/cache/temp_store; only Flint checks the SQLite version and vacuums); concurrency model (writer plus reader pool vs connection-per-thread). Markify handles the "new file opened by two threads at once" race (tests/open_concurrently.rs); Flint opens a single writer first, so it does not need to. Both refuse a newer schema.
Extraction: `appkit-sqlite` (rusqlite 0.41, both already on it): `pub struct Pragmas { wal: bool, synchronous_normal: bool, journal_size_limit: Option<i64>, busy: Duration, foreign_keys: bool, cache_kib: Option<i64> }`; `pub fn open(path, &Pragmas) -> Result<Connection>` (with Markify's `enable_wal` retry); `pub enum Step { Sql(&'static str), Rust(fn(&Transaction)->Result<bool>) }`; `pub fn migrate(conn, steps: &[(i64, Step)], marker: Marker::{UserVersion, Table}) -> Result<Migrated>` (refuses a newer schema, BEGIN IMMEDIATE, optional FK-off orphan check); `pub struct Pool { writer, readers }` (Flint's). Schemas stay local. Blockers: the two marker styles (keep both) and Flint's FK-off/orphan dance.
Risk/effort: M.

### Settings and small state persistence
Verdict: SIMILAR-BUT-DIFFERENT
Flint: crates/flint-core/src/db/mod.rs (around 591-620) — `config` table; `setting:` prefix slice via `get_settings`/`set_setting`; zoom persisted (app.rs:1359-1367)
Markify: crates/markify/src/recents.rs:152, 206-237, 284, 329-345 — versioned JSON file in `support_dir`, atomic write, ordered saves; disabled for fixture, shot and agent runs
Markify: zoom is not persisted. `hearth::zoom` (an identical copy of Flint's zoom.rs) is only stepped (keys.rs:615-619, palette.rs:295-303).
Differences: SQLite KV vs a JSON file. Markify's dev-run suppression (`store_path` returns None) is a good policy Flint lacks; Flint relies on `FLINT_DB` instead.
Extraction: `appkit-core::prefs::JsonPrefs<T: Serialize+DeserializeOwned+Default>` with `load(path) -> T`, `save_async(&T)` (atomic and ordered), and a `disabled()` mode for dev runs. Flint can keep its SQLite KV. Persisting zoom belongs in the shared zoom module (UI auditor) on top of this.
Risk/effort: S.

### Secrets / keychain
Verdict: SIMILAR-BUT-DIFFERENT
Flint: crates/flint-core/src/secrets.rs:1-140 — `SecretBox` seal/unseal in Electron safeStorage/OSCrypt v10 format (PBKDF2-SHA1, AES-128-CBC); `KeychainSecrets` lazily reads or creates the key
Flint: crates/flint-core/src/secrets.rs:172-229 — the `keychain` module on security-framework (find with fallback account, create random) plus a non-macOS stub
Markify: crates/markify-core/src/soloist/keychain.rs:1-64 — get/set/delete of one generic password (`markify.soloist-api-key`); `KeySource` trait; non-macOS stubs
Differences: Flint seals values with a derived key for legacy-Electron compatibility. Markify stores the secret itself in the Keychain. Both depend on security-framework 3.
Extraction: share only the thin layer: `appkit-core::keychain::{get(service, account) -> Option<Vec<u8>>, set(..), delete(..)}` with stubs (or a Secret Service backend later; Flint TODO.md:69-70). OSCrypt sealing stays in flint-core.
Risk/effort: S.

### Access-token caching
Verdict: SIMILAR-BUT-DIFFERENT
Flint: crates/flint-core/src/google/oauth.rs:241-318 — async `TokenSource::access_token(force_refresh)`, expiry slack, a tokio gate so one refresh runs at a time, refresh-token rotation callback
Markify: crates/markify-core/src/token.rs:23-115 — sync `TokenSource::{token, invalidate}`, 120 s margin, login5/keymaster provider switch
Differences: async vs sync, OAuth refresh vs librespot. The shared part is about 15 lines of "cached until expiry minus a margin".
Extraction: not worth it. At most `appkit-core::ExpiringValue<T>`.
Risk/effort: S, low value.

### Clock / now_ms
Verdict: SIMILAR-BUT-DIFFERENT
Flint: crates/flint-core/src/clock.rs:8-48 — `Clock` trait with `SystemClock` and `ManualClock`, injected into `Db`
Flint: duplicate `now_ms` at google/gmail.rs:867, google/oauth.rs:48, imap/mod.rs:79, flint/src/app.rs:214
Markify: crates/markify-library/src/time.rs:8-15 — `Millis` plus `now_ms()`; tests override through `SyncOptions.now`; covers.rs:65 and lyrics source.rs:713 use seconds instead
Differences: injection style; ms vs s.
Extraction: `appkit-core::time::{Millis, now_ms(), Clock, SystemClock, ManualClock}`.
Risk/effort: S.

### Dev hooks: scripted open steps and screenshots
Verdict: SHARED (Markify's dev.rs:1-2 says it is "the same idea as Flint's FLINT_OPEN / FLINT_SHOT"; it has since grown well past it)
Flint: crates/flint/src/dev.rs:12-27 — `FLINT_OPEN`: one command, run once the list has loaded; :49-64 `keys:` through the real dispatcher (Box::leak because `Keystroke::parse` needs `&'static str`)
Flint: crates/flint/src/dev.rs:104-130 — `FLINT_SHOT` (feature `screenshots`): `window.refresh()` then `render_to_image()`, delay `FLINT_SHOT_DELAY_MS` (default 1500)
Flint: crates/flint/src/app.rs:358 — `FLINT_OPEN` honoured only under `cfg!(debug_assertions)`
Markify: crates/markify/src/dev.rs:44-66 — `open_request`, `shot_requested`, `still_caret`, `window_size` (`MARKIFY_SIZE`)
Markify: crates/markify/src/dev.rs:70-110 — comma-separated step runner with `wait:`, `quit`, `scrollbench`; waits for page loads between steps
Markify: crates/markify/src/dev.rs:351-362 — `keys:` (same Box::leak); :334-366 `mouse:`/`click:`/`pointer:`
Markify: crates/markify/src/dev.rs:402-442 — shot waits for art to finish loading (up to about 10 s), then `window.draw(cx).clear(cx)` before `render_to_image`, because "a sleeping display sends no frames"; delay default 400; `MARKIFY_SHOT_NOW`
Markify: crates/markify/src/main.rs:37-43, 52, 64 — steady caret, sized window, `WindowKind::PopUp` for shot runs (keeps a tiling WM away)
Differences: single command vs a step list. Markify's force-draw fix (dev.rs:429) is missing from Flint's shot. Debug-only gating in Flint vs always-on in Markify (MARKIFY_OPEN works in the release app). Window size is fixed in Flint.
Extraction: `appkit-gpui::devhooks`: `pub struct DevHooks { prefix: &'static str }` with `open_steps() -> Option<Vec<String>>`, `shot_path()`, `window_size(default)`, `window_kind()`; `pub async fn run_steps<T>(this: WeakEntity<T>, steps, cx, step: impl Fn(&mut T, &str, &mut Window, &mut Context<T>), busy: impl Fn(&T)->bool)` handling the generic steps (`wait`, `quit`, `keys`, `mouse`, `click`, `pointer`); `pub async fn shoot(cx, path, delay, busy)` with the draw-then-render fix. App-specific steps (`thread:`, `album:`) stay as a callback. Blocker: each app's readiness predicate; pass it as a closure.
Risk/effort: M. High value for agent workflows in every future app.

### Frame timing and scroll benchmark
Verdict: FUTURE-REUSABLE (Markify only)
Flint: none
Markify: crates/markify/src/frame_stats.rs:18-133 — `MARKIFY_FRAME_STATS`: render-to-paint timing through a probe element, p50/p95/max every 2 s
Markify: crates/markify/src/frame_stats.rs:135-194 — `scroll_bench` (forced draws, thread CPU time via `libc::clock_gettime`)
Markify: docs/performance.md
Differences: n/a. Coupled to `MarkifyApp` only through `this.scroll`, `page_tracks()` and `route` (the log label).
Extraction: `appkit-gpui::frame_stats` with `scroll_bench(scroll: ScrollHandle, label: String, step, cx)` and an env-var name parameter.
Risk/effort: S.

### Env-flag parsing
Verdict: SHARED
Flint: crates/flint-core/src/lib.rs:64 and images.rs:129 — `var_os(..).filter(|p| !p.is_empty())`
Markify: crates/markify/src/session.rs:97-99 — `env_set` (non-empty and != "0"); repeated inline at recents.rs:232 and app.rs:1310
Differences: what counts as "set" is not consistent ("0" is "on" in some places).
Extraction: `appkit-core::env::{flag(name)->bool, value(name)->Option<String>, parse<T>(name)->Option<T>}`.
Risk/effort: S.

### Fixtures, demo data, test helpers
Verdict: APP-SPECIFIC (small shared bits)
Flint: crates/flint/dev/seed_demo.py:1-20 — Python script that writes a demo `mail.db` (schema v6) used with `FLINT_DB`
Flint: crates/flint-core/src/tests/mod.rs:1-40 — `TestDb` (TempDir, ManualClock, PlainSecrets), T0
Markify: crates/markify-core/src/fixture.rs:1-30 — generated library and covers (`MARKIFY_FIXTURE=1`), splitmix `Rng` at :13
Markify: crates/markify-library/src/fake.rs:1171 — another splitmix `Rng`; markify-lyrics/src/fixture.rs:69 a third
Markify: crates/markify/src/session.rs:15-33, 97-185 — staged failure, delay, empty and big modes
Markify: crates/markify-library/tests/common/mod.rs:1-30 — helpers around the fake source
Differences: Flint seeds a DB file from Python; Markify generates in Rust in-process and can stage failures. The domains do not overlap.
Extraction: only `appkit-core::testkit::{SplitMix64, temp_dir}` and the "staged source" idea (delay/fail/empty knobs) as a documented convention.
Risk/effort: S.

### macOS menu bar and app lifecycle
Verdict: FUTURE-REUSABLE (Flint has it; Markify lacks it)
Flint: crates/flint/src/menus.rs:1-33 — Quit/Hide/HideOthers/ShowAll actions, ⌘Q/⌘H/⌥⌘H, app menu with Services, File menu. Its comment: "Without it a bundled Flint has no ⌘Q."
Flint: crates/flint/src/main.rs:58-63 — quit when the last window closes
Markify: no `set_menus` and no `cmd-q` binding anywhere in crates/markify (keys.rs:228-247 has only app shortcuts)
Markify: crates/markify/src/main.rs:45-50 — the same quit-on-last-window code
Markify: crates/markify/src/app.rs:290-296 — `on_app_quit` cleanup (player, sync)
Differences: Markify's bundled app has no menu bar and no ⌘Q.
Extraction: `appkit-gpui::menus::install(cx, AppMenu { name, settings: Option<Box<dyn Action>>, extra: Vec<Menu> })` plus `quit_when_last_window_closes(cx)`. Each app adds its own menus.
Risk/effort: S. Also fixes a real gap.

### Now Playing / media keys
Verdict: APP-SPECIFIC (any future media app could reuse it as is)
Flint: none
Markify: crates/markify-macos/src/lib.rs:1-60 — GPUI-independent `NowPlaying` and `RemoteCommand`, main-thread rules, no-op on other platforms
Differences: n/a
Extraction: leave it as its own crate. Rename it out of the `markify-` namespace only if a second media app appears.
Risk/effort: n/a.

### Packaging: script/app, Info.plist, icon, build id
Verdict: SHARED
Flint: script/app:1-121 — build, bundle, sign (Apple Development or ad hoc), refuse while a terminal-started copy runs, polite quit, ditto install, open
Flint: packaging/macos/Info.plist — `@VERSION@`/`@BUILD@` template; packaging/macos/icon.svg (no generator script is checked in)
Flint: crates/flint/src/views/settings.rs:442 — shows `option_env!("FLINT_BUILD")`
Markify: script/app:1-184 — the same script grown: `--bundle-only`, `--auto-sign`, `--install`, a `target_dir` empty-guard (:87), the local-keychain fallback (:109-121), `codesign --verify --strict` (:133), a copy to `target/Markify.app` (:136-137)
Markify: packaging/macos/Info.plist — diff vs Flint is only names, the bundle id and the category (lines 8, 10, 14, 18, 26)
Markify: script/app_icon:1-15 plus crates/markify-core/examples/app_icon.rs — icon rendered from Rust, then sips/iconutil
Differences: Markify's is a strict superset. Flint main lacks the target_dir guard, so an empty `cargo metadata` would `rm -rf "/release/Flint.app"`. Stale copy text in Markify: script/app:8 documents "what `cargo app` does", but Markify has no `.cargo/config.toml` alias; :78 says the build id is "shown in Settings", but `MARKIFY_BUILD` is never read.
Extraction: one parameterised `tools/macos-app` script (or an `xtask app` subcommand) driven by a per-app `app.toml` or env: `APP_NAME`, `BIN`, `BUNDLE_ID`, `CATEGORY`, `SIGN_ENV`, `ICON`, `PRE_INSTALL_CHECK`. Use one Info.plist template with `@NAME@`/`@BUNDLE_ID@`/`@CATEGORY@`. Shared icon pipeline: PNG → iconset → icns. Per-app policy stays in hooks (Flint: "mailbox lock"; Markify: "second player").
Risk/effort: S/M.

### Local code signing
Verdict: SHARED (already intended: script/local-code-signing:2 "shared by Markify and Flint")
Flint: main has only Apple Development or ad hoc (script/app:69-79). `signing` branch (c195822 "Share local macOS signing with Markify", plus 33de4a1): `git show signing:script/app` lines 88-120 port Markify's identity order and keychain fallback, add `--bundle-only`/`--auto-sign` and the target_dir guard; README points to Markify's docs/macos-signing.md on GitHub.
Markify: script/local-code-signing:1-58 — creates `devah-local-code-signing.keychain-db` with a self-signed codesign identity
Markify: script/app:99-133; docs/macos-signing.md ("Sign local builds of Markify and Flint")
Differences: the signing branch is a partial port. It has no `codesign --verify --strict`, no `--install` flag, no `target/Flint.app` copy, and does not vendor `local-code-signing` (it depends on Markify's checkout and docs).
Extraction: move `local-code-signing`, the identity-selection block and macos-signing.md into the shared tooling directory used by the unified `script/app`. Merging the `signing` branch becomes unnecessary once the script is shared.
Risk/effort: S.

### xtask / cargo alias
Verdict: FUTURE-REUSABLE (Flint only)
Flint: xtask/src/main.rs:9-30 and .cargo/config.toml (`app = "run --quiet --package xtask -- app"`) — `cargo app` → `script/app --pull`
Markify: none (but script/app:8 claims it)
Differences: n/a
Extraction: one workspace `xtask` with `app <name> [opts]`, `shot`, `shot-remote`, `icon`.
Risk/effort: S.

### Linux headless render and bench tooling
Verdict: FUTURE-REUSABLE (Markify only)
Flint: none equivalent. crates/flint-html/examples/corpus.rs:1-30 is a Blitz HTML corpus harness (APP-SPECIFIC).
Markify: script/shot:1-20 — local fixture shot with a 60 s alarm
Markify: script/shot-remote:1-66 — checks the ref is on origin, ssh to `$MARKIFY_RENDER_HOST`, scp back
Markify: script/linux-render/render.sh:1-60 — Xvfb plus lavapipe, worktree per ref, flock queue, x-grab fallback because GPUI X11 has no `render_to_image`, exit codes
Markify: script/frame-bench-remote:1-18 plus linux-render/bench.sh; docs/rendering.md
Differences: hard-coded `MARKIFY_*` variables, `-p markify`, `REPO=$HOME/Dev/markify`, worktree path.
Extraction: parameterise by app (`APP`, `ENV_PREFIX`, `PKG`, `REPO`) in the shared tooling directory. It depends on the shared dev-hook env convention (`<PREFIX>_OPEN/_SHOT/_SIZE/_FIXTURE`).
Risk/effort: M.

### Cargo profiles and workspace dependencies
Verdict: SHARED
Flint: Cargo.toml:13-17 (workspace deps: serde, serde_json, anyhow, log), :34-42 `[profile.fast]`
Markify: Cargo.toml:11-17 (also gpui-kit 0.9.0 and image 0.25 png+jpeg), :22-30 `[profile.fast]` (byte-identical to Flint's), :34-41 dev-profile dependency optimisation
Differences: Flint pins gpui-kit per crate (crates/flint/Cargo.toml:9). image features differ (Flint png only). Flint patches Blitz from git (Cargo.toml:21-29). Two TLS stacks will meet in one workspace: flint-core uses reqwest/rustls/ring (crates/flint-core/Cargo.toml:18, 32-34); Markify uses librespot native-tls (crates/markify-core/Cargo.toml:14-21); both use ureq 3. Shared versions: rusqlite 0.41 bundled, tokio 1, sha1 0.10, security-framework 3, gpui-pre =0.3.11, env_logger 0.11.
Extraction: a root `[workspace.dependencies]` with all common versions; keep `[profile.fast]` once; adopt Markify's dev-profile opt-level for dependencies. The `[patch.crates-io]` Blitz entries become workspace-wide (harmless for Markify).
Risk/effort: S.

### Asset source layering
Verdict: SHARED (copied)
Flint: crates/flint/src/assets.rs:8-31 — own icons first, then `gpui_kit::assets::Assets`
Markify: crates/hearth/src/assets.rs:8-73 — the same code plus an "every glyph is an SVG" test
Differences: only the icon lists.
Extraction: `appkit-gpui::assets::Layered { own: &'static [(&str, &[u8])] }` implementing `AssetSource`.
Risk/effort: S.

### Colour math tangled into the art/theme module
Verdict: FUTURE-REUSABLE (Markify only, non-UI logic inside a UI module)
Flint: none
Markify: crates/hearth/src/art.rs:71-116 (`dominant_color`), :168-245 (`mix`, `luminance`, `contrast`, `rgb_to_hsl`, `hsl_to_rgb`). `art_tint` at :52-69 hard-codes theme `BG`/`BODY`/`META`.
Markify: duplicate `luminance` at crates/markify/src/views/now_playing_backdrop.rs:53 and lyrics_backdrop.rs:369
Differences: n/a
Extraction: pure `appkit-core::color` (u32 RGB math plus WCAG). `art_tint` takes its ground and text colours as parameters, so themes can override it.
Risk/effort: S.

### Optimistic updates and prefetch policy
Verdict: APP-SPECIFIC
Flint: crates/flint-core/src/lib.rs:273-282 and outbox.rs — intents written to SQLite first, then drained with backoff
Flint: crates/flint/src/app.rs:248-262, 535-600 — `hidden`/`sweeps` overlay reconciled by `list_seq`
Flint: crates/flint/src/prefetch.rs:19-122 — open-chance scoring for image prefetch
Flint: TODO.md:72-85 — the planned `cache_policy.rs` does not exist yet
Markify: the library is read-only (no optimistic writes); queue undo lives in the player
Differences: entirely domain logic.
Extraction: none. Only the generic pieces (Trigger, Latest/Coalesced, retry Policy) go into the crates above.
Risk/effort: n/a.

### Download helpers (unique names, quarantine)
Verdict: FUTURE-REUSABLE (Flint only)
Flint: crates/flint-core/src/attachments.rs:169-180 (`unique_path`), :192-221 (`is_executable`), :225-246 (`quarantine` via xattr), :264-270 (`save_copy`), :40-42 (`downloads_dir`)
Markify: none (no export by rule)
Differences: n/a
Extraction: `appkit-core::files::{unique_path, quarantine(path, agent_name), downloads_dir}`. The agent name is hard-coded "Flint" in `quarantine_value`.
Risk/effort: S.

1. RANKED LIST

Smallest and safest first:
1. Workspace `[workspace.dependencies]` plus the one `[profile.fast]` (S)
2. `appkit-core::{env, dirs, fs::write_atomic, time}` (S, pure std)
3. `appkit-core::log` (rotation plus dup2) and `single` (instance lock) (S)
4. `appkit-gpui::menus` plus quit-on-last-window (S; fixes Markify's missing ⌘Q)
5. `appkit-gpui::tasks` (Debounce, Latest, bg, pump_coalesced) and `assets::Layered` (S)
6. `appkit-net::retry::Policy` (from spclient `next_step`) and `http::parse_retry_after` (S)
7. Unified `script/app` plus Info.plist template, local signing, xtask (S/M)
8. `frame_stats` and the `kv_cache` prune (S)
9. `appkit-gpui::devhooks` (M)
10. `appkit-sqlite` open/pragmas/migrate/pool (M)
11. `appkit-net::url_cache` (L)

Highest value: url_cache (two near-copies with diverging fixes and bugs), devhooks plus the Linux render tooling (every future app's agent loop), the app shell (dirs/log/lock/menus), and `appkit-sqlite`.

2. LOOKS ALIKE, SHOULD NOT BE SHARED
- Token sources (oauth.rs:241-318 vs token.rs:27-115): async OAuth refresh with rotation vs librespot provider switching. The common part is trivial.
- Secret sealing: OSCrypt v10 exists only for Electron compatibility. Share only keychain get/set/delete.
- `Problem` and `error_text`: wording and classification are product voice. Share at most the enum shape.
- Migration markers: `user_version` plus Rust steps vs a `schema_migrations` table. Share the runner and support both markers; do not force one store format onto the other.
- Image-cache eviction: Flint's prefetch-aware S3-FIFO two-folder scheme only makes sense with speculative prefetch. Make it a policy option, not the default.
- Prefetch scoring, the outbox, optimistic overlays, the Spotify session supervisor, NowPlaying, and Flint's Blitz corpus harness are domain logic.
- Sync engines: tokio interval in the core vs a UI-scheduled thread. Share the job/cancel/progress plumbing, not the schedulers.

3. SURPRISES
- Markify has no menu bar and no ⌘Q/⌘H (no `set_menus`/`cmd-q` in crates/markify), the gap Flint's menus.rs:2 warns about.
- Markify's bundled app loses panic output: env_logger `Target::Pipe` (main.rs:87-91) redirects only log records, while Flint dup2's stderr (applog.rs:34-38).
- `markify/src/art.rs` `ArtStore.entries` is never evicted. It holds a second, uncapped BGRA copy on top of artwork.rs's 192 MB cache.
- Markify `Artwork::prefetch` (artwork.rs:196-212) is dead code, and it suppresses a failed URL permanently; Flint's twin retries after 60 s.
- `MarkifyApp._tasks` (app.rs:276) grows without bound; `push_task` (:1200) detaches instead of storing.
- The Markify mirror sync is polled every 100 ms from a std mpsc (app.rs:1321-1335), and `stop_sync` busy-waits on the main thread (:1392-1405).
- Non-atomic write in pathfinder.rs:193. The lyrics cache's fixed temp name (source.rs:704) lets concurrent writers collide. Image/artwork `tmp/` files and Flint attachment `.partial-*` files are never cleaned up, and Flint's attachment cache has no cap (TODO.md:49).
- Flint's Gmail 429 retry ignores Retry-After (gmail.rs:217-221). All three of Markify's Retry-After parsers handle seconds only.
- Flint's FLINT_SHOT uses `window.refresh()` (dev.rs:117); Markify found and fixed the sleeping-display blank frame with `window.draw(cx).clear(cx)` (dev.rs:429). That fix never went back to Flint.
- Flint gates FLINT_OPEN to debug builds (app.rs:358); MARKIFY_OPEN also works in release (app.rs:409).
- Flint main's script/app lacks the `target_dir` guard and `codesign --verify`. The `signing` branch adds the guard but not the verify.
- Markify script/app:8 documents a nonexistent `cargo app`, and :78 sets `MARKIFY_BUILD`, which nothing reads.
- `crates/flint/dev/__pycache__/seed_demo.cpython-314.pyc` is committed to git.
- hearth/src/zoom.rs is byte-identical to Flint's zoom.rs (no drift), but Markify never persists zoom; Flint does (app.rs:1359-1367).
- Duplicated helpers: 3 splitmix RNGs (core fixture.rs:13, library fake.rs:1171, lyrics fixture.rs:69), 3 `luminance` functions in Markify, 5 or more `now_ms`/`now()` helpers, 6 copies of the HOME/XDG lookup, 4 ureq agents in Markify, and 2 `Http` traits inside Markify.
- Search state was copied from Flint into Markify (same `_debounce`/`seq`/`loading` fields); only the debounce changed (120 ms vs 150 ms).
