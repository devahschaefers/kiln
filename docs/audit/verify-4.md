# verify-4: independent check of extract-4 (cfe0fdf)

Worktree `verify-4` = extract-4 `cfe0fdf`, which already includes main `69be99a` (main has not
moved). Verdict: **MERGE**. I found no pixel or behaviour change. Findings 1–3 are
follow-ups, not blockers.

## Findings
1. **`ButtonLook::INHERIT` now means "no pointer". That's a footgun for the next look
   (button.rs:80, :425).** Before this branch, every enabled `Button` got `cursor_pointer()`.
   Now it gets a pointer only when the look's `cursor` resolves to `Set`. Every look in use
   today keeps the pointer. I checked each one:
   - Flint's primary, secondary, ghost, text_action, row_action and strip are listed in its test.
   - Markify's primary, outline, ghost, text_action, pill_icon, glyph, transport, toggle and play are listed in its test.
   - Flint's outline and danger, and Markify's secondary and danger, come from
     `ButtonLooks::from_tokens`, whose `token_base` sets `PointingHand`.
   - The default `Button::bare`/`new` variant resolves the same way.

   A third app that uses only `from_tokens` gets the pointer on all five variants. But any
   new app look written as `..ButtonLook::INHERIT` silently drops the pointer, and only the
   per-app tests catch it. The doc says so (theme-api.md:150-152). Consider a kiln-ui test
   helper, or making "no cursor" an explicit choice rather than the INHERIT default.
2. **Nit: `ContextMenuLook.width: Inherit` gives a zero-width menu** (popover.rs:514, :528).
   `ContextMenu::new` builds `PopoverPanel::new(0.)`, and only `Set` overwrites that width.
   Everywhere else, Inherit means "set nothing". Neither app hits this (both use `Set`), and
   neither does `from_tokens` (`space.xl * 9`).
3. **Nit, docs.**
   - theme-api.md:152 is garbled ("every look but the inert ones does").
   - theme-api.md:272 says "Flint and Markify set every field", which isn't literally true:
     Flint's `StatesLook` ghost and message, Markify's `notice`, and some `ButtonLooks`
     variants are `from_tokens`. Those parts are never rendered by that app, so pixels don't
     depend on them. It should say "every field they render".
4. **Info: the builder's 6 differing states are timing, confirmed.** Details are in the table
   below. For the four that still differ, every pixel that differs between main and
   verify-4 also differs between runs of the same build (0 px outside same-build variance).
   - The loading pair is breathing phase.
   - offline-hover-retry is the live countdown digit.
   - In banner-hover-retry, xdotool sometimes misses the click on "Done". In round 3 it
     missed on both builds, which rendered the same frame (menu still open, no banner).
   - page-hover-next and ratelimited were byte-identical in all 9 cross pairs this time.
5. **Info: my Flint `search-keys` state didn't test keyboard navigation.** The selection
   didn't move on either build, so the xdotool key wasn't delivered or wasn't handled.
   Markify's `palette-keys` covers keyboard navigation inside a modal instead (the selection
   moved to row 3 on both builds).

Checked by reading, and found OK:
- **Cursor and hover.** The empty-hover skip (button.rs:486) changes only the inert looks.
  Every other enabled look has a non-empty hover, so it still gets `.hover(..)`. Disabled
  buttons keep `.hover(|s| s)`.
  - `inert_button` and `inert_play_button` now match main's plain divs exactly: no hover
    style, no cursor, so GPUI registers no hover listener and no stale `hover_state`
    (gpui-pre div.rs:2906).
  - Dead↔alive swaps reuse one id (`bar-*`), and both sides are `Button`s in the same type
    scope. So the element state carries over just as it did between main's two divs.
  - The added `"kiln-button"` group is inert, because no transport look sets `hover.icon`.
- **Transport buttons.** The call-site handlers, `stop_propagation`, `occlude`, tooltips,
  `drag_over` and `group_hover(CARD_GROUP)` are untouched and forward through
  `InteractiveElement`.
  - Glyph size is `size × 0.5` or `× 0.42`, zoomed by the same `px`.
  - Colours: MUTED or QUIET at rest, ACCENT through `icon_color` when on, ON_ACCENT on the play disc.
  - The `on_dot` child still comes after the glyph.
  - `inert_button` still takes clicks: `bar-lyrics` toggles lyrics, as on main.
- **Toast, states, modal, context menu.** Every value is equal to the old inline code: the
  pill's 12/20/1/8/18/8/13 and shadow (0,6,20) at 0.5; the ghost's `min(h/2, 6)`; the
  message's 140/44/20/16/15/6/400/13/20/18; the notice's 60/14/META; the modals' radius 14
  and 12, and shadows (0,24,70) and (0,24,64) at 0.55; the scrim at 0.35.
  - Flint's scrim is still a non-occluding sibling, and Markify's is still the occluding
    parent with a `stop_propagation` child.
  - Both panels still occlude. Focus is handle-based, and `key_context("Search")` is kept.
  - Context menu: priority 2, `anchored` + `snap_to_window_with_margin(8)`. The text and fg
    sit under the call-site styles, as before. Dismissal code is unchanged.
- **Motion.** Appear is 180 ms, `ease_out_quint`, top `8·(1−t)`, opacity `t`. Breathe is
  1400 ms repeat, `bounce(ease_in_out)`, `0.55 + 0.45·t`, on the same wrapper `div`. The
  animation ids sit inside a stable type scope, and the phase starts when the element state
  is first created, as before.
- **Neutrality.** There are no app literals in kiln-ui outside tests. Every `from_tokens` is
  derived from tokens. Toggle 36/20/16/2 and item `pad_y` 6 still come out equal to Flint's
  numbers under the neutral tokens, but they are derived, which closes verify-3 finding 3.
- **Ledger.** It is complete for what moved: pill ×2, Appear, states ×2, context_menu ×4,
  modal ×2, and the music.rs row widened.

## Checks (vs the builder's claims)
| Check | Builder | verify-4 |
|---|---|---|
| crates test / clippy -D warnings | 94 / 6 ignored, 0 | 94 passed / 6 ignored / 0 |
| Flint build / test / clippy | 331 | 0 warnings / 331 passed / 0 |
| Markify build / test / clippy | 425 + 3, 1 warning | 1 warning (`SearchScope::route`) / 425 + 3 ignored / 0 |
| baseline.sh | 16/16 | 16/16 identical (runs/20261206-083102, load ~7) |
| 6 timing states, main 69be99a vs verify-4, 3 rounds each, 9 cross pairs | timing | page-hover-next 9/9 and ratelimited 9/9 identical. banner-hover-retry 5/9 (round 3 missed the click on both builds; main3 == v4-3). offline-hover-retry 2/9 (countdown digit; main differs from main too). loading-home and loading-album 0/9 (breathing). All 0 px outside same-build variance |
| 16 extra states (mine), main vs verify-4 | — | 15/16 identical on the first pass; the 16th (`bar-play-hover-pause`) was 9/9 identical over 3 rounds (the first difference was the elapsed-time label, 0:01 vs 0:00). Markify: palette + ↓↓↓, click inside the palette (stays open), click on the scrim (closes), context menu snapped at the window edge (1000×560) and keyed ↑↑, a toast with no action, dead shuffle/lyrics hovered at zoom ×2, a click on the dead play disc, play hovered then paused. Flint: right-click menu near the bottom-right edge, menu + Esc (closes), search sheet + ↓ (see 5), click inside the sheet (stays), click on the scrim (closes), Spam folder |

Load was 7–36 throughout, from other agents' builds.
Renders and diffs are in `/mnt/hdd/devah-home/kiln-render/verify-4/` (`r1-*`, `r2-*`, `r3-*`, `t1..3-{main,v4}`, `timing-*.txt`).
