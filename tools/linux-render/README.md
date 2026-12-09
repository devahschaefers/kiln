# linux-render: Kiln's private headless renders (lemonstuff)

Adapted from `apps/markify/script/linux-render`, but renders a local Kiln worktree (no
fetch), for either app, on its own Xvfb (`:97`) with its own state in
`~/.local/share/kiln-render`. Details and why each knob exists: `docs/baseline/README.md`.

```bash
# One screen: <flint|markify> <worktree> <steps> <out.png> [VAR=value…]
tools/linux-render/render.sh markify ~/Dev/.worktrees/Kiln/my-branch album:0 /tmp/album.png
tools/linux-render/render.sh flint   ~/Dev/.worktrees/Kiln/my-branch thread:0 /tmp/thread.png
tools/linux-render/render.sh --build flint <worktree>      # build only
tools/linux-render/render.sh --selftest /tmp/probe.png      # Xvfb + Vulkan + fonts, no app
RENDER_DISPLAY=:98 tools/linux-render/render.sh --stop      # stop our Xvfb on :98 (default :97)

# The whole baseline: render docs/baseline/screens.tsv for a worktree, compare, exit 1 on any diff
tools/linux-render/baseline.sh <worktree> [--app flint|markify] [--only <name>]
tools/linux-render/baseline.sh <main worktree> --record     # (re)store the baseline from main

# Pixel diff of two PNGs or two folders of same-named PNGs (exit 0 = identical)
tools/linux-render/compare.py a.png b.png [--diff d.png | --no-diff] [--mask x,y,w,h] [--tolerance N]
```

- Steps: Markify takes `MARKIFY_OPEN` steps (its own in `crates/markify/src/dev.rs`; the runner
  and `wait`, `quit`, `scrollbench`, `mouse`, `click`, `pointer`, `keys` in `crates/kiln-dev`), with
  `MARKIFY_FIXTURE=1 MARKIFY_NO_SYNC=1 MARKIFY_HOUR=21` always set and `MARKIFY_AUDIO`
  refused. Flint takes one `FLINT_OPEN` step (`crates/flint/src/dev.rs`, debug builds) or
  `list`, on a demo mailbox seeded fresh per run (`FLINT_DB`, never the real store).
- Builds: debug, `--features screenshots`, into `~/Dev/.kiln-target/<app>`,
  `CARGO_BUILD_JOBS=3 nice -n 5`, one at a time (renders and builds share a `flock`).
  `RENDER_BIN=<binary>` skips the build.
- Displays: `RENDER_DISPLAY=:<n>` (default `:97`) picks the Xvfb. Each display has its own
  pid file (`state/xvfb-<n>.pid`) and log, and `--stop` stops only `RENDER_DISPLAY`'s Xvfb,
  and only if it is the Xvfb render.sh started there (an old shared `state/xvfb.pid` is still
  honoured when it holds that display's Xvfb). **The render lock is global**: renders and
  builds on different displays still run one at a time, queued on the same `flock`. A
  display of your own keeps pointer scripts (xdotool) apart; it doesn't make renders parallel.
- Determinism: wall clock pinned by `fakeclock.c` (LD_PRELOAD, 2026-11-04 10:30 UTC),
  `TZ=UTC`, one llvmpipe thread, empty private HOME, no session D-Bus, grab once the frame
  has held for 1.5 s, PNGs without timestamps.
- Exit codes (render.sh): 2 usage, 3 worktree, 4 build, 5 display/Vulkan, 6 app/grab,
  7 lock timeout, 8 frame never settled (PNG still written).
- Logs: `~/.local/share/kiln-render/logs/` (`build-<app>.log`, `last-run.log`, `xvfb-<n>.log`).
  Each baseline run keeps its PNGs and diff images in `~/.local/share/kiln-render/runs/<stamp>/`.
