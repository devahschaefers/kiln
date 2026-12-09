# Verify: markify-ee8c109 (Markify sync to upstream ee8c109, zoom scopes into kiln-ui)

Branch `markify-ee8c109`, head `ae095c4`, 12 commits on main `a708a40`. I verified it independently
on lemonstuff on 2026-12-08. I read the whole `crates/` and `apps/flint` diff and diffed Kiln's
`apps/markify` against upstream `ee8c109` file by file. I rebuilt and re-ran every check in the three
workspaces, and spot-checked main. I rendered all 30 Markify screens from the branch and from
**my own build of upstream ee8c109** (a throwaway detached worktree of main with `apps/markify`
replaced by upstream's tree, built from scratch: no `kiln_ui` symbols in the binary). I re-ran the
Flint baseline, then compared the flaky screens over repeated runs. Renders were on `RENDER_DISPLAY=:101`.

## Verdict: MERGE

The library API is sound and general. Flint is unchanged. The merge is faithful to upstream:
every difference from ee8c109 is an expected move into `crates/`. Every Markify screen is
byte-identical to upstream's own build, apart from the known non-deterministic row. Tests,
counts and clippy match the builder's numbers exactly. Nothing below blocks the merge.
F1 is a step the merger must do in the same go. The rest are small follow-ups.

## Findings (most severe first)

### F1 (medium, merge-time step): main's `baseline.sh --app markify` fails until the staged PNGs are copied
`docs/baseline/screens.tsv:17` sets palette's new sha256 (`14744ca8…`), and lines 21–34 add 13
screens. The shared store `~/.local/share/kiln-render/baseline/markify/` still holds main's
palette.png (its sha differs; I checked) and none of the 13 new PNGs. So, from the merge commit
on, `tools/linux-render/baseline.sh` stops with exit 3 at `palette` ("stored baseline changed",
`baseline.sh:99-101`). It would also stop at `home-300` ("no stored baseline", `:95-97`). Every
later verifier's Markify check would then fail before comparing anything. `docs/baseline/README.md:34-37`
says to copy them after the merge. The merger should do that copy in the same step
(`cp ~/.local/share/kiln-render/markify-ee8c109/baseline/markify/*.png ~/.local/share/kiln-render/baseline/markify/`).
The staged PNGs are right: all 24 are byte-identical to my branch renders and to my upstream renders.

### F2 (low, docs): the flicker claim holds, but two details in it are wrong
- **Holds:** the 1-row difference is upstream's own, not something the port added. My upstream
  build gave `album-300` = `fb1940f2…`, byte-identical to the builder's upstream run1. My upstream
  build also gave `album-200` = `ef23a044…`, byte-identical to the builder's Kiln run kiln3. So
  both builds produce both variants. The differing pixels are only y = 1616, x 65–193 (129 px, Δ18),
  plus one lone pixel at (842, 692) at 300%.
- **Wrong place:** y = 1616 of 1800 at x 65–193 is the top edge of the **bar's now-playing cover
  thumbnail** (bottom-left of the window), not "the sidebar's foot". I cropped and looked at it.
  This affects `screens.tsv:8`, `docs/baseline/README.md:31` and `docs/sync/markify-ee8c109.md:400`.
- **Not shown for queue-300:** the claim "Kiln's renders match one of upstream's two variants on
  each" (`docs/sync/markify-ee8c109.md:401`) isn't shown for `queue-300`. Kiln gave `a0faa4a2…` in
  4 of 14 runs (the builder's kiln2 plus 3 of my 11). Upstream never did in 13 runs (the builder's
  2 plus my 11). Its difference from the common `ed97667c…` is that same row (y = 1616, x 67–192,
  99 px) at Δ1, so it is almost certainly the same mechanism. 4/14 vs 0/13 is p ≈ 0.06 (Fisher),
  which is suggestive but not proof. queue-300 is already outside the hashed set, so nothing is at
  risk. Reword the claim, and if anyone hashes the zoomed album screens later, look at how the
  cover is laid out in the bar at fractional zooms.

### F3 (low, API): `RowWindow` now silently needs `zoom::set_window` every frame
`crates/kiln-ui/src/windowing.rs:41-43` (`row_px`) and `:143` (`gap`) round each row to
`zoom::scale()`. That is a process global, and it stays 1.0 until someone calls `set_window`
(`crates/kiln-ui/src/zoom.rs:70-81`). Only Markify calls it (`views/root.rs:115`). Neither the
windowing module docs nor `docs/theme-api.md:301` say that RowWindow depends on it.
Failure scenario: Flint (`docs/windowing-flint.md`) or Folio adopts RowWindow without
`set_window`, on a 2× screen at 110%, with 56 pt rows. `row_px` gives `round(61.6)` = 62 pt, but
GPUI draws 61.5 pt (123 device px). The spacer and the row range then drift 0.5 pt per row, so
200 rows down they are 100 pt off, and the wrong rows get built or rows pop in at the edge. Main
was unrounded, so this is a new requirement. Fix it in the docs (one line on `plan`/`gap`: "call
`zoom::set_window` before laying out"), or take the scale from `Window` in `plan`. (A related nit:
`set_window`/`window`/`scale` are per process, so a multi-window app gets the last window drawn,
as upstream does.)

### F4 (low, cross-branch): the `margin_zooms` token flips the default for apps that don't set it
`crates/kiln-ui/src/popover.rs:531` makes the token `Set(false)` (window points), and `INHERIT`
resolves to it. On main every app's context-menu margin zoomed. Flint pins `Set(true)` (good), and
Markify `Set(false)`. Folio (branch `folio`, `apps/folio/crates/folio/src/theme.rs:302`) uses
`..ContextMenuLook::INHERIT`, so when the two branches meet its menus' edge gap at 200% will
change from 16 pt to 8 pt with no edit on Folio's side. That is intended by the plan (§2,
"the better general rule"), but whoever merges folio should know, and Folio's verifier should
expect it at zoom ≠ 100%.

### F5 (low, test gap): nothing pins Flint's `margin_zooms: Set(true)`
The plan (§2, kiln-ui::popover) says "Both apps' theme tests list it". Neither app's theme tests do.
Flint's `theme.rs:318-` and hearth's `theme.rs:442-` have no ContextMenuLook check, and Flint's
renders are all at 100%, where the flag makes no difference. If someone dropped
`margin_zooms: Set(true)` from `apps/flint/crates/flint/src/theme.rs:284` (say to
`..ContextMenuLook::INHERIT`), every test and baseline would still pass, while Flint's menus moved
at every zoom but 100%. The kiln-ui test (`popover.rs`, `a_context_menus_margin_is_in_window_points_unless_it_zooms`)
covers only `margin_px`. Add one assert per app theme.

### F6 (nit): the `BuiltAt` unit test covers 3 of the 16 components
`crates/kiln-ui/src/tests.rs:137` checks Button, KeyHint and ContextMenu. I read all 16
`RenderOnce` impls in kiln-ui (Button; PopoverPanel, PopoverLabel, PopoverItem, PopoverDivider,
ContextMenu; Toggle, KeyHint; Toast; Scrim, ModalPanel; Ghost, Message, Notice; Appear, Breathe).
Each captures `BuiltAt::here()` in its only constructor and wraps its whole render body. The
300% renders cover ModalPanel, Scrim, KeyHint and the popover parts (palette-300, queue-menu-300,
menu-900x600-300). Toast, Toggle, Ghost, Message, Notice, Appear and Breathe in a scope are covered
only by reading the code. `Appear`'s animation closure stays unscoped, as upstream's `toast-in` is.

### F7 (nits)
- `kiln_ui::zoom::fit` (`zoom.rs:151`) has no caller. Markify does the same sum inline
  (`overlays.rs:141`, `toward(chosen(), …)`), as upstream does. That's fine for fidelity, but it is
  untested API, apart from its own unit test.
- `MENU_MARGIN = 8.` (`apps/markify/crates/markify/src/views/overlays.rs:202`) sizes the menu's
  fit and `max_h`, and hearth's theme sets the same 8 as `ContextMenuLook::margin` (`theme.rs:369`).
  Two sources for one value, but upstream has the same two.
- `from_home` in `tools/linux-render/render.sh:43` and `baseline.sh:25` resolves any relative path
  against `$HOME` and not the cwd (`KILN_TARGET=target` → `~/target`). The comment says so; it's
  just surprising.
- `scoped`/`BuiltAt::render` don't restore the scope if the closure panics (no guard). This
  matches upstream, and a panic in render is fatal anyway.

## What I checked, and how it compares with the builder's claims

### Merge fidelity (Kiln `apps/markify` vs upstream `ee8c109`)
The same 36 files differ from upstream as did before the sync (main vs `3072ece`); no new file
drifted. For each file I compared the set of +/− lines of (main vs 3072ece) and (branch vs ee8c109).
Only 7 files changed their Kiln-vs-upstream difference, and each change is an expected move:

| File | New difference from upstream | Accounted for |
|---|---|---|
| `Cargo.lock` | `kiln-ui` under kiln-dev | step 5's dependency |
| `hearth/src/theme.rs` | `margin_zooms: Slot::Set(false)` and its comment | step 3 |
| `hearth/src/zoom.rs` | upstream's body → `pub use kiln_ui::zoom::*` + `MIN_WINDOW` + `window()` fallback | step 1. The kiln-ui body is upstream's verbatim except `window() -> Option`, `fit`, `BuiltAt`, `TEST_LOCK` and a neutral comment |
| `markify/src/dev.rs` | the `zoom` arm and env read → `kiln_dev::apply_zoom(&DEV)` and the runner's `zoom:` | step 5. Same parse (`arg.parse().unwrap_or(1.0)`, no trim), same `set_zoom` + `notify` |
| `markify/src/main.rs` | min size via `hearth::zoom::MIN_WINDOW` inside `WindowSpec` | conflict resolution as planned |
| `views/overlays.rs` | upstream's `snap_to_window_with_margin(gpui_kit::px(MENU_MARGIN))` → ContextMenu with `margin_zooms: false` | step 3; same window-point margin |
| `views/root.rs` | upstream's `rows_height`, `impl RowWindow` rounding, `spacer` closures, `a_spacer_rounds…` → kiln-ui; `chrome(DRAG_BAND)` kept at the call site | step 4; the two leftovers named in the as-built notes are gone |

### Tests that moved into `crates/`
By test name across the source trees: the 19 upstream tests missing from Kiln's Markify are all in
`crates/`. They are 6 zoom (`steps_and_snapping`, `a_capped_piece…`, `main_content_slows…`,
`a_piece_that_barely_fits…`, `a_piece_that_must_fit…`, `a_scoped_piece…`), 4 row_window
(`a_long_list…`, `before_the_first_layout…`, `a_revealed_row…`, `the_keyboards_row…`), 1
`a_spacer_rounds…`, 5 selection (`all_and_clamp`, `clicks`, `keyboard`,
`a_cursor_follows_its_song…`, `a_selection_keeps_every_row…`), 2 colour (`contrast_matches_wcag`,
`hsl_round_trips`) and `a_menus_song_is_found_where_it_went`. The bodies of the moved zoom and
spacer tests are upstream's (plus `TEST_LOCK`). The 6 Kiln-only Markify tests (3 hearth theme,
3 keychain) were on main before.

### Build, test, clippy (my runs; `cargo clean -p` on every workspace crate in the target first)

| | Measured (branch) | Builder | Main (measured) |
|---|---|---|---|
| crates `cargo test --workspace` | 174 passed, 9 ignored (kiln-ui 62, kiln-dev 9) | 174 / 9 | 164 / 9 (kiln-ui 53, kiln-dev 8) |
| crates, `--features kiln-dev/screenshots` | 174 / 9 | – | 164 / 9 |
| crates clippy `--all-targets -D warnings` (plain and screenshots) | clean | clean | clean |
| Markify build `-p markify --features screenshots` | ok, 1 warning (`SearchScope::route`, pre-existing) | same | – |
| Markify `cargo test --workspace` | 447 passed, 3 ignored | 447 / 3 | not rebuilt (436 claimed). The source counts back +11: 449 → 461 test fns, +1 of them screenshots-only |
| Markify `test -p markify --features screenshots layout` | 9 passed (incl. `a_spacer_is_as_tall_as_the_rows_it_stands_for`) | – | – |
| Markify clippy `--all-targets -D warnings` | clean | clean | – |
| Markify clippy with `markify/screenshots` | only the `route` warning | same | – |
| Flint build (screenshots) / test / clippy `-D warnings` | 0 warnings / 333 passed / clean | 333 | 0 / 333 / clean |

### Renders

| Set | Result |
|---|---|
| Flint `baseline.sh --app flint` (branch) | 6/6 identical |
| Markify 30 screens, branch vs the builder's upstream ref | all equal one of the builder's two upstream runs (album-175/300 and menu-300 = run2) |
| Branch vs **my** upstream build, 30 screens | 28/30 identical. album-200 and album-300 differ only in the F2 row, and each variant also occurs in the other build |
| Branch vs the staged baseline (24) and `screens.tsv` sha256 (24) | 24/24 |
| Flaky screens (album-175/200/300, menu-300, queue-300), 3 runs each per build, and queue-300 11× each | see F2 |

## Housekeeping
- I removed my throwaway upstream worktree `verify-ref`. I recreated the `crates` target for these
  checks and removed it again with `cargo clean`. In each target, I ran `cargo clean -p` on the
  workspace crates I had last built (main's and upstream's), so the next branch build can't reuse
  them.
- Xvfb `:101` stopped. No markify or flint processes left. The staged baseline PNGs weren't copied.
- Disk at the end: 56 GB free on `/`. `~/Dev/.kiln-target` is 25 GB, 13 GB of it Folio's
  (52–53 GB free and 28 GB in the targets when I started).
