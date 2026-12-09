# verify-kiln-dev-fix: independent check of kiln-dev-fix (9f669cb)

I checked `kiln-dev-fix` at 9f669cb, which is `kiln-dev` plus main 8aeebdf plus four fix
commits (a4e1c4f, 1a986b3, 4bc70f0, 9f669cb). I compared it against main 8aeebdf, using two
detached worktrees and running every app on display :98. The diff against main is 19 files
and touches nothing under `apps/flint`.

**Verdict: MERGE.** Markify is line- and pixel-identical to main on every path I ran. The
earlier review (`verify-kd:docs/audit/verify-kiln-dev.md`) had three findings, and all three
are fixed. render.sh `--stop` never stopped a display it didn't own. What remains is
nits and information.

## Findings

Every finding below is a nit or information. None is blocking.

1. **Nit: on a stale pid, render.sh prints a shell error.**
   - Where: tools/linux-render/render.sh:135,
     `cmd=$(tr '\0' ' ' <"/proc/$1/cmdline" 2>/dev/null)`.
   - Cause: bash applies the input redirect before the `2>/dev/null`, so the error for a
     missing `/proc/<pid>` still reaches stderr.
   - Seen as: `render.sh: line 135: /proc/1047901/cmdline: No such file or directory` on
     `--stop` with a dead pid, and with a pid file that holds `0`.
   - Effect: only the message. The result is still correct ("no Xvfb of ours", file
     removed).
   - Fix: `cmd=$( { tr '\0' ' ' <"/proc/$1/cmdline"; } 2>/dev/null )`.
2. **Nit: `stop_xvfb` can leave the old shared `state/xvfb.pid` behind**
   (render.sh:141-149).
   - When it happens: both the display's own file and the legacy file name the same
     Xvfb. The own file wins, the Xvfb is stopped, and the legacy file stays, now pointing
     at a dead pid (attack case 8).
   - Why it's harmless: every later `--stop` checks the pid before killing anything, so it
     ignores the file.
   - Fix: remove `$legacy` as well whenever its pid equals the one being stopped.
3. **Info: mixed versions.** main's render.sh `--stop` still kills whatever
   `state/xvfb.pid` names, on any display. Case 11: called with `RENDER_DISPLAY=:94`, it
   killed :95's Xvfb.
   - The new render.sh never writes that file. So once this branch lands, an old-version
     `--stop` can only hit an Xvfb that an old-version render.sh started.
   - Until every worktree an agent renders from carries 9f669cb (`folio`, verify worktrees
     cut from old main), `--stop` from those worktrees keeps the old hazard.
   - Worth a line when this merges: "rebase before using `--stop`".
4. **Info: the `--stop` ownership check is a heuristic.** "Ours" means the pid in our file
   is alive and its cmdline contains `Xvfb <display> `. It can't prove that render.sh started
   that process. For a stale pid to fool it, the pid would have to be reused by an Xvfb on
   the same display, which is negligible.
5. **Info, pre-existing, the same on main: at its default 40 pt, `scrollbench` on `liked`
   doesn't finish inside a render.sh run.**
   - Under lavapipe at scale 2, the down-and-back run is up to 300 frames, each a full
     draw.
   - With the default settle, render.sh grabs and kills the app before the bench logs
     anything.
   - With `RENDER_SETTLE_MS=45000`, both binaries still logged nothing and ended rc 8,
     because the window was still changing.
   - `scrollbench:200` (64 frames) finishes and logs on both.
   - Anyone measuring through render.sh should use a coarse step or raise the timeouts.
6. **Info: API notes for Flint or a third app.** None of them blocks this merge.
   - **Scroll target.** `ScrollTarget` (runner.rs:30) takes only a `ScrollHandle`, so an app
     that scrolls with `ListState` or `UniformListScrollHandle` can't use `scrollbench`
     (already noted in the earlier review).
   - **Re-arming steps.** The runner sets `dev.pending = None` once the steps have run
     (runner.rs:110). Any steps a step re-arms are therefore dropped. That is how Flint's
     `reply` works today; docs/kiln-dev-flint.md handles it with the proposed `dev_alias`
     hook and says so.
   - **The `screenshots` feature.** `DevConfig::shot_requested` reads kiln-dev's own
     `screenshots` feature (config.rs:73). An app that forgets to forward
     `kiln-dev/screenshots` from its own `screenshots` feature gets `*_SHOT` silently
     ignored. Markify forwards it.
   - **Frame stats.** They are a thread-local, one-window-per-process global, the same as
     before the move.

## The earlier review's findings, re-checked

| Earlier finding | State at 9f669cb |
|---|---|
| 1. The log target moved to `kiln_dev::…` | **Fixed.** `DevConfig::log_targets("markify::dev", "markify::frame_stats")`. Every runner warning, keys error, shot line, frame-stats line and scrollbench line comes out under the same target as on main (see the log table below). |
| 2. docs/kiln-dev-flint.md: commas, readiness, line count | **Fixed.** 131 lines. Comma splitting has its own section with a `;` separator proposal. The readiness section is accurate against apps/flint/crates/flint/src/dev.rs: steps wait for connected and the list loaded once, `mode:` waits uncapped, the shot waits for `connected()` only, and kiln-dev caps the wait at 2 s. I re-read Flint's dev.rs and found no other inaccuracy. |
| 3. Nits: defaults, unused `window_kind`, misplaced doc comment | **Fixed.** `DevConfig::new` is neutral (1280×800, 500 ms, target `kiln_dev`). Markify's main.rs:56 calls `dev::DEV.window_kind()`, which is the same rule as before. The `scroll_bench` doc comment sits on the fn and `BENCH_FRAMES` has its own. |

## Code read: `main...kiln-dev-fix`

I compared main's dev.rs, frame_stats.rs, app.rs, main.rs and root.rs against kiln-dev
line by line. These are all unchanged from main:
- env names and defaults: 1440×900 and 400 ms, set explicitly;
- `OPEN` treated as unset when blank;
- `BLINK` and `SHOT_NOW` accepted only as exactly "1";
- a bad `SIZE` or `DELAY` falls back to the default;
- step splitting and trimming;
- `wait:` (500 ms when the value isn't a number);
- the `scrollbench` prefix and its argument;
- `quit`;
- the 150 ms pause and the 100 × 20 ms loading poll;
- the shot gating;
- the 200 × 50 ms wait for covers, then the delay, then draw → `render_to_image` → quit;
- the 50 ms pump, only when `SHOT` is set;
- the window kind;
- the frame-stats text.

No Markify `dev_step` arm shadowed `mouse`, `click`, `keys` or `pointer` on main, so moving
those steps ahead of the app's own changes nothing.

The `scrollbench` label is now built in `dev_scroll_target` as `"{route:?}, {rows} rows"`.
That gives the same text as main, read at the same point, after settling. Markify never
reassigns `self.scroll` (app.rs:406), so cloning the handle is equivalent.

Lockfiles only add `kiln-dev` and move `libc` from markify into it. The root lock's extra
`gpui-pre-wgpu` and `image` edges come from kiln-dev's optional `screenshots` feature.

## Checks against main

| Check | kiln-dev-fix 9f669cb | main 8aeebdf |
|---|---|---|
| Markify build / test / clippy (tools/cargo-checks.sh) | 1 warning (`SearchScope::route`, same as main) / 436 passed, 3 ignored / 0 | 1 / 436, 3 / 0 |
| Markify test, first run | 1 failure: `markify-core` `connect::player::tests::shuffle_and_repeat_are_spotifys_and_shown_as_reported` (`set_shuffling_context` vs `set_options`). The run had load average about 10 with another agent's builds. The branch doesn't touch markify-core, and the test passed on rerun, so it is a timing flake | — |
| Flint build / test / clippy | 0 / 333 / 0 | 0 / 333 / 0 |
| crates/ `cargo test --workspace` | 141 passed, 9 ignored | 133 passed, 8 ignored (the difference is kiln-dev's 8 tests and 1 `ignore` doc block) |
| clippy `-D warnings`: crates/ workspace, `-p kiln-dev`, `-p kiln-dev --features screenshots` | 0 / 0 / 0 | workspace: 0 |
| kiln-dev test `--features screenshots`; `cargo doc` | 8 passed, 1 ignored; 0 doc warnings | — |
| baseline.sh, :98 | **16/16 identical** (runs/20261208-024617) | — |

### Log targets (my own harness: logcases.sh)

**Method.**
- Each binary runs through a wrapper that appends its stderr to its own file, so nothing
  depends on the shared `last-run.log`.
- I strip timestamps and replace the numbers in timing lines with N, then compare the
  lines in order and as sorted multisets.
- Every case ran on :98 with `MARKIFY_SIZE=1440x900`.

**Reading the table.** "Dev lines" counts the `markify::dev`, `markify::frame_stats` and
`kiln_dev` lines, given as main / fix. Every row's PNG hash matched between main and fix,
and so did its exit code: rc 0 except `shot-devinfo` (6). The scrollbench rows used
`RENDER_SETTLE_MS=45000`.

| Case | RUST_LOG | Dev lines | Result |
|---|---|---|---|
| repro `album:0,bogus:1,mouse:12` | `markify=debug` | 2/2 | identical |
| repro | `markify::dev=debug` | 2/2 | identical |
| repro | default (`info`) | 2/2 | identical as a multiset; in-order diffs come only from GPUI/zbus startup threads |
| *mine:* `keys:down zzz+ ctrl-,click:abc,click:1x,pointer:x/y,wait,quit:now,menu:0` | `warn,markify::dev=warn` | 4/4 | identical |
| *mine:* `bogus:2,mouse:q,keys:zzz+` | `warn,kiln_dev=debug` | 2/2, all `markify::dev` | identical; kiln-dev itself logs nothing under `kiln_dev` |
| *mine:* `liked,scrollbench:200` | `off,markify::frame_stats=info` | 2/2 | identical |
| *mine:* `liked,scrollbench:200` | `markify=debug` | 2/2 | identical |
| *mine:* `liked,scrollbench:200` | `off,kiln_dev=info` | 0/0 | identical |
| *mine:* `MARKIFY_FRAME_STATS=1`, `liked,scrollbench:400,wait:3000` | `warn,markify::frame_stats=info` | 9/8 frame-stats and scrollbench lines | same target and text; the count of 2 s windows depends on timing |
| *mine:* `MARKIFY_SHOT=/nonexistent-dir/x.png` | `warn,markify::dev=info` | 1/1 | identical: `[ERROR markify::dev] screenshot failed: render_to_image not implemented…` |

### Edge cases from the earlier review, plus two of mine

These ran with the default `RUST_LOG`. For every case the exit code and the log multiset
were the same on main and fix. The PNG hash also matched within each pair, and where the
earlier review recorded a hash, it matches that too:

| Case | rc | PNG |
|---|---|---|
| bad-key | 0 | f0fce9ee35d2 |
| missing-album | 0 | ef53a12fae04 |
| empty-fixture | 0 | 86972dbe5111 |
| quit | 6 | none |
| wait-bad | 0 | a411f6f6fe99 |
| ws-empties | 0 | a411f6f6fe99 |
| pointer-bad | 0 | 66518b91b5f6 |
| recents-other | 0 | 825db2376454 |
| *mine:* `MARKIFY_SIZE=800by600` (falls back to 1440×900) | 0 | 66518b91b5f6 |
| *mine:* `MARKIFY_BLINK=1` on `search` | 8 (caret blinks), both | 825db2376454 |

**click-sp** (`click: 806 x 370`) is the one case that needs a note:
- The first pass differed: main gave 85d6e7a5df80 and fix gave df6b6ecba0e8.
- Over three reruns, both binaries gave df6b, df6b and 85d6, in lock-step.
- So the difference is a settle race, not the branch.

## render.sh attacks

I used a private `KILN_RENDER_HOME`, my own Xvfbs on :94, :95 and :98, and stopattack.sh.

| # | Setup | `--stop` on | Result |
|---|---|---|---|
| 1 | old-style `state/xvfb.pid` holds :98 | :94 (no file of its own) | nothing stopped; legacy file kept |
| 2 | same | no `RENDER_DISPLAY` (:97, idle) | nothing stopped |
| 3 | `xvfb-97.pid` holds :98's pid | default | nothing stopped; file removed as stale |
| 4 | `xvfb-94.pid` holds :95's pid | :94 | nothing stopped; file removed |
| 5 | stale: dead pid | :94 | nothing; file removed (finding 1's message) |
| 6 | reused: a live `sleep` pid | :94 | `sleep` survives; file removed |
| 7 | file holds `0`, `-1`, two pids, two lines, or nothing | :94 | nothing stopped each time (no `kill 0`) |
| 8 | own file and legacy file both hold :94 | :94 | :94 stopped, :95 and :98 untouched; legacy left behind (finding 2) |
| 9 | legacy holds :98 (an old-version start) | :98 | :98 stopped; legacy removed |
| 10 | :95 with no file at all | :95 | nothing |
| 11 | **main's** render.sh, legacy holds :95 | :94 | **:95 killed** (the old behaviour; finding 3) |

Against the real shared state, while another agent's Xvfb ran on :96 and mine (started by
render.sh) ran on :98:
- `--stop` with no `RENDER_DISPLAY`, with `RENDER_DISPLAY=:96` and with `RENDER_DISPLAY=:94`
  each said "no Xvfb of ours", and both Xvfbs survived.
- The baseline run wrote `state/xvfb-98.pid` holding the real Xvfb's pid (1174504). That
  confirms `setsid nohup … &`'s `$!` is the Xvfb itself.

## Files

- Results and scripts: `~/.local/share/kiln-render/verify-kdf/`.
  - Scripts: `logcases.sh`, `stopattack.sh`.
  - Results: `logcases.txt`, `out/` (per-case logs and PNGs), `baseline-fix.log`,
    `main-checks.txt`, and the crates, clippy and test logs.
- The interrupted verifier's leftovers are in `prev-stopped/`. I deleted its two copied
  binaries.
