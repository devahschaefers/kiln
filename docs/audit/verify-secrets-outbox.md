# Verify: secrets-outbox (bb1c8d0, 4dccffc, 1775554)

Verifier branch `verify-so` = `secrets-outbox` + main b69ea21 (clean merge). Linux box (lemonstuff).

## Verdict: MERGE

No behaviour change was found in Flint or Markify. Main and the branch match on the secrets
paths, the ops SQL, the schema and the drain loop. The findings below are design notes and nits
for later steps. None blocks the merge.

## Findings (most severe first)

1. **Design: the Executor has no way to choose a retry time.** At
   `crates/kiln-outbox/src/worker.rs:288`, a transient failure is always deferred to
   `now + backoff.delay_ms(attempts)`.
   - Plan step 9(a) (Retry-After: "defer the op until `now + retry_after`") will need a hook
     here, for example `fn retry_at(&self, &Error) -> Option<i64>` or a transient-with-delay
     outcome.
   - This is not a regression: it matches Flint today. It is still the main gap in making the API
     work for any app.
2. **Design deviation from opus-net §4.3, not a defect.** The plan's `Sealed` was AES-256-GCM
   with `enc2:`. The branch's `Sealed` (`crates/kiln-core/src/secrets.rs:247,295`) is generic over
   an app `Codec` and ships no cipher.
   - Flint uses it correctly with OSCrypt v10.
   - The next user (Markify, or step 9(e)) must write or choose its own AEAD codec. Write that
     down when 9(e) is planned.
3. **Nit: docs/optimistic.md:87 overstates a missing piece.** It lists "an `enqueue` that takes
   the app's transaction" as future work.
   - `Table::enqueue` (`crates/kiln-outbox/src/sql.rs:145`) takes `&Connection`, which a
     `Transaction` derefs to, so kiln-outbox can do this today.
   - The crash gap is in Flint's `Db::enqueue_op` and `apply_local_action`, which run as separate
     writes.
4. **Nit: duplicate method.** `Outbox` has an inherent `changed()`
   (`apps/flint/crates/flint-core/src/outbox.rs:75`) and `Executor::changed()` (`:707`), with
   identical bodies. Harmless.
5. **Pre-existing, not from this branch.**
   - `markify` warns "method `route` is never used". It comes from main (extract-4); this branch
     does not touch `apps/markify/crates/markify`.
   - Two `connect::player` tests failed under load 12: `queue_edits_go_through_set_queue_and_undo`
     timed out, and `shuffle_and_repeat_are_spotifys_and_shown_as_reported` failed an assertion.
     A rerun at load 6 passed 428/428.

## What was checked

**Secrets**, line by line against main's `flint-core/src/secrets.rs` and
`markify-core/src/soloist/keychain.rs`:
- **Keychain calls.** The same `get_generic_password`, `ItemSearchOptions` (generic_password,
  service, `load_data(true)`, `limit(1)`), `set_generic_password` and `delete_generic_password`.
- **Not-found handling.** -25300 is `Ok(None)` on get and on search; other codes are errors.
- **Names.** The service and account strings are unchanged. The fallback to any account (search
  by service alone) runs only after an exact miss, only for Flint (`or_any_account`), and never
  for Markify.
- **When the item is created.** Only on seal (`key(true)`), never on unseal.
- **Caching.**
  - A found key is cached.
  - "No key" (`Some(None)`) is cached only on the create path.
  - A miss or a failure on the read path is not cached.
- **Log lines.** Both texts are unchanged, with target `flint_core::secrets`.
- **Chromium password rule.** 16 random bytes, base64-encoded.
- **Error text.** Display shows the platform's own text (`base::Error`) in both of these:
  - Flint's two warnings;
  - Markify's "couldn't save to/remove it from the Keychain: {e}".
- **Off macOS.** The stub's "no keychain on this platform" matches main's `bail!` text.
- **Plaintext rule.** `Sealed::seal`/`open` are not used by Flint: `seal_with`/`unseal_with` and
  `plain:` stay, so Sealed's no-plaintext rule cannot change Flint (B2 TODO kept).
- **Default dependencies.** kiln-core has none by default (`cargo tree`). `security-framework`
  is optional and macOS-only.

**Outbox**, against main's `outbox.rs` and `db/ops.rs`:
- **SQL.** All 11 statements match main character for character after the table and scope
  substitution: insert, select, delete, delete-many, mark running, defer (`attempts + 1`), fail,
  retry by id and retry all (`state != 'running'`), reset running, and exists. The state strings
  are the same.
- **Backoff.** Same values, with the guard at `attempts >= 16` and `saturating_mul`.
- **Lanes.**
  - FIFO is label actions only, and a head that isn't pending or isn't due blocks it (`break`).
  - Independent ops are skipped one at a time (`continue`).
  - Ops are grouped by account in first-seen order, and accounts that are gone are skipped.
- **Start.** Recovery runs before the first drain; then `kick(0)` and an interval of 10 s with
  the first tick at +10 s (Delay).
- **Kicks and drains.**
  - The debounce is 50 ms.
  - A delayed kick wakes after the delay + 50 ms, but only if the delay is at most 6 polls.
  - A drain asked for during a drain is noted in `queued` and runs as a kick afterwards.
- **UI change notifications.** `changed()` fires after done, defer and fail, as before.
- **Error text and log lines.** Both use `to_string()` and `{:#}`, with the log target
  `flint_core::outbox`.
- **Interrupted-send recovery.**
  - Recovery still goes through `find_by_message_id`.
  - "Not found" and verification errors defer by `delay_ms(0)`, which is 5000 ms as before.
- **`is_transient`.** Unchanged (B4 kept).
- **Lockfile.** Flint's lockfile gains only `kiln-outbox` itself; no new tokio features or
  crates. The crates workspace lock adds `tokio-macros`, which affects only that workspace.
- **Generality.**
  - The API is not shaped around Gmail: scope, lane, view and `recover` are generic.
  - The table, scope column and FK are parameters.
  - There is no app value in non-test code. The defaults (10 s, 50 ms, 5 s–5 min) equal Flint's.
  - The one gap is finding 1.

**Optimistic.** docs/optimistic.md matches Flint's `app.rs`:
- `hidden`, `sweeps`, `RowFilter`, `HIDDEN_PAGES_MAX`, `removes_from`, the
  `landed.is_none_or(|l| seq <= l)` drop, and `thread_action`/`sweep_landed`.
- On failure, Flint logs and reloads, with no failure toast.

Not extracting it is justified: the state lives in FlintApp, it has one user, and it only
removes rows. The one doc inaccuracy is finding 3.

**Ledger.** It has 5 rows, covering each moved unit: flint secrets.rs, markify keychain.rs, flint
outbox.rs, ops.rs, and db/mod.rs SCHEMA_OPS. Each says what moved and what stayed.

## Probes (rerun by the verifier)

- **Secrets, main against the branch: 3283/3283 identical.** Main's file and the branch's were
  compiled side by side.
  - Fixed keys: `enc:` seal output identical byte for byte, both directions of seal/unseal across
    5 passwords × 9 tokens, `plain:`, and 20 edge and error cases. These include bad base64, a
    wrong key, non-v10 data, invalid UTF-8, whitespace, and prefixes in the wrong case.
  - `KeychainSecrets` through the Linux stub (no real keychain): results and log lines.
  - 3000 random sequences (36k `key()` calls) of main's `key()` logic against
    `Sealed::stored(..).or_any_account()` on a fake store, with failures injected into get,
    search and set. Compared per step: the result, the log lines, the store calls in order, and
    the item written.
  - 50 Chromium-rule passwords.
- **Schema and ops rows, main against the branch: identical (520 lines, 269 row snapshots).**
  A temporary integration test in flint-core, removed afterwards, recorded:
  - `sqlite_master`, `index_list`, `foreign_key_list` and `user_version` for a fresh DB, after
    one reopen, after a second reopen, and for a v1 fixture migrated to v6;
  - the raw ops rows (with `typeof`) after every enqueue, mark running, defer (including
    `i64::MIN`), fail, retry by id or all (with running and missing ids), reset running, a list
    with junk rows, delete, delete-many, and the account cascade.

## Check table

| Check | Builder | Verifier (post-merge with b69ea21) |
|---|---|---|
| crates test | 106 passed + 3 ignored; 111 all-features | 118 passed + 6 ignored (main added kiln-ui); all-features ok, rc 0 |
| crates clippy `-D warnings` | clean | clean, with and without `--all-features` |
| clippy aarch64-apple-darwin kiln-core `--all-features` | — | clean (also `--all-targets`) |
| Flint build / test / clippy | 331 | rc 0 / **332** passed / 0 warnings |
| Flint oracles | outbox 46/46, db 20/20 | 46/46, 20/20 (test files unchanged) |
| Markify build / test / clippy | 427 + 3 ignored | rc 0 (1 warning from main) / **428** + 3 ignored (after a quiet rerun) / 0 warnings |
| Token round-trip probe | 145/145 | 3283/3283 (own probe) |
| Schema and ops probe | 227/227 | identical, 520/520 lines (own probe) |
| baseline.sh | 16/16 | 16/16 identical |

## Only a Mac run exercises

These lines compile for aarch64-apple-darwin; it was checked here with clippy and cargo check:
- `crates/kiln-core/src/secrets.rs:179-227`: the `mac` module, with KeychainStore
  get/find_service/set/delete, the `err()` mapping, and -25300.
- `apps/markify/crates/markify-core/src/soloist/keychain.rs:54-67`: the macOS
  `get`/`set`/`delete` wrappers over `KeychainStore`.
- Flint's `KeychainSecrets::default()` over the real `KeychainStore`
  (`apps/flint/crates/flint-core/src/secrets.rs:161-167`).

On a Mac, check:
- An existing Electron-era item is found by service alone.
- A fresh install creates "flint Safe Storage"/"flint Key" on the first sign-in, not on launch.
- Markify's API key round-trips with set/delete.
