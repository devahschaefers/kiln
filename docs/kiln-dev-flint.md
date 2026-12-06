# Flint on kiln-dev: design note (no code yet)

Status: proposal for the owner. Markify runs on `crates/kiln-dev` since the `kiln-dev` branch.
Flint doesn't. Moving Flint over adds a feature to Flint's dev tooling (multi-step runs and a
pointer), and Flint's GitHub repo is still where Flint is developed, so the owner decides.

## What Flint has today

`apps/flint/crates/flint/src/dev.rs` (127 lines), wired from `app.rs`, `views/root.rs` and the
`screenshots` feature:

- `FLINT_OPEN=<screen>`: **one** screen, **debug builds only** (`cfg!(debug_assertions)` in
  `FlintApp::new`). It runs once the engine is connected and the list has loaded once (for the
  internal `mode:` step: once the opened thread has loaded). Screens: `thread:<n>`, `reply`,
  `reply-full`, `compose`, `draft`, `search:<q>`, `settings`, `menu`, `filter`,
  `folder:<name>`, `group:<category>`, `context`, `keys:<keystrokes>`.
- `FLINT_SHOT=<file.png>` (`--features screenshots`): once `FLINT_OPEN` has run and the engine
  is connected, waits `FLINT_SHOT_DELAY_MS` (1500 ms), calls `window.refresh()` and then
  `render_to_image()`, saves and quits.
- The window is always 1440×900 points, `WindowKind::Normal`. No frame pump, no steady caret.

What it lacks, and what the verifiers worked around (docs/audit/verify-4.md): there is no
pointer. Hover and click states of Flint (`context-hover`, `banner-hover-retry`,
`unpinned-notice`, `strip-hover`, …) were shot by driving the X server with `xdotool` from
`states.sh` after the window appeared, with a 6 s settle and hand-timed sleeps. And
`render_to_image` after `refresh()` reads the scene GPUI last drew, which can be the frame
before the screen changed (the audits' "Flint FLINT_SHOT lacks the draw fix"); Markify draws
first.

## What Flint would gain

1. **Step sequences**: `FLINT_OPEN=thread:0,keys:cmd-= cmd-=,wait:300` instead of one screen.
2. **Pointer steps through GPUI's own dispatch**: `mouse:<x>x<y>`, `click:<x>x<y>`,
   `pointer:<x>/<y>`, in points. The xdotool column of the verify state lists goes away, and
   hover renders stop depending on the settle timing. For example (xdotool coords are window
   pixels at scale 2, so points are half):

   | today (states.tsv, xdotool)            | with kiln-dev                               |
   |----------------------------------------|---------------------------------------------|
   | `context` + `1520,960`                 | `context,mouse:760x480`                     |
   | `context` + `c:1500,700;1584,1704`     | `context,click:750x350,mouse:792x852`       |
   | `folder:pins` + `2478,328;c:2478,328`  | `folder:pins,click:1239x164`                |
   | `list` + `64,218`                      | `mouse:32x109`                              |
   | `settings` + `c:1502,900;1200,1600`    | `settings,click:751x450,mouse:600x800`      |

3. `wait:<ms>`, `quit`, `scrollbench[:<pt>]` (Flint's list or thread scroll), and frame stats
   (`kiln_dev::frame_stats`, behind a `FLINT_FRAME_STATS` switch if wanted).
4. **The shot fixes**: draw-then-read (`kiln_dev::shot::save_frame`), frames pumped on a timer
   while a shot is pending (works with the display asleep), `WindowKind::PopUp` for shot runs
   (a tiling WM leaves the size alone), `FLINT_SIZE=<w>x<h>`, `FLINT_SHOT_NOW=1`, and a steady
   caret in dev runs (`FLINT_BLINK=1` to keep the blink).

## What changes in Flint's FLINT_SHOT path

- `FlintApp::dev_schedule_shot` becomes a one-line call to `kiln_dev::shot::schedule_shot`.
  `DevConfig::new("FLINT").shot_delay_ms(1500)` keeps the 1500 ms delay and the variable names.
- Readiness: Flint's `!connected()` moves to `DevApp::dev_ready` (connected and the list loaded
  once). `dev_loading` (between steps, and before the shot) would be "a thread is opening and
  not loaded yet" plus "a search is running".
- `window.refresh()` → `window.draw(cx)` before `render_to_image()`. **Shots may change**: a
  shot that today caught the stale frame would now show the screen as it is. That is the fix,
  but it means Flint's macOS shots aren't guaranteed byte-identical across the switch. The
  Linux renders (tools/linux-render) don't use `FLINT_SHOT` (X11 GPUI has no
  `render_to_image`), so they're unaffected by this part.
- A shot run's window becomes `PopUp`, and is pumped every 50 ms.
- `FLINT_OPEN` is read in debug builds only. kiln-dev reads `<P>_OPEN` in every build (Markify
  always did). Keeping Flint's rule needs one small knob in kiln-dev, e.g.
  `DevConfig::debug_only(true)` that makes `open_request()` return `None` in release builds.

## How Flint's steps map

All of Flint's screens become `DevApp::dev_step` arms, unchanged in what they do:
`thread:<n>`, `compose`, `draft`, `search:<q>`, `settings`, `menu`, `filter`, `folder:<name>`,
`group:<category>`, `context`.

- `keys:<keystrokes>` is dropped from Flint: kiln-dev has it. Flint's dispatches each key from
  a spawned task; kiln-dev defers them all to just after the step's update. Same keys, same
  order.
- `reply` / `reply-full` today open the thread, then re-arm `dev_open` with an internal
  `mode:<n>` step that waits for the thread to load. With kiln-dev the runner already waits
  for `dev_loading` between steps, so they become `thread:0` followed by `mode:1` / `mode:2`.
  To keep `FLINT_OPEN=reply` working as one word, kiln-dev would take a second small hook:
  `DevApp::dev_alias(&str) -> Option<&'static str>` (`reply` → `thread:0,mode:1`), expanded
  before the run.
- render.sh's Flint branch needs no change: it passes `<steps>` as `FLINT_OPEN` already, and
  `list` / `-` still mean "no steps". The baseline rows (`list`, `thread:0`, `search:garden`,
  `compose`, `settings`, `context`) stay valid single steps.

## Size

- Flint: `dev.rs` 127 → about 110 lines (the `DevApp` impl replaces the readiness check, the
  `keys` arm and the shot function); `app.rs` two fields → one `dev: DevState` (2 field lines
  and 2 init lines); `views/root.rs` 1 line; `main.rs` 2 lines (window size and kind), plus 3
  for the steady caret if wanted; `Cargo.toml` one dependency and `"kiln-dev/screenshots"` in
  the feature. About +60 / −80 lines in Flint.
- kiln-dev: `debug_only` and `dev_alias`, about 20 lines and two tests.
- Checks: Flint's baseline renders should come out identical (the Linux path doesn't use
  `FLINT_SHOT`, and the steps do what they did); the verify-4 Flint hover rows should be
  re-shot with the pointer steps and compared against the xdotool versions by eye, since
  synthetic GPUI events and X pointer events may not hover-paint identically.

## Upstream conflict risk

The files touched are among Flint's busiest upstream. Commits on `flint/main` since
2026-11-06 (112 in all): `app.rs` 19, `views/root.rs` 11, `main.rs` 11, `dev.rs` 4. Since
2026-11-20: 10, 4, 4 and 1.

- `dev.rs` is rarely touched upstream, but any upstream change to it (a new screen) would
  conflict with the rewrite. Low frequency, easy to port: a new screen is a new `dev_step` arm.
- `app.rs` and `views/root.rs` conflicts would come from lines next to the edited ones (the
  `dev_open` / `dev_shot_scheduled` fields at the end of `FlintApp`, and the top of
  `render`). The edits are 1–4 lines each; conflicts are likely now and then, and trivial.
- `main.rs`: the window options block changes upstream from time to time (titlebar, min
  size); a 2-line edit there conflicts rarely.
- A `sync/ledger.tsv` line for `crates/flint/src/dev.rs` makes `script/sync` flag upstream
  commits that touch it, so new screens get ported.

Lowest-risk route if the owner wants it: land it upstream in Flint's GitHub repo first (where
Flint is developed), or wait until Flint's development moves into Kiln, so it isn't a
long-lived local divergence.
