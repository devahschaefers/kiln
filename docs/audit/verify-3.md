# verify-3: independent check of extract-3 (4462a10)

Worktree `verify-3` = extract-3 + main `e5a112b` merged (clean, docs only). Verdict: **MERGE**.
No pixel or behaviour change found. Findings 1–3 are follow-ups, not blockers.

## Findings
1. **The builder's "19 states identical" has no artifact behind it.** Its last
   `~/.local/share/kiln-render/x3/compare.txt` (round3, 04:02) says 18/19:
   `flint-context-hover` DIFFERS because main's render missed the hover (no row lit). I
   re-rendered it and the result is identical (below). There's no code problem; the claim was
   just never re-checked.
2. **docs/theme-api.md doesn't cover what this step added.** It has no `PopoverLook`/`PopoverPanel`
   (`.bounded`), `PopoverLabel`/`PopoverItem`/`PopoverDivider`, `Toggle`/`ToggleLook`,
   `KeyHint`/`KeyHintLook` or `tooltip`/`TooltipLook`. The §4 caveat (line 167) still reads as an
   open "re-check before moving … the bounded popover panel". It should record the outcome: the
   scroll id is now `popover-panel` inside the `PopoverPanel` type scope (popover.rs:275), and
   nothing outside reads it (no `ScrollHandle`, `track_scroll` or `scroll_to` on any popover in
   either app; dev steps use coordinates). Smaller points: line 150 says wrappers keep their
   signatures, but `with_key`/`glyph_with_key` changed (an app-internal helper, which is fine).
   And `glyph_color` (button.rs:427) lets a `Disabled::Paint` icon beat the call site's
   `icon_color` too, which the doc doesn't say.
3. **Nit, kiln-ui neutrality.** `ToggleLook::from_tokens` hard-codes 36/20/16/2 (toggle.rs:71-74),
   which is exactly Flint's switch, and `PopoverItemLook::pad_y` is `space.xs + 2.` (popover.rs:180).
   There are no app colours, and both apps set every field, so pixels don't depend on these. They
   should be derived from tokens or commented as neutral defaults.
4. **Info:** the builder's report gives "crates 32+2". Its own log and mine both show kiln-core
   24 + 1 doc, kiln-ui 26 + 3 ignored doc.
5. **Info (pre-existing, not this branch):** if the pointer lands on a menu item before the menu's
   first paint, GPUI paints the hover background (live hitbox) but not the hover text colour
   (stored hover state). Nothing redraws, so the frame holds. I reproduced it on the **main**
   build (Flint compose From menu, click then immediate move: row text 204 = BODY under the
   hover ground). This was the cause of one verify-3 flake below.

Checked by reading, and found OK:
- **Every moved widget.** Each one gives the same style values as the old code:
  - Popover: panel, label, item and divider. The shadow is `elevation.popover` = (0, 16, 48, 0) at 0.5 black, zoomed like the old `px`. The border is 1 device px, as `border_1` was.
  - Toggle and KeyHint.
  - Tooltip: `fonts.ui` = `FONT`, 9/5 padding, radius 7, 1px EDGE border, POPOVER ground, BODY text at 12.
  - Flint's strip: 36 square, radius 9, glyph 18 QUIET, active BODY on HOVER, hover ground with no glyph change.
  - pill_button, pill_icon_button, glyph_button and row_icon_button. Each has no active state, `flex_none` and centring where the old code had them, and the group hover is innermost-wins, so the new `"kiln-button"` group can't leak.
- **Outline look.** outline = pill + {pad_x 14, my 0, border 1, rest fg BODY / border LINE_STRONG}, which is exactly extract-2's values (and Hearth's test asserts it).
- **Element ids.** RenderOnce ids are scoped by type name, so they are stable from frame to frame; hover, click and tooltip state stay put.
- **Click handling.** `with_key`/`glyph_with_key` only re-type the child, and every `stop_propagation` stays in the call-site handlers.
- **Deleted Hearth copies.** `quiet_button`, `row_action`, `toggle` and `ButtonLooks.secondary` have no readers: it compiles, and every Markify `Button` names a variant.
- **Transport glyphs.** They are untouched, with no half-converted leftovers. Each has its own `on_dot`, `veil` hover and size×0.5 glyph, so skipping them is reasonable.
- **Ledger.** It is complete for what moved.

## Checks (vs the builder's claims)
| Check | Builder | verify-3 |
|---|---|---|
| crates test / clippy -D warnings | 32+2 / 0 | kiln-core 24+1 doc, kiln-ui 26 + 3 ignored / 0 |
| Flint build / test / clippy | 0 / 329 / 0 | 0 warnings / 329 passed / 0 |
| Markify build / test / clippy | 1 / 424+3 / 0 | 1 warning (`SearchScope::route`) / 424 + 3 ignored / 0 (no flakes) |
| baseline.sh | 16/16 | 16/16 identical (runs/20261206-051036) |
| builder's 19 states, my main (e5a112b) vs verify-3 builds | 19/19 (own compare.txt: 18/19) | all identical; context-hover now identical |
| 10 extra states (mine) | — | all identical: Markify queue-menu hover on a key-hinted item, sidebar menu last item hover, selection bar + glyph hover + tooltip at zoom ×2, toast Undo hover at zoom ×2, row hover at zoom ×2, queue × glyph hover, home card glyph hover + tooltip; Flint compose From popover + item hover, filter at zoom ×2 + item hover, context hover |

In the first batch of 28 renders, 6 differed: markify menu-keys and menu-scroll, and flint menu-hover,
settings-off, strip-hover and compose-from-hover. All were timing flakes on a box at load ~15:
- menu-keys: 3/3 re-renders on each build were byte-identical, and matched the builder's.
- The other five, re-rendered 2× per build: every state has matching main and verify-3 renders, and the variance shows on main too (menu-scroll's outlier was main's; settings-off and strip-hover vary on main).
- The one verify-3 compose outlier is finding 5, which I reproduced on main.

PNGs: `/mnt/hdd/devah-home/.cache/claude-tmp/claude-1000/-home-devah-Dev/7e9230b6-97fa-48b1-9830-c20e7185aa64/scratchpad/r/`
(`main/`, `v3/`, `redo-*`, `race-*`).
