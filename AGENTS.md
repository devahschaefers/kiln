# Working on Kiln

Kiln holds Flint (`apps/flint`), Markify (`apps/markify`) and Folio (`apps/folio`) plus shared
crates (`crates/`). It is public at github.com/devahschaefers/kiln (remote `origin`). Kiln is
where all three apps are developed: the old GitHub repos devahschaefers/flint and
devahschaefers/markify are archived (cutover 2026-12-08, SYNC.md) and `script/sync` is retired.
Kiln is Folio's home (spec:
`apps/folio/docs/SPEC.md`; target dir `~/Dev/.kiln-target/folio`; render display `:96`).

To try a design before building it, with the owner drawing on it: `tools/sketch/README.md`. Current
sketches are in `sketches/`; ideas aren't in the repo, since it is public. Only made-up data in either.

## Hard rules
- Requested work that is ready and verified (see the last rule) is merged to `main` and pushed to
  `origin main` at once, without asking, so nothing drifts out of sync. Only hold back when the owner
  explicitly says so. Fast-forward pushes only (`git fetch origin main` first); never force-push.
  Push nowhere else, and never create a GitHub repo, without the owner saying so. The `flint` and
  `markify` remotes have their push URLs disabled on purpose.
- Before installing an app on the owner's Mac, check what the installed copy was built from; if it
  came from a branch not yet on `main`, merge that branch first rather than installing `main` over it.
- Each app's own AGENTS.md, CLAUDE.md, README.md, ISSUES.md and TODO.md bind you when you touch
  that app. In short:
  - Markify: never set `MARKIFY_AUDIO`; never launch the installed app; never touch the owner's
    playback, queue, volume, devices or library; `MARKIFY_NO_SYNC=1` on every live run (prefer
    `MARKIFY_FIXTURE=1`); never print or copy credentials; quit every process you start.
  - Flint: only a demo mailbox (`FLINT_DB`), never the real one; one instance at a time; quit
    what you launch.
- Don't edit the separate checkouts `~/Dev/Flint` or `~/Dev/markify`: other agents use them.
- Renders: render.sh takes one global lock, but pointer scripts (xdotool hovers) run outside it
  and move the pointer on whatever display they target. Any agent that drives the pointer must
  render on its own display: `RENDER_DISPLAY=:<n>` with a number no one else uses (:98, :99, …;
  :97 is the default for plain render.sh/baseline.sh runs), and `render.sh --stop` it at the end.
- Disk (lemonstuff NVMe is shared and tight): one cargo target per app workspace, shared by
  every worktree: `CARGO_TARGET_DIR=~/Dev/.kiln-target/{flint,markify,crates}`. Never make a
  per-branch or per-agent target. Build with
  `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_BUILD_JOBS=3 nice -n 5`
  (all agents must use the same settings, or each build evicts the other's artifacts).
  Stale artifacts from other branches pile up in `debug/deps`; when the targets pass 25 GB and
  nothing is building, delete them whole and let the next build refill them.
  Run `df -h /` before a big build and don't start one if it would leave less than 40 GB free.
  Keep `~/Dev/.kiln-target` under 25 GB; cold data you must keep goes to `/mnt/hdd/devah-home/`.
- Shared crates hold no app's look: no Flint or Markify colours or sizes. Apps install their
  theme once at startup.
- Every step lands on `main` only after an independent verifier: both apps build, `cargo test`
  and `cargo clippy` pass in each app workspace and in `crates/`, and renders are unchanged
  unless the change was meant to show.
- Commit small and often.
