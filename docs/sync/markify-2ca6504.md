# Markify sync to 2ca6504: classification

Written 2026-12-08 on lemonstuff, before the merge, on branch `markify-2ca6504` from Kiln main
`c2d8928` (which holds upstream `ee8c109`). Upstream `markify/main` is `2ca6504`, 23 commits past
`ee8c109`. **The sync is pinned to `2ca6504`**, not `script/sync markify`, which merges whatever
`markify/main` is when it runs (the ee8c109 sync found upstream moving during the work; §9 of
`markify-ee8c109.md`). **It landed as one squashed commit, not a merge** (§5, owner's decision
after this classification was written): upstream's commits carry Soloist's real device id, and
Kiln is public.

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
2. The merge, pinned: `git merge --no-ff -X subtree=apps/markify 2ca6504` (changed to a squashed
   import, §5), with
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

## 5. As built (2026-12-08, branch `markify-2ca6504`)

The classification above held. Nothing was ported, `crates/` and `apps/flint` are byte-identical
to main, and no sync conflict arose.

### Squashed, with Soloist's real device id replaced (owner's decision)

- **Why:** upstream's commits after ee8c109 (180a74e, 97c59ef, 6840c60, e40accc, 440b5a3, 9191cc0,
  d965292, …) carry the real Spotify Connect device id of the owner's Soloist (a UUID from its
  ready line) in tests, doc comments, ISSUES.md and a report. Kiln main is pushed to a public
  repo, so no commit reachable from it may hold that id, and a merge would bring upstream's
  commits along.
- **How:** `git merge --squash -X subtree=apps/markify 2ca6504` on main, the id replaced in the
  index, then one commit whose only parent is main: `Import markify ee8c109..2ca6504 from github
  main, squashed (23 commits)`. Its message lists the 23 upstream hashes and subjects. Upstream's
  history for the range stays in the markify repo, which is being archived (private). The
  classification, baseline and these notes were replayed on top. The first build of this branch
  was a real merge (`4d2794f`); it and its branch were deleted, and all the checks below were
  re-run on the squashed tree where it could matter (§ Checks).
- **The replacement:** `0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0` (same shape: 8-4-4-4-12 lowercase hex,
  version nibble 4), `0f1e2d3c-…` where upstream abbreviates. 16 occurrences in 6 files:
  `ISSUES.md` (1), `reports/2026-12-06-connect-fixes.md` (3), `markify-core/src/connect/own.rs`
  (2), `connect/player/regressions.rs` (1), `soloist/process.rs` (8, plus the parser table's
  lookalikes: the U+2010 hyphen, the Cyrillic last letter and the fullwidth prefix, rebuilt from
  the new id the same way) and `soloist/speaker.rs` (1). The ready line upstream quotes as the
  owner's (process.rs's `parse_device_id` doc, own.rs's module doc, the report) now says the id
  is made up. No hash of the real id appears upstream: own.rs's `sha1_of_uuid`
  (`8b0a3b9c…d0a1`) was never the real id's SHA-1 (checked), only some 40-hex id that isn't the
  UUID, which is all the test (`the_name_or_a_hash_is_never_ours`) needs, so it means
  the same with the new UUID and stays as upstream wrote it.
- **Kiln vs upstream now:** the 36 files main already differed in, plus these 5 (process.rs was
  already one): 41 files.
- **What this means for later syncs:** Kiln no longer has 2ca6504 (or ee8c109..2ca6504) as an
  ancestor, so `script/sync`'s ancestry check (`HEAD..markify/main`) now lists these 23 commits as
  new, and a plain `script/sync markify` would merge upstream's commits, real id included. Don't
  run it for Markify. Upstream is being archived and Kiln becomes where Markify is developed, so
  that ancestry-based check will be retired (script/sync is left as it is here). Any later import
  from upstream should be squashed the same way, from upstream's tree, with the id checked for.
- **Pending note:** `sync/pending/markify-2ca6504.md` holds the dry-run's list (8 ledger entries,
  10 commits) and is marked resolved, nothing to port, as the 0156e2d and 3072ece notes are. It
  went into the squashed commit.
- **Ledger:** no line changed. The lines for interact.rs, session.rs, app.rs, palette.rs,
  soloist/process.rs, root.rs and dev.rs still describe what moved, and upstream's new code in
  them is the app's ("the rest stays here").
- **Fidelity:** before the id was replaced, the merged `apps/markify` differed from upstream
  2ca6504 in the same 36 files, by the same lines, as main's does from ee8c109 (checked per file
  on the sorted +/− lines). The squashed tree differs from that merge only in the 6 files above.
- **`inert_button(..).opacity(0.35)`** compiled as expected (§0), and the bar's dimmed mute button
  and volume are byte-identical to upstream's build in every settled render below.

### Checks (one cargo at a time, the build prefix from AGENTS.md, `cargo clean -p` of the
workspace's own crates before each worktree)

| | main `c2d8928` | branch | upstream 2ca6504 alone |
|---|---|---|---|
| Markify build `-p markify --features screenshots` | ok, 1 warning (`SearchScope::route`) | same | ok |
| Markify `cargo test --workspace` | 447 passed, 3 ignored (450 listed) | **505 passed, 3 ignored (508 listed)** | 518 passed, 3 ignored (521 listed) |
| Markify `test -p markify --features screenshots layout` | 9 passed | 9 passed | – |
| Markify clippy `--all-targets -D warnings` | clean | clean | – |
| Markify clippy with `markify/screenshots` | only the `route` warning | same | – |
| Flint build (screenshots) / test / clippy `-D warnings` | 0 warnings / 333 / clean | same, identical test list | – |
| crates `test --workspace` (plain and `kiln-dev/screenshots`) | 174 passed, 9 ignored (183 listed) | same, identical test list | – |
| crates clippy `--all-targets -D warnings` (plain and screenshots) | clean | clean | – |

**Every Markify test accounted for (measured lists):** branch 508 = upstream 521 − 19 + 6. The 19
live in `crates/` (6 zoom, 4 row_window, 1 spacer rounding, 5 selection, 2 colour, 1 `nearest`),
the same 19 as at ee8c109. The 6 are Kiln-only (3 hearth theme, 3 soloist keychain), the same 6
as on main. Main → branch is −2 (upstream deleted `engine::tests::no_engine_*` with `NoEngine` in
d1651d8) and +60 (upstream's new tests, the same set by path as upstream's ee8c109 → 2ca6504).
In the source, upstream has 525 test functions (4 more than run on Linux: macOS-only and
feature-gated) and Kiln 512 = 525 − 19 + 6.

Soloist's new tests (keeper, round-four table, the expired path) run fake shell scripts in
`$TMPDIR/markify-soloist-*`, `/bin/sleep` and `/bin/sh`; none starts a real Soloist or reads the
keychain.

### Renders (`RENDER_DISPLAY=:99`)

- `baseline.sh` on the branch: **30/30 identical** (24 Markify, 6 Flint). No Markify screen
  changed, so none was re-recorded.
- The new Connect bar states, rendered from the branch and from upstream 2ca6504 built alone
  (`ref-2ca6504`: main with `apps/markify` replaced by upstream's tree, no `kiln_ui` symbols in its
  binary), `MARKIFY_REMOTE_FIXTURE=…`:

  | Screen | Result |
  |---|---|
  | none, offline-queue (`album:0,queue`), offline 900×600 | identical in all 6 runs (3 per build): **added to the baseline** as `remote-none`, `remote-offline-queue`, `remote-offline-900x600` |
  | paused, offline (Home, 1440×900) | identical first run; then both builds flip between two frames 90 px apart by 1/255 (y 1382–1614, the cards' fade). Renderer noise, left out |
  | offline at `MARKIFY_ZOOM=3` | upstream 6/6 one frame (`ff4d4e6b…`); Kiln 4/6 that frame, 2/6 a frame whose difference is single rows at cover-image edges (sidebar thumbnails, the two Home cards, the bar's thumbnail). The known ≥175% image-edge flicker (the y=1616 row) seen on more covers. 2/6 vs 0/6 isn't significant, and the merged tree carries no Kiln change beyond main's. Left out |
  | here, playing, episode, playing 900×600, playing 300% | never settle (the seek line and elapsed time move). Differences only there and in the cards' playing marks, none in the bar's mute or volume |

- New PNGs staged in `~/.local/share/kiln-render/markify-2ca6504/baseline/markify/` (3 files),
  not the shared store. The manifest rows were checked with `baseline.sh` against that staging
  home (3/3 identical). After the merge, copy them into `~/.local/share/kiln-render/baseline/markify/`
  (docs/baseline/README.md).

### Re-run on the squashed tree (after the id was replaced)

`crates/` and `apps/flint` are byte-identical to main, so their numbers above stand. Markify,
rebuilt from the squashed tree: build ok (the `route` warning), `cargo test --workspace` 505
passed, 3 ignored (508 listed), `layout` 9 passed, clippy `-D warnings` clean, clippy with
screenshots only the `route` warning. `baseline.sh --app markify`: the 24 stored screens and the
3 new ones all identical (the 3 checked against the staged PNGs, as the store doesn't have them
until the merge).

### Deviations from the brief

- Three baseline screens added (not asked for): the only hashed coverage of the bar states this
  sync brought in. The 30 existing screens kept their sha256.
- Upstream's reference was built and its tests run (measured list) although no screen changed,
  for the exact test accounting and the Connect screens.

### Left upstream after 2ca6504 (unmerged branches, out of scope)

`markify/main` is 2ca6504. Branches with commits not in it: `backup/render-38a1412` (16),
`connect-speaker` (11), `remote-playback` (5), `scroll-perf-baseline` (3),
`night/2026-12-05-nowplaying-neon` (2), `wip/connect-fixes-2026-12-08` (1, a WIP backup of
Soloist speaker/tracker changes). Every other upstream branch is contained in 2ca6504
(`connect-fixes` and `connect-round5` were merged into it).
