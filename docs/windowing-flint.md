# How Flint would adopt `kiln_ui::windowing` (proposal, not done)

Flint's list (`apps/flint/crates/flint/src/views/list.rs`) builds, lays out and paints every
loaded conversation on every frame, inside one `overflow_y_scroll` page (`page()`), and
loads 50 more when the bottom is within 400 px. Its TODO §4 ("a virtualized list") leaves
the fix open, to be decided with the memory policy. Adopting the primitive is that feature,
so it is not done in extract-5. This note says what it would take.

## What the primitive gives
- `row_range` / `RowWindow::plan`: which rows of a run of equal rows are near the view
  (with an overscan), from the page's `ScrollHandle`, including where the run starts below
  a header of any height (`first`: the run's first child, read from the last frame).
- `RowRuns`: the built rows plus one spacer per run of unbuilt ones, and `piece_of(row)` for
  `scroll_to_item`. The page stays one scroll container, so the header, the "Mark all done"
  hover and the infinite-scroll check keep working on the same `ScrollHandle`.
- `RowWindow::redraw_probe`: asks for one more frame when a jump moved the view past the
  rows built.
- `Reveal`: bring a row into view at `lead` rows below the top.

## What Flint's list needs beyond Markify's
1. **Sections.** The inbox and folders are date sections (`thread_sections`): a 26 pt
   section row and a 4 pt gap, then 48 pt rows (`ROW_HEIGHT`). Each section is one child
   `div` holding its header and rows today. Options, smallest first:
   - Flatten: make each section header and each row a direct child of the page. Section
     rows then have a different height, so the window can't be one `row_range`. Plan each
     section as its own run (`RowWindow::plan` per section with that section's first child
     as `first`), or
   - add a `row_range` variant over a prefix-sum of heights (two heights: header, row).
     That stays pure and testable like `row_range`.
   The "Mark all done" preview line is drawn from the header down `last_done` rows by
   arithmetic, so it does not need those rows to be built.
2. **Bundles and the smart inbox's group rows** (`render_inbox`) sit above the sections and
   would stay part of the header, built in full.
3. **Keyboard cursor** (j/k): pass the cursor row to `keeps(i, cursor)` and `near`, as
   Markify does, so the selected row is always built and a jump brings its screen.
4. **Hover state.** Row hover is keyed by `("row", ix)` element ids. A row scrolled out and
   back is rebuilt with the same id, so its hover state comes back. `hovered_row` lives in
   the app, which is fine.
5. **Infinite scroll** stays as it is (reads the same `ScrollHandle`); with windowing, a
   1,000-row list costs about a screen of rows per frame.

## Alternatives considered
- GPUI `uniform_list`: every child the same height, and its own scroll container, so the
  header and sections could not scroll with the rows.
- GPUI `list` (`ListState`): mixed heights, but its own scroll model (`ListState` instead of
  `ScrollHandle`) and an explicit `splice` on every change. Reasonable for a pure feed; it
  would mean replacing `page()` for the list screens.
- gpui-base `v_virtual_list`: needs every item's size up front.

## Steps (when the owner picks this up)
1. Flatten `thread_sections` into header and row children; keep ids.
2. Per section, `RowWindow::plan(.., first: Some(child of the section's first row), ..)`
   (or the two-height `row_range` above); build kept rows, `RowRuns` spacers for the rest.
3. Add `redraw_probe` next to the page; route j/k through `near`.
4. Check: baseline renders unchanged at the top; a 1,000-row mailbox scrolled to the middle
   and end renders the same as without windowing; frame time drops (`FLINT_OPEN` + render).
