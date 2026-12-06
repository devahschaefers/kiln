# kiln-net and kiln-sqlite: inventory, API proposal, migration plan (Opus)

Read-only audit of `~/Dev/Flint` @ 616bd22 and `~/Dev/Markify` @ 0156e2d. Every file:line below was read directly. Verdicts: **SAME** = same behaviour in both, **SIMILAR** = can be shared with a parameter or default, **APP** = app-specific.

---

## 0. TL;DR

- **Stacks.** Both apps already use **ureq 3** for plain blocking GETs and **rusqlite 0.41 (bundled)**. Flint's Gmail client is async **reqwest 0.12/rustls**; Markify's Spotify calls go through **librespot's hyper client (native-tls)**. Neither of those two moves into Kiln. kiln-net should wrap ureq only, which adds no new TLS stack.
- **What is really shared.**
  - Net: a configured ureq client that returns statuses as responses (6 hand-built agents today), one Retry-After parser (3 copies today, all seconds-only), and one pure retry decision function (5 different policies today).
  - SQLite: open with pragmas (busy 5 s, FK on, WAL, journal_size_limit 64 MB are the SAME in both), a migration runner (two marker styles), and an IMMEDIATE write transaction.
  - Later in kiln-net: the URL byte cache (Flint images.rs + Markify artwork.rs).
- **What stays in the apps.** Gmail REST + `GmailError` status convention, Google OAuth/PKCE loopback, IMAP/SMTP, librespot spclient/pathfinder/login5, LRCLIB, all schemas and FTS, Markify's text-based `Problem` wording, Flint's VACUUM policy.
- **Bugs found: 9 new.** Two are verified high-value:
  - **B1 (Markify, verified):** every non-404/429 HTTP failure from Markify's own `Spclient` is misread as a *network* error by `live_source::source_error`. It gets retried 5× and then fails the *whole* library sync instead of taking the designed per-playlist fallback.
  - **B2 (Flint, verified code path):** `KeychainSecrets::seal` silently writes the Google refresh token to SQLite **in plaintext** (`plain:`) whenever the keychain lookup errors.
  - The others are covered in §6.
- Both bugs share a root cause with the known lyrics NOT_FOUND bug: **errors classified by matching text.** kiln-net's main job is a typed `Error { kind, status }` so the apps can stop doing that.

---

## 1. Networking inventory

### 1.1 HTTP client construction

| # | Where | Crate | Timeouts | UA | Status handling | Body cap |
|---|---|---|---|---|---|---|
| F1 | `Flint/crates/flint-core/src/lib.rs:219-224` | reqwest 0.12 async, rustls, http2 | connect 20 s, total 120 s | `flint/<ver>` | n/a (caller reads status) | none (`res.text()` gmail.rs:206) |
| F2 | `Flint/crates/flint/src/http.rs:16-21` (GPUI `HttpClient` for mail images, installed `flint/src/main.rs:53`) | ureq 3 | global 20 s | **None** (`user_agent()` returns None, :26-28; ureq default UA) | `http_status_as_error(false)` | 16 MB (:9, :45) |
| F3 | `Flint/crates/flint/src/images.rs:116`, `get()` :358-366 | ureq 3 | global 15 s (:36) | ureq default | status-as-error default (`call().ok()?` then `is_success`) | 16 MB (:38) |
| F4 | `Flint/crates/flint-core/src/imap/conn.rs:25-30,72,92,105,124`; `imap/smtp.rs:13,37` | tokio TCP + tokio-rustls / lettre | connect 20 s, op 120 s, IDLE 4 min; SMTP 60 s | — | — | — |
| M1 | `Markify/crates/markify-core/src/api/http.rs:30-41` (`Ureq`, behind `trait Http` :18-20) | ureq 3 | global 30 s | `Markify/<ver>` | `http_status_as_error(false)` | 32 MB (:23) |
| M2 | `Markify/crates/markify-lyrics/src/source.rs:152-165` (second `Ureq`, second `trait Http` :128-130) | ureq 3 | connect 5 s, global 12 s | none on agent; LRCLIB adds a header (`source.rs:321`, default `"lyrics-client/0.1"` from `markify/src/views/lyrics.rs:211`) | `http_status_as_error(false)` | 1 MB + 1 byte (:136, :183) |
| M3 | `Markify/crates/markify-core/src/artwork.rs:221-231` (`static AGENT`) | ureq 3 | global 20 s | ureq default | status-as-error default | 8 MB |
| M4 | `Markify/crates/markify-core/src/soloist/process.rs:770-773` | `ureq::get` (default agent) | **none** | ureq default | default | none (streams to file) |
| M5 | `Markify/crates/markify-core/src/api/spclient.rs:76-119` + `pathfinder_post` :194-212 | librespot `http_client().request_fut` (hyper, native-tls) | **none** (librespot-core-0.8.0 `http_client.rs` sets no request timeout) | librespot's | statuses returned as responses | none |

Verdict: **SIMILAR** for the six ureq agents (F2, F3, M1–M4). They differ only in timeouts, UA, cap and whether a status counts as an error, so a builder with defaults covers all of them. F1, F4 and M5 are **APP**: different stacks, async, protocol-specific.

### 1.2 Auth

| Concern | Flint | Markify | Verdict |
|---|---|---|---|
| Interactive sign-in | Google OAuth 2.0 for native apps: PKCE S256 (`google/oauth.rs:63-67`), loopback `127.0.0.1:0` listener (:188-190), `prompt=consent` + `access_type=offline` (:72,79), 5 min flow timeout (:23,197), state check (:173), userinfo fetch (:217-227) | None in-app. librespot's cached `credentials.json` made by `librespot --enable-oauth` (`markify-core/src/session.rs:4-7,224-240`) | **APP** now. Flint's PKCE + loopback is generic (only URLs and scopes are Google's), so it is a FUTURE candidate for `kiln-net::oauth` once a second app needs it |
| Token cache + refresh | `RefreshTokenAuth` (`oauth.rs:250-318`): async `TokenSource::access_token(force_refresh)` (:241-244); cached `(token, expiry)`, 60 s slack (:25,282), single-flight `tokio::sync::Mutex` gate (:257,294-298), rotation callback persists the new refresh token (:311-314 → `sync.rs:197-201`) | `SessionTokens` (`markify-core/src/token.rs:55-115`): sync `token()` + `invalidate()` (:27-32), 120 s margin (:24), std `Mutex` held across the fetch (:84-105) so it is single-flight too, falls back between login5 and keymaster (:90-99, :109-114) | **SIMILAR** in shape (cached token + margin + single-flight + "401 → refresh once") but sync vs async and different providers. Don't share yet; at most a `TokenCache<T>` later |
| 401 handling | `gmail.rs:214-219`: refresh once with `access_token(true)`, retry | `spclient.rs:152-153`: retries after 200 ms **without invalidating** (see B5); `pathfinder.rs:269-272`: `tokens.invalidate()` then retry once | **SIMILAR** → `Step::Reauth` in the shared policy |
| Token storage | Refresh token sealed in `accounts.refresh_token` (`db/mod.rs:674-692`) via `SecretBox` (OSCrypt v10, AES-128-CBC, `secrets.rs:1-170`); keychain item "flint Safe Storage" | librespot writes `credentials.json` itself (plain JSON in the support dir; not opened by this audit). Soloist API key is in the Keychain (`markify-core/src/soloist/keychain.rs`) | **APP**. Goes on `kiln-core::secrets` later (§4.3) |

### 1.3 Retry, backoff, 429, Retry-After

| # | Where | Policy |
|---|---|---|
| F-r1 | `flint-core/src/google/gmail.rs:141,189-227` | `RETRIABLE = [429,500,502,503]`; up to 3 retries at 1/2/4 s (`1000 * 2u64.pow(attempt)`, :221); **Retry-After ignored** (flint#3); transport errors are **not** retried (:201-204, status 0 returned at once); 401 → refresh once |
| F-r2 | `flint-core/src/outbox.rs:28-49,548-550` | Durable: `5 s · 2^attempts`, cap 5 min, attempts stored in SQLite (`db/ops.rs:234-242`); transient = status 0, 429 or ≥500 (:47-49); everything else, including non-`GmailError` anyhow errors, is permanent |
| F-r3 | `flint/src/images.rs:45` | A failed image URL is retried after 60 s |
| M-r1 | `markify-core/src/api/spclient.rs:131-157` `next_step()` (pure, unit-tested) | 4 attempts; backoff `500ms << (attempt-1)` (cap shift 4); 429 honours Retry-After, default `backoff*2`; Retry-After > `MAX_WAIT` 30 s or last attempt → `RateLimited(wait)`; 5xx/network retry with `retry_after.unwrap_or(backoff).min(30 s)`; 404/410 → NotFound; 401 once |
| M-r2 | `markify-core/src/api/pathfinder.rs:229-291` | Ad hoc: 429 default 5 s, > 30 s or tries > 4 → `RateLimited`; 5xx `500ms * tries` while tries < 4; transport errors **not** retried (`?` at :251) |
| M-r3 | `markify-lyrics/src/source.rs:314-332` | LRCLIB gate: on 429 sets `wait_until = now + clamp(Retry-After or 60, 1, 3600)` and fails fast until then |
| M-r4 | `markify-library/src/sync.rs:456-494` + `SyncOptions` :77-80,101-102 | Sync-level: `max_retries` 5, `500ms << attempt.min(6)`, Retry-After capped at `max_retry_wait` 60 s, cancellable sleep in 100 ms slices (:444-454). Note that this **stacks on top of** M-r1, so up to 4 × 6 = 24 requests per call |
| M-r5 | `markify-core/src/connect/link.rs:253-258` | Connect writes: no retry ("a command sent twice would act twice", spclient.rs:219); 429 → `RateLimited(Retry-After or 5 s)` |
| M-r6 | `markify-library/src/source.rs:48-56` | `from_status`: 429 → `RateLimited(Retry-After or 1 s)` |

Retry-After parsers: `markify-core/src/api/http.rs:60-65`, `spclient.rs:110-115` and `markify-lyrics/src/source.rs:180` all parse **seconds only**; the HTTP-date form gives `None`. Flint has none.

Verdict: the **decision function** is SIMILAR across all of them. Spclient's `next_step` is the best base: pure and tested. Per-call parameters cover the rest (attempts, base, multiplier, cap, max in-call wait, retriable statuses, honour Retry-After, 401-once). Sleeping stays with the caller (async `tokio::time::sleep` in Flint, blocking/cancellable in Markify). The durable outbox backoff (F-r2) is the same exponential with a different base and cap, so one `Backoff` type serves both. The LRCLIB gate (M-r3) is single-use: **APP** for now.

### 1.4 Pagination

- Flint: Gmail `pageToken`/`nextPageToken` loops (`gmail.rs:338-377`, `:397-425`, `:478-500`). Empty token is treated as the end (`.filter(|t| !t.is_empty())`). There is a 500-per-page dedupe set (:361-371).
- Markify: spclient collection pager tokens (`api/collection.rs:78-81`), playlist `from/length` offsets (`api/playlists.rs:210-226`), resumable `PageAt` cursors persisted in `sync_state` (`markify-library/src/sync.rs:1560-1640`).

Verdict: **APP.** The cursor shapes differ and Markify's is durable and resumable. No shared helper is worth writing.

### 1.5 JSON decoding and error types

- Flint: `serde_json::from_str` on the body text; an empty 2xx body becomes `{}` (`gmail.rs:210-213`). `error_message` extracts Google's `{"error":{"message"}}` (:153-172). One error type, `GmailError { status: u16 (0 = transport), message }` (:28-49). Callers branch on `status` (outbox.rs:47-54; `sync::gmail_status` sync.rs:117-119 downcasts it).
- Markify:
  - `anyhow` everywhere, with two typed markers `api::NotFound` and `api::RateLimited` (`api/mod.rs:47-71`).
  - The library has its own `SourceError` enum (`markify-library/src/source.rs:13-66`). The bridge `live_source::source_error` (`markify/src/mirror/live_source.rs:507-555`) maps **by matching text** ("status code: ", "Requested entity was not found", …).
  - The UI's `Problem::from_message` (`markify/src/session.rs:443-490`) also classifies by lowercase substrings ("429", "401", "dns", "timeout", …).
  - Protobuf plus serde_json `Value` parsing.

Verdict: **APP** for the payload types, but **the error taxonomy should be shared.** Three bugs come from text classification: the known lyrics NOT_FOUND bug, B1 and B6. kiln-net's `Error` should carry `kind` and `status` so apps can downcast instead of grepping.

### 1.6 Caching, ETags, offline, fixtures

- **ETag / If-None-Match / Last-Modified: none in either app** (grep found nothing).
- **URL byte caches:** Flint `images.rs` (1 GB disk, LRU plus prefetch-aware eviction, 8/3 parallel, 500 MB/day background budget, 60 s failure retry, :29-45) and Markify `artwork.rs` (512 MB disk, 192 MB decoded memory, 4 threads, 20 s, 8 MB). These are **SIMILAR**; the prior non-UI audit (opus-nonui.md "url_cache") already covers the differences and Markify's permanent-fail bug. Plan them as kiln-net phase 2.
- **Other caches (APP):** Markify's lyrics disk cache (hit TTL 30 d / miss TTL 1 d, atomic tmp+rename, prune: `markify-lyrics/src/source.rs:509-706`), pathfinder hash file (`pathfinder.rs:174-226`), and Flint attachments on disk (`lib.rs:351-383`).
- **Offline detection:** Flint uses `status == 0` on `GmailError` (`gmail.rs:30`; IMAP and SMTP map onto it, `imap/smtp.rs:17-23`). Markify matches text (`session.rs:473-488`). Both are **SIMILAR in intent**: a typed `ErrorKind::Offline` from ureq errors would serve Markify's ureq paths.
- **Fixtures and fakes:**
  - Flint: a local TCP mock server for the REST client (`flint-core/src/tests/gmail_http_tests.rs:28-60`), an in-memory fake `GmailApi`, `TestDb` (tempdir + `ManualClock` + `PlainSecrets`, `tests/mod.rs:29-60`).
  - Markify: `FakeHttp`/`Canned` implementing the lyrics `Http` trait (`markify-lyrics/src/source.rs:771`, `tests/shapes/mod.rs:30`); `FakeSpotify`/`FakeSource`/`FakeClient` (`markify-library/src/fake.rs:646-962`); `Fixture` core source (`markify-core/src/fixture.rs:295`); `StaticApi` (`markify-library/tests/fixtures_sync.rs:10`).
  - Verdict **SIMILAR**: both inject a trait at the transport seam. kiln-net should ship `trait Get` plus a `testing::Canned` responder so the apps' fakes can converge.

### 1.7 Rate limiting, cancellation, GPUI executor

- **Client-side rate limiting:**
  - Flint: concurrency caps (`BACKFILL_CONCURRENCY` sync.rs:66, `LIST_ATTACHMENTS_CONCURRENCY` 6 gmail.rs:544, images 8/3 plus a daily byte budget).
  - Markify: the LRCLIB gate, art 4 threads, pathfinder refresh at most every 10 min (`pathfinder.rs:44,210-217`).
  - Verdict **APP** (values are domain-tuned).
- **Cancellation:**
  - Flint: none for HTTP. GPUI tasks call `Engine::block_on` (`lib.rs:255-257`), and dropping the GPUI task doesn't cancel the tokio future. The OAuth flow has a 5 min timeout.
  - Markify: `AtomicBool cancel` checked between pages and inside sleeps (`markify/src/mirror/app_side.rs:39-44,65-79`; `sync.rs:437-454`); seq/generation guards in the UI.
  - Verdict **SIMILAR**: a `Cancel` token (`Arc<AtomicBool>`) accepted by the blocking retry driver is enough.
- **Executor model:**
  - Flint: `App::bg` → `cx.background_spawn(work(&engine))` → `Engine::block_on` on a 4-worker tokio runtime `flint-engine` (`flint/src/app.rs:385-418`, `flint-core/src/lib.rs:211-216`). Long blocks happen: `add_account` holds a GPUI background thread for up to the 5 min OAuth timeout (`lib.rs:324-327`). The GPUI image client spawns one OS thread per request (`flint/src/http.rs:38`).
  - Markify: `cx.background_executor().spawn` running blocking calls (e.g. `markify/src/app.rs:446`); librespot on a 2-worker runtime with `Session::block_on` (`markify-core/src/session.rs:121-122,173-175`); a dedicated `library-sync` thread (`app_side.rs:69-91`).
  - Verdict **SIMILAR** ("blocking work off the main thread, result back via `this.update`"). That belongs in kiln-ui/kiln-core task helpers, not kiln-net. kiln-net should stay **blocking and executor-agnostic**.

---

## 2. Persistence inventory

| Concern | Flint (`flint-core`) | Markify (`markify-library`) | Verdict |
|---|---|---|---|
| Crate | rusqlite 0.41 bundled (`flint-core/Cargo.toml`) | rusqlite 0.41 bundled | **SAME** |
| Open | `Connection::open` then `configure` (`db/mod.rs:460-464,478-479`); `create_dir_all` parent (`lib.rs:84-89`) | `create_dir_all` (errors ignored), `Connection::open`, `configure(conn, true)` (`lib.rs:71-83`) | **SAME** shape |
| busy_timeout | 5 s (`db/mod.rs:219,461`) | 5 s (`db.rs:244`) | **SAME** |
| foreign_keys | ON (`db/mod.rs:462`) | ON (`db.rs:261`) | **SAME** |
| journal_mode | `PRAGMA journal_mode = WAL`, result ignored, no BUSY retry (`db/mod.rs:480`) | `enable_wal`: read mode first, retry BUSY with 1→50 ms pauses up to 5 s, warn if not WAL (`db.rs:220-250`) | **SIMILAR**: Markify's is a strict superset (harmless for Flint's single opener) |
| journal_size_limit | 64 MB (`db/mod.rs:483`) | 64 MB (`db.rs:257`) | **SAME** |
| synchronous | default (FULL in WAL) | NORMAL (`db.rs:255`) | **SIMILAR**: parameter; Flint must keep FULL for identity |
| wal_autocheckpoint / temp_store / cache_size / stmt cache | defaults | 8000 / MEMORY / −32000 / 128 (`db.rs:256,262-265`) | **SIMILAR**: parameter |
| Min SQLite | 3.43.0 check for FTS5 `contentless_delete` (`db/mod.rs:208-239,484-485`) | none (uses FTS5 trigram and fts5vocab, `db.rs:189-191`) | **SIMILAR**: `min_version: Option<(u32,u32,u32)>` |
| Schema marker | `PRAGMA user_version` = 6 (`db/mod.rs:206,486,521-523`) | `schema_migrations(version, applied_at)` table (`db.rs:270-331`) | **SIMILAR**: both styles must stay (changing a marker is a data migration) |
| Migration form | Rust fns per version, each idempotent by inspecting columns, returning "rewrote rows?" (`db/mod.rs:254-411`); then **every open** runs `schema()` CREATE-IF-NOT-EXISTS in the same tx (:513) | Numbered SQL batches (`db.rs:209`) | **SIMILAR**: `Step::Sql` / `Step::Rust` |
| Migration tx | `c.transaction()` (DEFERRED) on the single writer (:509); FK OFF before and orphan count compared (:502-519); never lowers marker (:520-523); refuses newer (:489-494); VACUUM after rewrite (:423-447,535) | `BEGIN IMMEDIATE`, re-reads version under the lock so concurrent openers don't double-migrate (`db.rs:286-323`); refuses newer (:293-312); no write when up to date (:299-301) | **SIMILAR**. Shared runner: IMMEDIATE, refuse-newer, optional FK-off + orphan guard, optional `ensure` DDL |
| Threading | One writer `Mutex<Connection>` plus up to 4 idle `query_only` readers opened lazily (`db/mod.rs:216-217,466-588`) | `Library` is `!Sync`, "one per thread" (`lib.rs:64-67`): UI keeps `Mutex<Library>` (`app_side.rs:115-131`), sync thread opens its own (`app_side.rs:73`). **Two writer connections** | **SIMILAR in intent** (WAL, UI reads never wait), different structure. Flint's pool is what the outbox needs |
| Transactions | `write_tx` = deferred tx on the writer mutex (`db/mod.rs:560-566`). Safe because there is only one writer | `unchecked_transaction()` (deferred) everywhere (`sync.rs:506,636,…`; `lib.rs:140,158`; `record_play` sync.rs:1798). **Unsafe with two writers** (B3) | **SIMILAR** → shared `write_tx` must be IMMEDIATE |
| FTS | Contentless FTS5 `messages_fts` maintained by hand (`db/mod.rs:33-38`, reindex in migrate_v3 :312-331) | External-content FTS5 with triggers, vocab and trigram typo index (`db.rs:160-197`) | **APP** |
| Backup | none | none | — (FUTURE: `VACUUM INTO`/online backup) |
| Corruption | none: open error bubbles up; no `integrity_check`/`quick_check` anywhere (grep) | none | — (FUTURE) |
| Vacuum | Startup VACUUM after rewrite or ≥25 % and ≥8 MB free (`db/mod.rs:211-214,423-447`) | none | **APP** (Flint) for now |
| Key-value | `config` table (`db/mod.rs:40-44,590-…`) | `meta` and `sync_state` tables with JSON values (`db.rs:22-23,333-…`) | **SIMILAR** but tiny; not worth sharing now |
| Tests | `TestDb` with `tempfile::TempDir`, reopen helper (`tests/mod.rs:29-60`); `Connection::open_in_memory` in `ids.rs:252` | `open_in_memory` (`lib.rs:86-91`); `tempdir_in(CARGO_TARGET_TMPDIR)`; concurrency test of 8 threads × 15 rounds opening a new file (`tests/open_concurrently.rs`) | **SIMILAR**: move the concurrency test into kiln-sqlite |

---

## 3. SAME / SIMILAR / APP: the lines that decide it

- **SAME pragmas.** Flint `db/mod.rs:461-462,480,483`:
  `c.busy_timeout(BUSY_TIMEOUT)?; c.execute_batch("PRAGMA foreign_keys = ON")?;` … `PRAGMA journal_mode = WAL` … `PRAGMA journal_size_limit = 67108864`.
  Markify `db.rs:244,247,254-261`: `conn.busy_timeout(Duration::from_secs(5))?` … `enable_wal(conn)?` … `PRAGMA journal_size_limit = 67108864;` … `PRAGMA foreign_keys = ON;`.
  Same four values. **Order differs:** Flint sets FK before WAL, Markify after. The order doesn't change behaviour, but keep each app's order in its adapter anyway, since the cost is zero.
- **SIMILAR retry.** Flint `gmail.rs:220-223`, `if RETRIABLE.contains(&status) && attempt < 3 { sleep(1000 * 2^attempt) }`, versus Markify `spclient.rs:144-154`, `Some(429) => { let wait = retry_after.unwrap_or(backoff * 2); if last || wait > MAX_WAIT { RateLimited } else { Retry(wait) } }`. Same skeleton; differences are attempts (4 vs 4 total), base (1 s vs 0.5 s), Retry-After (ignored vs honoured), transport retry (no vs yes) and 404 handling.
- **SIMILAR ureq agents.** `api/http.rs:32-36` (`timeout_global(30s) .http_status_as_error(false) .user_agent("Markify/…")`), `markify-lyrics/src/source.rs:157-161` (`timeout_connect(5s) .timeout_global(12s) .http_status_as_error(false)`) and `flint/src/http.rs:17-19` (`timeout_global(20s) .http_status_as_error(false)`) are three builders on one pattern.
- **APP: Gmail error convention.** `gmail.rs:7-9`: "Errors are GmailError with the HTTP status (0 for transport errors), because callers branch on it: 404 means gone (or history expired), 429 and 5xx are transient." The outbox, IMAP and SMTP all speak this convention (`imap/smtp.rs:17-23` maps SMTP codes onto it). Keep it; let kiln-net's `Error` convert into it.
- **APP: Markify transport discipline.** `api/http.rs:1-2`: "GET only, so the client can't change anything on Spotify's side even by mistake". `spclient.rs:215-232` allows `connect_state` as the only write. kiln-net must not force a POST-capable API on Markify's `Http` seam. Markify keeps its own GET-only trait and implements it over `kiln_net::Client`.

---

## 4. Proposed API

Rules: no GPUI, no tokio, blocking. Shared crates use no `workspace = true` (they are path deps of the app workspaces; LEAD-PLAN). Each knob defaults to the most common current value. Apps override per call site.

### 4.1 `kiln-net` (deps: `ureq = "3"`, `httpdate = "1"`, `anyhow`, `log`)

```rust
// kiln_net::client
#[derive(Clone, Debug)]
pub struct Config {
    pub timeout: Option<Duration>,          // default Some(30 s)   (Markify M1; Flint F2 = 20 s, F3 = 15 s, M2 = 12 s, M3 = 20 s)
    pub connect_timeout: Option<Duration>,  // default None        (M2 = 5 s)
    pub max_body: u64,                      // default 32 MiB      (F2/F3 16 MiB, M2 1 MiB + 1, M3 8 MiB)
    pub user_agent: Option<String>,         // default None = ureq's own UA (keeps F2/F3/M2/M3 identical); M1 passes "Markify/<ver>"
    pub web_only: bool,                     // default true: refuse non-http(s) URLs (Flint http.rs:40-41 behaviour; fixes Markify artwork accepting other schemes)
}
impl Default for Config { … }

#[derive(Clone)]
pub struct Client { agent: ureq::Agent, cfg: Config }
impl Client {
    pub fn new(cfg: Config) -> Client;               // agent built with http_status_as_error(false): statuses are responses
    pub fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response, Error>;
    pub fn send(&self, req: Request<'_>) -> Result<Response, Error>; // method + body, for future apps; Markify never calls it
    pub fn download_to(&self, url: &str, dest: &mut dyn std::io::Write) -> Result<u64, Error>; // streams, no max_body (soloist M4)
}

pub struct Request<'a> { pub method: Method, pub url: &'a str, pub headers: &'a [(&'a str, &'a str)], pub body: &'a [u8] }

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub retry_after: Option<Duration>,  // parsed by kiln_net::retry_after::parse (seconds and HTTP-date)
    pub body: Vec<u8>,
    pub truncated: bool,                // body hit max_body (lyrics' "one byte past the limit" rule becomes a flag)
}
impl Response { pub fn is_success(&self) -> bool; pub fn ok(self) -> Result<Vec<u8>, Error>; /* non-2xx → Error::Status */ }

// kiln_net::error
#[derive(Debug)]
pub struct Error { pub kind: ErrorKind, pub status: Option<u16>, pub retry_after: Option<Duration>, pub url: String /* redacted */, source: Option<Box<dyn std::error::Error + Send + Sync>> }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind { Offline /* DNS, refused, unreachable, reset */, Timeout, Tls, Refused /* non-web URL */, Status /* non-2xx via .ok() */, Body /* read failed */, Other }
impl Error {
    pub fn is_transient(&self) -> bool;     // Offline | Timeout | Status 408/429/5xx
    pub fn status_of(e: &anyhow::Error) -> Option<u16>; // downcast helper: what Markify's text matching should become
}
impl std::fmt::Display for Error { /* "GET <redacted url>: <kind/status>" , no query string */ }

pub fn redact(url: &str) -> &str;           // from markify api/http.rs:77-79

// kiln_net::retry_after
pub fn parse(value: &str, now: std::time::SystemTime) -> Option<Duration>; // "120" or "Wed, 21 Oct 2015 07:28:00 GMT"; past dates → Some(0)

// kiln_net::retry   (pure; the caller sleeps, async or blocking)
#[derive(Clone, Copy, Debug)]
pub enum Outcome { Status(u16), Transport }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step { Done, Retry(Duration), Reauth, NotFound, RateLimited(Duration), GiveUp }
#[derive(Clone, Copy, Debug)]
pub struct Backoff { pub base: Duration, pub factor: u32, pub cap: Duration }
impl Backoff { pub fn delay(&self, attempt: u32) -> Duration; } // base·factor^attempt, saturating, ≤ cap
#[derive(Clone, Debug)]
pub struct Policy {
    pub attempts: u32,                 // total tries; default 4
    pub backoff: Backoff,              // default 500 ms ×2, cap 8 s   (Markify spclient)
    pub retry_statuses: &'static [u16],// default 5xx via `retry_5xx: true` + this extra list; Flint passes [429,500,502,503] with retry_5xx=false
    pub retry_5xx: bool,               // default true
    pub retry_transport: bool,         // default true (Flint gmail passes false to stay identical)
    pub honor_retry_after: bool,       // default true (Flint passes false until the flint#3 fix step)
    pub max_wait: Duration,            // default 30 s: a longer Retry-After → RateLimited, not slept through
    pub rate_limit_default: Option<Duration>, // 429 without header: None = backoff·2 (spclient), Some(5 s) = pathfinder/link
    pub not_found: &'static [u16],     // default [404, 410]; Flint passes [] (404 is the caller's business)
    pub reauth_on_401: bool,           // default true: first 401 → Step::Reauth
}
impl Default for Policy { … }
impl Policy {
    pub fn step(&self, attempt: u32 /* 1-based */, outcome: Outcome, retry_after: Option<Duration>) -> Step;
    pub fn run_blocking<T>(&self, cancel: Option<&AtomicBool>,
                           mut attempt_fn: impl FnMut(u32) -> Result<(Outcome, Option<Duration>, T), Error>,
                           on_reauth: impl FnMut()) -> Result<T, Error>; // sleeps in ≤100 ms slices so cancel is prompt
}

// kiln_net::testing (feature "testing")
pub trait Get: Send + Sync { fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response, Error>; }
impl Get for Client { … }
pub struct Canned { /* url-prefix → queue of (status, headers, body) ; records requests */ }
```

**How apps override.** Construct `Config`/`Policy` per call site with struct-update syntax, e.g. `Policy { attempts: 4, backoff: Backoff { base: 1.s(), factor: 2, cap: 4.s() }, retry_5xx: false, retry_statuses: &[429,500,502,503], retry_transport: false, honor_retry_after: false, not_found: &[], ..Default::default() }` reproduces Flint `gmail.rs:220-223` exactly. App types wrap the shared ones: Markify's `api::http::Http` trait stays the seam and gets one impl over `kiln_net::Client`; Flint's `GmailError::from(kiln_net::Error)` maps `Offline/Timeout → 0`.

**Phase 2 in kiln-net (separate step, not "minimal now"):** `url_cache::UrlCache` merging Flint `images.rs` and Markify `artwork.rs` (design in opus-nonui.md). Its fetch function is a `Client`. Neither the decode layer nor GPUI goes in.

**Not in kiln-net now:** an async/reqwest client (Flint only), OAuth/PKCE loopback (Flint only; FUTURE `kiln-net::oauth` with `run_loopback_flow(cfg: OAuthEndpoints, open: impl Fn(&str))`), a `TokenCache` (sync vs async differ), the LRCLIB-style `Gate` (Markify only), the GPUI `HttpClient` bridge (Flint only; would live in kiln-ui if Markify ever renders remote images through GPUI).

### 4.2 `kiln-sqlite` (deps: `rusqlite = { version = "0.41", features = ["bundled"] }`, `anyhow`, `log`, `thiserror`; `tempfile` behind `testing`)

```rust
// kiln_sqlite::open
#[derive(Clone, Debug)]
pub struct Options {
    pub busy_timeout: Duration,               // default 5 s            (SAME in both)
    pub wal: bool,                            // default true            (with Markify's BUSY-retry switch)
    pub foreign_keys: bool,                   // default true            (SAME)
    pub journal_size_limit: Option<i64>,      // default Some(64 MiB)    (SAME)
    pub synchronous: Option<Synchronous>,     // default Some(Normal); Flint passes None (keeps FULL)
    pub wal_autocheckpoint: Option<u32>,      // default None; Markify passes Some(8000)
    pub temp_store_memory: bool,              // default false; Markify true
    pub cache_kib: Option<i64>,               // default None; Markify Some(32000)
    pub statement_cache: Option<usize>,       // default None (rusqlite's 16); Markify Some(128)
    pub min_sqlite: Option<(u32, u32, u32)>,  // default None; Flint Some((3,43,0))
    pub create_parent_dir: bool,              // default true
}
pub enum Synchronous { Off, Normal, Full }
pub fn open(path: &Path, o: &Options) -> anyhow::Result<Connection>;   // returns the journal mode warning via log, like Markify
pub fn open_in_memory(o: &Options) -> anyhow::Result<Connection>;      // skips WAL/journal pragmas (Markify configure(conn,false))
pub fn configure(c: &Connection, o: &Options, file_backed: bool) -> anyhow::Result<()>; // for apps that open themselves

// kiln_sqlite::migrate
pub enum Marker { UserVersion, Table(&'static str) /* "schema_migrations" */ }
pub enum Step { Sql(&'static str), Rust(fn(&Transaction<'_>) -> anyhow::Result<bool /* rewrote rows */>) }
pub struct Migrations<'a> {
    pub marker: Marker,
    pub steps: &'a [(i64, Step)],                 // versions ascending; SCHEMA_VERSION = last
    pub ensure: Option<&'a str>,                  // idempotent DDL run in the same tx on every *upgrade*; Flint passes schema() AND sets `ensure_every_open`
    pub ensure_every_open: bool,                  // Flint today runs schema() on every open (db/mod.rs:513); default false
    pub fk_off_with_orphan_check: bool,           // Flint: FK OFF before the tx, compare foreign_key_check counts, refuse if it grew
    pub is_existing: Option<fn(&Connection) -> anyhow::Result<bool>>, // Flint: has_table("messages") (v1 had no marker); default: version > 0
    pub app_name: &'a str,                        // for "written by a newer <app>" message
}
#[derive(Debug)] pub struct Migrated { pub from: i64, pub to: i64, pub rewrote: bool, pub elapsed: Duration }
#[derive(Debug, thiserror::Error)] pub enum MigrateError { TooNew { found: i64, supported: i64 }, Orphans { before: i64, after: i64 }, Sql(#[from] rusqlite::Error), Step(anyhow::Error) }
pub fn migrate(c: &mut Connection, m: &Migrations) -> Result<Migrated, MigrateError>;
// Behaviour: read version without a write lock; == latest and !ensure_every_open → return; else BEGIN IMMEDIATE,
// re-read under the lock (Markify's concurrency rule), refuse newer, run steps > current, write marker
// (UserVersion: never lowered; Table: one row per version with applied_at), commit, restore FK.

// kiln_sqlite::tx
pub fn write_tx<T>(c: &Connection, f: impl FnOnce(&Transaction<'_>) -> anyhow::Result<T>) -> anyhow::Result<T>; // BEGIN IMMEDIATE

// kiln_sqlite::pool  (Flint's model; what the outbox needs)
pub struct Db { /* path, writer: Mutex<Connection>, readers: Mutex<Vec<Connection>>, opts */ }
impl Db {
    pub fn open(path: &Path, o: &Options, m: &Migrations) -> anyhow::Result<(Db, Migrated)>;
    pub fn write<T>(&self, f: impl FnOnce(&mut Connection) -> anyhow::Result<T>) -> anyhow::Result<T>;
    pub fn write_tx<T>(&self, f: impl FnOnce(&Transaction<'_>) -> anyhow::Result<T>) -> anyhow::Result<T>; // IMMEDIATE
    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> anyhow::Result<T>) -> anyhow::Result<T>;          // query_only reader, ≤ max_idle_readers kept
    pub fn max_idle_readers(self, n: usize) -> Db;  // default 4 (Flint)
    pub fn path(&self) -> &Path;
}

// kiln_sqlite::maint
pub fn sqlite_version_at_least(c: &Connection, min: (u32,u32,u32)) -> anyhow::Result<()>; // Flint assert_sqlite_version
pub fn foreign_key_violations(c: &Connection) -> anyhow::Result<i64>;
pub fn has_table(c: &Connection, name: &str) -> anyhow::Result<bool>;
pub fn column_names(c: &Connection, table: &str) -> anyhow::Result<Vec<String>>; // table_xinfo (includes generated)

// kiln_sqlite::testing (feature "testing")
pub struct TempDb { pub dir: tempfile::TempDir, pub path: PathBuf }
pub fn temp_db(name: &str) -> TempDb;
```

**Stays in the apps:** every schema (Flint's v2–v6 steps, Markify's V1/V2 SQL), FTS DDL and query building, Flint's VACUUM policy (`maybe_vacuum`; becomes a 5-line call after `Migrated.rewrote`), body codecs, `config`/`meta`/`sync_state` KV helpers, Markify's per-thread `Library` (it can keep calling `kiln_sqlite::open` + `migrate`; adopting `Db` is optional and a behaviour change).

### 4.3 How `secrets` and `outbox` sit on top

```
kiln-core (no deps beyond std/serde/log)
  ├─ secrets::{SecretStore trait, KeychainStore (macOS), MemoryStore, Sealed (AES-256-GCM)}   [planned]
kiln-net   (ureq)            ── no dependency on secrets
kiln-sqlite (rusqlite)
  └─ outbox  (feature "outbox"; or crate kiln-outbox = kiln-sqlite + kiln-net::retry::Backoff)
kiln-ui::optimistic           ── overlays keyed by op id, reads outbox events
```

- **Token storage needs secrets, not kiln-net.**
  - Flint's `RefreshTokenAuth` keeps its `on_rotate` callback (`oauth.rs:246-249,311-314`). The callback writes through `Db` + a `SecretBox`.
  - Port the `SecretBox` to `kiln_core::secrets` in two layers. First, `KeychainSecrets::key()` (`secrets.rs:131-160`) becomes `SecretStore::get/set("flint Safe Storage","flint Key")` with the service-only fallback kept as a Flint-side lookup. Second, the OSCrypt v10 codec stays in flint-core for legacy rows.
  - New rows are written as `Sealed` (`enc2:` prefix). The read path accepts `enc:`, `plain:` and `enc2:`. Writing `enc2:` is a behaviour change, so it gets its own step.
  - **`Sealed::seal` must return `Result` and never fall back to plaintext** (see B2).
  - Markify's soloist key (`soloist/keychain.rs`) maps 1:1 onto `SecretStore`. librespot's `credentials.json` stays as it is (librespot reads the file itself).
- **The outbox needs kiln-sqlite (Db + IMMEDIATE tx + migrations) and kiln-net's `Backoff`.**
  - The generic parts of `flint-core/src/outbox.rs` + `db/ops.rs`: the ops table, enqueue, list_due, mark_running, defer (attempts+1, next_attempt_at), fail (park), retry, discard, reset_running-on-start, lanes (one strict FIFO lane per scope vs independent lanes, `outbox.rs:497-515`), the drain loop with `draining/queued` flags (:460-471), kick with delay (:442-457) and the poll interval.
  - The app supplies `trait Executor { type Payload: Serialize + DeserializeOwned; fn lane(&Payload) -> Lane; async fn run(&self, scope, &Payload, attempts) -> Result<(), OpError>; async fn recover(&self, op) -> Recovery /* for non-idempotent ops: Flint's send checks find_by_message_id, outbox.rs:385-439 */ }`, with `OpError::{Transient, Permanent, Gone}`.
  - **The table must stay byte-identical to Flint's** (`db/mod.rs:181-194`: `ops(id, account_id … REFERENCES accounts(id) ON DELETE CASCADE, kind, payload, state, attempts, next_attempt_at, last_error, created_at)` + `idx_ops_due`). So the outbox exports `fn ddl(table: &str, scope_col: &str, scope_fk: Option<&str>) -> String`, and the **app embeds it in its own migrations** (no second marker in one file).
  - The async drain loop needs a runtime handle. Keep the loop generic over a `Spawner` trait (Flint passes its tokio `Handle`) so kiln-sqlite itself takes no tokio dependency.

---

## 5. Migration order (each step behaviour-identical) and its risks

Each step: Flint and Markify both build, `cargo test` green, clippy clean, renders unchanged (LEAD-PLAN). Steps 1–7 are pure refactors. Steps marked **FIX** change behaviour on purpose and are labelled as such.

1. **kiln-net skeleton: `retry_after::parse`, `retry::{Policy, Step, Backoff}`, `redact`, `Error`.** No call sites change. Port spclient's `next_step` unit tests (`spclient.rs:238-…`) verbatim against `Policy::default()`.
   *Risk:* `Policy::default()` must reproduce `next_step` exactly, including `500ms << min(attempt-1, 4)`, `backoff*2` for a 429 without header, 401 only on attempt 1, and `Some(500..=599) | None if !last`. Test every (status, attempt) pair 1..=5 against the old function before deleting it.
2. **Markify spclient adopts `Policy` (`spclient.rs:48-73,137-157`).** `next_step` becomes `POLICY.step`.
   *Risks:* the 401 arm returns `Step::Reauth` and the spclient driver must sleep 200 ms there to stay identical (today it is `Retry(200ms)`); NotFound must still produce `api::NotFound` with the stripped endpoint. Keep the **seconds-only** Retry-After parse in `response()` (:110-115) in this step. Switching to the shared parser also accepts HTTP-dates, which is a behaviour change, so it gets its own step (step 9).
3. **Markify ureq agents → `kiln_net::Client`** (`api/http.rs`, lyrics `source.rs:152-185`, `artwork.rs:221-231`, `soloist/process.rs:770-773`). Each keeps its trait and seam (`Http` with `bearer`, lyrics `Http` with `retry_after: Option<u64>`) and maps from `Response`.
   *Risks:*
   - **timeouts:** carry each value (30 s; 5 s connect + 12 s; 20 s; none for soloist — use `download_to` with `timeout: None`).
   - **caps:** the lyrics "+1 byte" rule must stay (pass `max_body = MAX_BODY + 1`, or use `truncated`).
   - **status-as-error:** artwork and soloist today use ureq's default (`http_status_as_error(true)`). With the shared client they get a `Response` and must check `is_success()` themselves, or soloist would write an HTML error page to `download.tar.gz`.
   - **UA:** artwork and lyrics send ureq's default UA today, so `user_agent: None` must leave ureq's default untouched.
   - **`web_only`:** artwork currently accepts non-http schemes. Pass `web_only: false` in this step and flip it in a FIX step.
   - **Error text:** messages change from `"GET {url}: {e}"` to kiln-net's Display. `Problem::from_message` and `live_source::source_error` match on text, so diff their unit tests (`session.rs:866-880`, `live_source.rs:1098-1142`) and keep words like "timed out" and "dns" in the Display, or B6 behaviour shifts.
4. **Flint ureq agents → `kiln_net::Client`** (`flint/src/http.rs`, `images.rs:116,358-366`).
   *Risks:* the GPUI `HttpClient` returns any status (`http_status_as_error(false)`); `images::get` needs `is_success`. The 20 s and 15 s timeouts and the 16 MB caps stay. `user_agent()` on the GPUI trait stays `None`.
5. **Flint Gmail `call` uses `Policy::step` (`gmail.rs:189-227`)** with the Flint parameters from §4.1: `retry_transport=false`, `honor_retry_after=false`, statuses `[429,500,502,503]`, 3 retries at 1/2/4 s, `not_found=[]`, reauth on first 401. The sleep stays `tokio::time::sleep`.
   *Risks:* the attempt counter semantics (Flint's `attempt < 3` counts *retries*; `Policy.attempts` counts *tries*, so pass 4). The 401 refresh must **not** consume a retry (today `refreshed` and `attempt` are independent). Port `tests/gmail_http_tests.rs` unchanged as the oracle.
6. **kiln-sqlite `open`/`configure` adopted by both** (Flint `configure` + `Db::open` lines 478-485; Markify `db::configure`).
   *Risks:*
   - **pragma differences:** Flint must pass `synchronous: None`, `wal_autocheckpoint: None`, `temp_store_memory: false`, `cache_kib: None`, `statement_cache: None`. Accepting kiln defaults would silently move Flint from FULL to NORMAL durability.
   - Flint gains Markify's WAL BUSY-retry loop. That is harmless because Flint opens before any reader exists.
   - Flint readers keep `query_only = 1` and **don't** set the journal pragmas (`open_reader` :568-573).
   - `create_dir_all`: Markify ignores the error (`lib.rs:75`) while Flint propagates it (`lib.rs:86`). Keep each app's choice via the flag, or Markify starts failing on read-only parents.
7. **kiln-sqlite `migrate` adopted.** Markify: `Marker::Table("schema_migrations")`, `Step::Sql` V1/V2. Flint: `Marker::UserVersion`, `Step::Rust` v2–v6, `ensure_every_open: true` with `schema()`, `fk_off_with_orphan_check: true`, `is_existing: has_table("messages")`.
   *Risks:*
   - **Flint's tx changes from DEFERRED to IMMEDIATE.** Fine with a single writer, but it is a lock-timing change: test with the store open in two processes.
   - Flint today runs `schema()` in a write tx **on every open**. Dropping that would stop repairing missing `IF NOT EXISTS` objects, so keep `ensure_every_open`.
   - Flint's "never lower the marker" and Markify's "no write when up to date" must both hold.
   - VACUUM stays in Flint, keyed off `Migrated.rewrote && upgrading`.
   - Run both apps' DB suites (`flint-core/src/tests/db_tests.rs`, `markify-library/tests/open_concurrently.rs`) plus a Flint v1 fixture → v6.
8. **Outbox extraction** (kiln-sqlite `outbox` + Flint adapter), with Flint's `ops` DDL reproduced verbatim.
   *Risks:*
   - The backoff `5 s·2^n` with `attempts >= 16` saturating to 5 min (`outbox.rs:39-44`) → `Backoff { base: 5 s, factor: 2, cap: 5 min }`. Check the overflow guard.
   - FIFO lane semantics: a deferred head *blocks* its lane (`outbox.rs:497-506`).
   - `recover_interrupted` must run before the first drain (:363-369).
   - `is_transient` treats non-`GmailError` errors as permanent (:47-49); keep that (or fix B4 as its own step).
   - `outbox_tests.rs` (921 lines) is the oracle.
9. **FIX steps (each separate and labelled):**
   - (a) Flint honours Retry-After (flint#3) with `honor_retry_after: true` and `max_wait` 30 s; a longer wait → defer the outbox op until `now + retry_after` instead of `backoff(attempts)`.
   - (b) Accept the HTTP-date Retry-After everywhere.
   - (c) Markify `source_error` uses `kiln_net::Error::status_of` and typed errors (fixes B1, and the lyrics NOT_FOUND bug for free).
   - (d) Markify library writes use `write_tx` IMMEDIATE (B3).
   - (e) `Sealed` with no plaintext fallback (B2).
   - (f) artwork `web_only: true`.
   - (g) timeouts on librespot paths (B7).
10. **Phase 2: `kiln_net::url_cache`** merging images.rs and artwork.rs (M/L; separate design review).

**Cross-cutting risks**
- **TLS:** kiln-net must depend on plain `ureq = "3"` with default features, as both apps do today. Adding `native-tls` or a different rustls provider changes certificate behaviour and Cargo.lock in both apps.
- **Dependency versions:** both lockfiles must resolve kiln-net's ureq to the same 3.x the apps already use, or two ureq copies get compiled. Pin with `ureq = "3"` (no tighter).
- **`anyhow` downcasts:** Flint's `gmail_status` and Markify's `downcast_ref::<NotFound>/<RateLimited>` depend on the concrete error types staying in the chain. Wrapping with `kiln_net::Error` must not hide `GmailError`. Convert at the boundary; never wrap.

---

## 6. Bugs found

"Verified" means the failing path was read end to end in the code. "Plausible" means the code path is real but the outcome depends on timing or server behaviour.

**B1 — Markify: HTTP failures from its own Spclient are classified as network errors, so library sync fails instead of degrading. (Verified)**
- `markify-core/src/api/spclient.rs:65-69` builds `anyhow!("spclient {} {}: HTTP {}", method, endpoint, status)` for any non-retried status (400, 401 on the 2nd try, 403, …) and for 5xx after 4 attempts.
- `markify/src/mirror/live_source.rs:519-547` parses the status only from librespot's wording, `status_code()` = `text.split("status code: ")` (:552-555). So "HTTP 403" yields `None`, none of the `has(...)` phrases match, and the error falls to `_ => SourceError::Network(text)` (:547).
- Network is transient (`markify-library/src/source.rs:41`), so `Syncer::call` retries it 5 more times (`sync.rs:476-485`; for 5xx each retry repeats spclient's own 4 attempts).
- The result is not `NotFound|Forbidden` and not `Http{500..=599}`, so the playlist fallbacks at `sync.rs:1580-1636` never fire and `Err(e) => return Err(e)` (:1637) aborts the whole sync.
- *Failure scenario:* one playlist whose `/playlist/v2/playlist/{id}` returns 403 (the code's own comment at :1584 says Spotify does this for some of its mixes) → about 15.5 s of sleeps → "network: spclient GET …: HTTP 403" → sync Done(Err) on every run, and the rest of the library never refreshes.
- Unit tests only cover librespot's wording (`live_source.rs:1098-1142`).
- Same root cause as the known lyrics NOT_FOUND bug (`markify/src/views/lyrics.rs:190-199`).

**B2 — Flint: the refresh token is silently stored in plaintext when the keychain errors. (Verified code path)**
- `secrets.rs:164-166` `seal` → `seal_with(self.key(true), token)`. `key(true)` returns `None` when `find_password()` returns any error other than item-not-found (`:138-152`; e.g. errSecAuthFailed after a "Deny", or errSecInteractionNotAllowed while locked). `seal_with(None, …)` then writes `plain:<token>` (:66-70).
- The result is persisted by `save_refresh_token` (`db/mod.rs:674-679`), both at sign-in (`sync.rs:221`) and on rotation (`oauth.rs:311-314` → `sync.rs:197-201`).
- `key()` also caches `Some(None)` after a failed create-path lookup (:156-158). The cache is retried on the next `seal`, but not on `unseal` (`key(false)` returns the cached `None` at :133-135), so after one keychain failure every unseal fails with "keychain unavailable" for the rest of the process.
- *Failure scenario:* an ad-hoc-signed rebuild changes the code identity, the user clicks "Deny" on the keychain prompt during sign-in, and the Google refresh token lands in `mail.db` as `plain:…` with only a `log::warn`.

**B3 — Markify: a deferred write transaction can fail with SQLITE_BUSY between two writer connections. (Plausible, timing-dependent; code verified)**
- The UI's `MirrorSource` connection writes `record_play` (`app_side.rs:204` → `sync.rs:1786-1811`) on a background task (`markify/src/app.rs:446`), while the sync thread's own connection runs deferred transactions that **read first**. Example: `index()` `sync.rs:505-510` → `search::reindex` starts with `SELECT … FROM search_dirty` (`search.rs:177-181`) and then upserts.
- In WAL, when another connection commits between a deferred tx's first read and its first write, the upgrade fails with SQLITE_BUSY(_SNAPSHOT) **without** invoking the 5 s busy handler.
- *Failure scenario:* a song starts (record_play commits) while sync is in its index step → "database is locked" → sync ends with Err (it resumes next time, but the user sees a failed sync and boosts are stale). The same risk applies to any `unchecked_transaction` that reads before writing.
- Fix: `BEGIN IMMEDIATE` (kiln_sqlite::write_tx).

**B4 — Flint: a keychain or credential failure permanently parks outbox ops. (Verified)**
- `outbox.rs:584,636`: `(self.api_for)(account_id)?` returns a plain anyhow error for a missing token or an unseal failure (`sync.rs:185-189`; `db/mod.rs:689` → `secrets.rs:76-78`). `is_transient` only treats `GmailError` status 0/429/5xx as transient (:47-49), so `fail_op` parks the op (:562-575) and a queued **send** is marked `Failed`.
- *Failure scenario:* the login keychain is locked at wake → every archive/send queued meanwhile turns into a parked failure the user must retry by hand, although nothing is wrong with the requests.

**B5 — Markify: spclient's 401 retry reuses the same token. (Plausible; strong evidence)**
- `spclient.rs:152-153` retries after 200 ms; `raw()` fetches `s.login5().auth_token()` again (:89). The repo's own `token.rs:111` says "librespot would hand the same token back", and nothing invalidates it.
- *Scenario:* a revoked or expired login5 token produces two identical 401s, then `Fail` ("HTTP 401"), which B1 then turns into Network and 5 more retries.

**B6 — Markify: `Problem::from_message` substring matching can misread IDs. (Plausible, low)**
- `markify/src/session.rs:450-471` lowercases the whole chain (`{e:#}`, :444) and matches `"429"`/`"401"` anywhere, and the chain includes endpoints with Spotify base62 IDs (`spclient.rs:67`, `pathfinder.rs:287`).
- *Scenario:* "spclient GET /playlist/v2/playlist/37i9dQZF1DX4010…: HTTP 500" → shown as "Spotify signed Markify out" with no auto-retry (`retry_in` None for SignedOut, :518).
- The chance per random 22-char ID is about 2e-4, but it is permanent for that playlist.

**B7 — Markify: no timeout on librespot HTTP calls, and token fetch holds a mutex across the network. (Verified: no timeout in code)**
- `spclient.rs:86-103,198-211` → `librespot-core-0.8.0/src/http_client.rs` (no request timeout). `SessionTokens::token` holds `cached` across `block_on` (`token.rs:84-105`).
- *Scenario:* a stalled TCP connection (captive portal, sleep/wake) hangs the calling background thread indefinitely, and every other caller of `token()` blocks behind the mutex. The library sync thread can't be cancelled either, because cancel is only checked between calls (`sync.rs:464`).
- The soloist download has the same issue (`soloist/process.rs:770-773`, default ureq agent with no timeout).

**B8 — Flint: `messages.send` is retried inside `GmailClient::call` with no duplicate check. (Plausible)**
- `gmail.rs:438-441` sends via `call`, which retries 500/502/503 immediately (1 s) (:220-223). The outbox's double-send guard (`find_by_message_id` when `attempts > 0`, `outbox.rs:637-654`) runs only between *outbox* attempts, not between these inner retries.
- *Scenario:* a gateway 502/503 returned after Gmail accepted the message → a second POST within 1 s → the recipient gets the mail twice.
- The outbox guard itself relies on rfc822msgid search, which the code admits lags acceptance (`outbox.rs:417-419`), while the first deferred retry comes only 5 s later (`backoff(0)`).
- Fix: `retry_statuses: []` for non-idempotent calls (per-call policy).

**B9 — Markify: `Pathfinder::refresh` reports "changed" by whole-map inequality. (Verified, low)**
- `pathfinder.rs:222-224` compares the merged map (defaults + saved + extras) with the fresh scrape, so `changed` is nearly always true even when the failing op's hash is unchanged. The "no newer one" bail (:258-260) is then effectively unreachable.
- The query is resent once with the same stale hash. It also writes `pathfinder.json` non-atomically (:221; already known).
- *Scenario:* Spotify retires a query and the web player hasn't shipped a new hash → one wasted round trip plus a less specific error.

Also noted (known, unchanged): Flint ignores Retry-After (flint#3, `gmail.rs:220-223`), Markify's lyrics NOT_FOUND text match (`views/lyrics.rs:190-199`), and the pathfinder.json non-atomic write.

Minor, not counted:
- Flint's OAuth loopback reads each accepted connection with no per-read timeout (`oauth.rs:124-133`). An idle speculative browser connection can stall `await_code` until the browser closes it (bounded by the 5 min flow timeout).
- A forced refresh clears the shared cache before taking the gate (`oauth.rs:289-291`), so two concurrent 401s refresh twice.
