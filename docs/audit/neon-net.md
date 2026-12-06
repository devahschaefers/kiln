# Design Analysis: `kiln-net` and `kiln-sqlite`

Read-only audit of networking and persistence in **Flint** (`~/Dev/Flint`) and **Markify** (`~/Dev/Markify`), with minimal shared-crate API proposals, integration with `kiln-core::secrets` and `kiln-core::outbox`, a behaviour-identical migration plan, and verified upstream bugs.

---

## 1. Networking Inventory

### 1.1 HTTP Clients, TLS, Timeouts, User-Agent, and Body Limits

| Site (`file:line`) | Crate & Mode | TLS | Timeouts | User-Agent | `http_status_as_error` | Body Cap |
|---|---|---|---|---|---|---|
| `Flint/crates/flint-core/src/lib.rs:219-224` | `reqwest 0.12` (async, Tokio, `http2`, `json`) | `rustls-tls` (`ring`) | connect `20s`, total `120s` | `flint/<pkg_ver>` | N/A (returns `Response`) | None (`res.text().await`) |
| `Flint/crates/flint/src/http.rs:16-22,42-46` | `ureq 3` (blocking, GPUI `HttpClient` hook) | `ureq` default (`rustls`) | global `20s` | `None` (ureq default) | `false` | `16 MiB` (`.take(MAX_BYTES)`, **truncates silently**) |
| `Flint/crates/flint/src/images.rs:36-38,116,358-366` | `ureq 3` (blocking, 8 worker threads) | `ureq` default | global `15s` | ureq default | `true` (default) | `16 MiB` (`.take(MAX_IMAGE)`, **truncates silently**) |
| `Markify/crates/markify-core/src/api/http.rs:23-41,50-73` | `ureq 3` (blocking, behind `Http` trait) | `ureq` default | global `30s` | `Markify/<pkg_ver>` (overridden to Chrome UA in `pathfinder.rs:142,171-172`) | `false` | `32 MiB` (`.take(MAX_BODY)`, **truncates silently**) |
| `Markify/crates/markify-core/src/artwork.rs:24-28,221-231` | `ureq 3` (blocking, `OnceLock<ureq::Agent>`, 8 worker threads) | `ureq` default | global `20s` | ureq default | `true` (default) | `8 MiB` (`.take(MAX_IMAGE)`, **truncates silently**) |
| `Markify/crates/markify-core/src/api/spclient.rs:86-119,194-212` | `librespot-core 0.8` `http_client()` (`hyper`/`http 1` on Tokio) | `native-tls` (`markify-core/Cargo.toml:14`) | None explicit (librespot default) | librespot default | returns `http::Response` | None (`collect().await`) |
| `Markify/crates/markify-lyrics/src/source.rs:136,151-186` | `ureq 3` (blocking, behind `Http` trait, optional `http` feature) | `ureq` default | connect `5s`, global `12s` | Caller-supplied (`MARKIFY_LRCLIB_UA` or `lyrics-client/0.1`, `markify/src/views/lyrics.rs:211`) | `false` | `1 MiB` (`.take(MAX_BODY + 1)` + `too_large` check — **safe**) |

Non-HTTP network transports (all app-specific):
- **Flint IMAP/SMTP**: `async-imap 0.12` + `tokio-rustls 0.26` (`ring` + `webpki-roots`, `connect_timeout = 20s`, `OP_TIMEOUT = 120s`, `MAX_IDLE = 4m` pool) in `flint-core/src/imap/conn.rs:25-40,91-141`; `lettre 0.11` (`SMTP_TIMEOUT = 60s`) in `flint-core/src/imap/smtp.rs:13-39`.
- **Markify Spotify Connect & Soloist**: `librespot-core` dealer push channel (`markify-core/src/connect/link.rs:148-180`) and plain loopback WebSocket (`tungstenite 0.28`, `CONNECT_TIMEOUT = 3s`, `POLL = 25ms`) in `markify-core/src/soloist/client.rs:13-75`.

### 1.2 Auth, OAuth, Token Refresh, and Token Storage

- **Flint Google OAuth (RFC 8252)**: `flint-core/src/google/oauth.rs:19-237`.
  - Ephemeral `127.0.0.1:0` `TcpListener`, PKCE S256 (`pkce_pair`, 96 random bytes → 128-char b64url verifier), `state` CSRF check, `FLOW_TIMEOUT = 5m`, opens system browser via `open::that_detached` (`sync.rs:164`), exchanges code at `TOKEN_URL`, fetches `USERINFO_URL`.
  - Built-in desktop client ID/secret in `flint-core/src/google/client_defaults.rs:10-11`, overridable via SQLite `config` rows `google_client_id` / `google_client_secret` (`sync.rs:169-174`).
- **Flint Token Refresh**: `flint-core/src/google/oauth.rs:240-318`.
  - `#[async_trait] pub trait TokenSource { async fn access_token(&self, force_refresh: bool) -> GResult<String>; }`.
  - `RefreshTokenAuth`: caches `(token, expires_at)` with `EXPIRY_SLACK_MS = 60_000`, serializes refresh via `tokio::sync::Mutex<()>`, rotates refresh token via `on_rotate` callback (`sync.rs:197-201`).
  - `GmailClient::call` (`gmail.rs:215-219`) retries HTTP 401 once after `self.auth.access_token(true).await?`.
- **Flint Token Storage**: `flint-core/src/secrets.rs:31-227`, `db/mod.rs:674-692`.
  - `SecretBox` trait (`seal(&str) -> String`, `unseal(&str) -> Result<String>`).
  - Stored in SQLite `accounts.refresh_token` (also used for IMAP app-specific passwords, `sync.rs:284`) as `enc:<base64>` (Electron `safeStorage` / Chromium OSCrypt `v10` + AES-128-CBC + fixed 16-space IV + PBKDF2-HMAC-SHA1 1003 iters over `"saltysalt"` using macOS Keychain item `"flint Safe Storage"` / `"flint Key"`) or `plain:<token>` fallback.
- **Markify Spotify Auth & Tokens**:
  - Long-lived credentials: `librespot-core::cache::Cache` reads/writes `~/Library/Application Support/markify/credentials.json` directly (`markify-core/src/session.rs:4-8,223-240`). Markify only checks `.exists()` (`markify/src/session.rs:159`). No in-app OAuth yet.
  - Access tokens: `markify-core/src/token.rs:27-115`: sync `pub trait TokenSource { fn token(&self) -> Result<String>; fn invalidate(&self) {} }`. `SessionTokens` caches token with `MARGIN = 120s`, switches between `Login5` and `Keymaster` on error or `invalidate()`.
  - `Spclient::raw` (`api/spclient.rs:89,97-101`) bypasses `TokenSource` and calls `s.login5().auth_token()` + `sp.client_token()` directly on every call. `Pathfinder::query` (`api/pathfinder.rs:250,269-272`) uses `TokenSource` and calls `tokens.invalidate()` on first 401.
- **Markify Soloist API Key**: `markify-core/src/soloist/keychain.rs:6-64`: `KeySource` trait + macOS Keychain generic password (`service = "markify.soloist-api-key"`, `account = "soloist"`).

### 1.3 Retry, Backoff, 429, and `Retry-After`

Six independent retry loops exist across the two repos:

1. **Flint `GmailClient::call`** (`flint-core/src/google/gmail.rs:141,190-227`):
   - `RETRIABLE = [429, 500, 502, 503]`, `attempt < 3` (4 total tries), exponential backoff `1000 * 2^attempt` ms (`1s, 2s, 4s`), no jitter.
   - **Known bug (`flint#3`)**: completely ignores `Retry-After` header (`res.headers()` is never read). Also never retries transport errors (`status == 0`) or `504`/`408`.
   - 401 handled separately via `refreshed` flag (1 retry).
2. **Flint `Outbox`** (`flint-core/src/outbox.rs:28-31,39-49,548-576`):
   - Persistent queue retry: `is_transient` = `status == 0 || status == 429 || status >= 500`.
   - Backoff `(5_000 * 2^attempts).min(300_000)` ms (5s → 5m), no jitter, no `Retry-After` propagation from `GmailError`.
3. **Markify `Spclient::send` + `next_step`** (`markify-core/src/api/spclient.rs:48-73,121-157`):
   - `ATTEMPTS = 4`, `MAX_WAIT = 30s`, backoff `500ms << (attempt-1).min(4)` (`0.5s, 1s, 2s`).
   - `429`: uses `retry_after` (parsed as integer seconds only, `spclient.rs:110-115`) else `backoff * 2`; returns `Err(RateLimited)` if last attempt or `wait > 30s`.
   - `5xx` and transport errors (`None`): retries with `retry_after.unwrap_or(backoff).min(MAX_WAIT)`.
   - `401`: retries once ONLY if `attempt == 1` after `200ms` (without invalidating librespot's token).
   - `404`/`410`: returns `Err(NotFound)`.
4. **Markify `Pathfinder::query`** (`markify-core/src/api/pathfinder.rs:46,229-291`):
   - Custom loop separate from `spclient::next_step`: `tries <= 4`, `MAX_RETRY_WAIT = 30s`.
   - `429`: `retry_after.unwrap_or(5s)`, fails with `RateLimited` if `> 30s` or `tries > 4`.
   - `5xx`: linear `500ms * tries` (`0.5s, 1s, 1.5s`) while `tries < 4`.
   - `401`: calls `tokens.invalidate()` once (`!new_token`).
   - Stale persisted-query hash: scrapes web player once (`!refreshed`).
   - Transport errors: **not retried** (`?` at line 251).
5. **Markify `markify-library::Syncer::call`** (`markify-library/src/sync.rs:78-80,101-102,444-494`):
   - `max_retries = 5`, `max_retry_wait = 60s`.
   - `is_transient()` (`source.rs:39-45`): `RateLimited`, `Network`, `Http { status >= 500 }`.
   - `RateLimited { retry_after }` waits `retry_after.min(max_retry_wait)`; others wait `(500ms << attempt.min(6)).min(max_retry_wait)`.
   - Sleeps in 100ms slices checking `cancel` flag (`sync.rs:444-454`).
6. **Markify `Lrclib` circuit-breaker** (`markify-lyrics/src/source.rs:238,314-332`):
   - No per-request retry loop; on 429 records `wait_until = now + retry_after.unwrap_or(60).clamp(1, 3600)` and fast-fails subsequent calls until `wait_until`.
   - Also `Session::supervise` (`markify-core/src/session.rs:77-78,268-294`) reconnects librespot with `1s → 60s` doubling backoff, and `MarkifyApp::retry_library` (`markify/src/app.rs:697-720`, `session.rs:439-440`) retries library load after `15s` (offline) or `Retry-After` / `30s` (429).

**Critical gap across BOTH apps**: Neither app parses RFC 7231 HTTP-date `Retry-After` values (e.g., `Wed, 21 Oct 2026 07:28:00 GMT`). Markify only calls `.parse::<u64>()` (`api/http.rs:64`, `api/spclient.rs:114`, `markify-lyrics/src/source.rs:180`); Flint doesn't read the header at all.

### 1.4 Pagination

- **Flint**:
  - Opaque cursor (`pageToken` / `nextPageToken`) in `gmail.rs:338-377` (`list_message_ids`, `list_all_message_ids` with `HashSet` dedupe), `gmail.rs:397-426` (`list_history`), `gmail.rs:478-500` (`find_draft_id_for_message`), and resumable checkpointed `backfill_page_token` in SQLite (`sync.rs:329-360`).
- **Markify**:
  - `collection.rs:86-98`: protobuf `next_page_token` cursor with loop-guard `page.next_page_token == token`.
  - `playlists.rs:185-236`: offset (`from`, `length`) + `truncated` boolean flag.
  - `markify-library/src/api.rs:33-101` & `typed.rs:22-52`: unified `PageAt<'a>` (`Start | Offset(u32) | Cursor(&str) | ChangesSince(&str)`) and `Page<T> { items, next, total, sync_token }`, plus `WebApi` offset bisection over `added_at` timestamps in `markify-library/src/sync.rs`.

### 1.5 Decoding and Error Types

- **Flint**:
  - Strongly typed `#[derive(Deserialize)]` structs (`gmail.rs:254-328,570-614`, `oauth.rs:86-97`); empty 2xx bodies normalized to `"{}"` (`gmail.rs:211`).
  - Single flat error type: `GmailError { status: u16, message: String }` (`status == 0` for transport/DNS/timeout, `gmail.rs:28-39`). IMAP (`imap/conn.rs:47-68`) and SMTP (`imap/smtp.rs:15-24`) map onto the same `GmailError` status codes so `sync.rs` and `outbox.rs` branch uniformly on `gmail_status(&anyhow::Error)`.
  - Google error envelope parser (`{"error":{"message":...}}`, `gmail.rs:154-172`) and OAuth error parser (`oauth.rs:93-105`).
- **Markify**:
  - Mixed formats: `serde_json::Value` hand-indexing (`api/mod.rs:103-122,383-386`, `pathfinder.rs:395-565`, `markify-lyrics/src/spotify.rs:84-142`), forgiving serde structs with `nd` (`null` → `Default`) in `markify-library/src/api.rs:15-21`, bounded-seq `Records` deserializer in `markify-lyrics/src/source.rs:265-291`, protobuf (`protobuf 3.7` + hand-rolled `proto.rs`) in `collection.rs`/`metadata.rs`/`playlists.rs`, and YAML in `markify-lyrics/src/lyricsfile.rs`.
  - Fragmented errors: `anyhow::Error` carrying occasional typed structs (`api::NotFound`, `api::RateLimited`, `api/mod.rs:48-71`), which forces fragile string-matching in `markify/src/mirror/live_source.rs:510-555`, `markify/src/session.rs:449-490` (`Problem::from_message`), and `markify/src/views/lyrics.rs:190-198` (where string-matching caused a live bug!). Meanwhile `markify-library` has a clean typed `SourceError` enum (`source.rs:14-66`).

### 1.6 Caching, ETags, Offline Detection, and Test Fakes

- **ETags / Conditional GET (`304`)**: **None** in either app (verified by grep). Sync uses domain cursors (`historyId`, playlist `revision`/`snapshot_id`, `sync_token`).
- **Disk & Memory Caches**:
  - **Flint `images.rs:1-366`**: URL → SHA-1 disk cache, 2-tier S3-FIFO (`new/` + `kept/`), `CAP = 1 GiB`, `LOW_WATER = 900 MiB`, `UNUSED_GRACE = 7d`, `RETRY_AFTER = 60s` negative cache, 8 worker threads (`BACKGROUND_PARALLEL = 3`, `BACKGROUND_PER_DAY = 500 MiB`), priority upgrade `Background → Now`, atomic write via `tmp/<hash>`.
  - **Markify `artwork.rs:1-353`**: URL → SHA-1 disk cache, 1-tier LRU, `DISK_CAP = 512 MiB` (low water 90%), `MEMORY_CAP = 192 MiB` decoded RGBA LRU, `RETRY_AFTER = 60s` negative cache, 8 worker threads, in-flight dedupe, atomic write via `tmp/<hash>`, injectable `fetch: fn(&str) -> Option<Vec<u8>>`.
  - **Markify `covers.rs:60-116`**: 24h TTL JSON map (`playlist-covers.json`), atomic unique-tmp write (`pid.seq.tmp`).
  - **Markify `pathfinder.rs:174-226`**: `pathfinder.json` persisted query hashes (non-atomic `fs::write` at line 221).
  - **Markify `markify-lyrics/src/source.rs:505-743`**: `Cached<S>` per-track JSON disk cache, `CACHE_VERSION = 6`, `MISS_TTL = 24h`, `HIT_TTL = 30d`, `CACHE_LIMITS = 5000 files / 64 MiB`, `CACHE_ENTRY_BYTES = 512 KiB`, background prune every 64 writes + startup.
  - **Flint `flint-core/src/attachments.rs:48-55,250-261`**: content-addressed path (`sha256_prefix(acct)/sha256_prefix(msg)/idx/sanitized_name`), atomic UUID tmp write + macOS `com.apple.quarantine`.
  - **In-memory caches**: Markify `Metadata` (`metadata.rs:24,401-403`: 100k clear-all cap), `ArtistPages` (`markify/src/prefetch.rs:21-47`: 24 entries, 10m TTL), `ArtStore` (`markify/src/art.rs:37-41`: **unbounded** GPU `RenderImage` map).
- **Offline Detection**:
  - **Flint**: SQLite is primary source of truth; UI never blocks on network. `GmailError.status == 0` defers outbox ops (`outbox.rs:48`), logs and returns cached thread on `Engine::get_thread` (`lib.rs:265-271`), maps to user advice in `attachments.rs:276` & `sync.rs:109`.
  - **Markify**: `MirrorSource` serves SQLite while `load_library` still calls `source.me()` specifically as an online probe (`markify/src/app.rs:582-584,649-658`); classifies failures into `Problem::{Offline, SignedOut, RateLimited, Other}` via substring matching (`session.rs:449-490`) and schedules a 1s countdown retry (`app.rs:697-720`).
- **Fixtures & Test Fakes**:
  - **Flint**: `FakeGmail` with scripted closures + call log (`flint-core/src/tests/mod.rs:128-354`), raw Tokio `TcpListener` HTTP mock + `FakeTokens` (`tests/gmail_http_tests.rs:15-102`).
  - **Markify**: `FakeHttp` (`markify-lyrics/src/source.rs:766-782`), `FakeSpotify`/`FakeSource`/`FakeClient` (`markify-library/src/fake.rs`), `FakeCore` (`markify/src/mirror/live_source.rs:590-727`), `Fixture::generate` + `Staged` env-var chaos injector (`markify/src/session.rs:16-40,593-800`), `FakeSpotify` Connect link (`markify-core/src/connect/fake.rs`), `Artwork::open(..., fake_fetch)` (`artwork.rs:379-387`).

### 1.7 Rate Limiting, Cancellation, and GPUI Executor Integration

- **Client-side Rate Limiting / Pacing**:
  - Flint: `BACKFILL_CONCURRENCY = 6`, `LIST_ATTACHMENTS_CONCURRENCY = 6` (`futures::stream::iter(...).buffered(6)`), `PAGE_PAUSE = 150ms`, `ATTACHMENT_FILL_PAUSE = 500ms` (`sync.rs:31-39,66`), `images.rs` 3 background slots + 500 MiB/day cap, `prefetch.rs:31` 5m minimum pass gap.
  - Markify: `Metadata::BATCH = 200` × `PARALLEL = 3` (`metadata.rs:20-22`), `Prefetch` `DWELL = 150ms` + 1 in-flight + `PER_MINUTE = 12` (`markify/src/prefetch.rs:19-25,92-102`), `Pathfinder::REFRESH_EVERY = 10m` (`pathfinder.rs:44`), `Lrclib::wait_until` (`source.rs:238`).
- **Cancellation**:
  - Flint: No mid-HTTP cancellation. UI drops stale results via monotonic sequence counters (`list_seq`, `more_gen`, `toast_seq`, `warm_seq` in `flint/src/app.rs:168-174,546-666`); `zoom_save: Option<Task<()>>` cancels on replace; `Compactor::stop` aborts its Tokio `JoinHandle` (`compactor.rs:193-198`); `ensure_bodies` coalesces concurrent thread opens via `Shared<BoxFuture>` (`sync.rs:69,406-444`).
  - Markify: Cooperative `Arc<AtomicBool>` checked per page and every 100ms during retry sleep (`markify-library/src/sync.rs:437-454`); `stop_sync` sets cancel and polls `thread.is_finished()` up to deadline (`markify/src/app.rs:1535-1548`); UI drops stale results via `library.seq` / `page_seq` and cancels search debounce by replacing `_debounce: Option<Task<()>>` (`app.rs:140`).
- **GPUI Executor Integration**:
  - **Flint**: `Engine` owns a 4-thread Tokio runtime (`flint-engine`, `flint-core/src/lib.rs:211-216`) and exposes blocking methods via `rt().block_on(...)` (`lib.rs:255-257`). `FlintApp::bg` (`flint/src/app.rs:385-402`) runs blocking work on `cx.background_spawn`, awaits it in `cx.spawn`, then updates entity + `cx.notify()`. Change pushes come via `Notifier` (800ms trailing-edge throttle, `flint-core/src/notify.rs:9-78`) → `futures::channel::mpsc::unbounded` → coalescing `cx.spawn` loop (`app.rs:305-315`). Remote GPUI images use `ImageFetcher` spawning a raw OS thread per request (`flint/src/http.rs:38-49`).
  - **Markify**: `Session` owns a 2-thread Tokio runtime (`markify-net`, `markify-core/src/session.rs:121-126`) bridged via `block_on`. Background library sync runs on a dedicated OS thread (`library-sync`, `mirror/app_side.rs:69-90`) pushing `SyncEvent` over `std::sync::mpsc`, polled every 100ms by a GPUI `cx.spawn` timer (`markify/src/app.rs:1461-1495`). Queries/API calls run via `cx.background_executor().spawn(...)` awaited in `cx.spawn`. Note: `app.rs:596,677,701,858` still push finished tasks into `_tasks: Vec<Task<()>>` without ever clearing it (while newer call sites use `push_task` → `task.detach()`).

---

## 2. Persistence (SQLite) Inventory

### 2.1 Crate, Connection Setup, and Pragmas

Both apps depend on the **exact same crate and features**:
- `Flint/crates/flint-core/Cargo.toml:11`: `rusqlite = { version = "0.41", features = ["bundled"] }`
- `Markify/crates/markify-library/Cargo.toml:11`: `rusqlite = { version = "0.41", features = ["bundled"] }`

| Setting | Flint (`flint-core/src/db/mod.rs`) | Markify (`markify-library/src/db.rs`) |
|---|---|---|
| `busy_timeout` | `5s` on writer & readers (`:219,461,570`) | `5s` on every connection (`:244`) |
| `journal_mode` | `WAL`, single attempt (`:480`) | `WAL`, with `enable_wal` busy-retry loop (`1ms→50ms` up to `5s`, `:220-239,247`) |
| `foreign_keys` | `ON` on writer & readers (`:462`), toggled `OFF` during schema rebuilds + verified via `PRAGMA foreign_key_check` (`:502-527`) | `ON` on every connection (`:261`) |
| `synchronous` | Not set (SQLite default **`FULL`**) | `NORMAL` for file-backed (`:255`) |
| `journal_size_limit` | `67108864` (64 MiB, writer only, `:483`) | `67108864` (64 MiB, file-backed, `:257`) |
| `wal_autocheckpoint` | Default (`1000` pages) | `8000` pages (`~32 MiB`, `:256`) |
| `temp_store` | Default | `MEMORY` (`:262`) |
| `cache_size` | Default (`-2000` KiB) | `-32000` (32 MiB, `:263`) |
| `query_only` | `1` on pooled readers (`:571`) | Not set (UI `MirrorSource` also calls `record_play` write on its connection, `mirror/app_side.rs:204`) |
| Prepared stmt cache | rusqlite default (`16`) | `set_prepared_statement_cache_capacity(128)` (`:265`) |
| SQLite version check | `assert_sqlite_version >= 3.43.0` (for FTS5 `contentless_delete=1`, `:209,222-239,484-485`) | None (relies on bundled rusqlite) |
| Parent dir creation | In `Store::open_with` (`lib.rs:85-87`, fails on error) | In `Library::open` (`lib.rs:73-77`, ignores error) |

### 2.2 Migrations and Schema Versioning

- **Flint (`db/mod.rs:206,254-411,486-535`)**:
  - Marker: `PRAGMA user_version` (`SCHEMA_VERSION = 6`). Refuses `current > SCHEMA_VERSION`.
  - Detects legacy v1 (`user_version == 0` with existing `messages` table) via `has_table(c, "messages")`.
  - Runs Rust migration functions `v2..=v6` + idempotent `schema()` (`CREATE TABLE/INDEX IF NOT EXISTS`) inside one `DEFERRED` transaction (`c.transaction()`).
  - Disables `foreign_keys` before transaction when `upgrading`, counts baseline `foreign_key_check` violations before, aborts if `after > orphans_before`, re-enables `foreign_keys = ON` after commit.
  - Runs `maybe_vacuum`: always after a migration that rewrote rows, or on startup if `freelist >= 8 MiB` AND `>= 25%` of file (`:212-214,423-447`).
- **Markify (`db.rs:209-212,270-331`)**:
  - Marker: `schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL)` (`SCHEMA_VERSION = 2`). Refuses `seen > SCHEMA_VERSION`.
  - Lock-free fast path: `applied_version()` reads `sqlite_master` + `MAX(version)` without taking a write lock so opening an up-to-date DB never blocks on an active sync writer (`tests/open_concurrently.rs:54-71`).
  - Pending migrations run inside `TransactionBehavior::Immediate`, double-checking `schema_version(&tx)` so concurrent first-time openers serialize cleanly (`tests/open_concurrently.rs:8-49`).
  - Static SQL batches `&[(i64, &str)]`.

### 2.3 Threading Model and Transactions

- **Flint (`db/mod.rs:467-588`)**:
  - Shared `Arc<Db>` (`Send + Sync`): 1 `Mutex<Connection>` writer + `Mutex<Vec<Connection>>` pool of up to `MAX_IDLE_READERS = 4` `query_only = 1` read connections opened lazily.
  - Helpers: `write(&mut Connection)`, `write_tx(&Transaction)` (DEFERRED), `read(&Connection)`.
  - `Outbox` methods (`outbox.rs:95-96,119-127,137-149,167-170,188-204`) perform local-state mutation and op-enqueue in **separate** `Db` calls (separate transactions — see Bug #6).
- **Markify (`markify-library/src/lib.rs:64-67`, `sync.rs:506+`, `mirror/app_side.rs:73,115-131`)**:
  - `!Sync` `Library { conn: Connection }` — one connection per thread.
  - Sync thread opens its own `Library::open(&path)`; UI wraps one `Library` in `Mutex<Library>` inside `MirrorSource`.
  - Sync commits page-by-page using `self.c.unchecked_transaction()?` (`sync.rs:506,636,...`) so UI reads observe incremental progress and cancellation/crash loses at most one page.

### 2.4 FTS5, Backup, Corruption Handling, and Test Databases

- **FTS5**:
  - **Flint (`db/mod.rs:33-38`, `storage/search.rs:1-104`)**: contentless-delete FTS5 (`content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2'`), maintained manually on every insert/update/delete (`db/messages.rs`, `db/mod.rs:664`). Safe query builder quotes every term, neutralizes FTS operators, supports `"phrase"` and trailing `*` prefix.
  - **Markify (`db.rs:160-197`, `search.rs:1-160`)**: external-content FTS5 (`content='search_docs'`, `prefix='1 2 3'`) kept in sync by SQL triggers + `fts5vocab` + trigram FTS5 (`search_terms_fts`) for typo correction + `search_dirty` batch queue + `rebuild_search_index()`.
- **Backup & Corruption Handling**:
  - **Neither app** uses SQLite online backup, `PRAGMA integrity_check`, or automatic DB rebuild/quarantine on `SQLITE_CORRUPT`. Both refuse newer schema versions (`SchemaTooNew` / `bail!`).
  - Non-SQLite JSON resilience: Markify `recents.rs:188-202` parses item-by-item and resets corrupt files; `covers.rs:84-86` and `pathfinder.rs:191-195` fall back to empty/defaults on unreadable JSON.
- **Temp Databases in Tests**:
  - **Flint (`flint-core/src/tests/mod.rs:29-61`)**: `TestDb { dir: TempDir, store: Arc<Store>, clock: Arc<ManualClock> }` with `PlainSecrets` and `reopen()`. Always file-backed (WAL + reader pool requires a file path, not `:memory:`).
  - **Markify (`markify-library/src/lib.rs:86-91`, `tests/open_concurrently.rs:11`, `mirror/app_side.rs:545`)**: `Library::open_in_memory()` for fast unit/sync/query tests; `tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR"))` / `tempfile::tempdir()` for multi-connection WAL tests.

---

## 3. Classification: SAME / SIMILAR / APP-SPECIFIC

### Networking Concerns

| Concern | Verdict | Evidence & Justification |
|---|---|---|
| Blocking HTTP (`ureq 3`) + bounded body read + `http_status_as_error(false)` | **SIMILAR** | Used in 4 places: `flint/src/http.rs:17-21`, `flint/src/images.rs:116`, `markify-core/src/api/http.rs:32-38`, `markify-lyrics/src/source.rs:157-163`. Differ only in timeouts (`5s/12s`, `15s`, `20s`, `30s`), UA, and body cap (`1/8/16/32 MiB`). `markify-lyrics/src/source.rs:183` already has the right `.take(limit + 1)` check. |
| Async HTTP (`reqwest 0.12`, `rustls`, `http2`) | **APP-SPECIFIC** (optional feature in `kiln-net`) | Only `flint-core/src/lib.rs:219-224` uses `reqwest` directly; Markify's async HTTP is buried inside `librespot-core`. Share only a tiny `reqwest` builder/header helper behind a feature flag if useful, don't force `reqwest` on Markify. |
| `Retry-After` parsing (delta-seconds + HTTP-date) | **SAME** | Needed by Flint `gmail.rs:220` (`flint#3`), Markify `api/http.rs:60-65`, `spclient.rs:110-115`, `markify-lyrics/src/source.rs:180`. Identical RFC 7231 semantics everywhere. |
| Retry & backoff state machine (429 / 5xx / transport / 401-once) | **SIMILAR** | `spclient.rs:137-157`, `pathfinder.rs:254-289`, `gmail.rs:198-226`, `markify-library/src/sync.rs:457-494`, and `outbox.rs:39-49` implement the exact same state machine with different parameters (`attempts`, `base_delay`, `max_wait`, whether transport/401 are retried, optional `cancel` flag). |
| Error classification (Offline / Auth / NotFound / RateLimited / Transient / Permanent) | **SIMILAR** | Flint's `GmailError.status` (`gmail.rs:28-39`, `attachments.rs:273-289`), Markify's `SourceError` (`markify-library/src/source.rs:14-66`), `api::NotFound`/`RateLimited` (`api/mod.rs:48-71`), and `Problem::from_message` (`markify/src/session.rs:449-490`) all classify the same 6 outcomes. |
| Disk-backed URL byte cache + worker pool + dedupe + negative cache | **SIMILAR** | `flint/src/images.rs:1-366` and `markify-core/src/artwork.rs:1-353` explicitly note they have the same shape ("The same shape as Flint's `images.rs`", `artwork.rs:4`): SHA-1 filenames, 8 worker threads, `pending` dedupe, `failed` 60s cooldown, 90% low-water eviction. Differ in 2-tier S3-FIFO + priority/daily budget (Flint) vs 1-tier LRU + decoded-RGBA memory cache (Markify). |
| Small JSON disk caches & atomic saves | **SIMILAR** | `covers.rs:103-114`, `recents.rs:206-217`, `pathfinder.rs:221`, `markify-lyrics/src/source.rs:703-707`, `attachments.rs:250-261` all re-implement atomic write (already in `kiln-core::fs::write_atomic`). TTL/prune logic in `covers.rs` & `lyrics` is small enough to stay local or share a tiny helper later. |
| URL redaction (`strip_query`) & `is_http_url` & query percent-encoding | **SAME** | `markify-core/src/api/http.rs:77-79` & `spclient.rs:187-189` (`split('?')`); `flint/src/http.rs:40-41` & `images.rs:149-152` (`is_web`); `markify-lyrics/src/source.rs:189-198` (`encode`) & `gmail.rs:250-252` (`urlencode`). |
| Token caching + 401 refresh serialization | **SIMILAR** | Flint `RefreshTokenAuth` (`oauth.rs:250-318`, async, 60s slack, `on_rotate`) vs Markify `SessionTokens` (`token.rs:55-115`, sync, 120s slack, Login5/Keymaster fallback). Same cache-with-margin + compare-and-invalidate pattern, different sync/async & backend hooks. |
| OAuth 2.0 PKCE loopback flow | **APP-SPECIFIC** (for now) | Only Flint (`oauth.rs:62-237`) implements it today; Markify reads librespot's `credentials.json`. Keep in `flint-core` until a second app needs browser OAuth. |
| Pagination | **APP-SPECIFIC** | Gmail `pageToken`, spclient protobuf `next_page_token`, playlist `from`+`truncated`, and `markify-library` `PageAt` + `added_at` bisection have genuinely different wire protocols and stop conditions. |
| API protocols, JSON/protobuf schemas, IMAP/SMTP, Connect dealer, Soloist WS, Lyrics Chain | **APP-SPECIFIC** | Domain protocols (`GmailApi`, `imap`, `smtp`, `Spclient`, `Pathfinder`, `connect::Link`, `soloist::client`, `Lrclib`, `Spotify`). |
| GPUI executor bridge (`bg` + `seq` stale-drop + `Notifier` throttle) | **SIMILAR** | Both apps run blocking work on `cx.background_executor().spawn(...)` and update entities via `cx.spawn` + `this.update` + monotonic `seq`. Belongs in `kiln-ui` (or stays small per app), not `kiln-net`. |
| Test fakes (`FakeHttp`) | **SIMILAR** | `markify-lyrics/src/source.rs:766-782` and `flint-core/src/tests/gmail_http_tests.rs:15-82` both mock HTTP responses + record requests. Domain fakes (`FakeGmail`, `FakeSpotify`, `Fixture`) are **APP-SPECIFIC**. |

### Persistence Concerns

| Concern | Verdict | Evidence & Justification |
|---|---|---|
| SQLite crate (`rusqlite 0.41`, `bundled`) | **SAME** | Exact same version and feature in both `Cargo.toml` files. |
| Connection pragmas (`busy_timeout`, `WAL` + busy retry, `foreign_keys`, `journal_size_limit`, optional `synchronous`/`cache_size`/`temp_store`/`wal_autocheckpoint`/`query_only`/`stmt_cache`) | **SIMILAR** | Same core setup (`flint-core/src/db/mod.rs:460-485`, `markify-library/src/db.rs:220-268`), parameterized by config struct so Flint and Markify keep their exact current pragmas initially. |
| `enable_wal` busy-retry loop | **SAME** | `markify-library/src/db.rs:220-239` solves a real SQLite quirk (`PRAGMA journal_mode = WAL` bypasses `busy_timeout`). Strictly better for every app. |
| Migration runner + future-version refusal (`SchemaTooNew`) | **SIMILAR** | Both refuse `found > supported` and run pending steps in one transaction. Differ in marker (`PRAGMA user_version` in Flint vs `schema_migrations` table in Markify), `IMMEDIATE` lock + lock-free fast path (Markify), and `foreign_keys = OFF` + `foreign_key_check` diff + post-rewrite `VACUUM` (Flint). Parameterizable cleanly! |
| Writer mutex + bounded `query_only` reader pool | **SIMILAR** | Flint (`db/mod.rs:467-588`) uses `Pool` (`Mutex<Connection>` writer + up to 4 `query_only` readers). Markify uses 1 `Connection` per thread (`Library`), which can either stay direct via `kiln_sqlite::open` or adopt `Pool` later. Both need `kiln_sqlite::open` + `Pool`. |
| KV table helpers (`config`, `meta`, `sync_state`) | **SAME** | `flint-core/src/db/mod.rs:592-624` (`config`) and `markify-library/src/db.rs:333-377` (`meta`, `sync_state`) run identical `INSERT ... ON CONFLICT(key) DO UPDATE SET value = excluded.value` and `SELECT value ... .optional()` queries. |
| Startup `maybe_vacuum` | **SIMILAR** | Flint (`db/mod.rs:423-447`) reclaims free pages at `>=25%` & `>=8 MiB` or after row-rewriting migration. Opt-in via `VacuumPolicy` in `kiln-sqlite`. |
| Temp DB test harness | **SAME** | Both wrap `tempfile::TempDir` + path + reopen (`flint-core/src/tests/mod.rs:29-61`, `markify-library/tests/open_concurrently.rs:11`). |
| FTS5 schema, maintenance & query parsing | **APP-SPECIFIC** | Flint uses manual contentless-delete FTS5 with quoted phrases; Markify uses trigger-synced external-content FTS5 + `fts5vocab` + trigram typo expansion + boosted ranking. Sharing would force awkward abstractions. |
| Domain tables, zstd body compaction, library sync/bisection | **APP-SPECIFIC** | `flint-core/src/storage/bodies.rs`, `compactor.rs`, `db/messages.rs`, `markify-library/src/store.rs`, `sync.rs`, `queries.rs`. |

---

## 4. Proposed APIs

Both crates live under `crates/` in the Kiln workspace, **must not** use `workspace = true` inheritance (so app workspaces can path-depend on them), and **must not** depend on GPUI.

### 4.1 `kiln-net`

**Dependencies**:
- Always: `kiln-core`, `log`, `sha1`, `http` (types only, optional if we keep header pairs as `&[(&str, &str)]` — simpler without `http`!).
- Feature `ureq` (default): `ureq = "3"`.
- Feature `reqwest` (opt-in, for Flint): `reqwest = { version = "0.12", default-features = false, features = ["json", "rustls-tls", "http2"] }`.
- Feature `testkit` (opt-in): in-memory `FakeHttp`.

#### Module 1: `kiln_net::error`
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Offline,      // DNS, connect, reset, timeout
    Unauthorized, // 401
    Forbidden,    // 403
    NotFound,     // 404, 410
    RateLimited,  // 429
    Transient,    // 408, 5xx
    Client,       // other 4xx
    TooLarge,     // exceeded body byte cap
    Decode,       // JSON/protobuf/UTF-8 parse error
}

#[derive(Debug)]
pub struct NetError {
    pub kind: ErrorKind,
    pub status: Option<u16>,
    pub retry_after: Option<Duration>,
    pub message: String,
    source: Option<Box<dyn std::error::Error + Send + Sync>>,
}
impl NetError {
    pub fn from_status(status: u16, retry_after: Option<Duration>, message: impl Into<String>) -> Self;
    pub fn transport(message: impl Into<String>) -> Self; // kind = Offline, status = None
    pub fn too_large(limit: u64) -> Self;
    pub fn is_transient(&self) -> bool; // Offline | RateLimited | Transient
}
```
*Why*: Eliminates string-scraping (`Problem::from_message`, `live_source::source_error`, `views/lyrics.rs:190`) and gives both apps a typed `retry_after` and `ErrorKind` while mapping 1:1 to Flint's `GmailError` (`status: e.status.unwrap_or(0)`) and Markify's `SourceError`.

#### Module 2: `kiln_net::retry`
```rust
/// Parse RFC 7231 `Retry-After`: delta-seconds ("120") OR HTTP-date ("Wed, 21 Oct 2026 07:28:00 GMT").
/// Returns None if unparseable; past dates clamp to Duration::ZERO.
pub fn parse_retry_after(value: &str, now: SystemTime) -> Option<Duration>;

#[derive(Clone, Debug)]
pub struct RetryPolicy {
    pub max_attempts: u32,             // default: 4 (1 initial + 3 retries)
    pub base_delay: Duration,          // default: 500ms
    pub max_delay: Duration,           // default: 30s
    pub max_retry_after: Duration,     // default: 30s (wait longer -> Step::RateLimited)
    pub retry_transport: bool,         // default: true
    pub retry_401_once: bool,          // default: false (opt-in when caller refreshes token)
    pub retriable_statuses: &'static [u16], // default: &[408, 429, 500, 502, 503, 504]
    pub jitter: bool,                  // default: false (opt-in; off keeps tests & migration deterministic)
}
impl Default for RetryPolicy { ... }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Done,
    Retry(Duration),
    RefreshAuth,                // caller invalidates/refreshes token, then retries
    NotFound,
    RateLimited(Duration),
    Fail,
}

impl RetryPolicy {
    /// `attempt` is 1-based; `status == None` means transport error.
    pub fn next_step(
        &self,
        status: Option<u16>,
        retry_after: Option<Duration>,
        attempt: u32,
        auth_refreshed: bool,
    ) -> Step;

    /// Exponential backoff for `attempt` (0-based retry count), clamped to `max_delay`.
    pub fn backoff(&self, retries: u32) -> Duration;
}

/// Cooperative cancellable sleep (100ms slices when `cancel` is Some), extracted from markify-library.
pub fn sleep_cancellable(d: Duration, cancel: Option<&AtomicBool>) -> Result<(), Cancelled>;
```
*App overrides*:
- Flint `GmailClient` (behaviour-identical phase): `RetryPolicy { max_attempts: 4, base_delay: 1s, max_delay: 4s, retry_transport: false, retry_401_once: true, retriable_statuses: &[429, 500, 502, 503], .. }`, then in the `flint#3` fix step enable `Retry-After` honoring.
- Markify `Spclient`: `RetryPolicy { max_attempts: 4, base_delay: 500ms, max_delay: 8s, max_retry_after: 30s, retry_transport: true, retry_401_once: true, .. }`.
- Markify `markify-library::Syncer`: `max_attempts: opts.max_retries + 1`, `max_retry_after: opts.max_retry_wait`, `sleep_cancellable`.
- `kiln-core::outbox`: uses `RetryPolicy { base_delay: 5s, max_delay: 5m, .. }.backoff(attempts)` + honors `retry_after` if present!

#### Module 3: `kiln_net::http` (blocking, feature `ureq`)
```rust
#[derive(Clone, Debug)]
pub struct HttpConfig {
    pub connect_timeout: Option<Duration>, // default: Some(10s)
    pub timeout: Option<Duration>,         // default: Some(30s)
    pub user_agent: Option<String>,        // default: None
    pub max_body: u64,                     // default: 16 * 1024 * 1024
}
impl Default for HttpConfig { ... }

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub retry_after: Option<Duration>,
    pub body: Vec<u8>,
}

pub trait Http: Send + Sync {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response, NetError>;
}

pub struct UreqClient { /* agent: ureq::Agent, max_body: u64 */ }
impl UreqClient {
    pub fn new(config: HttpConfig) -> Self; // always http_status_as_error(false)
}
impl Http for UreqClient { ... } // reads with .take(max_body + 1) -> Err(NetError::too_large) if > max_body

/// Utilities shared by both apps:
pub fn read_bounded(reader: impl std::io::Read, limit: u64) -> Result<Vec<u8>, NetError>;
pub fn redact_url(url: &str) -> &str;
pub fn is_http_url(url: &str) -> bool;
pub fn percent_encode(s: &str) -> String;
```

#### Module 4: `kiln_net::async_http` (feature `reqwest`, for Flint)
```rust
#[derive(Clone, Debug)]
pub struct AsyncHttpConfig {
    pub connect_timeout: Duration, // default: 20s
    pub timeout: Duration,         // default: 120s
    pub user_agent: String,
}
pub fn build_client(cfg: &AsyncHttpConfig) -> Result<reqwest::Client, NetError>;
pub fn retry_after_from_headers(headers: &reqwest::header::HeaderMap, now: SystemTime) -> Option<Duration>;

/// Token source with compare-and-invalidate semantics (fixes Flint's 401 refresh race).
#[async_trait::async_trait]
pub trait AsyncTokenSource: Send + Sync {
    async fn access_token(&self) -> Result<String, NetError>;
    /// Invalidate only if the cached token still equals `failed_token`.
    async fn invalidate_if(&self, failed_token: &str);
}
```

#### Module 5: `kiln_net::cache::UrlCache` (unifies Flint `images.rs` & Markify `artwork.rs`)
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority { Now, Background }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvictionPolicy {
    /// Single folder, pure LRU (Markify artwork.rs)
    Lru,
    /// Two folders (`new/` + `kept/`): unused prefetches past `unused_grace` evicted first, then LRU (Flint images.rs)
    TwoTier { unused_grace: Duration },
}

pub struct UrlCacheConfig {
    pub dir: PathBuf,
    pub parallel: usize,                      // default: 8
    pub background_parallel: usize,           // default: 3
    pub background_bytes_per_day: Option<u64>,// default: None (Flint: Some(500 MiB))
    pub disk_cap: u64,                        // default: 512 MiB (Flint: 1 GiB)
    pub low_water_fraction: f32,              // default: 0.9
    pub failure_cooldown: Duration,           // default: 60s
    pub eviction: EvictionPolicy,             // default: Lru (Flint: TwoTier { unused_grace: 7d })
    pub http: HttpConfig,                     // default: timeout 20s, max_body 16 MiB
}

/// Optional validation hook before persisting fetched bytes to disk (e.g. verify image header).
pub type FetchFn = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;
pub type ValidateFn = Arc<dyn Fn(&[u8]) -> bool + Send + Sync>;

#[derive(Clone)]
pub struct UrlCache { /* Arc<Inner> */ }

impl UrlCache {
    pub fn open(cfg: UrlCacheConfig) -> Self; // uses UreqClient + is_http_url
    pub fn open_with(cfg: UrlCacheConfig, fetch: FetchFn, validate: Option<ValidateFn>) -> Self;
    /// Non-blocking disk hit (promotes `new/` -> `kept/` in TwoTier mode, touches mtime).
    pub fn get_cached(&self, url: &str) -> Option<Vec<u8>>;
    /// Enqueue at Priority::Now (or attach waiter to in-flight, promoting Background->Now).
    /// `on_done` runs on a worker thread (or immediately if cached/cooling-down).
    pub fn fetch(&self, url: &str, on_done: Box<dyn FnOnce(Option<Vec<u8>>) + Send>);
    /// Enqueue at Priority::Background (skips cached, pending, or within failure_cooldown).
    pub fn prefetch<'a>(&self, urls: impl IntoIterator<Item = &'a str>);
    pub fn background_queued(&self) -> usize;
    pub fn disk_usage(&self) -> (u64, usize);
}
```
*Why this fits both cleanly*:
- Uses `kiln_core::fs::write_atomic` (unique temp filename) instead of shared `tmp/<hash>`.
- Fixes Markify's `prefetch` permanent-failure bug (`failure_cooldown` checked uniformly) AND Markify's captive-portal-HTML-cached-forever bug (via `validate`), AND Flint's `Background→Now` promotion-while-in-flight keeping the file in `kept/`.
- Keeps Markify's RGBA decode + 192 MiB decoded LRU in `markify-core::artwork` (thin wrapper around `UrlCache`), and keeps Flint's `flint_html::Fetcher` + `UnboundedReceiver<()>` in `flint/src/images.rs` (~50 lines instead of 366).

---

### 4.2 `kiln-sqlite`

**Dependencies**: `rusqlite = { version = "0.41", features = ["bundled"] }`, `log`, `serde`, `serde_json` (for `kv::get_json`/`set_json`). Zero GPUI, zero networking, zero Tokio.

```rust
#[derive(Debug)]
pub enum SqliteError {
    Sql(rusqlite::Error),
    Io(std::io::Error),
    SchemaTooNew { found: i64, supported: i64 },
    SqliteTooOld { found: String, required: [u32; 3] },
    ForeignKeyViolations { before: i64, after: i64 },
    Migration(String),
}
pub type Result<T> = std::result::Result<T, SqliteError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Synchronous { Normal, Full }

#[derive(Clone, Debug)]
pub struct SqliteConfig {
    pub busy_timeout: Duration,                // default: 5s
    pub wal: bool,                             // default: true
    pub synchronous: Synchronous,              // default: Normal (Flint sets Full during step 1)
    pub foreign_keys: bool,                    // default: true
    pub journal_size_limit: Option<i64>,       // default: Some(64 * 1024 * 1024)
    pub wal_autocheckpoint: Option<u32>,       // default: None (Markify: Some(8000))
    pub temp_store_memory: bool,               // default: false (Markify: true)
    pub cache_size_kib: Option<i32>,           // default: None (Markify: Some(32_000) -> PRAGMA cache_size = -32000)
    pub stmt_cache_capacity: Option<usize>,    // default: None (Markify: Some(128))
    pub min_sqlite_version: Option<[u32; 3]>,  // default: None (Flint: Some([3, 43, 0]))
    pub create_parent_dirs: bool,              // default: true
}
impl Default for SqliteConfig { ... }

/// Open and configure a single connection (Markify `Library` uses this directly).
/// Uses Markify's busy-retry loop when switching a new file to WAL.
pub fn open_connection(path: &Path, cfg: &SqliteConfig) -> Result<Connection>;
pub fn open_in_memory(cfg: &SqliteConfig) -> Result<Connection>;
pub fn enable_wal(conn: &Connection, timeout: Duration) -> Result<String>;
pub fn assert_sqlite_version(conn: &Connection, min: [u32; 3]) -> Result<()>;
```

#### Migrations (`kiln_sqlite::migrate`)
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionStore {
    /// `PRAGMA user_version` (Flint)
    UserVersion,
    /// `schema_migrations(version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL)` (Markify)
    MigrationsTable,
}

pub enum StepKind<'a> {
    Sql(&'a str),
    /// Returns `true` if rows were rewritten (eligible for post-migration VACUUM).
    Fn(&'a dyn Fn(&Connection) -> std::result::Result<bool, Box<dyn std::error::Error + Send + Sync>>),
}

pub struct Migration<'a> {
    pub version: i64,
    pub step: StepKind<'a>,
}

#[derive(Clone, Debug)]
pub struct VacuumPolicy {
    pub min_free_bytes: i64, // default: 8 MiB
    pub min_free_ratio: f64, // default: 0.25
    pub after_rewrite: bool, // default: true
}

pub struct MigrateOptions<'a> {
    pub store: VersionStore,
    pub target_version: i64,
    /// Optional idempotent DDL run after migrations (Flint's `schema()`).
    pub post_ddl: Option<&'a str>,
    /// Disable `foreign_keys` around upgrade and assert `foreign_key_check` count doesn't grow (Flint).
    pub check_foreign_keys: bool,
    /// Skip opening a write tx when `current == target_version` (Markify fast path).
    pub fast_path_read: bool,
    pub vacuum: Option<VacuumPolicy>,
    pub now_ms: fn() -> i64,
}

pub struct MigrateReport { pub from: i64, pub to: i64, pub rewrote: bool }

/// Runs pending migrations in one `BEGIN IMMEDIATE` transaction (double-checking version under lock).
pub fn migrate(conn: &mut Connection, steps: &[Migration<'_>], opts: &MigrateOptions<'_>) -> Result<MigrateReport>;
pub fn maybe_vacuum(conn: &Connection, policy: &VacuumPolicy, after_rewrite: bool) -> Result<bool>;
pub fn has_table(conn: &Connection, name: &str) -> Result<bool>;
pub fn column_names(conn: &Connection, table: &str) -> Result<Vec<String>>; // PRAGMA table_xinfo
```

#### Writer + Reader Pool (`kiln_sqlite::Pool`)
```rust
pub struct Pool { /* path: Option<PathBuf>, writer: Mutex<Connection>, readers: Mutex<Vec<Connection>>, cfg, max_readers */ }

impl Pool {
    pub fn open(path: &Path, cfg: SqliteConfig, max_readers: usize) -> Result<Self>;
    pub fn open_in_memory(cfg: SqliteConfig) -> Result<Self>; // reads fall back to writer mutex
    pub fn write<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T>;
    pub fn write_tx<T>(&self, f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T>) -> Result<T>;
    pub fn write_tx_immediate<T>(&self, f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T>) -> Result<T>;
    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T>;
}
```

#### KV Helpers (`kiln_sqlite::kv`) & Testkit (`kiln_sqlite::testkit`)
```rust
/// Works on any `(key TEXT PRIMARY KEY, value TEXT NOT NULL)` table (`config`, `meta`, `sync_state`).
pub struct KvTable { table: &'static str }
impl KvTable {
    pub const fn new(table: &'static str) -> Self;
    pub fn get(&self, c: &Connection, key: &str) -> Result<Option<String>>;
    pub fn set(&self, c: &Connection, key: &str, value: &str) -> Result<()>;
    pub fn delete(&self, c: &Connection, key: &str) -> Result<()>;
    pub fn get_json<T: DeserializeOwned>(&self, c: &Connection, key: &str) -> Result<Option<T>>;
    pub fn set_json<T: Serialize>(&self, c: &Connection, key: &str, val: &T) -> Result<()>;
    pub fn list_prefix(&self, c: &Connection, prefix: &str) -> Result<HashMap<String, String>>;
}

// Feature `testkit`:
pub struct TempDb { pub dir: tempfile::TempDir, pub path: PathBuf }
impl TempDb { pub fn new(filename: &str) -> Self; }
```

### 4.3 How `secrets` and `outbox` Fit On Top

```
             ┌──────────────────────────────────────┐
             │  kiln-core (no GPUI, no SQLite/HTTP) │
             │  dirs, fs, time::Clock, log, single, │
             │  secrets (SecretStore + Sealed AEAD) │
             └──────┬───────────────────┬───────────┘
                    │                   │
       ┌────────────▼────────┐   ┌──────▼──────────────┐
       │     kiln-sqlite     │   │      kiln-net       │
       │ open, Pool, migrate │   │ NetError, retry,    │
       │ kv, maybe_vacuum    │   │ UreqClient, UrlCache│
       └────────────┬────────┘   └──────┬──────────────┘
                    │                   │
             ┌──────▼───────────────────▼───────────┐
             │ kiln-outbox (or kiln-sqlite::outbox) │
             │ Durable SQLite intent queue + lanes  │
             │ + RetryPolicy + atomic enqueue_in(tx)│
             └──────────────────────────────────────┘
```

- **Dependency hygiene note**: Putting `outbox` directly inside `kiln-core` without a feature flag would drag `rusqlite` (bundled C SQLite) into every crate that only needs `kiln-core::color` or `kiln-core::dirs`. Put it in either a `kiln-outbox` crate (or `kiln-core` behind an `outbox` feature depending on `kiln-sqlite` + `kiln-net`).
- **Outbox on `kiln-sqlite` + `kiln-net`**:
  - Owns the generic `ops(id, scope, lane, kind, payload, state, attempts, next_attempt_at, last_error, created_at)` table (mapping cleanly onto Flint's existing `ops` table with a `TableSchema` adapter or optional `lane` derived from `kind` so existing Flint DBs need zero migration!).
  - Exposes **`enqueue_in(tx: &rusqlite::Transaction<'_>, ...)`** so callers atomically commit their optimistic local mutation AND enqueue the outbox op in **one SQLite transaction** (closing Flint's crash-between-writes gap in `outbox.rs:95-96`).
  - Uses `kiln_net::retry::RetryPolicy` + `NetError::{is_transient, retry_after}` for deferral scheduling instead of hardcoding `5_000 * 2^attempts`, so a `429 Retry-After: 120` actually defers the op for 120s.
  - Exposes `OpHandler` trait (`async fn execute(&self, op: &Op) -> Result<(), NetError>` + `async fn recover(&self, op: &Op) -> Recovery`) so Flint's send-dedup recovery (`find_by_message_id`) and lane rules (FIFO for `Action`, parallel/independent for `Send`/`Draft`) plug in cleanly.
- **Token storage on `kiln-core::secrets` + `kiln-net`**:
  - `kiln-core::secrets` provides `SecretStore` (`get/set/delete` over OS Keychain + `InMemorySecretStore` for tests) and `Sealed` (AES-256-GCM with random nonce + key from `SecretStore`).
  - **Flint**: `flint-core` keeps its Chromium OSCrypt `v10` codec as a legacy unsealer (`enc:` prefix) while routing Keychain access through `kiln-core::secrets::KeychainStore::new("flint Safe Storage", "flint Key")`. New or rotated tokens can stay `v10` during behaviour-identical migration, then optionally adopt `enc2:` (AES-GCM) later while still reading `enc:` (`v10`) and `plain:`.
  - **Markify**: `markify-core/src/soloist/keychain.rs` shrinks to a thin wrapper over `kiln-core::secrets::KeychainStore::new("markify.soloist-api-key", "soloist")`.
  - **Future OAuth apps**: `kiln-net`'s token refresher takes an `Arc<dyn SecretStore>` (or `on_rotate` closure backed by `Sealed`) so refreshed/rotated tokens persist safely without app boilerplate.

### 4.4 What Must Stay in the Apps

- **Flint (`flint-core`, `flint`)**: `GmailApi` trait & `GmailClient` endpoints, Gmail MIME/RFC5322/attachment parsing, Google OAuth PKCE flow (until a second app needs it), `imap::*` & `smtp::*`, `storage::bodies` (zstd codec + `Compactor`), mail schema & v1–v6 migrations, manual contentless-delete FTS5 & `build_match_expression`, `Outbox` mail-specific handlers, `flint/src/prefetch.rs` (open-probability scoring), `flint/src/http.rs` (GPUI `HttpClient` impl, though its body can delegate to `kiln_net::http::UreqClient`).
- **Markify (`markify-core`, `markify-library`, `markify-lyrics`, `markify`)**: `librespot-core` `Session` & `credentials.json` handling, `Spclient` protobuf endpoints (`collection`, `metadata`, `playlists`, `connect_state`), `SessionTokens` (login5/keymaster), `Pathfinder` GraphQL scraper & parsers, `connect::LiveLink` dealer, `soloist::client` WS, `markify-lyrics` (`Spotify`, `Lrclib`, `Chain`, `same_recording`, `lyricsfile`), `markify-library` schema, incremental/bisection sync, trigram FTS5 search, `MirrorSource` read-through, `ArtStore` GPU `RenderImage`/mosaic/dominant color, `markify/src/prefetch.rs` (hover dwell).

---

## 5. Behaviour-Identical Migration Order & Risks

Each step keeps both apps' external behaviour, tests, and renders identical. Behaviour **fixes** are isolated in explicitly tagged follow-up steps.

1. **Scaffold `crates/kiln-sqlite` (`open_connection`, `enable_wal`, `migrate`, `Pool`, `kv`, `testkit`)**
   - *Risk*: None yet (unused). Ensure no `workspace = true` in `Cargo.toml` and `rusqlite = { version = "0.41", features = ["bundled"] }` matches both lockfiles so only one copy of `libsqlite3-sys` compiles.
2. **Adopt `kiln-sqlite` in `markify-library/src/db.rs` and `lib.rs`**
   - Pass `SqliteConfig` matching Markify's exact pragmas (`synchronous: Normal`, `wal_autocheckpoint: Some(8000)`, `journal_size_limit: Some(64 MiB)`, `temp_store_memory: true`, `cache_size_kib: Some(32_000)`, `stmt_cache_capacity: Some(128)`) and `VersionStore::MigrationsTable` with `fast_path_read: true`.
   - *Risks*:
     - Losing `fast_path_read: true` would regress `tests/open_concurrently.rs::opening_never_waits_on_a_writer`.
     - Losing `BEGIN IMMEDIATE` or `enable_wal` retry would regress `tests/open_concurrently.rs::threads_opening_a_new_file_at_once`.
     - `create_parent_dirs` currently ignores errors in `markify-library/src/lib.rs:75`; make sure error mapping preserves `markify_library::Error::Db` / `SchemaTooNew`.
3. **Adopt `kiln-sqlite` in `flint-core/src/db/mod.rs`**
   - Pass `SqliteConfig` matching Flint's exact pragmas (`synchronous: Full` initially, `min_sqlite_version: Some([3, 43, 0])`, `journal_size_limit: Some(64 MiB)`), `Pool` with `max_readers = 4`, and `VersionStore::UserVersion` with `check_foreign_keys: true`, `post_ddl: Some(&schema())`, `vacuum: Some(VacuumPolicy::default())`.
   - *Risks*:
     - **Pragma drift**: Silently changing Flint from `synchronous = FULL` to `NORMAL` changes crash-durability guarantees (and performance) — keep `Full` here, switch to `Normal` only as a deliberate separate decision.
     - **Reader connection flags**: `Pool` must set `PRAGMA query_only = 1` on readers and `busy_timeout = 5s` + `foreign_keys = ON`.
     - **Migration v1 detection**: Flint treats `user_version == 0` with an existing `messages` table as `upgrading = true` (disabling FK checks during rebuild + running `maybe_vacuum`), whereas a brand-new empty DB runs `schema()` without `VACUUM`. Preserve this exact predicate (`has_table(c, "messages")`) in `MigrateOptions` so `attachment_tests.rs:254` and `storage_tests.rs` pass unchanged.
     - **`BEGIN IMMEDIATE` vs `DEFERRED`**: Upgrading Flint's migration transaction to `IMMEDIATE` is strictly safer for concurrent opens; verify no read-only test opens fail.
4. **Scaffold `crates/kiln-net` (`error`, `retry`, `http` [`ureq`], `async_http` [`reqwest`], `cache::UrlCache`, `testkit`)**
   - *Risk*: Feature-gating `reqwest` off by default is essential so Markify does not pull `reqwest` + `hyper` + `rustls` into its dependency graph (Markify uses `ureq` + `librespot` `native-tls`).
5. **Adopt `kiln-net::http` + `retry` in Markify (`markify-core/src/api/http.rs`, `spclient.rs`, `markify-lyrics/src/source.rs`, `markify-library/src/sync.rs`)**
   - Preserve exact per-site timeouts (`30s` API, `5s/12s` lyrics), exact body caps (`32 MiB`, `1 MiB`), exact `RetryPolicy` counts (`ATTEMPTS = 4` / `max_retries = 5`), and exact error display strings where `Problem::from_message` still parses them.
   - *Risks*:
     - **Silent truncation → error**: Switching `api/http.rs` from `.take(32 MiB)` to `read_bounded` turns silent truncation into `NetError::TooLarge` (strictly better, negligible risk on <32 MiB responses).
     - **HTTP-date `Retry-After`**: Adding HTTP-date parsing alongside integer seconds only activates when a server actually sends a date header (currently ignored).
     - **`Problem::from_message` coupling**: Changing `RateLimited` display format (`"try again in Ns"`) would break `markify/src/session.rs:454` unless `Problem::classify` is updated to downcast `NetError` directly!
6. **Adopt `kiln-net::cache::UrlCache` in Markify (`artwork.rs`) and Flint (`images.rs`)**
   - Markify: `EvictionPolicy::Lru`, `disk_cap = 512 MiB`, `timeout = 20s`, `max_body = 8 MiB`; keep `Artwork`'s `decode` + 192 MiB RGBA memory LRU on top.
   - Flint: `EvictionPolicy::TwoTier { unused_grace: 7d }`, `disk_cap = 1 GiB`, `background_parallel = 3`, `background_bytes_per_day = Some(500 MiB)`, `timeout = 15s`, `max_body = 16 MiB`.
   - *Risks*:
     - Disk cache folder layout MUST remain identical (`<dir>/<sha1>` for Markify, `<dir>/new/<sha1>` + `<dir>/kept/<sha1>` for Flint) so existing user caches aren't orphaned or re-downloaded.
     - Verify `images::fetch` still wakes receivers once per URL and closes the channel after the last URL (Flint's `mailview.rs` relies on stream termination).
7. **Adopt `kiln-net` (`async_http` + `retry`) in Flint (`flint-core/src/lib.rs`, `google/gmail.rs`, `flint/src/http.rs`)**
   - Initially configure `RetryPolicy` to match Flint's current `1s/2s/4s` × 3 retries on `[429, 500, 502, 503]` (`retry_transport: false`), keeping `GmailError` mapping intact.
   - *Risks*:
     - `flint-core/src/tests/gmail_http_tests.rs:168` asserts `started.elapsed() >= 900ms` on a 503 retry — keep `base_delay = 1s` (not 500ms) for `GmailClient`!
     - `flint/src/http.rs` returns HTTP status codes as-is (`http_status_as_error(false)`) — `UreqClient` matches this.
8. **Deliberate behaviour-change / bugfix commits (separate PRs/commits after parity passes)**:
   - Fix `flint#3` (honor `Retry-After` in `GmailClient` and `Outbox`), add `504`/`408` to retriable statuses, fix `RefreshTokenAuth` 401 refresh race (`invalidate_if`), fix `SyncEngine::start_scheduler` not restarting stalled backfill/body fill.
   - Fix Markify `views/lyrics.rs:190` `NOT_FOUND` string mismatch, `artwork.rs:201` prefetch permanent-fail & pre-decode caching, `pathfinder.rs:221` atomic write, `lyrics/source.rs:704` unique tmp name, `app.rs` `_tasks` leak, and `art.rs` unbounded `ArtStore`.
9. **Lift `kiln-outbox` on top of `kiln-sqlite` + `kiln-net`**, migrating `flint-core/src/outbox.rs` and making local-mutation + op-enqueue atomic in one transaction.

---

## 6. Bugs Found

All bugs below were **verified directly by reading the referenced source code**.

| # | Location (`file:line`) | Verified | Failure Scenario |
|---|---|---|---|
| 1 | `Flint/crates/flint-core/src/google/gmail.rs:205-225` (known `flint#3`) | **Verified** | Gmail returns `429 Too Many Requests` with `Retry-After: 60`. `GmailClient::call` never reads `res.headers()`, sleeps fixed `1s`, `2s`, `4s`, hammers Gmail during the rate-limit window, fails all 4 attempts, and `Outbox` (`outbox.rs:550`) then defers for only `5s` (also ignoring `Retry-After`). |
| 2 | `Flint/crates/flint-core/src/google/oauth.rs:288-298` | **Verified** | 6 concurrent `fetch_messages` requests hit `401` on expired token `T0`. Request 1 calls `access_token(true)`, clears `cached`, takes `gate`, refreshes to `T1`, stores `T1`, releases `gate`. Request 2 then enters `access_token(true)` and **unconditionally clears `cached = None` before acquiring `gate`**, wiping out `T1` and forcing a redundant refresh to `T2` — turning 6 concurrent 401s into up to 6 sequential OAuth token refreshes. |
| 3 | `Flint/crates/flint-core/src/sync.rs:720-728` | **Verified** | During initial backfill or phase-2 body fill, laptop sleeps or loses Wi-Fi. `backfill_loop` (`sync.rs:322`) or `body_fill_loop` (`sync.rs:382`) returns `Err`, logs it, drops its `SetGuard`, and exits. The 60s scheduler (`sync.rs:723-727`) only restarts `start_attachment_fill(&a.id)` — it **never** calls `start_backfill` or `start_body_fill`. Backfill/body-fill stays permanently stalled until app restart. |
| 4 | `Flint/crates/flint-core/src/outbox.rs:95-96,119-127,137-149,167-170,188-204` | **Verified** | User archives or sends a message. `apply_action` commits `db.apply_local_action(...)` in transaction 1, then calls `db.enqueue_op(...)` in transaction 2. A crash or disk error between the two leaves local state mutated with no outbox op — the action never reaches Gmail and silently disappears on resync. |
| 5 | `Markify/crates/markify/src/views/lyrics.rs:190-198` | **Verified** | Track has no Spotify lyrics (HTTP 404). `Spclient::send` (`spclient.rs:63`) returns `Err(api::NotFound("/color-lyrics/v2/track/..."))`, whose `Display` (`api/mod.rs:53`) is `"not found: /color-lyrics/v2/track/..."`. `session_lyrics` checks `format!("{e:#}").contains("Requested entity was not found")` — **always false**. Every lyricless track returns `Err` instead of `Ok(None)`, preventing `Cached` (`markify-lyrics/src/source.rs:731-733`) from caching the miss, spamming Spotify + LRCLIB on every play and showing an error instead of "No lyrics". |
| 6 | `Markify/crates/markify-core/src/artwork.rs:201` | **Verified** | Cover URL fails once during a brief offline blip (`state.failed.insert(url, Instant::now())`). Later, `Artwork::prefetch` checks `state.failed.contains_key(url)` without checking `at.elapsed() < RETRY_AFTER` (unlike `get_url` at line 158). That cover is permanently skipped by prefetch for the rest of the process lifetime. |
| 7 | `Markify/crates/markify-core/src/artwork.rs:229,321-323` | **Verified** | Hotel/airport captive portal returns `200 OK` HTML for a cover URL (or a >8 MiB image is silently truncated by `.take(MAX_IMAGE)`). `fetch_loop` calls `inner.store(&h, &bytes)` **before** `decode(&bytes, px)`. The corrupt/HTML bytes are written permanently to disk under the URL's SHA-1; every future `get_url` hits disk, fails `decode()`, and returns `None` forever without evicting or re-fetching. |
| 8 | `Flint/crates/flint/src/images.rs:364`, `Flint/crates/flint/src/http.rs:45`, `Markify/crates/markify-core/src/api/http.rs:69` | **Verified** | `.take(MAX).read_to_end(&mut bytes)` silently truncates bodies larger than the cap instead of reading `MAX + 1` and rejecting. In `flint/src/images.rs:364`, a >16 MiB image is truncated and permanently saved to the disk cache as broken bytes. |
| 9 | `Markify/crates/markify-core/src/api/spclient.rs:89,153` | **Verified** | On HTTP 401, `next_step` retries only if `attempt == 1` (`200ms` sleep), and `Spclient::raw` calls `s.login5().auth_token().await` again without invalidating librespot's cached token (re-sending the same rejected token). Also, if attempt 1 got a `503` (retried) and attempt 2 gets a `401`, `attempt == 1` is false so 401 fails immediately without retrying. |
| 10 | `Markify/crates/markify-core/src/api/pathfinder.rs:221,251` | **Verified** | Line 221 writes `pathfinder.json` non-atomically (`std::fs::write`), risking a truncated JSON file on crash or concurrent refresh. Line 251 uses `?` on `sp.pathfinder_post(...)`, so any transient socket reset/timeout fails Search / Made for You immediately without retry (unlike `spclient.rs`). |
| 11 | `Markify/crates/markify-lyrics/src/source.rs:704-706` | **Verified** | `Cached::write` uses a fixed temp path `path.with_extension("json.tmp")` with no in-flight deduplication. Two concurrent fetches for the same track race on `<track_id>.json.tmp`, risking partial-file rename or `ENOENT`. |
| 12 | `Markify/crates/markify/src/art.rs:38-39,72,109` | **Verified** | `ArtStore.entries` and `ArtStore.colors` grow without bound (no eviction of GPU `RenderImage`s), and `Entry::Failed` is permanent (never cleared after `Artwork`'s 60s `RETRY_AFTER`), so any cover that failed while offline remains permanently blank until restart. |
| 13 | `Markify/crates/markify/src/app.rs:284,596,677,701,858` | **Verified** | Four call sites push one-shot/retry `Task<()>` handles onto `self._tasks` which is never drained (unlike `push_task` at line 1343 which detaches), leaking completed task handles over long sessions. |
| 14 | `Flint/crates/flint-core/src/db/mod.rs:480` | **Verified** | `PRAGMA journal_mode = WAL` runs once without retrying `SQLITE_BUSY`. SQLite does not invoke `busy_timeout` during a `journal_mode` switch (documented and tested in `Markify/crates/markify-library/src/db.rs:216-239`), so an external tool (`xtask`, CLI) opening a newly created Flint DB concurrently can fail immediately with `DatabaseBusy`. |
| 15 | `Flint/crates/flint/src/images.rs:226-233,302` | **Verified** | If a URL is popped from `background_queue` (in flight with local `priority = Priority::Background`) and a render calls `images::fetch` for it before it finishes, `state.pending[url].priority` is upgraded to `Now`, but `fetch_loop` still uses the stale local `priority` and writes it to `new/` (`kept = false`) instead of `kept/` (mitigated on next `read()`, which promotes it). |
