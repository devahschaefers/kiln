# Markify sync to 2ca6504: classification

Written 2026-12-08 on lemonstuff, before the merge, on branch `markify-2ca6504` from Kiln main
`c2d8928` (which holds upstream `ee8c109`). Upstream `markify/main` is `2ca6504`, 23 commits past
`ee8c109`. **The merge is pinned to `2ca6504`** (`git merge --no-ff -X subtree=apps/markify 2ca6504`),
not `script/sync markify`, which merges whatever `markify/main` is when it runs (the ee8c109 sync
found upstream moving during the work; §9 of `markify-ee8c109.md`).

## 0. Summary

- **Kinds:** 0 need a shared-crate change. 10 touch a ledger path, but only the app's own part
  of it (merge as they are). 6 are app-only on paths the ledger doesn't list (Spotify Connect,
  the engine, clippy fixes). 7 are ISSUES, TODO and reports (one of them also adds a log line in
  `connect/mod.rs`, and d965292 a Soloist parser test in process.rs).
- **`script/sync --dry-run markify` flags 8 ledger entries** (7 files; root.rs twice and app.rs
  twice). For each, the upstream hunks miss the part that moved into `crates/`:

  | Ledger file | Extracted part | What upstream changed instead |
  |---|---|---|
  | `markify/src/interact.rs` (kiln-core::selection) | `nearest()` and its test | `QueueStart::Defer`, `queue_toast`, `play_pause`, `tell_playback_problem` taking `error_as_is`, `set_volume` keeping the speaker's volume, `loaded()` in place of `track.is_some()`, one new test |
  | `markify/src/session.rs` (kiln-core::env) | `env_set` (`env::value`) | per-install Connect controller id (`install_observer_id`), saved speaker volume (`volume_file`/`saved_volume`/`save_volume`), `remove_learned_file()` before Soloist starts |
  | `markify/src/app.rs` (kiln-core::env, kiln-dev::config) | the `MARKIFY_NO_SYNC` read in `start_sync`; the `dev: DevState` field | new fields (`speaker_volume`, `held_back`, `queue_sent`, `queued_note`), volume saved on quit, the queued note in `player_changed`, `send` holding back and counting queue edits, `is_queue_edit` → `Command::is_queue_edit`, `QUEUED_NOTE_WAIT` |
  | `markify/src/views/palette.rs` (kiln-ui::modal) | the panel's ground/border/radius/shadow and the scrim | the Play command's handler is `play_pause` |
  | `markify-core/src/soloist/process.rs` (kiln-net::client) | `install_official`'s download (`kiln_net::Client::stream`) | ready-line-only `parse_device_id` (+ `is_timestamp`, `looks_ready`), `spawn()` retrying ETXTBSY, `EXPIRED` matched exactly, `stop_leftover` before `setup-api-key`, the `Keeper` (a `/bin/sh` that stops Soloist when Markify's pipe closes), the first ready id kept, 7 new tests |
  | `markify/src/views/root.rs` (kiln-ui::shell, kiln-ui::windowing) | `root_frame`, `drag_band`; `RowWindow`/`RowRuns`/`scroll_view`/`rows_height` | the bar: `loaded()`, an "offline" line (`offline_line`), a dimmed inert mute button and volume when playing elsewhere, `play_pause` on the bar's and the sidebar row's play |
  | `markify/src/dev.rs` (kiln-dev) | the env reads, step runner, shots, `zoom:` | doc comment only: `MARKIFY_REMOTE_FIXTURE` gains `offline` and `episode` (read in `elsewhere.rs`, which isn't Kiln's) |

- **Trial merge** (on this branch, aborted): no conflicts, `Cargo.lock` untouched (upstream
  changed no `Cargo.toml`). The merged `apps/markify` differs from upstream `2ca6504` in the same
  36 files as main differs from `ee8c109`, and in each file by exactly the same added/removed
  lines. So the merge carries upstream's change whole and keeps every Kiln edit as it was.
- **One API contact to check at build time, not a port:** `root.rs` now writes
  `inert_button("bar-mute", icon, 32.).opacity(0.35)` and picks between it and
  `transport_button(..).on_click(..)` in an `if`. In Kiln both are `kiln_ui::Button` (so the
  two arms have one type), and `Button: Styled` refines the call site's style over its look
  (`crates/kiln-ui/src/button.rs`, render: "look, then everything wrappers and call sites set"),
  so the opacity applies as it does on upstream's `Div`. No crate change.
- **Flint:** nothing in these commits reaches a shared crate, so `crates/` and `apps/flint` are
  untouched by this sync.

## 1. The 23 commits

Kind: **port** = a shared crate must change; **ledger, app part** = touches a ledger file but not
the extracted code (merge as is); **app** = app-only; **other** = docs, reports, ISSUES.

| # | Commit | Subject (short) | Ledger paths hit | Kind | What to do in Kiln |
|---|---|---|---|---|---|
| 1 | 180a74e | Soloist: id only from its own ready line; two flaky starts | process.rs | ledger, app part | merges (parser, `spawn` ETXTBSY retry, `EXPIRED`; not `install_official`) |
| 2 | d1651d8 | engine: remove dead `backend()` / `NoEngine` | – | app | merges |
| 3 | 97c59ef | Connect: the tester's findings in the controller | interact.rs, session.rs, app.rs, palette.rs, root.rs | ledger, app part | merges (Connect controller, own-device proof, queue, view; app glue listed in §0) |
| 4 | d0b7939 | Dev: offline and episode Connect fixtures | dev.rs | ledger, app part | merges (dev.rs doc lines; `elsewhere.rs` is the app's) |
| 5 | c0fefed | Connect: two clippy fixes | – | app | merges |
| 6 | 6840c60 | Report, screenshots, ISSUES for the Connect fixes | – | other | merges (reports PNGs) |
| 7 | e40accc | Connect: own device only by proof; drop edits against another queue | process.rs | ledger, app part | merges (process.rs: the device-id read; not `install_official`) |
| 8 | aa3e670 | Connect: the player decides play/resume and queue/start before the first cluster | interact.rs, app.rs, palette.rs, root.rs | ledger, app part | merges (`play_pause`, `QueueStart::Defer`) |
| 9 | 8226018 | Connect: clippy (undo key's type; try_update) | – | app | merges (and ISSUES/report) |
| 10 | a174623 | Report and ISSUES: round two | – | other | merges |
| 11 | 440b5a3 | Connect: Soloist's id from its real ready line; queue commands keep their aim | process.rs, session.rs | ledger, app part | merges (session.rs: `remove_learned_file`; not `env_set`) |
| 12 | ca8bc76 | App: queue notes wait for Spotify; every play button resumes like space | interact.rs, app.rs, root.rs | ledger, app part | merges (`queue_toast`, `queued_note`; root.rs bar only) |
| 13 | 5d4e03a | Connect: notice a silent push channel | – | app | merges |
| 14 | 11f90b2 | Report and ISSUES: round three | – | other | merges |
| 15 | 7519253 | Report: offline Play next render | – | other | merges |
| 16 | 9191cc0 | Soloist: own id is the ready line's alone | process.rs | ledger, app part | merges (process.rs: logging the other ids) |
| 17 | f0ee2a1 | Connect: check the channel on demand, with timeout and backoff | – | app | merges (its own backoff in `connect/mod.rs`, not kiln-net's; see §3) |
| 18 | 12d9913 | Report, live check, ISSUES: round four; a log line per check | – | other | merges (one `log::` line in `connect/mod.rs`) |
| 19 | d965292 | Soloist: round-four parser table as a test; report | process.rs | other | merges (test `the_round_four_table`) |
| 20 | 72a6844 | Connect: decide a toggle when pressed | – | app | merges |
| 21 | fef6f01 | ISSUES: round five; rebased hashes | – | other | merges |
| 22 | 11f350d | Soloist: stop a leftover before setup-api-key | process.rs | ledger, app part | merges (`stop_leftover` moves from `run_once` to `supervise`) |
| 23 | 2ca6504 | Soloist: a keeper stops it when Markify ends | process.rs | ledger, app part | merges (`Keeper`, 3 tests) |

Counts, per commit: port 0; ledger, app part 10 (1, 3, 4, 7, 8, 11, 12, 16, 22, 23); app 6
(2, 5, 9, 13, 17, 20); other 7 (6, 10, 14, 15, 18, 19, 21). d965292 touches process.rs (a test
only) and is counted as other.

## 2. Shared crates: what changes

Nothing. Each ledger hit is in the app's own part (§0 table). Flint is untouched.

## 3. Not ported, on purpose (candidates for later, owner's call)

These are new app code that resembles something a shared crate already offers. They stay in the
app as upstream wrote them, because the sync carries upstream's behaviour and a rewrite is not a
port:

- `session.rs` `save_volume` writes the volume file with `std::fs::write` (not atomic).
  `kiln_core::fs::write_atomic` (used by `recents.rs`) would fit. Upstream's
  `connect/link.rs::install_observer_id` already writes a temp file and links it into place.
- `connect/mod.rs`'s channel check has its own timeout thread and doubling backoff (5 s → 60 s).
  `kiln_net::retry::Policy` is a per-request retry for HTTP, not a background reconnect loop, so
  it isn't the same thing.
- `process.rs`'s `Keeper` (a child that dies with its parent) and `spawn` (ETXTBSY retry) are
  process supervision; no shared crate has that yet.

## 4. Plan

1. This document (commit).
2. The merge, pinned: `git merge --no-ff -X subtree=apps/markify 2ca6504`, with
   `sync/pending/markify-2ca6504.md` (the dry-run's list, marked resolved: nothing to port), as
   the 3072ece and 0156e2d syncs did.
3. Ledger: no line moves; the lines for these files stay true. Update the process.rs line only if
   the build shows otherwise.
4. Checks against main, measured the same way: build, test, clippy `-D warnings` in `crates/`
   (also `--features kiln-dev/screenshots`), `apps/flint`, `apps/markify`. Markify tests =
   upstream 2ca6504's set − those in `crates/` + Kiln-only ones.
5. Renders: `baseline.sh` (16 screens) plus the 14 extra Markify screens in
   `docs/baseline/screens.tsv`. Upstream changed the bar (an offline line, `loaded()`, dimmed
   volume when playing elsewhere); the fixture plays locally, so the hashed screens should not
   move. If any does, render upstream 2ca6504 standalone as the reference.
