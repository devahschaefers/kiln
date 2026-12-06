Requested model gemini-4-neon; the provider reported running gemini-4-neon-high.

# Non-UI Behaviour & Tooling Audit: Flint vs Markify

All paths are relative to `/Users/devahschaefers/Dev/Flint` (Flint) and `/Users/devahschaefers/Dev/Markify` (Markify), audited against `gpui-kit 0.9.0` (`gpui-pre 0.3.11`, `gpui-base 0.9.0`). Note that `gpui-kit` / `gpui-base` provide UI components, `smol::channel` (`gpui_base::async_util`), the `HttpClient` trait, and `window.render_to_image()` (behind `gpui-pre/test-support`), but provide none of the app-shell, storage, caching, logging, packaging, or dev-harness primitives below.

Proposed shared workspace crates referenced in `Extraction` sections:
- **`app-core`** (no GPUI): `paths`, `fs`, `single`, `applog`, `clock`, `keychain`, `cache`, `retry`, `sqlite` (feature-gated `rusqlite`)
- **`app-gpui`** (depends on `gpui-kit` + `app-core`): `menus`, `tasks`, `dev`, `frame_stats`, `http_client`, `assets`, `zoom`
- **Workspace tooling**: root `xtask` + parameterized `script/` (`app`, `local-code-signing`, `shot`, `shot-remote`, `frame-bench-remote`, `linux-render/`)

---

### App directories & installed-bundle detection
Verdict: SHARED
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/lib.rs:63-74` — `Store::default_path()` resolves `~/Library/Application Support/flint/mail.db` (or `$XDG_CONFIG_HOME/flint/mail.db`, or `$FLINT_DB`).
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/attachments.rs:22-42` — `default_cache_dir()` (`Library/Caches/flint/attachments` / `$XDG_CACHE_HOME`), `home_dir()`, `downloads_dir()`.
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/images.rs:128-139` — duplicates `Library/Caches/flint/images` / `$XDG_CACHE_HOME` + `$FLINT_DB` override.
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/applog.rs:14,18-28` — detects `.app/Contents/MacOS/` substring and resolves `~/Library/Logs/Flint/flint.log`.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/session.rs:50-70` — `home()`, `support_dir()`, `cache_dir()` (`Library/Application Support/markify`, `Library/Caches/markify`, XDG fallbacks).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-lyrics/src/source.rs:636-644` — duplicates `cache_dir()` as `default_cache_dir() -> Option<PathBuf>`.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/main.rs:84,95-101` — resolves `~/Library/Logs/Markify/markify.log`.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/live_player.rs:71-77` — `is_installed_app(exe)` checks `Contents/MacOS` inside `*.app` AND excludes any path containing a `target` component.
Differences: Converged independently, then copied in pieces (7 separate copies across the two repos). Flint checks `.contains(".app/Contents/MacOS/")`, which misclassifies `--bundle-only` apps under `target/release/Flint.app` as installed; Markify's `is_installed_app` explicitly excludes `target/`. `markify-lyrics` returns `Option<PathBuf>` if `HOME` is unset, while every other copy falls back to `"."`. Flint supports `$FLINT_DB` sibling overrides (`.images`, `.attachments`, `.log`).
Extraction: `app-core::paths`:
```rust
pub struct AppPaths { pub slug: &'static str, pub display_name: &'static str }
impl AppPaths {
    pub fn support_dir(&self) -> PathBuf;
    pub fn cache_dir(&self) -> PathBuf;
    pub fn log_dir(&self) -> PathBuf; // ~/Library/Logs/<display_name> on macOS, XDG_STATE_HOME elsewhere
    pub fn downloads_dir() -> PathBuf;
}
pub fn is_installed_app(exe: &Path) -> bool;
```
Each app keeps its env-var overrides (`FLINT_DB`, `MARKIFY_RECENTS_FILE`) and subdirectory names (`art`, `images`, `soloist`). Nothing blocks extraction.
Risk/effort: S — pure `std::path`/`std::env`, zero external deps, immediately removes 7 duplicates.

---

### Bundled-app logging & single-backup log rotation
Verdict: SHARED
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/applog.rs:10-39` — when stderr is not a terminal and running from `.app/Contents/MacOS/`, rotates `flint.log` → `flint.previous.log`, opens `flint.log` (append), and redirects fd 1 & 2 with `libc::dup2`.
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/main.rs:25-27` — calls `applog::to_file_when_bundled()` before `env_logger::Builder::from_env(...default_filter_or("info")).init()`.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/main.rs:31,82-101` — `init_logging()` / `log_file()` checks `is_installed_app(&exe) && !stderr().is_terminal()`, rotates `markify.log` → `markify.previous.log`, and routes `env_logger` via `Target::Pipe(Box::new(file))`.
Differences: Same design (same `*.previous.log` convention), diverged in implementation. Flint's `dup2(fd, 1/2)` captures panics, `eprintln!`, and native stderr; Markify's `Target::Pipe` only captures `log::*` macros (panics in bundled Markify are lost!). Conversely, Markify's `is_installed_app` avoids redirecting `target/Markify.app`, and Markify sets different default filters for installed vs dev (`info,librespot=warn,markify_core::soloist=debug` vs `info,librespot=warn`). Flint uses `OpenOptions::append(true)` after rename; Markify uses `File::create`.
Extraction: `app-core::applog`:
```rust
pub struct LogConfig<'a> {
    pub log_path: PathBuf,
    pub dev_filter: &'a str,
    pub installed_filter: &'a str,
}
pub fn init(cfg: LogConfig<'_>); // uses is_installed_app + !stderr().is_terminal() + unix dup2(1, 2) + env_logger
```
Each app supplies its `log_path` (Flint adds `$FLINT_DB.log` override) and default filter strings. No blockers (`libc` + `env_logger` are already in both).
Risk/effort: S — ~50 lines; directly fixes panic-log loss in bundled Markify and `target/` misclassification in Flint.

---

### Atomic file writes (temp file + rename)
Verdict: SHARED
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/attachments.rs:250-261` — `write_file()` creates parent dirs, writes `.partial-<uuid>`, calls `quarantine(&tmp)` before renaming into place, deletes tmp on rename error.
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/images.rs:303-305` — writes `dir/tmp/<sha1>` then renames to `kept/` or `new/` (no cleanup on error).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/recents.rs:206-217` — `write()` creates parent dirs, uses `static SEQ: AtomicU64` + `std::process::id()` for `<name>.<pid>.<seq>.tmp`, cleans up tmp on rename error.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/api/covers.rs:104-113` — verbatim copy of `recents.rs`'s `SEQ`/`pid` atomic write.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/artwork.rs:248-252` — writes `dir/tmp/<sha1>` then renames to `dir/<sha1>` (no cleanup on error).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-lyrics/src/source.rs:703-707` — writes `<id>.json.tmp` (not PID/seq-unique!) then renames.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/api/pathfinder.rs:192-193` — raw `std::fs::write` (not atomic at all).
Differences: Seven call sites implementing 4 subtly different variants, with real gaps (non-unique `.json.tmp` in `markify-lyrics`, non-atomic write in `pathfinder.rs`, uncleaned tmp files in `images.rs`/`artwork.rs`). Only `attachments.rs` needs a pre-rename hook (`quarantine`).
Extraction: `app-core::fs`:
```rust
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()>;
pub fn write_atomic_with(path: &Path, bytes: &[u8], before_rename: impl FnOnce(&Path)) -> std::io::Result<()>;
pub fn quarantine(path: &Path, agent_name: &str); // macOS com.apple.quarantine xattr, no-op elsewhere
```
Each app keeps its own serialization. No blockers.
Risk/effort: S — ~30 lines, eliminates race/truncation bugs across both repos.

---

### Single-instance OS file lock
Verdict: FUTURE-REUSABLE
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/single.rs:1-15` — `InstanceLock(File)` using `std::fs::File::try_lock()` on `<db_path>.db.gpui.lock`; called in `crates/flint/src/main.rs:30-36`.
Markify: none in Rust (`script/app:144-149` relies on a `pgrep` check; `crates/markify-core/src/soloist/process.rs:28` only tracks a child-process PID file).
Differences: Only Flint has it, yet Markify's `script/app:144` explicitly notes a second instance would conflict over playback/account state, and Soloist's data directory is single-writer. Flint hardcodes `"Flint is already running."` and `.db.gpui.lock`.
Extraction: `app-core::single`:
```rust
pub struct InstanceLock(File);
pub fn acquire(lock_path: &Path, app_name: &str) -> Result<InstanceLock, String>;
```
Each app chooses its lock path (and Markify skips locking in fixture/screenshot runs so parallel `script/shot` invocations still work). No blockers.
Risk/effort: S — 15 lines of pure `std`.

---

### URL-keyed disk cache + deduped parallel HTTP fetcher pool (Images / Artwork)
Verdict: SHARED (core disk cache & fetch queue) / APP-SPECIFIC (eviction tiering, image decoding & fade UI)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/images.rs:1-366` — SHA-1 URL-keyed disk cache (`1 GB` cap, `90%` low-water), 8 `ureq` fetcher threads (`15 s` timeout, `16 MB` cap), request dedupe via `pending` map, `60 s` failure cooldown, 2 priorities (`Now` vs `Background`), S3-FIFO `new/` vs `kept/` folders with 7-day unused grace, `500 MB/day` background byte budget, `is_web()` guard; global `OnceLock` singleton.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/artwork.rs:1-460` — explicitly modeled on Flint's `images.rs` (comment line 4): SHA-1 URL-keyed disk cache (`512 MB` cap, `90%` low-water), 4 `ureq` fetcher threads (`20 s` timeout, `8 MB` cap), request dedupe via `pending` map, `60 s` failure cooldown; adds instantiable `Arc<Inner>`/`Weak<Inner>` worker lifecycle, injectable `fetch` fn, `192 MB` in-memory LRU decoded `RgbaImage` cache, and centered-square crop/resize.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/art.rs:1-277` — GPUI `ArtStore` (size buckets `[64, 128, 256, 512, 640]`, `160 ms` fade-in, RGBA→BGRA `RenderImage`, 2×2 `compose_mosaic`, fixture cover generation).
Markify: `/Users/devahschaefers/Dev/Markify/crates/hearth/src/art.rs:1-343` — dominant color bucketing + WCAG AAA/AA contrast-preserving tint math (`art_tint`, `dominant_color`, `mix`, `contrast`, `rgb_to_hsl`) + `Cover` enum.
Differences: Copied in design (`artwork.rs` from `images.rs`) and diverged heavily:
- Lifecycle: `artwork.rs` is a clean instantiable handle whose worker threads exit via `Weak<Inner>` on drop (fully unit-testable); `images.rs` is a process-global `OnceLock` singleton with immortal threads.
- Tiering/budgets: `images.rs` has `Now` vs `Background` queues, `new/` vs `kept/` S3-FIFO grace period, and `500 MB/day` background cap; `artwork.rs` has flat LRU disk eviction + in-memory decoded LRU.
- Notification: `images.rs` returns `futures::channel::mpsc::UnboundedReceiver<()>` for batch notifications; `artwork.rs` invokes `FnOnce(Option<Arc<RgbaImage>>)` per waiter (plus sync `load()`).
- Drift/bugs: `artwork.rs:201` ignores `RETRY_AFTER` in `prefetch()` (failed URLs stay skipped forever in prefetch) and `artwork.rs:239-245` fails to remove deleted files from `index`/`bytes` (both fixed in `images.rs:181-194`). `images.rs` validates `http(s)://` (`is_web`); `artwork.rs` does not.
Extraction: `app-core::cache::blob`:
```rust
pub struct BlobCacheConfig {
    pub dir: PathBuf,
    pub disk_cap: u64,
    pub low_water_fraction: f32,
    pub parallel: usize,
    pub background_parallel: usize,
    pub background_daily_cap: Option<u64>,
    pub unused_grace: Option<Duration>, // enables new/ vs kept/ S3-FIFO tiering when Some
    pub retry_after: Duration,
    pub max_bytes: u64,
    pub timeout: Duration,
}
pub struct BlobCache { /* Arc<Inner> + Weak<Inner> workers */ }
impl BlobCache {
    pub fn open(cfg: BlobCacheConfig, fetch: Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>) -> Self;
    pub fn read_cached(&self, url: &str) -> Option<Vec<u8>>;
    pub fn fetch(&self, url: &str, priority: Priority, done: impl FnOnce(Option<Arc<[u8]>>) + Send + 'static);
    pub fn prefetch(&self, urls: impl IntoIterator<Item = String>);
}
```
Flint keeps `prefetch.rs` (mail open-chance scoring) and the `flint_html::Fetcher` adapter; Markify keeps decoded `RgbaImage` LRU + `decode()` square resize, `Art::Mosaic`, `ArtStore` fade-in, and `hearth::art` tinting (though `hearth::art`'s pure color math / `dominant_color` is reusable in a UI crate). Blockers: decoupling `images.rs` from its global `OnceLock` and adapting `artwork.rs`'s multi-size decode coalescing on top of `BlobCache`.
Risk/effort: M — moderate concurrency + disk-layout compatibility (`new/`/`kept/` vs flat dir migration or config toggle).

---

### TTL JSON disk caches & periodic directory pruning
Verdict: SHARED (primitives) / SIMILAR-BUT-DIFFERENT (single-file map vs per-key directory)
Flint: none yet (though `/Users/devahschaefers/Dev/Flint/TODO.md:49` notes the attachment download cache needs cap + LRU trimming).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/api/covers.rs:59-116` — `CoverCache`: single JSON file (`playlist-covers.json`), lazy-loaded `Mutex<Option<HashMap<String, Entry>>>`, 24 h TTL, prunes expired entries on write, atomic rename.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-lyrics/src/source.rs:505-743` — `Cached<S>` + `prune()`: one versioned JSON file per key, separate `HIT_TTL` (30 d) and `MISS_TTL` (24 h), `CACHE_ENTRY_BYTES` (512 KB) guard, `Limits { files: 5000, bytes: 64 MB }`, cleans `.json.tmp` older than 1 h, background prune thread on first use + every 64 writes.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/api/pathfinder.rs:146-198` — `pathfinder.json` key-value cache with 10 min refresh cooldown (non-atomic write).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/recents.rs:141-217,282-345` — `RecentStore`: versioned lenient JSON file with monotonic `saves`/`WRITTEN` sequence ordering for background writes.
Differences: Converged independently inside Markify across 3 crates. `covers.rs` fits in one JSON file (small map); `lyrics/source.rs` uses one file per key with filesystem mtime pruning so no file is opened during eviction; `recents.rs` adds per-item lenient deserialization + out-of-order write prevention.
Extraction: `app-core::cache::ttl` and `app-core::cache::dir_prune`:
```rust
pub struct JsonMapCache<V> { /* path: Option<PathBuf>, ttl: Duration, map: Mutex<Option<...>> */ }
pub struct OrderedFileWriter { /* per-instance AtomicU64 / Mutex<u64>, replaces global WRITTEN static */ }
pub struct DirLimits { pub max_files: usize, pub max_bytes: u64 }
pub fn prune_dir(dir: &Path, now: SystemTime, limits: DirLimits, ttl_for: impl Fn(&Metadata) -> Option<Duration>) -> Pruned;
```
Each app keeps its domain value types and cache versions. No blockers; `prune_dir` also directly enables Flint's planned attachment-cache trimming (`TODO.md:49`).
Risk/effort: S — self-contained filesystem helpers, easy to unit test with `tempfile`.

---

### SQLite setup, WAL concurrency & schema migrations
Verdict: SHARED (connection pragmas, WAL retry, migration runner, KV helpers, startup vacuum) / SIMILAR-BUT-DIFFERENT (connection pooling model)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/db/mod.rs:206-253,413-625` — bundled `rusqlite 0.41`, `busy_timeout(5s)`, `WAL`, `journal_size_limit = 64 MB`, `foreign_keys = ON`, `assert_sqlite_version([3, 43, 0])`, `PRAGMA user_version` + refuse-newer check (`SCHEMA_VERSION = 6`), `PRAGMA foreign_key_check` around table-rebuilding migrations, `maybe_vacuum` (when >=25% free and >=8 MB, or after row-rewriting migration), `Db` holding `writer: Mutex<Connection>` + `readers: Mutex<Vec<Connection>>` (`MAX_IDLE_READERS = 4`, `PRAGMA query_only = 1`), and `config` KV table (`get_config`/`set_config`/`get_settings`/`set_setting`).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-library/src/db.rs:209-377` — bundled `rusqlite 0.41`, `busy_timeout(5s)`, `enable_wal()` retrying `SQLITE_BUSY` with exponential backoff (1 ms → 50 ms for 5 s), `synchronous = NORMAL`, `wal_autocheckpoint = 8000`, `journal_size_limit = 64 MB`, `foreign_keys = ON`, `temp_store = MEMORY`, `cache_size = -32000`, `set_prepared_statement_cache_capacity(128)`, `schema_migrations` table + `BEGIN IMMEDIATE` multi-opener-safe migration + `SchemaTooNew`, `meta` and JSON `sync_state` KV helpers; each thread opens its own `Library` connection.
Differences: Converged independently on the same `rusqlite 0.41` + WAL + `64 MB` `journal_size_limit` + `5 s` busy timeout + refuse-newer-schema design, with complementary strengths:
- Markify handles concurrent DB open races (`enable_wal` busy retry + `BEGIN IMMEDIATE` migration check) and tunes read/write pragmas (`synchronous = NORMAL`, `temp_store = MEMORY`, `cache_size`, prepared-stmt cache) that Flint lacks.
- Flint has a reusable read-connection pool (`query_only = 1`), `foreign_key_check` migration verification, and `maybe_vacuum` that Markify lacks.
- Version tracking differs: Flint uses `PRAGMA user_version` (supporting Rust migration functions that transform rows/codecs); Markify uses a `schema_migrations` table with pure SQL batches.
Extraction: `app-core::sqlite` (behind `sqlite` Cargo feature):
```rust
pub struct DbConfig { pub busy_timeout: Duration, pub cache_kb: i64, pub journal_size_limit: i64, pub wal_autocheckpoint: i64 }
pub fn open_configured(path: &Path, cfg: &DbConfig, read_only: bool) -> rusqlite::Result<Connection>;
pub fn enable_wal(conn: &Connection, timeout: Duration) -> rusqlite::Result<String>;
pub fn maybe_vacuum(conn: &Connection, force: bool, min_free_bytes: i64, min_free_fraction: f64) -> rusqlite::Result<bool>;
pub fn foreign_key_violations(conn: &Connection) -> rusqlite::Result<i64>;
pub struct ReadWritePool { /* writer: Mutex<Connection>, readers: Mutex<Vec<Connection>>, max_readers: usize */ }
```
Keep each app's schema and migrations (especially Flint's complex v2–v6 legacy migrations and `schema_migrations` vs `user_version` choice — existing user DBs must not break). No blockers for the connection/pragma/WAL/vacuum/pool layer.
Risk/effort: S/M — low risk if existing `user_version` / `schema_migrations` conventions are preserved per app.

---

### Settings & local UI state persistence
Verdict: SIMILAR-BUT-DIFFERENT
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/db/mod.rs:41-44,592-624` — `config` KV table (`setting:signature`, `setting:hide_done`, `setting:show_word_count`, `setting:zoom`); `/Users/devahschaefers/Dev/Flint/crates/flint/src/app.rs:431-438,1222-1237,1359-1368` loads settings on startup and persists zoom with 400 ms debounce.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/recents.rs:128-236,329-345` — standalone atomic JSON file (`recent-searches.json`), disabled in fixture/shot/open/no-sync runs; `/Users/devahschaefers/Dev/Markify/crates/markify-library/src/db.rs:22-23,333-377` — `meta` / `sync_state` KV tables for sync metadata only. Markify does not persist zoom (`crates/markify/src/keys.rs:614-625`) or have a settings store yet.
Differences: Flint stores user prefs in its single `mail.db` SQLite store; Markify keeps its local SQLite DB strictly as a disposable Spotify mirror ("never the mirror's synced tables", `recents.rs:4`) and stores user-local state in JSON under `support_dir()`.
Extraction: Do NOT force a single SQLite vs JSON settings backend; instead provide a small `JsonStore<T>` helper in `app-core::fs` (atomic + ordered writes + lenient load + dev-run `None` path gating) for apps without a user-owned SQLite DB (Markify, future apps) while Flint can keep SQLite `config` (or share a tiny `SettingStore` trait for shared features like zoom persistence).
Risk/effort: S — small optional helper, no need to migrate Flint's `config` table.

---

### Optimistic updates, prefetching & caching policies
Verdict: SIMILAR-BUT-DIFFERENT
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/app.rs:252-262,598-599,806-905,1398-1459` — optimistic row hiding (`hidden: HashMap<ThreadRef, (ThreadAction, Option<u64>)>` + `sweeps: Vec<Sweep>`) reconciled against reload sequence watermarks (`list_seq`), backed by SQLite-first durable writeback `Outbox` (`flint-core/src/outbox.rs:91-250`).
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/list.rs:75-87`, `app.rs:535-680` — scroll-near-bottom keyset paging (`THREAD_PAGE = 50`, `HIDDEN_PAGES_MAX = 40`), plus planned `cache_policy.rs` (`TODO.md:72-85`).
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/mailview.rs:38-49,306-368` — 65 ms hover-to-warm thread layout LRU (`WARM_THREADS = 4`); `/Users/devahschaefers/Dev/Flint/crates/flint/src/prefetch.rs:1-166` — Priority-Inbox-style sender open-rate heuristic for background image prefetch; `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/sync.rs:69,134,406-444` — in-flight `Shared<BoxFuture>` thread fetch dedupe.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/mirror/app_side.rs:115-366`, `app.rs:567-663,803-818` — read-only SQLite mirror-first + live-fallback + stale-copy-on-error; optimistic local play recording (`app.rs:436-465`, `app_side.rs:200-211`).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/api/metadata.rs:24,315-400` — in-memory metadata cache (clears at `100_000` entries); `/Users/devahschaefers/Dev/Markify/crates/markify/src/session.rs:499-521` — `Shared<T>` retryable lazy-init cache; `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/lyrics.rs:101-121,651-677,863-884` — 0.6 s settle debounce + 5 s next-track lyrics prefetch; `/Users/devahschaefers/Dev/Markify/docs/performance.md:71-89` — viewport row windowing (`RowWindow`) instead of keyset paging.
Differences: The domain semantics are fundamentally different: Flint is read-write with an outbox, optimistic removals, keyset paging, and email open-rate heuristics; Markify is strictly read-only with a local mirror + stale fallback and in-memory lists with virtualized windowing.
Extraction: Keep domain policies app-specific. Extract only the tiny generic building blocks into `app-core::sync_util` / `app-gpui::tasks`:
- `LazyShared<T>` (Markify's `session.rs:499-521` — retryable `OnceLock` that doesn't cache errors)
- `SingleFlight<K, V>` (deduplicating concurrent fetches by key)
- `HoverWarm` / `Debouncer` (see next section)
Risk/effort: S for the tiny primitives; L (and counterproductive) if over-abstracting domain cache policies.

---

### Background task orchestration, debouncing, coalescing & periodic loops
Verdict: SHARED (GPUI task/channel/debounce helpers) / SIMILAR-BUT-DIFFERENT (backend runtime: Tokio vs std::thread)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/app.rs:304-315,385-418,476-505,541-618,1253-1266,1359-1368` — `bg()` / `run()` blocking-work-to-UI bridge, coalesced `UnboundedReceiver<()>` change pump, `reloading`/`reload_again` coalescing gate, `seq` stale-response drops, `zoom_save` 400 ms debounce, toast auto-dismiss timer.
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/search.rs:19,33-34,56-59,94-110` — 120 ms search debounce + `seq` guard; `/Users/devahschaefers/Dev/Flint/crates/flint/src/views/mailview.rs:40,313-328` — 65 ms hover debounce; `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/notify.rs:1-78` — 800 ms trailing-edge `Notifier` (immediate bypass cancels pending timer); `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/lib.rs:211-216` — 4-worker Tokio runtime; `sync.rs:38,714-748` — 60 s delta interval; `prefetch.rs:31-78` — 5 min Condvar-throttled thread.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/app.rs:124-146,284-319,416-451,568-712,773-860,953-986,1049-1069,1301-1405` — manual `background_executor().spawn` + `cx.spawn` pairs with `seq` guards, coalesced `UnboundedReceiver<()>` player change pump (identical 8-line loop to Flint's `app.rs:305-315`!), 150 ms search debounce, 15 min sync loop polling `std::sync::mpsc` every 100 ms, `on_app_quit` 2 s graceful shutdown, 16 ms fade pump, 500 ms clock tick, 1 s retry countdown.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/views/lyrics.rs:101-111,863-924` — 0.6 s settle debounce + `seq` guard + 4 s / 12 s retry timers; `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/session.rs:121-126,268-295` — 2-worker Tokio runtime + `std::thread` supervisor with 1 s–60 s backoff.
Differences: The GPUI-side patterns are nearly identical across both apps (`background_executor().spawn` → `this.update` → `seq` check → `cx.notify()`; `UnboundedReceiver<()>` drain-coalesce pump; `Option<Task<()>>` timer debounce). Flint encapsulated the bridge nicely as `FlintApp::bg` / `run`, while Markify repeats the boilerplate ~12 times (and accidentally leaks completed `Task<()>` handles in `self._tasks` at 4 sites). On the backend, Flint uses async Tokio (`sync.rs`, `outbox.rs`, `notify.rs`, `compactor.rs`), whereas Markify's `markify-library` and `player` are synchronous `std::thread` + `mpsc` (with Tokio encapsulated inside `markify-core::Session` for librespot).
Extraction: `app-gpui::tasks`:
```rust
pub fn spawn_bg<T, R>(cx: &mut Context<T>, work: impl FnOnce() -> R + Send + 'static, done: impl FnOnce(&mut T, R, &mut Context<T>) + 'static);
pub fn on_signal<T>(rx: UnboundedReceiver<()>, cx: &mut Context<T>, on_fire: impl Fn(&mut T, &mut Context<T>) + 'static) -> Task<()>;
pub struct Debouncer { task: Option<Task<()>> }
impl Debouncer { pub fn schedule<T>(&mut self, delay: Duration, cx: &mut Context<T>, f: impl FnOnce(&mut T, &mut Context<T>) + 'static); }
pub struct Latest { seq: u64 } // next() -> u64, is_current(u64) -> bool
pub struct CoalescedReload { running: bool, again: bool }
```
And `app-core::notify::TrailingNotifier` (works with or without Tokio). Each app keeps its own backend worker runtime model. No blockers.
Risk/effort: S — pure generic helpers, zero coupling to app types, immediately cleans up `app.rs` in both apps and prevents Markify's `_tasks` leak.

---

### HTTP clients, retry/backoff, 429/`Retry-After`, and error classification
Verdict: SIMILAR-BUT-DIFFERENT (shared retry policy & `ureq` helper; separate async vs sync transports)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/google/gmail.rs:141,190-227` — async `reqwest` 0.12 client; retries `[429, 500, 502, 503]` 3 times (`1 s * 2^attempt`); ignores `Retry-After`; refreshes token once on 401; `GmailError { status, message }`.
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/outbox.rs:29-30,39-49` — exponential backoff (`5 s` base, `5 min` cap) on transient status `0 | 429 | 500..`.
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/http.rs:1-52` — `ImageFetcher` implementing `gpui_kit::http_client::HttpClient` over `ureq` 3 (`20 s` timeout, `16 MB` cap, http(s)-only, spawns one thread per request).
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/attachments.rs:273-289` — `error_text` maps HTTP status to user-facing copy.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/api/http.rs:1-79` — `Ureq` implementing `Http` trait (`ureq` 3, `30 s` timeout, `32 MB` cap, `http_status_as_error(false)`, parses `Retry-After`, `redact(url)` strips query strings).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/api/spclient.rs:45-70,118-154` — pure `next_step(status, retry_after, attempt) -> Step` state machine (`ATTEMPTS = 4`, `500 ms` exponential backoff, `Retry-After` capped at `MAX_WAIT = 30 s`, `NotFound` / `RateLimited`, single 401 retry).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/api/pathfinder.rs:201-263` — second retry loop (401 invalidate, 429 `Retry-After` ≤ 30 s, 5xx `500 ms * tries`).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-lyrics/src/source.rs:121-186,314-332` — second `Ureq` + `Http` trait (`5 s` connect / `12 s` global, `1 MB + 1` cap, `Retry-After` cooldown mutex clamped `1..=3600 s`).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/session.rs:381-491` — `Problem::classify` maps errors to `Offline | SignedOut | RateLimited(Option<u64>) | Other` with auto-retry timers (`15 s` / `30 s`).
Differences: Flint core uses async `reqwest` (HTTP/2 + rustls) while Flint UI, `markify-core`, and `markify-lyrics` all use sync `ureq 3`, and `spclient` uses librespot's hyper client. Retry rules are implemented 5 separate times with inconsistent `Retry-After` handling (Flint's `gmail.rs` ignores `Retry-After` completely).
Extraction:
- `app-core::retry`: pure `RetryPolicy` + `parse_retry_after(header: &str) -> Option<Duration>` + `next_step(status, retry_after, attempt) -> RetryStep` (generalizing `spclient.rs:118-154`) and `ureq` helper (`fetch_bounded`, `redact_url`).
- `app-gpui::http_client`: Flint's `ImageFetcher` (`http.rs:11-52`, `ureq`-backed `gpui_kit::http_client::HttpClient`) for any GPUI app that needs `cx.http_client()`.
Keep transport choice (`reqwest` async vs `ureq` sync vs librespot) and app-specific error copy (`Problem::detail`, `login_error`) local.
Risk/effort: S — pure state machine + small `ureq` helper; improves Flint's Gmail 429 handling by adding `Retry-After` support.

---

### OAuth & TokenSource caching
Verdict: SIMILAR-BUT-DIFFERENT
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/google/oauth.rs:24-25,63-84,124-160,260-325` — full RFC 8252 PKCE + `127.0.0.1` loopback HTTP listener + async `TokenSource` trait (`access_token(force_refresh)`), 60 s expiry slack, Tokio mutex preventing concurrent refreshes, refresh-token rotation callback.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/token.rs:23-115` — sync `TokenSource` trait (`token()`, `invalidate()`), 120 s margin, switches between librespot Login5 and Keymaster providers.
Differences: Async vs sync, Google OAuth2 refresh flow vs librespot internal token provider. Only the conceptual "cache bearer token until `expires - margin`, invalidate on 401" overlaps; Flint's RFC 8252 PKCE loopback listener could become `FUTURE-REUSABLE` if Markify adds native Spotify OAuth (as `markify-core/src/session.rs:6` mentions "or later by the app's own OAuth flow").
Extraction: Keep `TokenSource` local to each app; optionally extract `app-core::oauth_pkce` (PKCE pair + loopback redirect listener) only when a second app actually implements browser OAuth.
Risk/effort: M if extracted prematurely; S to leave separate until Markify implements native OAuth.

---

### Secrets & macOS Keychain
Verdict: SHARED (thin macOS Keychain wrapper) / APP-SPECIFIC (Flint's Electron OSCrypt v10 format)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/secrets.rs:1-302` — uses `security-framework 3` generic passwords (`find_password` by service+account with fallback to service-only, `create_password`), wraps it in `SecretBox` (`KeychainSecrets`, `FixedKeySecrets`, `PlainSecrets`), and implements Chromium/Electron `safeStorage` OSCrypt v10 (AES-128-CBC + PBKDF2-HMAC-SHA1) so tokens migrated from Electron Flint still decrypt.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/soloist/keychain.rs:1-64` — uses `security-framework 3` generic passwords (`get`, `set`, `delete` for `markify.soloist-api-key` / `soloist`), `KeySource` trait, non-macOS stubs. (Spotify session credentials are managed directly by `librespot_core::cache::Cache` in `session.rs:224-240`.)
Differences: Both depend on `security-framework = "3"` under `cfg(target_os = "macos")` and stub out non-macOS platforms (both lack Linux Secret Service; noted in Flint `TODO.md:69-70`). Flint stores an encryption key in the Keychain to seal DB columns; Markify stores a single API key directly.
Extraction: `app-core::keychain`:
```rust
pub fn get_generic_password(service: &str, account: &str) -> Result<Option<Vec<u8>>>;
pub fn find_by_service(service: &str) -> Result<Option<Vec<u8>>>;
pub fn set_generic_password(service: &str, account: &str, secret: &[u8]) -> Result<()>;
pub fn delete_generic_password(service: &str, account: &str) -> Result<()>;
```
Flint keeps `SecretBox` + OSCrypt v10 (`aes`/`cbc`/`pbkdf2`) locally; Markify keeps `KeySource` + API key whitespace validation locally. Future Linux Secret Service support then lands once for all apps.
Risk/effort: S — ~60 lines wrapping `security-framework 3`, clean seam.

---

### Dev hooks, scripted screenshot capture & frame timing (`*_OPEN`, `*_SHOT`, `frame_stats`)
Verdict: SHARED (harness, step runner, input injection, frame pump, screenshot capture, frame stats) / APP-SPECIFIC (domain screen steps)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/dev.rs:1-131` — `FLINT_OPEN` (single command, including `keys:`), `FLINT_SHOT` / `FLINT_SHOT_DELAY_MS` (default 1500 ms, behind `screenshots` feature using `gpui-pre/test-support` + `window.render_to_image()`); only read when `cfg!(debug_assertions)` (`app.rs:358`).
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/dev.rs:1-443` — explicitly modeled on Flint's `dev.rs` (comment line 1), significantly evolved: comma-separated `MARKIFY_OPEN` step sequencer (`wait:`, `keys:`, `mouse:`, `click:`, `pointer:`, `scrollbench`, `quit`, plus app steps), `MARKIFY_SIZE`, `MARKIFY_SHOT_NOW`, `MARKIFY_BLINK` + `still_caret()` + `show_in_inactive_windows(true)` (`main.rs:38-43`), `WindowKind::PopUp` when shooting (`main.rs:64`), `pump_frames()` 50 ms `window.draw(cx).clear(cx)` loop for sleeping displays/headless X (`dev.rs:385-396`), waits for `art.loading() == 0` before shooting (`dev.rs:418-424`), default delay 400 ms.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify/src/frame_stats.rs:1-194` — `MARKIFY_FRAME_STATS=1` paint probe (`render_started()`, `probe()`, p50/p95/max + `>8.3 ms` / `>16.7 ms` budgets every 2 s) and `scroll_bench()` timing `Window::draw` + `libc::clock_gettime(CLOCK_THREAD_CPUTIME_ID)`.
Differences: Markify's `dev.rs` + `frame_stats.rs` are strictly more capable than Flint's: Flint lacks `pump_frames` and calls `window.refresh()` (which hangs when the Mac display sleeps), lacks `WindowKind::PopUp` (tiling WMs resize screenshots), lacks `*_SIZE`, comma-separated steps, `mouse:`/`click:`/`pointer:`, `wait:`/`quit`, and `frame_stats`. Note also both apps leak keystroke strings via `Box::leak` (`Flint/dev.rs:54`, `Markify/dev.rs:353`) — harmless in dev runs, worth keeping consistent.
Extraction: `app-gpui::dev` and `app-gpui::frame_stats`:
```rust
pub struct DevConfig { pub prefix: &'static str } // e.g. "FLINT" or "MARKIFY"
impl DevConfig {
    pub fn open_steps(&self) -> Option<Vec<String>>;
    pub fn shot_path(&self) -> Option<PathBuf>;
    pub fn window_size(&self, default: (f32, f32)) -> (f32, f32);
    pub fn window_kind(&self) -> WindowKind;
    pub fn still_caret(&self) -> bool;
}
pub fn pump_frames<T: 'static>(window: &mut Window, cx: &mut Context<T>); // #[cfg(feature = "screenshots")]
pub fn dispatch_builtin_step(step: &str, window: &mut Window, cx: &mut App) -> BuiltinResult; // keys/mouse/click/pointer/wait/quit
pub fn schedule_shot<T: 'static>(path: PathBuf, delay: Duration, is_ready: impl Fn(&T) -> bool + 'static, window: &mut Window, cx: &mut Context<T>);
// frame_stats: render_started(), probe(), summary(&mut [f32]), scroll_bench(scroll: &ScrollHandle, ...)
```
Each app keeps only its `match name { ... }` domain steps (`thread`, `compose`, `album`, `playlist`, etc.) and its `is_ready` predicate. Blockers: minor — `frame_stats::scroll_bench` currently reads `this.scroll` / `this.route` directly; pass a `ScrollHandle` + label closure instead.
Risk/effort: M — high leverage; immediately gives Flint sleeping-display screenshots, scripted multi-step flows, `FLINT_SIZE`, and `scrollbench`/`FRAME_STATS` (critical for Flint's virtualized-list work in `TODO.md:83-85`).

---

### macOS application menu bar (`Quit`, `Hide`, `HideOthers`, `ShowAll`)
Verdict: SHARED
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/menus.rs:1-33` — registers `Quit` (`cmd-q`), `Hide` (`cmd-h`), `HideOthers` (`alt-cmd-h`), `ShowAll`, Services submenu, Settings item, and `File > New Message`; installed at `crates/flint/src/main.rs:57`.
Markify: none (`crates/markify/src/keys.rs` has no `Quit` action, no `cmd-q` binding, and `crates/markify/src/main.rs` never calls `cx.set_menus`).
Differences: `gpui-kit` explicitly leaves menus and `Quit` to the app (`gpui-kit-0.9.0/src/lib.rs:176`). As Flint's comment (`menus.rs:2`) warns, "Without it a bundled Flint has no ⌘Q" — bundled Markify currently has this exact gap!
Extraction: `app-gpui::menus`:
```rust
pub fn install_standard_menus(cx: &mut App, app_name: &str, app_items: Vec<MenuItem>, extra_menus: Vec<Menu>);
```
Registers `Quit`, `Hide`, `HideOthers`, `ShowAll` + standard macOS shortcuts and wraps app-specific items (`Settings…`, `File > New Message`, or Markify's playback/view menus). No blockers.
Risk/effort: S — ~40 lines; fixes missing ⌘Q / App menu in bundled Markify immediately.

---

### macOS Now Playing & media keys (`markify-macos`)
Verdict: APP-SPECIFIC
Flint: none.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-macos/src/lib.rs:1-334`, `mac.rs`, `other.rs`, `docs/macos-integration.md`.
Differences: Self-contained crate (`objc2-media-player`, `MPNowPlayingInfoCenter`, `MPRemoteCommandCenter`) with no-op non-macOS fallback and GPUI-free API. Only relevant to audio/media apps.
Extraction: Keep `markify-macos` as a standalone crate in the unified workspace (already cleanly decoupled from GPUI and `markify-core`); rename only if a second media app ever needs it.
Risk/effort: S (keep as-is).

---

### macOS app bundling, code signing & `cargo app` (`script/app`, `local-code-signing`, `Info.plist`, `xtask`)
Verdict: SHARED
Flint: `/Users/devahschaefers/Dev/Flint/script/app:1-121` (and unmerged `signing` branch commit `c195822`, which aligns signing with Markify), `/Users/devahschaefers/Dev/Flint/packaging/macos/Info.plist:1-34`, `/Users/devahschaefers/Dev/Flint/xtask/src/main.rs:1-30`, `/Users/devahschaefers/Dev/Flint/.cargo/config.toml:1-4`.
Markify: `/Users/devahschaefers/Dev/Markify/script/app:1-184` (literally copied from Flint's `script/app` and evolved: adds `--bundle-only`, `--auto-sign`, `--install`, `Devah Local Code Signing`, `codesign --verify --strict`, `target/Markify.app` copy), `/Users/devahschaefers/Dev/Markify/script/local-code-signing:1-58` (explicitly shared with Flint), `/Users/devahschaefers/Dev/Markify/packaging/macos/Info.plist:1-34` (identical template except 4 strings), `/Users/devahschaefers/Dev/Markify/docs/macos-signing.md:1-94` (documents both apps), `/Users/devahschaefers/Dev/Markify/script/app_icon:1-15`.
Differences: Literally copied and visibly drifted:
- Flint `main` doesn't have the `signing` branch merged yet.
- Even Flint's `signing` branch (`c195822`) is missing Markify's `codesign --verify --strict "$app"` (`Markify/script/app:133`), `--install`, and `target/<App>.app` copy (`Markify/script/app:136-137`).
- Markify's `script/app:8` mentions `cargo app` (copied from Flint) despite Markify having no `xtask` or `.cargo/config.toml`; line 78 sets `MARKIFY_BUILD` ("shown in Settings") even though Markify never reads `MARKIFY_BUILD`.
- `Info.plist` files are 100% identical XML templates differing only in `CFBundleDisplayName`/`CFBundleName`, `CFBundleExecutable`, `CFBundleIdentifier`, and `LSApplicationCategoryType`.
Extraction: Unified workspace `xtask` + single `script/app <flint|markify|...> [flags]` (or pure-Rust `xtask` subcommand `cargo app <app> [flags]`) + single `script/local-code-signing` + `docs/macos-signing.md` + per-app `packaging/macos/AppIcon.icns` and tiny manifest/plist vars. Also reusable `script/icon-from-png <in.png> <out.icns>` from `Markify/script/app_icon:9-13`.
Risk/effort: S — zero Rust code coupling; immediately eliminates script drift and gives Markify `cargo app`.

---

### Linux headless screenshot & frame-benchmark tooling (`script/shot*`, `script/linux-render/`)
Verdict: SHARED / FUTURE-REUSABLE
Flint: none for GPUI app rendering (only `/Users/devahschaefers/Dev/Flint/crates/flint-html/examples/corpus.rs:1-618` for standalone Blitz HTML mail rendering on Linux CPU, plus `crates/flint/dev/export_corpus.py`).
Markify: `/Users/devahschaefers/Dev/Markify/script/shot:1-20`, `script/shot-remote:1-66`, `script/frame-bench-remote:1-18`, `script/linux-render/render.sh:1-354`, `script/linux-render/bench.sh:1-55`, `script/linux-render/make-fonts.py:1-56`, `script/linux-render/probe/`, `docs/rendering.md`, `docs/performance.md`.
Differences: Only Markify has this infrastructure, yet ~95% of `render.sh`, `bench.sh`, `shot`, `shot-remote`, `frame-bench-remote`, and `make-fonts.py` is generic GPUI-on-Linux (Xvfb, lavapipe/nvidia Vulkan, Nimbus Sans→Helvetica Neue font aliasing, `flock` serialization, `xwd` frame-stability grab, blank-PNG check). Only the crate/binary name, env prefix (`MARKIFY_*`), and default fixture env vars are Markify-specific.
Extraction: Parameterize `script/shot <app> ...`, `script/shot-remote <app> ...`, `script/frame-bench-remote <app> ...`, and `script/linux-render/{render.sh,bench.sh}` by app name (`flint`, `markify`, future apps). In a unified workspace, all apps share ONE `CARGO_TARGET_DIR` and render worktree on `lemonstuff`, compiling GPUI once instead of per-repo! Flint's `flint-html/examples/corpus.rs` stays in `flint-html`.
Risk/effort: S/M — straightforward shell parameterization; huge multiplier for Flint and future GPUI apps.

---

### Cargo workspace profiles & shared dependency alignment
Verdict: SHARED
Flint: `/Users/devahschaefers/Dev/Flint/Cargo.toml:1-42` — `[profile.fast]` (`inherits = "release"`, `opt-level = 1`, `incremental = true`, `codegen-units = 256`, `package."*": opt-level = 3, codegen-units = 16`); `[patch.crates-io]` for forked Blitz; `gpui-kit = "0.9.0"`, `rusqlite = "0.41"`, `ureq = "3"`, `tokio = "1"`, `sha1 = "0.10"`, `image = "0.25"`, `env_logger = "0.11"`, `futures = "0.3"`, `libc = "0.2"`, `security-framework = "3"`, optional `gpui-pre = "=0.3.11"` + `gpui-pre-platform = "=0.3.11"` for `screenshots`.
Markify: `/Users/devahschaefers/Dev/Markify/Cargo.toml:1-41` — identical `[profile.fast]` (literally copied from Flint per line 21), plus `[profile.dev.package."*"] opt-level = 2` (and `markify-core`/`hearth` at `opt-level = 2`); identical versions for all shared crates above.
Differences: Flint lacks Markify's `[profile.dev.package."*"] opt-level = 2` (which makes debug builds usable for image/HTML/audio decoding). `gpui-kit` and `image` are workspace deps in Markify but direct deps in Flint. `image` features differ slightly (`["png"]` in Flint vs `["png", "jpeg"]` in Markify). Both apps repeat the same `#[cfg(feature = "screenshots")]` optional `gpui-pre` / `gpui-pre-platform` dependency dance.
Extraction: Unified root `Cargo.toml` with shared `[workspace.dependencies]` (including `gpui-kit`, `rusqlite`, `ureq`, `tokio`, `image`, `sha1`, `env_logger`, `futures`, `libc`, `security-framework`, `tempfile`) and both `[profile.fast]` and `[profile.dev.package."*"] opt-level = 2`. Moving `screenshots` into `app-gpui` removes direct `gpui-pre`/`gpui-pre-platform` pins from individual app `Cargo.toml`s.
Risk/effort: S — directly happens as part of workspace unification.

---

### Wall-clock injection & Unix-ms timestamps
Verdict: SHARED
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/clock.rs:1-48` — `Clock` trait (`now_ms() -> i64`), `SystemClock`, `ManualClock`; also duplicated free `now_ms()` in `crates/flint/src/app.rs:214-219` and `crates/flint-core/src/google/oauth.rs:48-50`.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-library/src/time.rs:8-15` — `Millis = i64`, `now_ms()`, plus hand-rolled ISO-8601 parser/formatter; `SyncOptions::now: Option<Millis>` (`sync.rs:84`); plus duplicated `now_secs()` in `markify-lyrics/src/source.rs:714-716` and `markify-core/src/api/covers.rs:65-67`.
Differences: Flint uses a `Clock` trait + `ManualClock` (great for advancing time across async/outbox tests); Markify passes `Option<Millis>` or `SystemTime` into functions directly. Both reimplement `now_ms()`/`now_secs()` in 5 places.
Extraction: `app-core::clock`: `Clock`, `SystemClock`, `ManualClock`, `now_ms()`, `now_secs()`. Keep Markify's zero-dep ISO-8601 parser in `markify-library` (or move to `app-core::clock` if another app needs ISO-8601 without `chrono`).
Risk/effort: S — 50 lines, zero dependencies.

---

### Interface zoom & bundled `AssetSource` overlay (non-UI plumbing)
Verdict: SHARED (note: UI auditor likely covers visual usage in `hearth`)
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/src/zoom.rs:1-53` — `AtomicU32` global zoom with Chromium `STEPS`, `zoom()`, `set_zoom()`, `step()`, `px()`; `crates/flint/src/assets.rs:1-31` — static `OWN` byte slice table + `gpui_kit::assets::Assets` fallback.
Markify: `/Users/devahschaefers/Dev/Markify/crates/hearth/src/zoom.rs:1-53` — **byte-for-byte identical** (`diff` exit 0) copy of Flint's `zoom.rs`; `crates/hearth/src/assets.rs:1-83` — identical `AssetSource` overlay pattern with 48 SVGs.
Differences: `zoom.rs` has zero drift, except Flint persists zoom (`app.rs:1359-1368`) and handles Windows `ctrl-` bindings (`app.rs:66-76`) while Markify only binds `cmd-` (`keys.rs:274-277`) and does not persist zoom.
Extraction: `app-gpui::zoom` (add `bind_zoom_keys(cx)` with cross-platform `ctrl`/`cmd` + optional persistence callback) and `app-gpui::assets::OverlayAssets::new(entries: &'static [(&'static str, &'static [u8])])`.
Risk/effort: S — trivial drop-in.

---

### Deterministic fixtures, fault injection & test helpers
Verdict: SIMILAR-BUT-DIFFERENT
Flint: `/Users/devahschaefers/Dev/Flint/crates/flint/dev/seed_demo.py:1-417` — external Python script generating a SQLite DB with duplicated v6 DDL; `/Users/devahschaefers/Dev/Flint/crates/flint-core/src/tests/mod.rs:1-354` — `TestDb` (`TempDir` + `ManualClock` + `PlainSecrets`) and scriptable `FakeGmail`.
Markify: `/Users/devahschaefers/Dev/Markify/crates/markify-core/src/fixture.rs:1-605` — in-Rust `splitmix64` `Rng` + deterministic `Fixture` implementing `Source`; `/Users/devahschaefers/Dev/Markify/crates/markify/src/session.rs:15-34,109-180,612-800` — `Staged` decorator driven by `MARKIFY_FIXTURE_{DELAY,PAGE_DELAY,FAIL,FAIL_PART,EMPTY,LONG,BIG,PLAYBACK,MIRROR}` env vars; `/Users/devahschaefers/Dev/Markify/crates/markify-library/src/fake.rs` — `FakeSpotify` + fault injector; `markify-library/tests/common/mod.rs:1-249`.
Differences: Markify's in-Rust `Fixture` + `Staged` fault/latency/scale injection is far better for automated visual and perf testing than Flint's external Python SQLite seeder (which duplicates SQLite DDL and cannot stage offline/rate-limited/loading/empty states on the fly). Domain data models are completely app-specific.
Extraction: Keep domain fixtures and fakes per-app. Optionally put the tiny 40-line `splitmix64` `Rng` (`markify-core/src/fixture.rs:13-49`, also duplicated in `markify-library/src/fake.rs`) in `app-core::rng` (or test-util), and adopt Markify's `Staged` pattern in Flint as a pattern rather than a shared trait.
Risk/effort: S for `Rng`; keep domain fixtures separate.

---

## 1. Ranked Extraction Plan

### Smallest & Safest First (Quick Wins — low coupling, zero behavior risk)
1. **Cargo workspace `[profile.fast]`, `[profile.dev.package."*"]`, and `[workspace.dependencies]`** — immediate build parity; unblocks everything else.
2. **`app-core::paths` + `is_installed_app`** — replaces 7 duplicated path/bundle checks across both repos.
3. **`app-core::fs` (`write_atomic`, `write_atomic_with`, `quarantine`)** — replaces 7 ad-hoc file writers and fixes non-atomic/colliding writes in `pathfinder.rs` and `markify-lyrics`.
4. **`app-core::applog`** — unifies log rotation and gives Markify Flint's `dup2` panic capture + gives Flint Markify's `target/` exclusion.
5. **`app-core::single` (`InstanceLock`)** — 15 lines; ready for Markify and future apps too.
6. **`app-core::clock`** — replaces 5 duplicate `now_ms`/`now_secs` helpers + shares `ManualClock`.
7. **`app-gpui::menus` + `app-gpui::zoom` + `app-gpui::assets`** — tiny drop-ins; immediately fixes missing ⌘Q/App menu in bundled Markify and cross-platform zoom keys.
8. **`app-core::keychain`** — ~60 lines wrapping `security-framework 3`; single place to add Linux Secret Service later.

### Highest Value (Biggest Leverage for Flint, Markify, and Future Apps)
1. **Unified `script/app`, `script/local-code-signing`, `xtask`, and parameterized `script/shot*` / `script/linux-render/`** — eliminates active script drift (Flint's `signing` branch!), gives Markify `cargo app`, gives Flint remote Linux screenshots + frame benchmarks, and shares one `lemonstuff` GPUI build cache across all apps.
2. **`app-gpui::dev` + `app-gpui::frame_stats`** — upgrades Flint to Markify's scripted step runner, `pump_frames` (sleeping-display safe), `WindowKind::PopUp`, `*_SIZE`, `still_caret`, and `scrollbench`/`FRAME_STATS` (directly needed for Flint's upcoming virtualized list work).
3. **`app-core::sqlite` (pragmas, `enable_wal` busy retry, `ReadWritePool`, `maybe_vacuum`, `foreign_key_check`)** — combines the best reliability work from both DB layers for every local-first SQLite app.
4. **`app-core::cache::blob` + `dir_prune` / `JsonMapCache`** — merges `images.rs` and `artwork.rs` into one testable, leak-free URL disk cache + fetcher pool (fixing drift bugs in both), and gives Flint's attachment cache the pruning helper it needs (`TODO.md:49`).
5. **`app-gpui::tasks` (`spawn_bg`, `on_signal`, `Debouncer`, `Latest`, `CoalescedReload`) + `app-core::retry`** — cuts repetitive GPUI async boilerplate in Markify, fixes Markify's `_tasks` handle leak, and gives Flint proper `Retry-After` handling on 429s.

---

## 2. Things That Look Alike But Should NOT Be Shared

- **Sync engines (`flint-core/src/sync.rs` + `outbox.rs` vs `markify-library/src/sync.rs`)**: Both are "incremental SQLite sync against a remote API", but Flint is bidirectional (Gmail historyId / IMAP UIDVALIDITY + durable FIFO outbox with undoable sends), while Markify is strictly read-only multi-phase collection/playlist mirroring with timestamp bisection and staging tables. A generic sync trait would be pure abstraction overhead.
- **Full-text search (`flint-core/src/storage/search.rs` vs `markify-library/src/search.rs`)**: Both use SQLite FTS5 (`unicode61 remove_diacritics 2`), but Flint uses a manually maintained contentless-delete FTS5 table over zstd-compressed email bodies with thread grouping, while Markify uses content-backed FTS5 + `fts5vocab` + trigram typo correction + play-recency boosting across 4 entity kinds.
- **Optimistic UI & list caches (`FlintApp::hidden`/`sweeps` + `TODO.md` `cache_policy.rs` vs `MirrorSource` + `RowWindow`)**: Flint hides rows optimistically until SQLite writeback catches up to `list_seq` and keyset-pages from SQLite; Markify serves immutable mirror snapshots with virtualized windowing and stale-playlist fallback.
- **HTTP transport libraries (`reqwest` async vs `ureq` sync vs librespot hyper)**: Share the pure retry/`Retry-After` decision logic (`next_step`), not a forced unified HTTP client trait that drags Tokio/`reqwest` into `markify-library`/`markify-lyrics` or forces sync I/O onto `flint-core`'s async IMAP/Gmail concurrency.
- **OAuth / credential storage (`flint-core/src/secrets.rs` OSCrypt v10 + `google/oauth.rs` vs `librespot` `credentials.json` + `soloist/keychain.rs`)**: Flint's OSCrypt v10 format exists strictly for backwards compatibility with Electron Flint's `safeStorage` DB column; Markify's credentials belong to `librespot`'s cache format. Share only the raw Keychain wrapper.
- **`markify-macos` (Now Playing / media keys)**: Cleanly isolated already, but media-player-specific — Flint and non-media future apps have no use for it.
- **SQLite schema migration mechanisms (`PRAGMA user_version` + Rust row transforms vs `schema_migrations` SQL table)**: Existing user databases in both apps already rely on their respective versioning mechanisms; keep the migration runners per-app and share only connection/WAL/vacuum/pool primitives.

---

## 3. Surprising Findings, Drift & Bugs

1. **Bug in Markify's lyrics 404 check (`/Users/devahschaefers/Dev/Markify/crates/markify/src/views/lyrics.rs:189-199`)**: `session_lyrics()` calls `Spclient::get()` and checks `format!("{e:#}").contains("Requested entity was not found")` (librespot's error string). However, `Spclient::get()` (`markify-core/src/api/spclient.rs:60`) converts HTTP 404 into `super::NotFound`, which formats as `"not found: /color-lyrics/v2/track/..."`! As a result, a track without Spotify lyrics returns `Err` instead of `Ok(None)`, preventing negative caching and triggering error logs/retries (note `Live::color_lyrics` in `markify-core/src/api/mod.rs:234-243` does it right via `ErrorKind::NotFound`, and appears unused by `views/lyrics.rs`).
2. **Task-handle leak in Markify (`/Users/devahschaefers/Dev/Markify/crates/markify/src/app.rs:588,669,693,826`)**: `MarkifyApp::push_task` (`app.rs:1200-1202`) detaches tasks so they don't accumulate, yet `load_library`, `load_more_liked`, `retry_library`, and every single navigation in `open_route` still push completed `Task<()>` handles onto `self._tasks: Vec<Task<()>>` forever.
3. **Bundled Markify has no macOS App menu or ⌘Q (`/Users/devahschaefers/Dev/Markify/crates/markify/src/main.rs`, `keys.rs`)**: Flint has `menus.rs` specifically because "Without it a bundled Flint has no ⌘Q". Markify never calls `cx.set_menus` and has no `Quit` action or `cmd-q` binding.
4. **Bundled Markify loses panic logs (`/Users/devahschaefers/Dev/Markify/crates/markify/src/main.rs:88-90`)**: Unlike Flint's `applog.rs:35-38` (`libc::dup2` on stdout/stderr), Markify only pipes `env_logger` to `markify.log`, so panics and `eprintln!` in a Finder-launched app disappear.
5. **Bug in Markify `Artwork::prefetch` cooldown (`/Users/devahschaefers/Dev/Markify/crates/markify-core/src/artwork.rs:201`)**: `prefetch()` skips any URL present in `state.failed` without checking `at.elapsed() < RETRY_AFTER` (unlike `get_url()` at line 158 and Flint's `images.rs:193`), so a transient failure permanently blocks prefetch for that URL. Also `artwork.rs:238-246` doesn't evict missing files from `state.index`/`state.bytes` if deleted externally (Flint fixed this in `images.rs:181-185`).
6. **Non-atomic / colliding disk writes in Markify**: `markify-core/src/api/pathfinder.rs:193` writes `pathfinder.json` directly with `std::fs::write` (non-atomic), and `markify-lyrics/src/source.rs:704` uses a fixed `<id>.json.tmp` path (collides under concurrent writes to the same track, unlike `covers.rs`/`recents.rs`'s `<pid>.<seq>.tmp`).
7. **Flint `check.svg` omitted from `Assets::OWN` (`/Users/devahschaefers/Dev/Flint/crates/flint/src/assets.rs:10-15`)**: `crates/flint/assets/icons/check.svg` exists on disk and `views/list.rs:844` loads `"icons/check.svg"`, but `assets.rs` forgot to include it in `OWN`, so it silently falls back to `gpui-kit`'s bundled `check.svg` instead of Flint's custom SVG.
8. **Dead copy-paste artifacts in `Markify/script/app`**: Line 8 references `cargo app` (Markify has no `xtask` or `.cargo/config.toml`) and lines 78–83 pass `MARKIFY_BUILD="$build_id"` with comment `# The commit this build is from, shown in Settings` — `MARKIFY_BUILD` is never read anywhere in Markify.
9. **Flint's `signing` branch drift (`c195822`)**: Even on the unmerged `signing` branch, Flint's `script/app` missed Markify's `codesign --verify --strict "$app"` verification (`Markify/script/app:133`) and `target/Flint.app` copy; meanwhile Flint's `applog.rs:14` still uses `.contains(".app/Contents/MacOS/")`, which triggers file-log redirection even for `--bundle-only` builds under `target/`.
10. **Flint's `gmail.rs:220-224` ignores `Retry-After` on HTTP 429**: Unlike Markify's `spclient.rs`, `pathfinder.rs`, and `markify-lyrics`, Flint uses fixed `1 s / 2 s / 4 s` sleeps on 429 without reading the response's `Retry-After` header.
11. **Flint's `dev.rs:117` calls `window.refresh()` instead of `window.draw(cx).clear(cx)` + `pump_frames()`**: Markify fixed sleeping-display / headless screenshot hangs in `dev.rs:385-396,429`, whereas Flint still hangs if the display is asleep.
12. **Duplicated `splitmix64` PRNG inside Markify**: Implemented identically in both `markify-core/src/fixture.rs:13-49` and `markify-library/src/fake.rs`, and `Flint/crates/flint/dev/seed_demo.py:34-84` duplicates SQLite v6 DDL (omitting `IMAP_DDL` from `db/mod.rs:201`, masked only because `Store::open` re-runs `schema()`).
