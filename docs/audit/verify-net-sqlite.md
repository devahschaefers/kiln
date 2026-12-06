# Verify net-sqlite (kiln-net, kiln-sqlite, steps 1–7)

Verifier: independent review of `net-sqlite` @ 8f93111 (10 commits on e5a112b), merged with
main bdbb6e8 (extract-3) on branch `verify-ns` (clean merge). Nothing fixed; probes were
temporary and reverted.

## Verdict: MERGE

Every probe I ran shows the old and new behaviour are the same. All findings are minor: a
test-robustness fix and some nits. None blocks the merge.

## Findings (most severe first)

1. **Minor (test flake risk): `crates/kiln-sqlite/tests/migrate.rs:64`**
   - What: `threads_opening_a_new_file_at_once` puts its files in `$TMPDIR` via `TempDb::new`.
     Markify's original of this test uses `CARGO_TARGET_TMPDIR` (NVMe).
   - Scenario: on lemonstuff an agent's `$TMPDIR` is on the spinning disk. Under load the
     migrating connection holds the write lock past the 5 s busy timeout, and the others fail
     with "database is locked".
   - Reproduced with the apps' own `Library::open`, 8 threads × 5 rounds:
     - Spinning disk: main failed 14/40 and 14/40; branch failed 7/40 and 21/40.
     - NVMe: 0/40 on both trees.
   - The kiln-sqlite test itself passed, but took 77 s.
   - Fix: `TempDb::new_in(env!("CARGO_TARGET_TMPDIR"), …)`.
   - Pre-existing, not a regression: Markify's first concurrent open has the same limit on a
     slow disk.
2. **Nit: `crates/kiln-net/src/retry.rs:118`**
   - What: `Policy::default()` is Markify spclient's rules: 404/410 → `NotFound`, reauth on
     the first try only, 429 as `RateLimited`. A third app that writes `..Default::default()`
     inherits Spotify-shaped semantics.
   - The design allows it ("default = most common current value"). Flint spells out every
     field. Worth a doc line, or a neutral default later.
3. **Nit, pre-existing: `apps/markify/crates/markify-core/src/soloist/process.rs:783`**
   - What: if the download fails mid-body, a partial `download.tar.gz` stays behind.
   - Old and new behave the same (probe cases "bodystall" and "bodycut": "file created, copy
     Err"). A 4xx/5xx still creates no file in both.
4. **Pre-existing flake (untouched code):
   `soloist::process::tests::a_retry_right_after_a_stuck_state_is_not_lost`**
   - What: failed once under load 17 with `ETXTBSY` (text file busy) on its fake binary, and
     passed on the rerun.
5. **Nit: kiln-net `Config::default().timeout` is 30 s, while ureq's own default is none.**
   - Every adoption spells the field out (the Soloist download passes `None`), so nothing
     changes now. A future caller that relies on "ureq defaults" would get a timeout.

## Old vs new probes

**HTTP** (temporary `kiln-net/examples`, local servers, no real hosts):
- Five sites, each old ureq code next to its new kiln_net code: Web API, lyrics,
  artwork/images, Soloist and Flint's GPUI hook.
- 15 cases each: 200, 404, 429 (`Retry-After:  7 `), 429 with an HTTP-date, 500, global
  timeout, body stall, body cut, redirect, connection refused, DNS (`.invalid`), connect
  timeout (10.255.255.1), `file:`, `data:` and `http://`.
- Each case compares:
  - status, body length and the seconds-only Retry-After;
  - `Option` results;
  - the exact error text each site builds (`GET <redacted>: …`, `reading …`, `GET failed: …`,
    `download …`, `refused non-web URL`);
  - the `{:#}` source chain for the `?`/`into()` paths.
- Result: **75/75 identical, 0 diffs.**
- Implications:
  - Text-matching consumers see the same words: `Problem::from_message` and
    `live_source::source_error`.
  - Downcasts are unaffected: `NotFound`, `RateLimited` and `GmailError` are still made at
    the same places and never wrapped.

**SQLite** (temporary in-crate tests, the same file dropped into main and into verify-ns):
- Flint:
  - Covers writer and reader pragmas (13 each), the full `sqlite_master`, rows and the WAL
    file.
  - Cases: fresh, reopened, a v1 fixture with duplicate headers plus an orphan row and its
    reopen, an empty v1, and a too-new store (error text, and `user_version` left at 7).
  - **1392/1392 lines identical.**
- Markify:
  - Covers pragmas, `sqlite_master` and `schema_migrations` rows.
  - Cases: fresh in a nested folder, reopened, in memory, a v1 store, too new, and 8 threads
    racing.
  - **952/952 identical**, apart from the race line, which is the slow-disk effect in
    finding 1 and also happens on main.

## Semantics checked by reading (beyond the probes)

**Retry**
- The exhaustive oracle tests pass:
  - Markify: every status 0–1000 × attempts (including `u32::MAX`) × Retry-After against
    the old `next_step`;
  - Flint: every status × retries 0–6 × refreshed × Retry-After against the old `call` loop.
- Flint counts tries (`attempts: 4`, with `attempt` 1-based and incremented only on
  `Retry`), so a 401 refresh doesn't use up a retry.
- Markify reauths on the first attempt only, mapped to the 200 ms retry.
- A transport error is not retried (Flint), and its message is kept.
- Retry-After is still seconds-only in both apps.

**SQLite**
- Final pragma state is the same. The order changed: Flint now sets WAL before foreign keys;
  the result is the same.
- Flint keeps DEFERRED, runs `schema()` on every open, turns FKs off with the orphan check,
  and detects v1 by `has_table("messages")`.
- Neither app ever lowers the marker, and Markify writes nothing when the schema is already
  up to date.
- VACUUM is unchanged (keyed off `done.rewrote`).
- Error texts and both migration log lines are kept.
- Markify's WAL retry loop has the same 5 s deadline and 1→50 ms pauses.

**Dependencies**
- One ureq per app (Flint 3.5.1, Markify 3.5.2) and one rusqlite 0.41.1.
- rustls 0.23.46, no TLS change.
- `cargo tree -d` is identical to main for both apps.
- App lockfiles only gain the two path crates.
- kiln-core still has no dependencies by default.

## Deviations from opus-net.md (all justified)

- **Errors:** `Error` shows ureq's own text, not "GET url: kind". This keeps the apps'
  wording, which the design required anyway.
- **`Config::status_as_error`, instead of `Response::ok`:** artwork, images and Soloist keep
  ureq's exact `http status: N`.
- **`stream()` instead of `download_to`.**
- **`Reauth::{Never, FirstAttempt, Once}` plus a `reauthed` argument, instead of
  `reauth_on_401`:** it is needed to express both apps.
- **`Wal::{Off, Set, Retry}`:** Flint keeps `Set`, so it does not gain the retry loop. That
  keeps it more identical than the design asked.
- **Flint stays DEFERRED:** the design proposed IMMEDIATE and flagged it as a risk; DEFERRED
  keeps it identical.
- **No `anyhow` or `thiserror` in the shared crates; typed errors instead.**
- **Deferred to later steps:** the `pool::Db`, `min_sqlite`, `Request/send`, `testing::Canned`
  and `run_blocking`.
- No app values are in the shared crates beyond finding 2.
- The ledger has 13 rows, covering every adopted site.

## Paths only a Mac would exercise

- Nothing in the diff is `cfg(target_os = "macos")`.
- The macOS-only dependency tables in markify-core and flint-core don't name ureq or
  rusqlite, so the Mac build should compile the same code.
- Not exercised here:
  - Soloist `install_official` end to end (real download, `tar`, `verify_signature`). It is
    called only from markify-cli playback.
  - Real HTTPS handshakes (rustls + webpki-roots, unchanged).
  - macOS resolver and socket error wording, for example "nodename nor servname provided",
    against `Problem::from_message`. It passes through unchanged by construction, but it was
    not probed.
  - SQLite on APFS in the real Application Support folders (Flint `synchronous` FULL,
    unchanged).
  - Flint's GPUI image hook inside the Mac app window.

## Checks vs builder's claims

| Check | Builder | Verifier (verify-ns = net-sqlite + main bdbb6e8) |
|---|---|---|
| crates test / clippy `-D warnings` | 71 + 2 ignored / clean | 82 + 3 ignored (includes extract-3's kiln-ui) / clean |
| Flint build / test / clippy | 330 (+1) | 0 warnings / 330 passed / 0 |
| Markify build / test / clippy | 423 + 3 ignored | 1 warning (`SearchScope::route`, also on main) / 424 + 3 ignored (= main per verify-3; one ETXTBSY flake, finding 4) / 0 |
| Pragma and schema probe | identical | identical (Flint 1392 lines; Markify 952 except the race line, see finding 1) |
| HTTP error text | (unit test vs a raw agent) | 75/75 identical, per site |
| `cargo tree -d` | unchanged | unchanged |
| Renders | never 16/16 in one run (load) | **16/16 identical in one run** (load ≈8; run 20261206-064038), rc=0 |
