# verify-5: independent check of extract-5 (fa5a898)

Worktree `verify-5` = extract-5 `fa5a898` plus main `199108c` (AGENTS.md only; no code moved).
Verdict: **MERGE**. I found no pixel or behaviour change. The builder's 3 "timing" states were
not timing: they came from pointer scripts sharing display `:97` with another agent's renders
(finding 1). On a private display all 3 are identical, 9 of 9 each.

## Findings
1. **The builder's 3 differing states were caused by display sharing, not timing.**
   - Cause: x5's `states.sh` picks "any visible window over 1 Mpx" on `:97` and
     sends xdotool moves, wheels and clicks to it while render.sh waits on its lock. During
     extract-5, kiln-dev was rendering Markify on `:97`, so some hovers and wheels landed on
     its window (and moved the pointer over its renders).
   - Reproduced: my own first runs on `:97` found kiln-dev's "Markify" window (0x200001)
     while my Flint render was still queued.
   - On my own display (`RENDER_DISPLAY=:98`, own `KILN_RENDER_HOME`), main 8cca85a against
     extract-5, back to back, 3 rounds each:
     - flint-context-hover-first: 9/9
     - markify-sidebar-z2-scrolled: 9/9
     - markify-queue-long-scrolled: 9/9
     - main-main and v5-v5 were 3/3 for all three.
   - main 199108c now has the rule in AGENTS.md. Re-render anything x5 drove with a pointer on
     `:97` (redo, hover2, extra) on a private display before trusting its "variance".
2. **Pre-existing, not reachable: `row_range` overflows on non-finite input**
   (crates/kiln-ui/src/windowing.rs:66, :73).
   - Failure: with `view_h` or `over` infinite or around 1e30, `row_at` saturates to
     `usize::MAX` and `at + row_at(..) + 2` panics in debug (wraps in release).
   - It is the same arithmetic as main's Markify code. My property test hit it on 515,424
     special-float inputs, and old and new panic on exactly the same ones.
   - Layout never feeds it such values. Worth a `saturating_add` now that it is a public,
     shared function.
3. **Info: Markify has no sidebar collapse.** So the "sidebar collapsed/expanded" state became
   these sidebar windowing states:
   - the sidebar keyboard jump (`cmd-alt-down` ×25, plus ×12 at zoom ×2), which drives
     `row_child` through `scroll_to_item`;
   - a 60-click wheel down the sidebar with 150 playlists (`MARKIFY_FIXTURE_BIG=3000`).
4. **Info: my `big-keys-far-up` state didn't exercise the upward keyboard jump.** After
   `scroll:90000,select:3,keys:k`, neither build shows the selected row in view. Both builds
   render the same frame. The property test covers `near` both ways instead.

Checked by reading, and found OK:
- **WindowOptions, per app.** Flint and Markify get the same options from `WindowSpec` as
  from main's literal:
  - bounds `Bounds::centered(None, size)`, computed at the same point, before
    `open_window`;
  - `window_min_size` 800×600 (Flint) and 900×600 (Markify);
  - title "Flint" / "Markify";
  - `appears_transparent: true` and `traffic_light_position: Some((20,18))`;
  - `WindowBackgroundAppearance::Opaque`;
  - kind: Flint `Normal` (was the Default), Markify `PopUp` iff `shot_requested()`;
  - everything else `Default` on both sides: focus, show, is_movable, app_id,
    display_id, window_decorations.
  - `cx.activate(true)` still follows the open, and `expect("open window")` is kept.
- **Quit on last window.** It is the same closure, and it is registered at the same point
  (after `menus::install` / `bind_keys`, before the window opens).
- **Menus and keys (Flint).**
  - The menu bar has the same entries in the same order: Settings…, separator, Services,
    separator, Hide Flint, Hide Others, Show All, separator, Quit Flint; then File > New
    Message.
  - The keys are cmd-q, cmd-h and alt-cmd-h, with no context, and the handlers are the same
    (`quit`, `hide`, `hide_other_apps`, `unhide_other_apps`).
  - Only the action namespace changed (`flint_menu::*` → `kiln_shell::*`). Nothing anywhere
    in the repo (code, tests, docs, dev steps) still names `flint_menu`.
  - Flint's zoom keys are the same 5 bindings in the same order, with no context, and with
    the Windows `cfg` arms moved as they were.
  - The Settings (cmd-,) and New Message (cmd-n) bindings are untouched.
- **Markify.** It gets no `set_menus`, no `bind_app_menu_actions` and no `zoom_bindings`.
  keys.rs (its 4 zoom keys) and app.rs are not in the diff.
- **RootLook.** Both themes resolve to `bg c(BG)`, `text_color c(STRONG)`,
  `font_family(FONT)` and `text_size 14`, applied after `relative/size_full/flex/flex_col`
  at the same spot in the root div's chain. The font is set by family only, as before (no
  fallbacks added). Both apps' tests pin these values.
- **drag_band.** Same id `"drag-band"`, the same handler (double-click →
  `titlebar_double_click`, else `start_window_move`), and the same app-side size and place.
- **Cursor.**
  - `INHERIT` → `Token` adds no pointer anywhere. The only looks on main that resolved to
    "no pointer" were Markify's `glyph_box` descendants `inert` and `inert_play`, and both
    now call `.no_cursor()`.
  - Every other look in both themes already had `cursor: Token`, or got
    `PointingHand` from `token_base`. That covers Flint primary, secondary, ghost,
    text_action, row_action, strip, outline and danger, and Markify primary, ghost,
    outline, text_action, pill_icon, glyph, transport, toggle, play, secondary and danger.
  - The `Button::bare` users (Flint strip; Markify glyph, pill_icon and transport via
    `Themed`) point as before.
  - No popover or context-menu item builds on `ButtonLook`.
- **ContextMenu.** Both apps set `width: Set`, so they render the same. Inherit now sets no
  width, which fixes verify-4 #2.
- **Windowing.** I checked these line by line against main:
  - `plan_rows`: same `scroll_view` maths, the same fallback to `viewport.height`, the
    same clamp at `max_offset`, and `top` read only when `(route, n)` matches.
  - `covers` / `redraw_probe` are unchanged.
  - `Reveal { lead: 2, home_below: 5 }.top_row()` equals main's `i < 5 → offset 0,
    else row_child[i-2]`.
  - The sidebar's `max(1)` clamp is kept.
  - kiln-ui's `px` is hearth's `px` (hearth re-exports `kiln_ui::zoom`).
- **Property test, old vs new**
  (`/mnt/hdd/devah-home/kiln-render/verify-5/verify5_windowing_prop.rs`, run as a
  temporary kiln-ui integration test and not committed): all passed.
  - `row_range`: 2,000,000 random inputs, including n 0–20 000, h ≤ 0 and tiny h,
    negative y, negative view_h, top `None`/`Some`, and reveal and near both in and out of
    range.
  - The full grid of special floats (±0, 1e-30, 1e30, ±∞, NaN) × n × top × reveal × near.
    I compared the result or the panic.
  - Run splitting: 200,000 random cases. The children sequence and `row_child` are
    identical for the track page (old `run` loop vs `RowRuns` + `piece_of`) and the sidebar
    (old `next`/spacer loop vs `RowRuns`, Liked at child 0). Masks were both random and
    window-plus-cursor.
- **Neutrality.** shell.rs and windowing.rs hold no app values outside tests ("Ember", 20/18
  and the 20 pt test row are test fixtures).
- **Ledger.** It is complete: 4 Flint rows (main.rs, menus.rs, app.rs, root.rs) and 3
  Markify rows (main.rs, and root.rs ×2 for shell and windowing). The theme.rs `RootLook`
  lines are app looks, not moves.
- **Docs.** The theme-api additions match the code. "Markify binds its own four zoom keys"
  is true (keys.rs:274-277). The facts in windowing-flint.md check out against list.rs:
  `ROW_HEIGHT`, `SECTION_ROW` 26, the 400 px load trigger, and TODO §4.

## macOS-only lines changed
No `cfg(target_os = "macos")` line was added, removed or moved. The only `cfg` lines that
moved are the Windows zoom-key arms (`cfg(target_os = "windows")` and its `not`), from Flint's
app.rs:66-69 to kiln-ui shell.rs:219-222, verbatim.

Moved code whose effect shows only on a Mac, which the lead should check there:
- **Both apps, transparent titlebar.** `appears_transparent: true` with the traffic lights
  at (20, 18) (shell.rs `options`, from the Flint and Markify main.rs).
- **Markify, window kind.** `WindowKind::PopUp` only on screenshot runs; otherwise `Normal`.
- **Flint, menu bar.** The app menu's order, the Services submenu, and the ⌘ shortcuts shown
  next to Hide / Hide Others / Quit. Those come from `kiln_shell::*` keybindings now.
- **Flint, keys.** ⌘Q quits, ⌘H hides, ⌥⌘H hides others, and Show All. On Linux, Super+Q
  quits on both builds and Super+H does nothing visible.
- **Both apps, drag band.** A double-click on it runs `titlebar_double_click` (zoom or
  minimise per System Settings). There is no window manager on Xvfb, so nothing happens
  there on either build.
- **Markify.** No menu bar and no ⌘Q, as before (checked by reading).

## Checks (vs the builder's claims)
| Check | Builder | verify-5 |
|---|---|---|
| crates test / clippy -D warnings | 133 + 8 ignored, clean | 133 passed / 8 ignored / 0 warnings |
| Flint build / test / clippy | 333 | 0 warnings / 333 passed / 0 |
| Markify build / test / clippy | 436 + 3, 1 warning | 1 warning (`SearchScope::route`) / 436 passed + 3 ignored / 0 |
| windowing old vs new | 4 tests moved | property test: 2M random + special-float grid + 200k run splits, all equal |
| baseline.sh | 16/16 | 16/16 identical (runs/20261206-115659, load ~8) |
| 3 "timing" states, main 8cca85a vs verify-5, 3 rounds, `:98` | timing | context-hover-first, sidebar-z2-scrolled and queue-long-scrolled: 9/9 cross each, main-main 3/3, v5-v5 3/3 (finding 1) |
| 25 extra states (mine), 2 rounds per build, `:98` | — | 23/25 identical 4/4 (main-main and v5-v5 1/1 each; Super+Q has no frame on either: the app exits). 2 vary on both builds alike, 0 frames only v5 rendered |

The two extra states that varied:
- `flint-key-new-message`: 2/4 cross. It is the To field's caret (2×40 px, blink phase), and
  both frames appear on both builds. In a separate 3-round run it was 5/9 cross, with
  main-main 1/3 and v5-v5 1/3.

`big-refresh-scrolled` never settled (rc=8) on either build:
- The only differing pixels are the live progress bar and its elapsed digit (0:28 vs 0:29).
- main differs from main there too, and both v5 renders matched main round 1 except for
  30 px of that digit.

My 25 extra states, Markify (`MARKIFY_FIXTURE_BIG=3000` unless noted):
- **Data change while scrolled.** Liked scrolled 60 000 pt, then a Liked drop onto the queue
  (the queue changes, playback starts and the page re-renders). Also
  `MARKIFY_FIXTURE_MIRROR=1` with a delayed fixture-mirror sync landing after the scroll.
- **Route swap.** Liked scrolled → playlist 0 scrolled (same n, different route).
- **Reveal.** Row 2000 from Home; row 3 and row 5 (the `home_below` edge) from scrolled
  60 000.
- **Keyboard jumps.** select 1500 + `j`, and select 3 + `k` from 90 000 down (finding 4).
- **Sidebar.** Keyboard jump ×25, the same ×12 at zoom ×2, and a 60-click wheel.
- **Window sizes.**
  - Launch at the minimum 900×600, scrolled.
  - Live resize to the minimum (1800×1200 px) while scrolled 60 000.
  - Resize below the minimum (1000×700 px; Xvfb has no WM to enforce it).
- **Keys.** Super+Q then Super+H (Markify stays open on both), and Super+Shift+= twice (no
  binding on either).

My 25 extra states, Flint:
- Super+N (New Message, via its binding; the two frames are the caret's blink, on both
  builds).
- Super+, (Settings).
- Super+= / Super+Shift+= / Super++ (zoom).
- Resize to the minimum 1600×1200 px, and below it to 1000×800.
- A double-click on the drag band.
- Super+H.
- Super+Q: the app exits with code 0 on both builds, so `kiln_shell::Quit` dispatches.

Renders, lists, scripts and logs are in `/mnt/hdd/devah-home/kiln-render/verify-5/`:
- `timing-*`, `extra-*`, `*.out`, `states.sh` and `run.sh`;
- `prop.log` and `verify5_windowing_prop.rs`;
- `refresh-crop.png` (the progress-bar digit).

Load was 7–21 throughout, from the kiln-dev verifier's builds.
