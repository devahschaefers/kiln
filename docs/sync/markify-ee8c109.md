# Markify sync to ee8c109: port plan

Plan only: nothing here was compiled or rendered. Written 2026-12-08 on lemonstuff from Kiln
main `8aeebdf`, with `kiln-dev-fix` (`9f669cb`) and `url-cache` (`c53cccb`) assumed merged
first. Upstream `markify/main` is `ee8c109`; Kiln last synced `3072ece`. 39 commits.

## 0. Summary

- **Kinds:** 8 need a shared-crate change (7 zoom/menu/palette, 1 dev harness), 11 touch a
  ledger path but only the app's own part of it (merge as they are), 7 are app-only on paths
  the ledger doesn't list, 13 are docs, reports, ISSUES and render scripts. 20 of the 39 touch a
  ledger path (not ~30): the ledger lists whole files, and most hits land in the app's part.
- **Actual conflicts** (trial merge on main + kiln-dev-fix + url-cache, aborted, throwaway branch
  deleted): 5 files, 13 hunks. `hearth/src/zoom.rs` 1, `markify/src/main.rs` 1,
  `markify/src/dev.rs` 1, `views/overlays.rs` 2, `views/root.rs` 8. Everything else, including
  `palette.rs`, `library.rs`, `now_playing.rs`, `states.rs`, `music.rs` and `hearth/src/theme.rs`,
  merges cleanly.
- **The main finding:** upstream's new `zoom::scoped(z, || build)` sets a thread-local that only
  lasts while the closure builds elements. Upstream's widgets are `Div` builders, so their `px`
  runs inside the closure. Kiln's widgets are `RenderOnce` components (`Button`,
  `PopoverPanel`, `KeyHint`, `ModalPanel`, …). GPUI calls their `render`, which is where they
  turn looks into `px`, later, in `request_layout` (`ViewElement`, gpui-pre 0.3.11
  `view.rs:371`), after the scope has ended. So without a fix, every Kiln widget inside a scoped
  piece draws at the chosen zoom instead of the piece's: the bar's transport (at 300% in
  1440×900 the bar is at 120% but its buttons would be at 300%), the queue panel, Now Playing,
  the palette (ModalPanel, KeyHint), Library's toolbar (KeyHint) and the context menu. The merge
  would still compile and still pass every test, and only renders above 100% would catch it.
  The fix is step 2: components remember the scoped zoom they were built in.

## 1. The 39 commits

Kind: **port** = shared crate must change; **ledger, app part** = touches a ledger file but
not the extracted code (merge as is; resolve any conflict hunk); **app** = app-only;
**dev** = dev harness; **other** = docs, reports, ISSUES, scripts.

| # | Commit | Subject (short) | Ledger paths hit | Kind | What to do in Kiln |
|---|---|---|---|---|---|
| 1 | 9eccfea | Dev: MARKIFY_ZOOM, `zoom:<factor>` step | dev.rs, main.rs | dev | kiln-dev: `<P>_ZOOM` and a `zoom:` runner step (step 5) |
| 2 | a1a4c44 | Zoom: one rule for where it applies | hearth zoom.rs, main.rs, palette.rs, root.rs | port | kiln-ui::zoom `set_window`/`window`/`scale`/`chosen`/`scoped`/`cap(ped)` (step 1); `MIN_WINDOW` stays in hearth; palette `max_h` fix is app code (fixes audit bug palette.rs:722) |
| 3 | aab4846 | Lyrics: cover beside words only in landscape | – | app | merges |
| 4 | 3965a5b | Report and render docs for zoom | – | other | merges (reports/ PNGs, ~25 MB in history) |
| 5 | 405f2d4 | Zoom: per-element caps | hearth zoom.rs, root.rs | port | zoom (step 1); `rows_height` → kiln-ui::windowing (step 4); `frame_layout` stays in the app |
| 6 | 1e2548c | Now Playing gives way; hairline, ⌃↩ menu offset | – | app | merges |
| 7 | afec261 | Collection header caps, stacks, facts lines | states.rs | ledger, app part | merges (`render_page_loading` is the app's; ghost/message untouched) |
| 8 | 7b764d5 | ISSUES and rendering notes | – | other | merges |
| 9 | 6286e43 | Queue drawer shadow; NP transport room; Home tiles | root.rs | ledger, app part | merges (drawer is app layout) |
| 10 | 35b6a7b | Palette keeps inside the window; drawer edge; Library toolbar wraps | palette.rs, root.rs | port | palette and toolbar built in `scoped`: needs step 2 (ModalPanel, Scrim, KeyHint, PopoverLabel) |
| 11 | 57c80dc | Report: zoom caps | – | other | merges |
| 12 | 73a0695 | Zoom: soft caps | hearth zoom.rs, palette.rs, root.rs | port | `soft_cap`, `toward` (step 1); Now Playing in `scoped` needs step 2 |
| 13 | 2eaad4e | Rows give up album, verbs, trail | hearth music.rs | ledger, app part | merges (`track_row`/`row_columns` are the app's; the extracted button fns are untouched) |
| 14 | 12a1a90 | Queue drawer dims page, esc, keyboard | root.rs | ledger, app part | lands in conflicted hunks of root.rs `render`; keep upstream's drawer code |
| 15 | a18e224 | Menus keep inside the window; shot-remote | overlays.rs | port | kiln-ui::popover: margin in window points (look field), fit zoom (step 3); script is upstream-only |
| 16 | a1be8ef | Bar: narrowest row is a test's figure | root.rs | ledger, app part | merges (`frame_tests`) |
| 17 | 50fe7e0 | Zoom: frame pieces hard caps, main content slows | hearth zoom.rs, root.rs | port | final `cap`/`soft_cap`/`chrome` (step 1); drag band height `zoom::chrome` (app side) |
| 18 | 843f544 | Docs; private render lane; ISSUES | – | other | merges; Kiln's tools/linux-render already has lanes (kiln-dev-fix) |
| 19 | 7e07391 | Report: chrome caps | – | other | merges |
| 20 | 7210832 | ISSUES dedupe | – | other | merges |
| 21 | 9541a85 | Drawer: page gets no keys; 85% | app.rs, root.rs | ledger, app part | `uncover` merges (not the dev fields); root.rs `render` hunk conflicts with kiln-dev-fix's `self.dev.pending()` |
| 22 | 2c1c855 | NP: long title two lines | – | app | merges |
| 23 | afbe608 | Narrow pages keep their words | – | app | merges |
| 24 | 73cab51 | Lyrics cover gives way to a large title | – | app | merges |
| 25 | 7c8d414 | Rows share one column rule; `toward` holds a bad limit | hearth music.rs, zoom.rs | port | `toward` NaN / ≤1 guard and its test (step 1); music.rs part merges |
| 26 | 39c4b89 | shot-remote lane; render.sh bare `~` | – | other | optional: Kiln's render.sh `from_home` (open question 8) |
| 27 | a77087c | Titles measured (`text_width`); title/toolbar share of height | states.rs | ledger, app part | merges (hearth theme.rs `text_width` merges cleanly above `kiln_theme()`) |
| 28 | a3952fb | ISSUES | – | other | merges |
| 29 | ca601f6 | Report | – | other | merges |
| 30 | a4c6952 | NP: next songs never meet the transport | – | app | merges |
| 31 | 48d137e | Drawer grows; no key hints under queue; seek line gives way | root.rs | ledger, app part | merges |
| 32 | 3f367c1 | shot-remote `~` | – | other | upstream-only script |
| 33 | 8ed565e | ISSUES and report | – | other | merges |
| 34 | 1ab9d36 | Queue rows: title first | root.rs | ledger, app part | merges; its test lands in the conflicted `frame_tests` hunk, keep it |
| 35 | 9ae3d40 | No explainer text: palette hints, liked line, sign-in | palette.rs, states.rs | ledger, app part | merges; `kiln_ui::Message` already drops an empty detail as upstream's `message` does |
| 36 | cc86ef7 | NP: cover keeps 100% size, grows with room | – | app | merges |
| 37 | 18209ef | ISSUES and report | – | other | merges |
| 38 | 5b22dca | Drop remaining explainer sentences | interact.rs, session.rs, states.rs | ledger, app part | merges (toast text, `Problem::detail`; not `nearest()` or `env_set`) |
| 39 | ee8c109 | ISSUES | – | other | merges |

Counts: port 7, dev 1, ledger-app-part 11, app 7, other 13.

## 2. Shared modules: what changes, API, how Flint stays identical

### kiln-ui::zoom (from hearth zoom.rs at ee8c109)

Upstream: `zoom()` returns the zoom of the piece being built (thread-local `SCOPED`), else
`chosen()`; adds `chosen`, `set_window(w, h, scale)`, `window()`, `scale()`, `cap`, `capped`,
`soft_cap` (`PAST_SHARE = 0.5`), `toward` (with the NaN/≤1 guard), `scoped`, `chrome`, and
`MIN_WINDOW = (900, 600)`. `step` now steps from `chosen()`.

Proposed shared API: take all of it as written, except:

- `MIN_WINDOW` is Markify's window, so it stays in the app:
  `hearth/src/zoom.rs` = `pub use kiln_ui::zoom::*;` + `pub const MIN_WINDOW: (f32, f32) = (900., 600.);`.
- `window()` before the first `set_window`: upstream returns 900×600 (its statics' initial
  values). The shared statics can't hold an app's size, so `kiln_ui::zoom::window() -> Option<(f32, f32)>`
  (`None` until `set_window`), and hearth shadows it, which a local item may do over a glob:
  `pub fn window() -> (f32, f32) { kiln_ui::zoom::window().unwrap_or(MIN_WINDOW) }`. Every
  Markify call site (`lyrics.rs` `chrome_zoom`, `poster`) keeps its meaning, including in tests
  that never call `set_window`. (Alternative: keep `(f32, f32)` and start at `(0, 0)`; rejected
  because a lyrics test reading `window()` would silently change.)
- Keep Kiln's `TEST_LOCK` on every test that sets the chosen zoom, and take upstream's 5 new
  tests (`a_piece_that_barely_fits…`, `a_capped_piece…`, `main_content_slows…`,
  `a_piece_that_must_fit…`, `a_scoped_piece…`). Reword the "232 pt sidebar" comment so it's
  neutral, and keep the numbers.

Flint: it calls `px`, `zoom`, `set_zoom` and `step`, never `scoped` or `set_window`. With no
scope, `zoom() == chosen()` and `step` steps from the same value, so nothing changes.

### All kiln-ui components: honour the zoom they were built in (new, needed by every scoped piece)

Problem: see §0. Proposed API in `kiln_ui::zoom`:

```rust
/// The zoom a component was built in, for sizes it works out later (in render)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BuiltAt(Option<f32>);          // only the *scoped* zoom; None outside any scope
impl BuiltAt {
    pub fn here() -> Self;                // SCOPED's value now
    pub fn render<R>(self, f: impl FnOnce() -> R) -> R;   // scoped(z, f) if Some, else f()
}
```

Every `RenderOnce` in kiln-ui (`Button`, `PopoverPanel`, `PopoverLabel`, `PopoverItem`,
`PopoverDivider`, `ContextMenu`, `Toggle`, `KeyHint`, `Toast`, `Scrim`, `ModalPanel`, `Ghost`,
`Message`, `Notice`, `Appear`, `Breathe`) stores `at: BuiltAt::here()` in its constructor and
wraps its `render` body in `self.at.render(|| …)`. Children the caller adds were built in the
caller's scope already, and components made inside a render body pick up the restored scope.

- Tooltips (`tooltip(..)` builds a view on hover) and animation closures (`with_animation`,
  run in prepaint) stay unscoped, as upstream's do: upstream's `tip` and `toast-in` also size at
  the chosen zoom, so nothing changes. Leave `Appear`'s and `Breathe`'s animation closures alone.
- Flint: it never opens a scope, so `BuiltAt` is always `None` and render runs exactly as now.
- Test (kiln-ui, `TestAppContext`): a `Button`, a `KeyHint` and a `ContextMenu` built inside
  `scoped(1.5, ..)` at chosen 3.0 lay out at 1.5×, and built outside at 3.0×.

### kiln-ui::popover: ContextMenu (from overlays.rs, a18e224)

Upstream: the menu's whole tree is built in `scoped(toward(chosen, (window_h − 2·8) / tall))`,
where `tall` is an estimate from the entries (`MENU_ITEM 38`, `MENU_DIVIDER 17`, `MENU_PAD 18`).
`max_h = window_h − 16` window points (was `− px(24)` zoomed). The snap margin is
`gpui_kit::px(8)`, in window points (was the zoomed `px(8)`).

Proposed:

- `ContextMenuLook` gains `pub margin_zooms: Slot<bool>`. `Token`/`INHERIT` gives `false`: the
  gap to the window's edge belongs to the window, the better general rule. Markify sets
  `Set(false)`; **Flint sets `Set(true)`**, keeping its zoomed 8 pt margin. Both apps' theme
  tests list it.
- `ContextMenu` captures `BuiltAt` (above). The fit zoom stays in the app, because the
  estimate is Markify's row metrics: `render_context_menu` scopes its build as upstream does.
  An optional helper for any app is `kiln_ui::zoom::fit(room: f32, size: f32) -> f32 = toward(chosen(), room / size)`.
- `max_h` is already the caller's (`context_menu(position, max_h)`): Markify passes
  `self.viewport.height - gpui_kit::px(2. * MENU_MARGIN)`.

Flint: same margin (zoomed), same width, same text. It doesn't fit-zoom its menus, so nothing
changes. Whether Flint should take window-point margins and fitted menus is open question 1.

### kiln-ui::modal and kiln-ui::toggle (palette and toolbar in scopes; 35b6a7b, 73a0695)

No API change. `ModalPanel`, `Scrim`, `KeyHint` and `PopoverLabel` must honour `BuiltAt`
(above). Palette's `max_h` fix (`self.viewport.height - px(220.)`) is the app's and merges
cleanly. Flint's search sheet is unscoped, so nothing changes.

### kiln-ui::button (music.rs, 2eaad4e, 7c8d414)

No API change. The rows' column rule (`row_columns`, `ROW_GAP`, `ROW_SPACER`, `TrackRow::room`)
is `track_row`'s, which stays in hearth. Transport, glyph and play buttons inside the bar,
queue and Now Playing scopes need `BuiltAt`. Flint is unaffected.

### kiln-ui::states (afec261, a77087c, 9ae3d40, 5b22dca)

No change. Every upstream edit is in the app's part (the loading page's header shape, the page
title row, the text). `Message` with an empty detail already omits the sentence and its
6 pt gap, exactly as upstream's `message` does since 9ae3d40.

### kiln-ui::shell (drag band, main.rs)

- The drag band's height is `hearth::zoom::chrome(DRAG_BAND)`, applied at Markify's call site on
  `kiln_ui::shell::drag_band()`. No API change. `chrome` lives in `kiln_ui::zoom`.
- `WindowSpec::new("Markify", size(px(w), px(h)), size(px(MIN_WINDOW.0), px(MIN_WINDOW.1)))`
  (`gpui_kit::px`, window points), as upstream.
- Flint keeps `px(DRAG_BAND)`. Taking `chrome` for Flint (its band would stop shrinking under
  the traffic lights at 50–90%) is open question 2.

### kiln-ui::windowing (root.rs, 405f2d4)

Upstream: each row's height is rounded to device pixels on its own:
`rows_height(h, n, zoom, scale) = n · round(h·zoom·scale) / scale`. Spacers are that tall;
`covers`, `plan_rows` and the sidebar's pitch measure with it. `row_range` itself is
unchanged.

Proposed:

- `pub fn rows_height(h: f32, n: usize, zoom: f32, scale: f32) -> f32` in `kiln_ui::windowing`.
- `RowWindow::plan` and `RowWindow::covers` measure a row as
  `rows_height(row_h, 1, zoom::zoom(), zoom::scale())` instead of `px(row_h)`.
- `RowWindow::gap(len) -> Pixels`: the spacer's height for `len` rows (`rows_height(row_h, len, ..)`).
- Markify's `page_frame` uses `Run::Gap { len, .. } => div().h(w.gap(len))`. The sidebar
  spacer stays app code (its rows and gaps are rounded separately), using `rows_height`.
- Move upstream's `a_spacer_rounds_each_row_as_it_would_be_drawn` to kiln-ui. The GPUI layout
  test `a_spacer_is_as_tall_as_the_rows_it_stands_for` stays in Markify's screenshots-feature
  layout tests, importing `rows_height`.
- Drop upstream's re-added `impl RowWindow` / `row_range` / `row_window_tests` in root.rs:
  they're kiln-ui's already, and unchanged upstream except the height above.

Flint doesn't use windowing (docs/windowing-flint.md is a proposal), so nothing changes.

### kiln-dev (9eccfea), on top of kiln-dev-fix

- `DevConfig::zoom() -> Option<f32>`: `<P>_ZOOM`, trimmed and parsed (upstream's parse).
- `kiln_dev::apply_zoom(&DevConfig)`: sets `kiln_ui::zoom::set_zoom` when `<P>_ZOOM` is set.
  Markify's `dev::apply_zoom()` calls it before `window_size()`, as upstream does in `main`.
- `steps::action("zoom:<f>") -> Action::Zoom(f32)` (`unwrap_or(1.0)`), applied in `apply` as
  `set_zoom(z); cx.notify()`. The runner pauses `STEP_PAUSE` after it, as it did after
  Markify's own app step, so the timing is the same.
- This makes kiln-dev depend on kiln-ui (for `zoom` only), which is fine since both apps' zoom
  is kiln_ui's (open question 4). Doc header: add `<P>_ZOOM` and the `zoom:` step to the
  runner's own list. Remove the `zoom:` mention from Markify's app-step list and keep the
  `MARKIFY_ZOOM` line, as it reads now.
- Flint doesn't run on kiln-dev yet, so nothing changes.

### kiln-net (url-cache): untouched by these 39 commits

None of them touch `markify-core/src/artwork.rs` or Flint's images.

## 3. Conflicts

### With kiln-dev-fix and url-cache landing first

| Where | Cause | Resolution |
|---|---|---|
| `sync/ledger.tsv` (kiln-dev-fix vs url-cache) | both append lines at the end | keep both sets (seen in the trial); `Cargo.lock`s auto-merge |
| `markify/src/dev.rs` (sync vs kiln-dev-fix) | upstream added `"zoom"` between `mouse/click` and `keys`, which kiln-dev-fix moved to the runner | keep Kiln's side (no mouse/click/keys arms). `zoom` goes to kiln-dev (step 5), not a `dev_step` arm. `apply_zoom` becomes `kiln_dev::apply_zoom(&DEV)` |
| `markify/src/main.rs` (sync vs extract-5 shell + kiln-dev-fix) | upstream's inline `WindowOptions` with `MIN_WINDOW` vs Kiln's `WindowSpec` + `DEV.window_kind()` | keep `WindowSpec`; min size from `hearth::zoom::MIN_WINDOW`; keep the auto-merged `dev::apply_zoom()` line before `window_size()` |
| `views/root.rs` render hunk 1 (sync vs kiln-dev-fix) | upstream's drawer-keyboard block before `if self.dev_open.is_some()` | upstream's block + `if self.dev.pending()` |
| url-cache vs the sync | – | none |

### The sync itself (on main + both branches): 5 files, 13 hunks

| File | Hunks | Resolution |
|---|---|---|
| `hearth/src/zoom.rs` | 1 | Kiln's re-export, plus `MIN_WINDOW` and the `window()` shadow. Upstream's body goes to kiln-ui (step 1) |
| `markify/src/main.rs` | 1 | above |
| `markify/src/dev.rs` | 1 | above |
| `views/overlays.rs` | 2 | `render_context_menu` = upstream's (estimate, `toward`, `scoped`) calling `render_context_menu_at`, which builds `context_menu(menu.position, self.viewport.height - gpui_kit::px(2. * MENU_MARGIN))` with Kiln's entries and returns `Some(panel.into_any_element())`. Keep upstream's `MENU_*` consts. Markify's theme sets `margin_zooms: Set(false)` |
| `views/root.rs` | 8 | (1) render: above. (2) drag band: `kiln_ui::shell::drag_band().absolute().top_0().left_0().right_0().h(hearth::zoom::chrome(DRAG_BAND))`. (3) `impl RowWindow`/`row_range`: drop (kiln-ui). (4) `page_frame` runs: Kiln's `RowRuns` loop, with the gap as `w.gap(len)`. (5) `plan_rows`: Kiln's `RowWindow::plan` (now rounding, step 4). (6) sidebar runs: Kiln's `RowRuns` loop, with upstream's spacer closure (`rows_height` pitch-minus-gap + gaps, `gpui_kit::px`). (7) `sidebar_rows`: `scroll_view` + `pitch = rows_height(PITCH − GAP, 1, z, s) + rows_height(GAP, 1, z, s)`. (8) tests: keep `frame_tests` (moving `a_spacer_rounds…` to kiln-ui), drop `row_window_tests` |

Clean merges to read over anyway, because they run inside a scope and depend on step 2:
`palette.rs`, `library.rs` (toolbar), `now_playing.rs`, `lyrics.rs` (poster), `pages.rs` (title
row).

## 4. Steps

On branch `markify-sync` from main after kiln-dev-fix and url-cache are merged. One commit
each; the verifier runs build, `cargo test` and clippy in `crates/`, `apps/flint` and
`apps/markify`, plus the listed renders, after each.

| Step | Commit | Acceptance |
|---|---|---|
| 0 | **Reference** (not merged): branch `ref-markify-ee8c109` = main with `apps/markify` replaced by upstream's tree (`git rm -r apps/markify && git read-tree --prefix=apps/markify -u markify/main`). Upstream builds alone (no kiln deps). Render the 10 baseline Markify screens and the extra screens below from it with `tools/linux-render`, and save `cargo test --workspace -- --list` | the reference PNGs and test list are stored under `~/.local/share/kiln-render/ref-ee8c109/` |
| 1 | kiln-ui::zoom: `chosen`, `scoped`, `set_window`, `window() -> Option`, `scale`, `cap`, `capped`, `soft_cap`, `toward`, `chrome`, `fit`, plus upstream's tests under `TEST_LOCK` | crates tests pass (5 new). Both apps build. All 16 baseline renders byte-identical (no caller yet) |
| 2 | kiln-ui: `zoom::BuiltAt`; every RenderOnce captures and renders in it | new TestAppContext test (§2). 16 baselines byte-identical (nothing scoped yet) |
| 3 | kiln-ui::popover: `ContextMenuLook::margin_zooms`; Flint `Set(true)`, Markify `Set(true)` for now (flipped in step 6) | unit test: margin zoomed vs window points at chosen 1.5. 16 baselines byte-identical. Flint `context` screen identical |
| 4 | kiln-ui::windowing: `rows_height`, rounding in `plan`/`covers`, `RowWindow::gap`, moved test | windowing tests pass. Markify baselines byte-identical (100%: whole-point rows; scale stays 1.0 until step 6 calls `set_window`) |
| 5 | kiln-dev: `DevConfig::zoom`, `apply_zoom`, `Action::Zoom` + tests (`zoom:1.5` parses; `"zoom"` no longer an app step) | kiln-dev tests pass. Markify baselines identical |
| 6 | **The sync merge** (`script/sync markify`), resolved per §3, with the app glue: hearth zoom re-export + `MIN_WINDOW` + `window()`; Markify theme `margin_zooms: Set(false)`; dev.rs on kiln-dev's zoom. Delete `sync/pending/markify-ee8c109.md` in the same commit | (a) `cargo test --workspace -- --list` in apps/markify ∪ the moved tests in crates/ (§5) = the reference list, and all pass; (b) the 10 baseline + extra Markify screens are **byte-identical to the step-0 reference**; (c) the 6 Flint baselines are byte-identical to main; (d) clippy is clean |
| 7 | Ledger lines (§6), docs/theme-api.md (zoom scope and `BuiltAt`, `margin_zooms`, `rows_height`/`gap`, kiln-dev zoom), PLAN.md bug list (palette `max_h` fixed upstream in a1a4c44) | docs only |
| 8 | Re-record the Markify baseline from the merged main (`baseline.sh --record`) and add the extra screens to `docs/baseline/screens.tsv`. The 100% screens change on purpose: palette (active row's hints gone), queue (title first, no key hints), maybe liked/home. Note it in docs/baseline/README.md as the 2026-12-06 re-record was | new shas equal the reference's |

Steps 1–5 are independent of each other except 2 → 3 (the ContextMenu capture), and each keeps
both apps identical. Step 6 is the only one that changes Markify, and it is checked against
upstream, not against the old baseline.

### Extra render screens (Markify, env on top of `MARKIFY_FIXTURE=1 MARKIFY_NO_SYNC=1 MARKIFY_HOUR=21`)

| Name | Steps | Env | Why |
|---|---|---|---|
| home-300 | `home` | SIZE 1440x900, ZOOM 3 | capped sidebar and bar, page title row cap, tiles drop a column |
| album-300 | `album:0` | 1440x900, 3 | header caps, rows at 300%, bar buttons at bar zoom (step 2) |
| album-110 | `album:0` | 1440x900, 1.1 | row and spacer rounding (`rows_height`), sidebar pitch 28.6 |
| album-50 | `album:0` | 1440x900, 0.5 | zooming out applies in full |
| album-175 | `album:0` | 1440x900, 1.75 | between the caps |
| library-300 | `library` | 1440x900, 3 | Library toolbar in its scope (KeyHint) |
| liblist-portrait-300 | `library,liblist` | 900x1400, 3 | upstream's report screen |
| search-portrait-300 | `search:tide` | 900x1400, 3 | upstream's report screen |
| album-portrait-300 | `album:0` | 900x1400, 3 | rows give up columns, stacked header |
| palette-300 | `palette` | 1440x900, 3 | ModalPanel, Scrim and KeyHint in `toward` scope |
| palette-900x600 | `palette` | 900x600, 1 | the panel's width fit |
| menu-300 | `album:0,menu:0` | 1440x900, 3 | ContextMenu fit zoom, window-point margin |
| menu-900x600-300 | `album:0,menu:0` | 900x600, 3 | upstream's `zoom-after-menu-900x600-300` |
| queue-300 | `album:0,play,pause,queue` | 1440x900, 3 | the queue as a drawer: dim, shadow, 85%, buttons at queue zoom |
| queue-menu-300 | `album:0,play,pause,queue,qmenu:0` | 1440x900, 3 | menu over the drawer |
| queue-portrait | `album:0,play,pause,queue` | 900x1400, 1 | drawer or beside at 100% in a narrow window |
| album-900x600 | `album:0` | 900x600, 1 | narrowest window at 100%: columns and bar centre (`bar_center(900)`) |
| liked-900x600 | `liked` | 900x600, 1 | playlist rows give up the album |
| zoom-step | `album:0,zoom:2` | 1440x900, - | the `zoom:` step matches `MARKIFY_ZOOM=2` (album-200 in the reference) |

Lyrics and Now Playing stay excluded from hashes (docs/baseline: not reproducible). Eyeball
them at 300% in 1440×900 and 900×1400 against the reference (`nowplaying`, `lyrics`), since
Now Playing's transport is the most exposed to step 2.

Flint: the 6 baselines only. It has no zoom env, so `margin_zooms: true` and the unscoped
`BuiltAt` are covered by the kiln-ui unit tests in steps 2 and 3.

## 5. Tests that move

| Upstream test | Kiln home |
|---|---|
| hearth zoom: `steps_and_snapping` | kiln-ui zoom (already) |
| hearth zoom: `a_piece_that_barely_fits_still_moves_and_a_bad_limit_holds_still`, `a_capped_piece_stops_growing_at_its_share`, `main_content_slows_down_past_its_share_but_never_stops`, `a_piece_that_must_fit_reaches_its_most_at_the_last_step`, `a_scoped_piece_draws_at_its_own_zoom` | kiln-ui zoom (step 1) |
| root.rs `row_window_tests` (4) | kiln-ui windowing (already) |
| root.rs `frame_tests::a_spacer_rounds_each_row_as_it_would_be_drawn` | kiln-ui windowing (step 4) |
| root.rs `frame_tests` (others), music.rs `row_tests`, layout tests | stay in Markify |

## 6. Ledger lines (step 7)

- `markify crates/hearth/src/zoom.rs kiln-ui::zoom`: now `pub use kiln_ui::zoom::*` (chosen,
  scoped, cap/soft_cap/toward, set_window/window/scale, chrome) plus `MIN_WINDOW` (900×600) and
  `window()` falling back to it before the first frame; the zoom tests are kiln-ui's.
- `markify crates/markify/src/views/root.rs kiln-ui::windowing`: append `rows_height` (rows
  rounded to device pixels), `RowWindow::gap` for page_frame's spacers, and the test
  `a_spacer_rounds_each_row_as_it_would_be_drawn`; the sidebar's spacer closure and
  `frame_layout` stay.
- `markify crates/markify/src/views/overlays.rs kiln-ui::popover`: the margin is now in window
  points (`ContextMenuLook::margin_zooms: Set(false)`); the fit zoom (`MENU_*` estimate,
  `toward`, `scoped`) and `max_h` stay here.
- `markify crates/markify/src/dev.rs kiln-dev`: add `MARKIFY_ZOOM` (`DevConfig::zoom`,
  `kiln_dev::apply_zoom`) and the `zoom:` step (runner).
- `markify crates/markify/src/main.rs kiln-ui::shell`: min size from `hearth::zoom::MIN_WINDOW`.
- `markify crates/markify/src/views/root.rs kiln-ui::shell`: the drag band's height is
  `zoom::chrome(DRAG_BAND)` (app side).
- No line for hearth's theme.rs (`margin_zooms` is a look value). If open question 6 moves
  `text_width`, add `markify crates/hearth/src/theme.rs kiln-ui::text`.
- Flint: no ledger change (theme.rs's `margin_zooms: Set(true)` is Kiln's own edit).

## 7. Risks

1. **`BuiltAt` coverage.** Any component missed in step 2 draws at the chosen zoom inside a
   scope. Tests and 100% renders won't show it; only the 300% screens will. Mitigation: grep
   `impl RenderOnce` in kiln-ui (13 sites plus `Appear`/`Breathe`), and a unit test per family.
2. **Scope leaking into later closures.** `BuiltAt` re-enters a scope during layout. A
   component whose render builds a list or `uniform_list` item closure would capture the scope
   only for what it builds now, as upstream's `Div`s do. Keep animation and tooltip closures
   unscoped (§2).
3. **`window()` before the first frame.** Lyrics helpers read it. The hearth shadow keeps
   900×600, so check that no Kiln code calls `kiln_ui::zoom::window()` directly from Markify.
4. **Rounding change before the merge (step 4).** Markify at non-100% zoom changes between
   steps 4 and 6 (scale 1.0 until `set_window` is wired). This is harmless, since baselines are
   at 100%, but don't release from a commit between them.
5. **Render determinism at 300%.** Lavapipe at 2560×1600 can't finish the lyrics fade
   (upstream docs). The 900×1400 screens are cut to the 5120×3200 screen at 2×, which is fine.
   Expect each extra screen to need `RENDER_SETTLE_MS` tuning, and render the reference and
   Kiln with the same knobs.
6. **History size.** Upstream added about 25 MB of report PNGs (`reports/2026-12-05/`). They
   come in with the merge; nothing to do but know it.
7. **Theme literal churn.** Adding `margin_zooms` breaks every `ContextMenuLook { .. }` literal
   (2 apps + kiln-ui tests). It's mechanical, but it touches Flint's theme.rs (Kiln's own
   lines, not upstream's).
8. **Upstream moving on.** Upstream has newer branches (`artist-*`, `connect*`,
   `library-search`, `clickable-links`). If main moves past ee8c109 before step 6, either pin
   the merge to `ee8c109` (`git merge -X subtree=apps/markify ee8c109`) or redo §1 for the new
   commits.

## 8. Open questions for the owner

1. **Context menus for Flint:** keep the edge margin in window points and fit the menu inside
   the window at any zoom (upstream's rule), or keep Flint as is? The plan keeps Flint as is
   (`margin_zooms: true`, no fit).
2. **Drag band for Flint:** take `zoom::chrome` (never shorter than the traffic lights when
   zoomed out)? It would change Flint at 50–90% only.
3. **Capped chrome for Flint:** Flint's strip, list column and toolbar grow without limit at
   300%. Adopt `cap`/`scoped` per piece, as Markify did, as a later Flint feature?
4. **kiln-dev → kiln-ui dependency** for the `zoom:` step (proposed), or a `DevApp::dev_zoom`
   hook and no dependency?
5. **Queue drawer:** upstream's dim layer is a hand-rolled scrim (0.45 black, occludes, click
   closes) and an edge panel with a shadow. Keep it in the app (proposed for this sync), or
   later make a shared `Drawer` on `Scrim` with an overridable colour?
6. **`text_width` (measured titles)** and **`row_columns` (give-way columns):** leave them in
   hearth (proposed), or make them shared `kiln_ui::text::width` and a priority-drop helper
   later?
7. **Render scripts:** port upstream's bare-`~` handling (`from_home`) into
   `tools/linux-render/render.sh`?
8. **Baseline re-record:** OK to re-record the Markify baseline after step 6, since 2–3 screens
   change at 100% by upstream's design (palette, queue)? Acceptance is against the upstream
   reference, not the old shas.

## 9. As built (2026-12-08, branch `markify-ee8c109`): what the plan got wrong or left out

Built on main `a708a40` (kiln-dev-fix and url-cache merged), with the owner's defaults for §8:
Flint unchanged (1–3, `margin_zooms: Set(true)`), kiln-dev depends on kiln-ui (4), the
drawer, `text_width` and `row_columns` stay in Markify (5–6), Markify baseline re-recorded (8).

- **Upstream moved during the work** (`d965292`, 19 commits past ee8c109 by 13:30), so
  step 6 is a manual pinned merge, `git merge --no-ff -X subtree=apps/markify ee8c109`,
  not `script/sync markify` (which merges whatever `markify/main` is).
- **§4 step 8 / §8 question 8: only the palette changes at 100%.** Upstream's queue,
  liked and home at 100% are byte-identical to the old baseline; palette alone changed
  (the active row's key hints are gone).
- **The reference isn't fully deterministic.** Rendered twice from upstream's own tree,
  `album-175`, `album-300` and `menu-300` came out in two variants: one 129×1 device-pixel
  row at the sidebar's foot (y = 1616 of 1800, max delta 18/255) plus two lone pixels at
  300%. Everything else was identical run to run. Kiln's renders match one of upstream's
  two variants on each.
- **§3 root.rs hunk (4) has two clean-merged leftovers to remove:** upstream's own
  `rows_height` (it comes in outside the conflict, above `impl Render`; import
  `kiln_ui::windowing::rows_height` instead) and upstream's `spacer` closure in
  `page_frame` (unused once the gap is `w.gap(len)`).
- **Lockfiles:** kiln-dev's new kiln-ui dependency adds one line to the root `Cargo.lock`
  (step 5) and to `apps/markify/Cargo.lock` (comes in with the merge).
- **dev.rs doc:** Markify's step list keeps upstream's `zoom:<factor>` (as it keeps `keys`,
  `pointer` and `wait`, which are also the runner's); the header's list of runner steps
  gains `zoom`.
- **Test counts at ee8c109:** upstream 463 tests (460 passed, 3 ignored). Kiln's Markify
  450 (447 passed, 3 ignored) = 463 − 19 that live in `crates/` (6 zoom, 4 row_window,
  1 spacer rounding, 5 selection, 2 colour, 1 `nearest`) + 6 Kiln-only (3 hearth theme,
  3 soloist keychain), all present before this sync.
- **`BuiltAt` landed in step 1's commit** with the rest of `zoom.rs`; step 2 wires it into
  the components. Its unit test lives in kiln-ui's `tests.rs`
  (`components_size_at_the_zoom_they_were_built_in`): line heights round to device pixels,
  so the KeyHint check is within 1 pt, and the ContextMenu check compares widths inside the
  panel's hairline border.
