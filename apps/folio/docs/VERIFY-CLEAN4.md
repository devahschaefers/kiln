# Folio clean-up round 4: independent verification (VERIFY-CLEAN4)

Verified 2026-12-08 on lemonstuff, branch `folio` at `de2094f`. The range is `acb6a5b..de2094f`:
the builder's fixes for VERIFY-CLEAN3 (M-1, M-2, L-1..L-7, the nits and the design pass).

## Verdict: PASS (no blockers; two Mediums to fix before `main`)

**Everything VERIFY-CLEAN3 asked for is fixed.**
- **M-1:** the countdown ticks live with no pointer. Try Again never moves, and the first real
  click retries. The store-race fix works, and check-retry really fails without it.
- **M-2:** a wide sidebar narrows to fit at every width from 1200 down to 420 pt.
- **L-1..L-3:** the hostile answers read right while streaming and when finished. A display cut
  off by Stop or a failure now shows its TeX whole.
- L-4, L-6, N-1, N-2 and N-3 are fixed. L-5 and L-7 are fixed, each with a residual below.

**The fixes brought two new Mediums.** Neither loses data, but both are visible on ordinary
answers:
- **M-1:** the L-1 "prose between `$$`" test also catches real formulas whose variables are
  words. "Attention(Q, K, V) = softmax(…)" and "Precision = …, Recall = …" now show as raw
  `$$ … $$` source. `\[ Loss = CrossEntropy(…) \]` loses its backslashes and shows as
  "[ Loss = … ]".
- **M-2:** the table fade's invisible markers are real text. Copying a selection that crosses a
  table puts `<folio-edge/>` on the clipboard.

## Setup

- **Builds:** release, in `~/Dev/.kiln-target/folio`, with the AGENTS.md flags.
- **Display:** `:96` only, at scale 1 and 2 (`script/shots` renders at 2), with NVIDIA Vulkan.
  - `render.sh --stop` ran at the end.
  - No Xvfb, Folio, mock, fake-browser or xclip process is left.
- **Network:**
  - Every check and every run of mine was in `bwrap --unshare-net`, except check-text and
    check-store-lock (as before: they make no network calls).
  - All AI traffic went to `script/mock-openai`, or to a scratch copy of it. The copy adds
    `#adv<name>`, which serves an answer from a file, and `#ms<n>`, which sets the stream's pace.
  - `FOLIO_LIVE` was never set. The only keys used were made-up `sk-mock-…` strings.
- **Documents:** corpus PDFs only (`paper.pdf`, `spec.pdf`).
- **Input:** real XTEST clicks, drags, wheel and keys, plus `xdotool windowsize`. Dev steps were
  used only to set up state.
- **The code:** I restored the one temporary edit (the store-fix revert, below) with
  `git checkout`, and rebuilt HEAD after it.

## Gates

| Gate | Result |
|---|---|
| `cargo test --workspace` | **250 passed, 0 failed, 1 ignored** (43 + 153 + 42 + 7 + 5) |
| `cargo clippy --workspace --all-targets` | **0 warnings** |
| check-ask (35), check-baseline (30), check-clipboard (5), check-files (6), check-install (6), check-math (8), check-names (6), check-nav (9), check-panels (9), check-retry (5), check-secrets, check-signin (39), check-store-corrupt (6), check-typing (13), check-watchdog | all **exit 0**, every line `ok`/`pass`, in `bwrap --unshare-net` |
| check-text (18), check-store-lock (6) | **exit 0**, outside the sandbox |
| check-retry **with the store fix removed** | **exit 1**: "FAIL a key connected while the store was held stays connected when it frees (done, 1 turns)" |
| `script/app-icon` | output **byte-identical** to the committed `AppIcon.icns` |

`crates/`, Flint and Markify are unchanged in the range.

## VERIFY-CLEAN3 items

| # | Verdict | How checked |
|---|---|---|
| M-1 frozen countdown | **Fixed** | Below (`c3-m1-countdown-live-1x.png`) |
| M-1 store race | **Fixed**; the normal startup order loses nothing | Below |
| M-2 wide sidebar | **Fixed** (nit N-2 below 420 pt) | Sweeps with Ask closed and open, and real clicks (`c3-m2-*.png`) |
| L-1 prose between `$$`s, cite in a formula | **Fixed** for the reported cases (regression: M-1) | `#hostile` streaming at 250 ms a chunk, and finished (`c3-l1-l3-hostile-*.png`) |
| L-2 unclosed display | **Fixed** | Stop and `#fail` landing inside a long display (`c3-l2-stop-and-fail-in-display.png`) |
| L-3 `\[1\]` | **Fixed** | `#hostile`; `\[2\]` mid-sentence too |
| L-4 Title Case | **Fixed** | By reading, and the find bar on screen |
| L-5 wide table | **Fixed** (residuals M-2, L-1, L-2, L-3) | Below |
| L-6 dark lit row | **Fixed** | `c3-l6-l7-view-menu-model-menu-dark.png` |
| L-7 two "one page" items | **Partly** (L-6 below) | The View menu and the menu bar |
| N-1 display in a quote | **Fixed** | "F = ma" is drawn inside the quote (`c3-l1-l3-hostile-final.png`) |
| N-2 held prose | **Fixed** | Streaming grabs: prose after a stray `$$` shows at once |
| N-3 icon rim | **Fixed** (nit N-3) | Rendered at 512/128/32/16 on light, #1e1e1e and black (`c3-n3-icon-light-dark-black.png`) |
| Design pass | **Done** (L-4 below) | `design-*.png` |

### M-1 (rate limit) in detail
- **Countdown:** `#rate8`, with the pointer parked in the window's corner and nothing touched.
  - `retrystate` each second read "0:08, 0:07, … 0:01, Try Again".
  - Grabs each second show the same.
  - The button's left edge and top stay at (603, 313), height 32. The width moves
    133 → 132 → 130 → 86 (N-1).
- **The first click lands:** one real click at the button's centre, right after it turned live,
  sent the second request (the mock logged 2). Clicks during the wait do nothing, as intended.
- **Store race:**
  - `early_settings` is filled only by `remember_setting`, which only a reader's action calls.
  - Nothing calls it during the normal startup order before `Reply::Ready`. `set_night` and
    `set_reduce_motion` in the Ready handler don't remember.
  - A two-launch test (key, night and model set in the first launch, then a plain relaunch)
    kept every row: `ai_connected 1`, `ai_key_hint`, `ai_model`, `ai_provider key` and `night 1`.
    The relaunch read back night on and key connected.
  - The only way an early value wins over a remembered one is a reader acting before the store
    answers. Then their newer action should win. The edge: a ChatGPT sign-in started while
    another process holds the store makes a new host id, which replaces the remembered one.
    That is harmless.

### L-5 (table fade) in detail: is the one-pixel-marker hack robust?
- **Scrolling: yes.** In a 30-row and a 400-row table, scrolled so that neither the header nor
  the row under the table is on screen, the fade is still drawn: the rows' lines thin out at the
  edge. It follows a horizontal scroll and goes once the last column is reached
  (`c3-l5-tall-scrolled-fade-light-night.png`).
- **Themes: yes.** Light, dark and night. The fade is drawn in `sidebar_bg` at paint time.
- **One row: yes.** A header-only table, a one-row table and a narrow table all draw right
  (`c3-l5-one-row-list-light-dark.png`).
- **Inside a list: yes. Inside a quote: no** (L-2).
- **Large table: fine.** 400 rows × 6 columns (27 KB) streamed with 800 extra markers. Scrolling
  100 wheel notches took 0.57 s, with no stalls I could see. The HUD's frame CPU
  (1.8 / 48 / 63 ms) covers the whole stream, because the answer is re-parsed on every delta.
  That cost existed before this range; the markers add nothing measurable next to the
  2,400 cells.
- **Not robust:**
  - The markers are text, so they leak into copy (M-2).
  - The table detection is line-based and looser than GFM (L-1).
  - Quoted tables aren't seen (L-2).

### The switch to the kit's base text view
- **Read:** `gpui-component` 0.9.0's `TextView` is a thin wrapper over the base view. Without
  `.style()`, which Folio never passed, it adds only the stream fade. Its constants (280 ms,
  10 ms stagger, ease-out) are exactly the ones `answer_motion()` now sets.
- **Rendered:** headings, bold, inline code, a link, a numbered list with a nested bullet list,
  a fenced block with its "python" label, a quote with a citation and math, and tables.
  Light and dark both look the same as before (`l2-quoted-table-and-markdown-light-dark.png`).
- **Real inputs:**
  - A drag over prose selects it, and ⌘C copies "Planck's result p. 5 has three parts, …" with
    σ₈ as Unicode.
  - A real click on a "p. 6" citation goes to page 6.
  - No regression, apart from the markers in a copied table (M-2).

## Findings, by severity

### M-1 (Medium, new, from the L-1 fix): real formulas with word-named variables show as raw TeX
- **Where:** `folio-core/src/ai/math.rs`, `prose()`. A `$$…$$` or `\[…\]` body counts as prose,
  and is left as text, when it has **two words of four or more letters** outside commands, even
  when it is plainly TeX (`=`, `\frac`, `^`, `_`).
- **Repro:** a mock answer (`#adv`) with:
  ```
  $$ Attention(Q, K, V) = softmax\left(\frac{QK^T}{\sqrt{d_k}}\right) V $$

  $$
  Precision = \frac{TP}{TP + FP}, \quad Recall = \frac{TP}{TP + FN}
  $$

  The loss \[ Loss = CrossEntropy(y, \hat{y}) \] is minimised.
  ```
- **Seen** (`m1-real-formulas-shown-as-tex.png`):
  - The first two show as raw source: `$$ Attention(Q, K, V) = softmax\left(\frac{QK^T}{\sqrt{d_k}}\right) V $$`.
  - The third shows as "The loss [ Loss = CrossEntropy(y, \hat{y}) ] is minimised.": Markdown
    ate the `\[`'s backslashes.
  - Before this range all three were displays: `prose()` is new in `06b66f3`.
  - `$$H_0 = 67.4 \pm 0.5 \text{ km s}^{-1}$$` still typesets, because `\text{…}` is skipped.
- **Why it matters:** models write formulas this way all the time:
  - "Attention", "softmax", "MultiHead", "Concat";
  - "Precision", "Recall", "Loss", "Accuracy";
  - "Total = Price × Quantity".

  These are exactly the papers Folio is for. The answer view otherwise looks like a typeset
  paper, and these regress to raw LaTeX.
- **Fix direction:**
  - Treat a body with TeX structure (`\frac`, `\left`, `^`, `_`, `=` between terms, `\quad`) as
    a formula whatever its words. Keep `prose` for bodies with no TeX at all, or with sentences
    (punctuated runs of short common words).
  - Add these three to `what_isnt_a_formula_stays_as_written` as formulas.
  - For a `\[…\]` refused as prose, keep the backslashes (escape them, as `\$` already is).

### M-2 (Medium, new, from L-5): copying across a table puts `<folio-edge/>` on the clipboard
- **Where:** `tables::mark` puts the literal inline HTML `<folio-edge/>` into the Markdown the
  view draws. The base view's selection copies that node as its source.
- **Repro:**
  1. Get an answer with a table (any `#widetable`, or the `md` answer in this round's shots).
  2. Drag from the quote above it to "Done." below it, and press ⌘C.
- **Clipboard (real XTEST drag, read with `xclip`):**
  ```
  <folio-edge/> Term Value <folio-edge/>
  H₀ 67.4 <folio-edge/>

  Bullet with a table below
  <folio-edge/> A B <folio-edge/>
  1 2 <folio-edge/>
  ```
  (`m2-selection-over-tables.png` is the answer that was copied.)
- The Copy button is clean: it copies `turn.answer`.
- **Fix direction:** give `Edge` an empty copy text, if the base view's inline elements can carry
  one. Otherwise use a marker the view copies as nothing, or strip it in the view's copy hook.
  Whichever way, check-clipboard or check-ask should cover a selection over a table.

### L-1 (Low, new, from L-5): a line with a `|` over a `---` is taken for a table, and its fade dims the prose below
- **Where:** `tables::mark` and `delimiter`. `---` alone counts as a delimiter row, and any line
  containing `|` before it counts as a header. GFM needs the cell counts to match, and here
  `---` makes a setext heading.
- **Repro:** an answer of
  ```
  Use the pattern `a | b` to match either side
  ---

  <a long paragraph>

  | Parameter | Planck 2018 | Planck 2015 | Shift in units of sigma | Most constraining data combination |
  |---|---|---|---|---|
  | $H_0$ | 67.4 | 67.8 | 0.4 | TT,TE,EE+lowE+lensing |
  ```
- **Seen** (`l1-setext-stray-fade-zoom.png`):
  - The heading gets markers. The next table's fade then runs from the heading's top to the
    table's bottom, so the paragraph's last words at the right edge ("of", "fade") are faded.
  - Copying the heading also copies `<folio-edge/>`.
- **Fix direction:** require the delimiter row's cell count to equal the header's, as GFM does.
  Also have `reset()` clear what was noted after each table's fade, not only before each answer.

### L-2 (Low, residual L-5): a table in a quote gets no fade, and its long cells are cut
- **Where:** `tables::mark` and `short_cells` read `> | Q | R |` as not a table, because of the `>`.
- **Repro:** `> | Q | R |⏎> |---|---|⏎> | quoted table row that is fairly long and keeps going past the edge | 2 |`,
  in an answer whose other tables have only short values.
- **Seen** (`l2-quoted-table-and-markdown-light-dark.png`, the last table):
  - The cell is cut at "keeps going pa" with no fade. Column R is entirely hidden.
  - `short_cells` saw only the unquoted tables, so it set one-line cells for the whole answer,
    and the long quoted cell couldn't wrap.
- **Fix direction:** strip quote markers (as `math::quoted` does) before detecting a table, in
  both functions.

### L-3 (Low, design, residual L-5): the fade runs into a solid frame edge, and hidden columns leave almost no cue
- The fade stops 1 px inside the frame, so the table's right border stays crisp. The table reads
  as closed.
- When the cut falls between columns (the 400-row table: columns 5–6 wholly hidden), the only
  cue is the row lines thinning over ~28 pt of empty padding.
- **Fix direction:**
  - Let the fade cover the frame's right border, so the table looks open on that side.
  - Or draw the cut table without a right border, as Preview and Safari do for overflowing
    content.

### L-4 (Low, design): the empty Ask panel's two states put the passage in different places
- **What happens** (`design-ask-empty-states.png`):
  - With no way to ask yet, the passage is a full quote at the top, and the connect card is
    centred below. This is good.
  - Once connected, the same passage becomes a one-line chip at the foot, above the field, and
    a faint sparkle sits alone in the middle.
  - So when a reader connects from the card, the passage jumps from top to bottom.
- **The sparkle:** it repeats the header's sparkle about 470 pt above it, and says nothing. On the
  owner's "every string must earn its place", a decorative glyph is borderline. An empty column
  over the chip and field reads calmer.
- **Fix direction:** keep the passage where it was: the quote at the top in both states, or
  the chip in both. Consider dropping the sparkle.

### L-5 (Low, pre-existing, owner's eye): a bookmark row says "Page 2" twice
- **Repro:** bookmark a page of a PDF with no outline, or before the outline has loaded
  (`page:2,bookmark` right after opening `paper.pdf`). Open the bookmarks panel.
- **Seen:** "Page 2" over "Page 2" (`l5-bookmark-row-page-page.png`). `panels.rs:855` always adds
  the "Page n" line, even when the label is that same "Page n".
- **Also:** a label made before the outline arrives stays "Page n" forever, though the outline
  would have named it.
- **Fix direction:** when the label is the page, show the one line. Name labels from the
  outline when the panel draws, not when the bookmark is made.

### L-6 (Low, residual L-7): "Single Page" and "One Page Wide" are still two names for "one page"
- Each now has its own icon, and the menu bar has both. That fixes the menu bar's dead end.
- But "Single Page" (paging) and "One Page Wide" (spread) still sit in one menu, and only the
  separator and icon tell them apart (`c3-l6-l7-view-menu-model-menu-dark.png`).
- "One Page Wide" also has no shortcut, though its siblings have ⌘1–⌘4.
- **Fix direction** (VERIFY-CLEAN3's suggestion stands):
  - Preview's split: "Continuous Scroll / Single Page / Two Pages" as one radio group, and
    cover as a toggle.
  - Or rename the paging pair "Scroll Continuously / Page by Page", so neither says "one page".

### Nits
- **N-1:** Try Again's width changes each second (133, 132, 130 pt) and drops to 86 pt when the
  wait ends. The left edge holds, so clicks land, but the right edge twitches. Tabular digits
  would steady it.
- **N-2:**
  - A window narrower than 420 pt (the sidebar's 180 minimum + the 240 pt page floor) can't
    show the sidebar. Its button then does nothing. This is the M-2 class at a size few will
    reach.
  - Folio sets no minimum window size, so macOS allows it. A minimum of about 480 pt would
    close this.
- **N-3:** the icon's brighter rim and ground are Folio's only. VERIFY-CLEAN3 noted the dim rim
  as the family's (Flint, Markify), so the three now differ on a dark Dock.
- **N-4 (pre-existing):** `\[ x^2 \]` mid-sentence becomes a display. The sentence's closing "."
  is left alone on its own line (`m1-real-formulas-shown-as-tex.png`, last line).
- **N-5:**
  - Copying a selected numbered list drops the numbers.
  - Copying a table joins its cells with spaces ("Term Value").
  - I didn't compare against the build before this range; this is likely the kit's behaviour.
- **N-6 (by reading):**
  - With no AI provider, the toolbar has no Ask button (`app.rs:1544`).
  - In a narrow window, pressing the sidebar button hides an open connect card. Nothing on
    screen brings it back; only ⌘↩ or the menu does.

## Fresh pass, with the owner's eye

- **Clean, and better than Preview:**
  - The rate-limit card is now one title and one button that says when, which is better than
    the old sentence.
  - A stopped display shows its source whole.
  - The connect state is calm: the passage, then two buttons.
  - Settings with a key leads with "API key …0000 · Disconnect". The plan sits below a hairline.
  - The welcome is a title, the guideline's sentence and Got It: nothing extra.
  - Find, the context menu (Copy / Select All / Ask), Settings with no key, the outline, and
    dark and night all hold up.
- **What reads unfinished now, in order:**
  1. M-1: a classic formula shown as raw `$$ … softmax\left(\frac…` in an answer that otherwise
     looks typeset.
  2. M-2: `<folio-edge/>` in pasted text. It is invisible until it lands in someone's notes.
  3. L-4: the passage jumping from top to bottom on connecting, and a decorative sparkle.
  4. L-5: "Page 2 / Page 2" in the bookmarks list.
  5. L-6, L-3 and the nits.

## Screenshots (`docs/shots/verify-clean4/`)

| File | What |
|---|---|
| `m1-real-formulas-shown-as-tex.png` | M-1 (and N-4 on its last line) |
| `m2-selection-over-tables.png` | M-2: the answer whose selection was copied |
| `l1-setext-stray-fade-zoom.png` | L-1: "of" and "fade" dimmed at the right edge |
| `l2-quoted-table-and-markdown-light-dark.png` | L-2, and the base text view's Markdown in light and dark |
| `design-ask-empty-states.png` | L-4: connect (light, dark), then ready |
| `l5-bookmark-row-page-page.png` | L-5 |
| `c3-l6-l7-view-menu-model-menu-dark.png` | L-6, and VERIFY-CLEAN3 L-6 fixed |
| `design-settings-key-and-welcome.png` | Settings with a key; the welcome |
| `c3-m1-countdown-live-1x.png` | M-1 fixed: 0:08, 0:01, Try Again, with no pointer |
| `c3-m2-sidebar480-ask-closed-720-520-420-400.png`, `c3-m2-sidebar480-ask-open-1000-900-660-440.png` | M-2 fixed (and N-2 at 400) |
| `c3-l1-l3-hostile-streaming.png`, `c3-l1-l3-hostile-final.png` | L-1, L-3, N-1 and N-2 fixed |
| `c3-l2-stop-and-fail-in-display.png` | L-2 fixed: Stop and `#fail` inside a display |
| `c3-l5-one-row-list-light-dark.png`, `c3-l5-tall-scrolled-fade-light-night.png` | L-5 fixed: one row, a list, scrolled, night |
| `c3-n3-icon-light-dark-black.png` | N-3: 512, 128, 32 and 16 px, plus 32 px at 4× |
