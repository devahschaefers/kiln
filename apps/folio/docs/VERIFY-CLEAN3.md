# Folio clean-up round 3: independent verification (VERIFY-CLEAN3)

Verified 2026-12-08 on lemonstuff, branch `folio` at `3a19bf3`. The range is `a7d8701..1574e4c`
(the builder's fixes for VERIFY-CLEAN2), plus the merged `e0919a4` (app icon) and `e0c1e75`
(Kiln's shared macOS signing).

## Verdict: PASS (no blockers; two Mediums to fix before `main`)

**B-1 is fixed, and fixed properly.** I measured about 90 inline formulas, at 1×, 1.5× and 2×:
- Greek, blackboard bold, calligraphic, digits, operators and accents.
- Subscripts and descenders, measured on their first glyph.
- Formulas beside prices, in a heading, a list, a quote, a table, bold and italic.
- Formulas pushed to a new line by wrapping, shrunk formulas, and the scrolling strip.

Every one sits on the text's baseline to the device pixel. `script/check-baseline` really does
fail on a 1-px offset in either direction (proved below on doctored grabs).

M-1, M-2, M-4, L-1, L-2, L-4 and N-1..N-5 are fixed. M-3 is fixed for default panel widths.

Two Mediums remain. Neither loses data, but both are the dead-control class this round set out
to remove:
- **M-1 (new, from the L-3 fix):** the rate-limit countdown freezes. "Try again in 10 seconds."
  stays on screen forever, and Try Again stays greyed after the wait, until the pointer happens
  to cross the card. Then the line vanishes and the button jumps up under the pointer.
- **M-2 (left over from VERIFY-CLEAN2 M-3):** a sidebar wider than the window minus 240 pt never
  shows, and its button does nothing.

## Setup

- **Builds:** release, in `~/Dev/.kiln-target/folio`, with the AGENTS.md flags.
- **Display:** `:96` only, at scale 1, 1.5 and 2, with NVIDIA Vulkan.
  - The check scripts started their own Xvfb there. I stopped it at the end, and ran
    `render.sh --stop` for `:96`.
  - No Folio or mock process is left running.
- **Network:**
  - Every check except check-text and check-store-lock ran in `bwrap --unshare-net`. Those two
    ran outside it, as VERIFY-CLEAN2 advised; they make no network calls.
  - All AI traffic went to `script/mock-openai` and `script/fake-browser`, or to a scratch copy of
    the mock. The copy adds two things: `#adv<name>` serves an answer from a file, and `#ms<n>`
    sets the stream's pace.
  - `FOLIO_LIVE` was never set, and the only keys used were made-up `sk-mock-…` strings.
- **Documents:** corpus PDFs only (`paper.pdf`, `spec.pdf`, `map.pdf`, `images.pdf`).
- **Input:** real XTEST clicks, drags, keys and `xdotool windowsize`. Dev steps were used only to
  set up state.
- **Measurement:** raw `xwd` grabs. For each formula, the bottom edge of its ink was compared with
  the bottom edge of the "Hxe" beside it, using check-baseline's half-coverage rule. A sub-pixel
  estimate was taken too.

## Gates

| Gate | Result |
|---|---|
| `cargo test --workspace` | **244 passed, 0 failed, 1 ignored** (41 + 148 + 42 + 7 + 5 + 1 ignored) |
| `cargo clippy --workspace --all-targets` | **0 warnings** |
| check-ask, check-baseline, check-clipboard, check-files, check-install, check-math, check-names, check-nav, check-panels, check-secrets, check-signin, check-store-corrupt, check-typing, check-watchdog | all **exit 0**, every line `ok`, in `bwrap --unshare-net` |
| check-text, check-store-lock | **exit 0**, outside the sandbox |
| `script/app-icon` | output **byte-identical** to the committed `AppIcon.icns` |

`crates/` is unchanged in the range, and so are Flint and Markify.

## VERIFY-CLEAN2 items

| # | Verdict | How checked |
|---|---|---|
| B-1 baseline | **Fixed** | ~90 formulas × 1×/1.5×/2×, offset 0 everywhere (below) |
| M-1 stray `$$` | **Fixed** for the reported case (residuals L-1, L-2, L-3) | Hostile answers, mid-stream grabs, Stop and failure inside a display |
| M-2 dark tables | **Fixed** (nit L-5) | Light, dark and night (`m2-tables-light-dark-night.png`) |
| M-3 dead sidebar button | **Fixed at default widths** (residual: M-2) | Real clicks at 700 pt, and a sweep from 520 to 1300 pt |
| M-4 wide inline formula | **Fixed** | It shrinks to fit, then becomes a strip with a fade. No leading space after it. Baseline exact (`b1-m4-wide-2x.png`) |
| L-1 Title Case | **Mostly** (L-4 below) | Grep of every menu item, button and tooltip, plus screens |
| L-2 one name for Ask | **Fixed** | "Ask" on the text menu, the menu bar, the toolbar tooltip and the pill |
| L-3 rate-limit card | **Regressed** (M-1 below) | Live, over 40 s |
| L-4 model menu lit row | **Fixed** in light (dark: L-6) | Keyboard Tab → Return → Down (`l4-model-menu-light-dark.png`) |
| N-1, N-2 | **Fixed** | By reading |
| N-3 Settings after Got It | **Fixed** | Real sign-in from Settings through fake-browser, then a real click on Got It (`n3-settings-after-gotit.png`) |
| N-4 key row | **Fixed** | "API key …klmn", light and dark (`n4-settings-key-row.png`) |
| N-5 passage above the connect card | **Fixed** | `n5-passage-above-connect.png` |

### B-1 in detail

**Sets measured** (every TeX string unique, because `mathboxes` keys by TeX):
- **g1 (48):** k z w A K Ω Λ Γ Δ Σ Π 2 3 7 100 0 ℕ ℤ 𝓛 ℓ ∇ ∂ θ λ ϵ ε τ ν κ ω ℏ ℵ, dx, **E**,
  m i t, sin x, log n, E = mc², a + b, n!, ×, ≤, ≈, √2, a/b, x̄.
- **g2 (19):** x_i, H_0, σ_8, a_{ij}, k_B, N_eff, Ω_m h², T_{μν}, xy, x + y, n log n, Δt, ℝⁿ,
  x₁ + x₂, e^{−x}, 10^{−3}, Σ_i x_i, ∫f, ∏. These are measured on their first glyph's columns
  only.
- **ctx (19):**
  - in a heading, beside the prices "$5", "$3.50", "$20 to $30", in bold, in italic, in a list,
    in a quote, and in a table header and cell;
  - eight formulas in a wrapping paragraph, some pushed to the start of a line;
  - the shrunk formula and the scrolling strip.

**Result:** at 1×, 2× and 1.5×, **every formula whose lowest ink is on the baseline sits on the
text's baseline row, offset 0, with a sub-pixel estimate of +0.00.**

Some rows read as "off" on the first pass: log n, a + b, ≤, √2, a/b, ×, ≈, k_B, T_{μν}, Q, and
x at the start of a line beside "$20". Each of these has its lowest ink off the baseline:
- a descender (g, μ, the tail of Q, a subscript, the descent of "$");
- or a symbol centred on the math axis (×, ≈, ≤, a fraction).

Re-measured on a flat-bottomed glyph in the same formula, every one is 0.

Shots: `b1-glyphs-2x.png`, `b1-glyphs-1x-zoom2.png`, `b1-subscripts-2x.png`,
`b1-contexts-2x.png`, `b1-m4-wide-2x.png`.

**Does check-baseline catch a 1-px offset? Yes.**
1. I took check-baseline's own analysis (the heredoc, verbatim) and its `#baseline` answer.
2. I grabbed the window at 1× and 2×, then shifted each formula's pixels by one row in a copy of
   the grab.
   - **All 14 shifted +1:** 14 FAIL lines, exit 1, at both scales.
   - **All 14 shifted −1:** the same.
   - **Only "1" shifted +1:** exactly one FAIL, "offset +1 device px", at both scales.
3. The undoctored grabs pass. The window it searches is the app's reported box −1/+2 rows, so a
   1-px shift is always inside it.

## Findings, by severity

### M-1 (Medium, new): the rate-limit countdown freezes, and Try Again's first click is lost
- **Where:** `ask.rs` `ask_countdown`. Its tick calls `cx.notify()` on `FolioApp`, but the thread
  is drawn by `AskThread`, a cached view (`.cached(…)`, ask.rs:1151).
  - `AskThread` redraws only when `ask_frame` sees a dirty turn, when an answer's view changes, or
    when something in it is hovered or clicked.
  - The countdown dirties nothing, so the card keeps the frame it was first drawn with.
- **Repro:**
  1. Connect a mock key, select a passage, and ask "Why #rate" (429, `Retry-After: 12`).
  2. Don't touch the Ask panel. Grab at 2.5 s, 5.5 s, 13 s and 40 s.
- **Seen:** "Try again in 11 seconds.", then "10 seconds.", "10 seconds." and still
  "10 seconds." at 40 s. Try Again stays greyed throughout (`l3-countdown-frozen-2x.png`).
  Moving the pointer elsewhere in the window changes nothing.
- **When it unfreezes:** the pointer crosses the card, or a click lands on the disabled button.
  - That repaint drops the line, so Try Again **jumps up ~24 pt**.
  - A click aimed at the greyed button is swallowed, since it hit the stale, disabled hitbox, and
    the button then moves out from under the pointer (`l3-hover-then-click-1x.png`).
  - Clicking where it now sits retries: the mock logs the second request.
- **Effect:** the card says something false ("in 10 seconds", forever), shows a disabled control
  that is really live, and eats the click that should retry. Before this range, Try Again was
  always pressable.
- **Fix direction:**
  - Mark the turn dirty, or notify the `AskThread` entity, from the tick.
  - Keep the card's height fixed when the line goes, for example by replacing the line with the
    button's own state, so the button doesn't move.
- **Seen once, not reproduced (1 of 3 runs):** a retry after the frozen card showed "Connect
  OpenAI to ask / Open Settings…" with a key connected, and sent no request
  (`l3-unreproduced-connect-card.png`). Two later runs with the same clicks retried correctly.
  Worth a look while touching this code; I can't give repro steps.

### M-2 (Medium, left over from VERIFY-CLEAN2 M-3): a wide sidebar never shows in a narrower window, and its button does nothing
- **Where:** `ask::fit_columns`. The sidebar is hidden whenever
  `win − side − ask < DOC_FLOOR (240)`, and is never narrowed.
  - With `side_first` and `win − side < 240`, it still falls through to "Ask wins".
  - `show_panel` then treats the press as "asking for a hidden panel" and does nothing.
  - Ask, by contrast, shrinks to fit.
- **Repro** (`m3-wide-sidebar-dead-660.png`):
  1. In a 1600 pt window, open the thumbnails and drag the sidebar's edge to its 480 pt maximum.
     Close Ask.
  2. Resize the window to 660 × 800. The sidebar is gone and its button is unlit.
  3. Click the sidebar button. Click it again.
- **Seen:**
  - Both clicks change nothing; the frames are identical (`compare -metric AE` = 0).
  - ⌥⌘S does the same, since it uses the same path.
  - At 760 pt the sidebar comes back at 480, leaving 280 pt of tiny pages.
  - Any window narrower than (sidebar width + 240) does this, with or without Ask. For example, a
    400 pt sidebar in a window tiled to half of a laptop screen.
- **Fix direction:** narrow the sidebar to fit, down to its 180 pt minimum, before hiding it, as
  Ask already does. Or, at the least, a press shows it at the width that fits.
- **At default widths M-3 is right:**
  - At 700 pt the panel asked for last shows. Ask's or the sidebar's button brings that one back,
    and pressing the shown one's button gives the other its room back (`m3-700-clicks.png`).
  - A sweep at 1300, 960, 860, 780, 700, 620, 560 and 520 pt never overflows, and never lights a
    button with nothing showing (`m3-size-sweep.png`).

### L-1 (Low): `$$…$$` pairs in prose still become displays, and a citation inside leaks its internal URL
- **Repro:** a mock answer (`m1-hostile-final-2x.png`) with:
  - `Two: $$ twice $$ on one line, then a cite [p. 5].`
  - `$$ starts this line in prose,⏎then a second line with a cite [p. 5],⏎and a price of $$10 to close it.`
- **Seen:**
  - "twice" is a centred italic display that splits the sentence.
  - The second paragraph becomes one math-italic display, "startsthislineinprose,then…cite[p.5](folio://page/5)".
    It is cut by the fade, the words "and a price of" are lost from sight, and the citation is
    dead.
- **Why it matters:**
  - Both are technically TeX displays.
  - But `[p. 5]` is turned into `[p. 5](folio://page/5)` before math is found, so Folio's own
    internal URL shows up inside the formula.
  - Readers asking about LaTeX papers ("in TeX, $$ starts a display…") will hit the first case.
- **Fix direction:**
  - Link citations after math is extracted, or never inside it.
  - Optionally, refuse a display whose body is mostly prose words, as `readable` already does for
    broken TeX.

### L-2 (Low): an unclosed display isn't shown "as written": Markdown eats parts of it
- DECISIONS says "one never closed is text, as written". It is re-read as Markdown, not as source.
- **Repro:**
  - **Never closed:** an answer of
    `$$⏎S = \sum_i a_i b_i + c_j d_j + \frac{x^*}{y^*} \cdot w_k⏎⏎Next paragraph [p. 5].`
    shows `\frac{x^}{y^}`: the `*`s were taken as emphasis
    (`m1-unclosed-display-asterisks-2x.png`).
  - **Stopped or failed mid-display:** Stop or `#fail` inside a display shows
    `$$ \int_0^\infty e^{-x^2},dx = …`, with the `\,` eaten as an escape
    (`m1-stop-fail-complete-1x.png`, left and middle).
- This is common in practice: displays are long, so Stop and a failed stream often land inside
  one.
- **Fix direction:** show the unclosed body with `source()` (a code span or fence), or escape
  Markdown in it.

### L-3 (Low, pre-existing): `\[1\]`, an escaped bracket, becomes a display
- **Repro:** `\[1\] An escaped reference number, as models write them [p. 5].`
- **Seen:** a centred display "1" above the sentence (`m1-hostile-final-2x.png`). Models escape
  brackets this way in Markdown.
- **Fix direction:** a `\[…\]` whose body is only digits, or that isn't alone on its line, could
  stay text.

### L-4 (Low): Title Case misses three strings (COPY round 3 says every button, menu item and toolbar tooltip)
- `find.rs:453` "Match case" and `find.rs:457` "Whole words" (find bar toggles) → "Match Case",
  "Whole Words".
- `view.rs:226` "Leave presentation  Esc" (presentation tooltip) → "Leave Presentation".
- Everything else I found complies: the menu bar, the Reading menu, the text menu, the toolbar
  tooltips, the Ask header, Settings and the error cards.

### L-5 (Low): a table wider than the panel is cut with no cue, under a tall empty header
- **Repro:** a five-column table in an answer at the default Ask width
  (`m2-tables-light-dark-night.png`, second table).
- **Seen:**
  - Columns 1–4 show. The fifth is cut at the panel's edge with no fade, though wide formulas get
    one.
  - The header row is twice as tall as the rows, because the hidden column's long header wraps.
- **Fix direction:** reuse `texmath::fade` on the table's scroller, and don't let a header wrap
  more than its column's cells.

### L-6 (Low): the dark model menu's lit row has 2.5:1 contrast
- White text on the dark look's lit fill (rgb 115,166,232) measures **2.52:1**. Light measures
  6.56:1.
- macOS uses a deeper accent for the selected menu row in dark. Darken the fill, or use dark
  text on it (`l4-model-menu-light-dark.png`).

### L-7 (Low, pre-existing): "Single Page" and "One Page Wide" in one menu
- The toolbar's Reading menu has both, with the same page icon. One means paged scrolling, the
  other one-page spreads; the reader can't tell which is which.
- The menu bar has no "One Page Wide" at all, so after ⌘3 the menu bar offers no way back to one
  page across (`design-bookmarks-viewmenu.png`).
- Preview's View menu avoids this: "Continuous Scroll / Single Page / Two Pages". Consider
  merging into one radio group: Single Page · Two Pages · Two Pages with Cover, each paged or
  continuous.

### L-8 (Low): Kiln's `script/macos-sign`: identity fallbacks that don't fall back
Reviewed by reading; macOS can't run here.
- **Silent abort under `set -e`:**
  - `identity=$(security find-identity … | awk '…; exit')` runs with `pipefail`.
  - If `security` fails, for example on a damaged local keychain, the assignment fails and the
    script exits with no message instead of trying the next identity.
  - With many identities, `awk`'s early `exit` can also SIGPIPE `security`, with the same result.
  - Fix: append `|| true` to each of the two lookups.
- **`KILN_SIGN_IDENTITY="Devah Local Code Signing"`:**
  - Naming the local identity explicitly skips the `--keychain` and unlock that the automatic
    path adds.
  - If that keychain isn't in the search list (`security create-keychain` doesn't add it), codesign
  finds no identity. The auto path works, so this bites only someone who sets the variable to the
  documented name.
- **`KILN_SIGN_IDENTITY=-`** prints "ad hoc: … run script/local-code-signing once", which is
  advice for a choice the user just made on purpose.
- **Nits:**
  - `local-code-signing`: `export LOCAL_CODESIGN_IMPORT_PASS=$(openssl rand …)` masks a failure
    of `openssl` (SC2155).
  - `local-code-signing`: the import passphrase goes on `security import -P`'s argv. It is a
    throwaway for a file deleted at once, so this is harmless, but `-P` can be avoided.
  - Folio's `script/app --to` with no directory dies with "unbound variable" rather than the usage
    line.
- **Checked and fine:**
  - The order: env, then Apple Development, then the local identity, then ad hoc, as documented.
  - Without `-v` on the local lookup, the self-signed (untrusted) identity is still listed, and
    `$2` is the hash.
  - `--force --timestamp=none`. The nested `libpdfium.dylib` is signed before the bundle, and the
    bundle gets `--identifier dev.kiln.Folio`.
  - `codesign --verify --strict` runs at the end. `ditto` keeps the signature.
  - The engine workers are the same binary (`current_exe() --folio-worker`), so there is no other
    Mach-O in `Contents/MacOS` to sign.
  - Bash 3.2: no `declare -A`, `mapfile`, `${x,,}` or `;&`. `args+=()` is 3.1+. `args` is never
    empty when expanded under `set -u`, and `(( ))`/`[[ ]]` are fine.
  - Info.plist: `CFBundleIconFile` = `AppIcon` (the extension is optional) and the file is copied
    to `Contents/Resources`. `CFBundleDocumentTypes` has one dict: `com.adobe.pdf`, `Viewer`,
    `LSHandlerRank Alternate`. That is right for a viewer that shouldn't seize the default. The
    plist is well-formed.

### Nits
- **N-1** A display in a blockquote (`> $$ / > E = mc^2 / > $$`) now shows as the text
  "$$ E = mc^2 $$" in the quote. Before the range it opened a display that took the `>`s with it,
  so it is no worse, just not typeset (`m1-hostile-final-2x.png`).
- **N-2** While streaming, a `$$` line followed by prose with single newlines holds everything
  after it back until a blank line or a closing `$$` arrives. Nothing is lost, and it reappears
  (`m1-hostile-streaming-1x.png` shows that earlier lines are never held).
- **N-3** The app icon's dark tile has a 3–16% white rim. On a dark Dock or desktop the tile edge
  almost disappears (`icon-sizes-light-dark.png`, bottom row). Flint and Markify share the style,
  so this is for the family, not Folio. At 16 px the page reads as a blob with a blue stripe,
  which is acceptable.

## Merged commits: the icon and signing

- **`AppIcon.icns`** is 224,267 bytes and well-formed:
  - The header length equals the file length.
  - It has 11 PNG entries: `icp4` 16, `icp5` 32, `icp6` 64, `ic07` 128, `ic08` 256, `ic09` 512,
    `ic10` 1024, `ic11` 32 (16@2x), `ic12` 64 (32@2x), `ic13` 256 (128@2x), `ic14` 512
    (256@2x). Each is a valid RGBA PNG of the right size, all chunk CRCs check, and each ends in
    IEND.
  - There is no `TOC `, which is optional.
- **`script/app-icon`** (Inkscape 1.4.4) reproduces it byte for byte. I restored the tree with
  `git checkout` afterwards.
- **The icon:** a cream page with a folded corner, a blue bookmark ribbon, grey text lines and
  one selected blue band, on the family's dark rounded tile. It is clean, legible at 128–1024,
  and not slop. Its glow (`#glow` at 0.5 × 0.45) is barely visible; it could go.

## Design pass, with the owner's eye

**Better than Preview, and clean:**
- **Inline math** is now indistinguishable in placement from typeset text: on the line, in
  every context, at every scale.
- **The Ask composer:** field, model switcher, send. The model menu is a real Mac menu.
- **The start screen:** an icon, "Open a PDF…", and covers with "N pages · just now"
  (`design-start-screen.png`).
- **Find:** a compact floating bar ("26 of 311", match case, whole words, arrows, close) with soft
  yellow hits. It resumes from the reader's place.
- **Settings:** two toggles, one account row, and a folded "API key". Nothing else.
- **Dark and night** are consistent. Tables, citations and math all read in every look
  (`design-dark-night.png`).

**Still reads unfinished:**
1. **M-1:** a card stating a wait that never ends, beside a greyed button that is actually live.
   This is the most visibly "broken" thing left.
2. **M-2:** a dead sidebar button for anyone who likes a wide sidebar.
3. **Stopped mid-display:** raw, half-mangled TeX (L-2) in an answer view that otherwise looks
   like a typeset paper.
4. **The empty Ask panel** (no provider yet, or before the first question) is still a tall blank
   column with everything at the foot (`n5-passage-above-connect.png`). This is unchanged since
   VERIFY-CLEAN. With N-5's quote now at the bottom, top-aligning the passage and the connect
   card would read as intended rather than empty.
5. **Settings with a key connected and no ChatGPT sign-in** still leads with the big black
   "Continue with ChatGPT" and its line, while the key the reader actually uses is a muted row
   underneath (`n4-settings-key-row.png`). If OpenAI's guidelines allow it, show the key row first
   when it is the active way to ask.
6. **The welcome** says "Manage usage in your ChatGPT settings." directly above a "Manage Usage"
   link. If that sentence isn't required by OpenAI, it doesn't earn its place.
7. L-5 (the wide table), L-6 (dark menu contrast) and L-7 (two "one page" items).

## Strings the range changed, seen on screen

- **Seen on screen:**
  - "Manage Usage" and "Got It" (the welcome, and Settings in `n3-settings-after-gotit.png`).
  - "Use an API Key…" (`n5-passage-above-connect.png`).
  - "API key …klmn".
  - "Ask" in the text menu (`design-menu-find-selection.png`).
  - "Try Again", disabled then enabled.
  - "Try again in N seconds." (frozen: M-1).
  - The toolbar tooltips "Sidebar  Ctrl+Alt+S" and "Ask  Ctrl+Enter".
- **By reading:** "Ask with Your API Key", "Remove Bookmark", "Remove from Recents", "Zoom Out", "Zoom In", "Go to Page", "Actual Size", "Night Mode", "Fit Width",
  "Fit Page", "Reading Mode", "New Thread", "Ask Without This Passage". All are in Title Case.
- **The three that missed Title Case:** L-4.

## Screenshots (`docs/shots/verify-clean3/`)

| File | What |
|---|---|
| `b1-glyphs-2x.png`, `b1-glyphs-1x-zoom2.png`, `b1-subscripts-2x.png`, `b1-contexts-2x.png`, `b1-m4-wide-2x.png` | B-1 and M-4 measured sets |
| `m1-hostile-final-2x.png`, `m1-hostile-streaming-1x.png`, `m1-stop-fail-complete-1x.png`, `m1-unclosed-display-asterisks-2x.png` | M-1 residuals (L-1, L-2, L-3, N-1, N-2) |
| `m2-tables-light-dark-night.png` | M-2 fixed, L-5 |
| `m3-700-clicks.png`, `m3-size-sweep.png`, `m3-wide-sidebar-dead-660.png` | M-3 fixed at default widths, M-2 |
| `l3-countdown-frozen-2x.png`, `l3-hover-then-click-1x.png`, `l3-unreproduced-connect-card.png` | M-1 |
| `l4-model-menu-light-dark.png` | L-4 fixed, L-6 |
| `n3-settings-after-gotit.png`, `n4-settings-key-row.png`, `n5-passage-above-connect.png` | N-3, N-4, N-5 |
| `icon-sizes-light-dark.png` | The icon at 256, 32 and 16 px, on light and dark |
| `design-start-screen.png`, `design-bookmarks-viewmenu.png`, `design-menu-find-selection.png`, `design-dark-night.png` | Design pass |
