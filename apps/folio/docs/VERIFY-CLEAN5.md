# Folio clean-up round 5: independent verification (VERIFY-CLEAN5)

Verified 2026-12-08 on lemonstuff, branch `folio` at `e9952ca`. The range is `5878d83..e9952ca`:
the builder's fixes for VERIFY-CLEAN4 (M-1, M-2, L-1..L-6, N-1..N-6).

## Verdict: PASS (no blockers; two Mediums to fix before `main`)

Nothing loses data, and every gate passes. Most of VERIFY-CLEAN4 is fixed. But both Medium fixes
bring a problem of their own:

- **M-1 (new, from the M-1 fix):** the new "words upright" rule sets every run of three or
  more letters in roman, and many of those are italic products in real papers:
  - `$abc$`, `$xyz$` and `$ijk$`;
  - the Levi-Civita `\epsilon_{ijk}`, Riemann's `R_{abcd}` and `C_{ijkl}`;
  - `e^{ikx}` and `pV = nRT`;
  - `A = PDP^{-1}`, `LDL^\top`, `\det(ABC)` and `dxdydz`.

  The physics and linear-algebra formulas that used to be right are now wrong.
- **M-2 (newly exposed by the M-2 fix):** copying a selection that holds a matrix, an `aligned`
  or a `cases` puts `beginpmatrix a & b ;  c & d endpmatrix` on the clipboard. DECISIONS says
  "a formula is its TeX", but what is copied is a Unicode reading that can't handle environments.

The rest: L-1, L-2, L-3, L-4, L-5, L-6, N-1, N-2, N-3 and N-4 are fixed. N-5 is fixed (lists
keep their numbers, and tables copy with tabs). N-6 works but squeezes the title (L-1 below).

## Setup

- **Build:** release, in `~/Dev/.kiln-target/folio`, with the AGENTS.md flags.
- **Display:** `:96` only, at scale 1 and 2, with NVIDIA Vulkan. `render.sh --stop` ran at the
  end, and no Xvfb, Folio, mock or xclip process is left.
- **Network:**
  - Every run and check of mine was in `bwrap --unshare-net`, except check-text and
    check-store-lock, which make no network calls.
  - All AI traffic went to `script/mock-openai`, or to a scratch copy of it. The copy adds
    `#adv<name>`, which serves an answer from a file of mine.
  - `FOLIO_LIVE` was never set. The only keys were made-up `sk-mock-…` strings.
- **Documents:** the corpus's `paper.pdf` only.
- **Input:**
  - Real XTEST drags, clicks, wheel and keys, with the clipboard read back by `xclip`.
  - `xdotool windowsize` for the window floor.
  - Dev steps were used only to set up state.
- **Probes:** two temporary test files, `folio-math/tests/zz_verify.rs` and
  `folio-core/tests/zz_verify.rs`. They printed `upright()`, `render_checked()` and `md::plain()`
  on my inputs, and were deleted afterwards. No code was changed.

## Gates

| Gate | Result |
|---|---|
| `cargo test --workspace` | **260 passed, 0 failed, 1 ignored** (48 + 157 + 42 + 7 + 6) |
| `cargo clippy --workspace --all-targets` | **0 warnings** |
| check-ask (35), check-baseline (30), check-clipboard (5), check-copy (11), check-files (6), check-install (6), check-math (9), check-names (6), check-nav (9), check-panels (9), check-retry (6), check-secrets, check-signin (39), check-store-corrupt (6), check-typing (13), check-watchdog | all **exit 0**, every line `ok`/`pass`, in `bwrap --unshare-net` |
| check-text (18) | **exit 0**, outside the sandbox |
| check-store-lock (6) | **First run: exit 1**, "FAIL a fling while locked dropped 1 frames" (one 32 ms gap). The machine's load was about 5, with another app's cargo build running. **Three reruns: exit 0**, 0 frames dropped. I read it as a flake under load, not a regression: nothing in the range touches the store or scrolling |
| `script/app-icon` | not re-run (N-3's icns is the builder's; the shot matches) |

`crates/`, Flint and Markify are unchanged in the range.

## VERIFY-CLEAN4 items

| # | Verdict | How checked |
|---|---|---|
| M-1 worded formulas | **Fixed** (new regression: M-1 below) | 30 formulas of my own from papers (below), plus prose and prices |
| M-2 `<folio-edge/>` in copy | **Fixed** (new: M-2, L-2 below) | Real drags over my own answer; the clipboard read with `xclip` |
| L-1 setext heading `a \| b` | **Fixed** | Nothing fades under it; it copies as one line (`tables-light-dark-l1-l2.png`) |
| L-2 quoted table | **Fixed** | The quoted table's long cell wraps; tables in lists fade |
| L-3 open edge | **Fixed** | The right border is gone under the fade, in light and night (`l3-fade-open-edge-light-night-2x.png`) |
| L-4 passage moves | **Fixed** | The quote is at the top in both states. × drops it, and the field then says "Ask…" (`l4-passage-quote-x-before-hover-after.png`) |
| L-5 "Page 2" twice | **Fixed** | The builder's shot, and by reading `panels.rs` |
| L-6 one-page names | **Fixed** | No shortcut collides (below). Real ⌘5, ⌘4, ⌘4, ⌘3, ⌘1, ⌘2, ⌘4 each did what its menu row says (`l6-keys-…png`) |
| N-1 Try Again width | **Fixed** | check-retry |
| N-2 least window | **Fixed** | `WM_NORMAL_HINTS` reads "program specified minimum size: 520 by 380". Below that (Xvfb has no WM), the panel test holds |
| N-3 icon | **Fixed** | Shot `clean5/n3-icon-before-after-flint.png` |
| N-4 stop after a display | **Fixed** | `$$x^2$$.` → the stop sits in the display |
| N-5 lists and tables in copy | **Fixed** | "1. ", "• " and tab-indented nested items. Cells are a tab apart |
| N-6 Ask button with no provider | **Works** (new: L-1 below) | 600 × 700, no key, Ask open, then the sidebar |

### L-6: the shortcuts don't collide

- **The bindings:**
  - ⌘1–⌘5 are the five layouts;
  - ⌘⌥1–⌘⌥3 are the sidebar's panels;
  - ⌘8, ⌘9 and ⌘0 are Fit Width, Fit Page and Actual Size.
- No other binding uses a digit, and the kit binds none.
- The View menu and the toolbar's menu show the same keys.

## Findings, by severity

### M-1 (Medium, new, from the VERIFY-CLEAN4 M-1 fix): italic products and indices are set roman

- **Where:** `folio-math/src/lib.rs`, `upright()`. It wraps any run of three or more ASCII
  letters outside a named command in `\mathrm{…}`. It applies to inline formulas as well as
  displays, through `readable` and `render`.
- **Repro:**
  1. Serve this answer (any mock; I used `#advital`):
     ```
     Inline: $abc$, $xyz$, $ijk$, $\alpha\beta\gamma$, $pV = nRT$, $e^{ikx}$, $\epsilon_{ijk}$, $A = PDP^{-1}$.

     $$ \psi(x) = A e^{ikx} + B e^{-ikx} $$
     $$ (\mathbf{a}\times\mathbf{b})_i = \epsilon_{ijk} a_j b_k $$
     $$ R_{abcd} = -R_{bacd}, \quad \sigma_{ij} = C_{ijkl}\varepsilon_{kl} $$
     $$ A = PDP^{-1} = LDL^\top, \quad V = abc, \quad dV = dxdydz $$
     $$ \sum_{ijk} T_{ijk} u_i v_j w_k = \det(ABC) $$
     ```
  2. Look at the answer.
- **Seen** (`m1-italic-products-set-roman-2x.png`): every run above is roman.
  - abc, xyz, ijk, nRT, e^ikx, ε_ijk, PDP⁻¹, LDL^⊤, R_abcd and C_ijkl;
  - Σ over ijk, det(ABC), and dV = dxdydz.
  - `\alpha\beta\gamma` stays italic: it is commands.
  - `upright()` gives, for example, `\epsilon_{\mathrm{ijk}}`, `A e^{\mathrm{ikx}}` and
    `pV = \mathrm{nRT}`.
- **Why it matters:**
  - In papers these are products of variables or index lists, always italic.
  - Roman `ikx` reads as an operator name.
  - Roman `ijk` on ε, `abcd` on R, and `PDP⁻¹` are plainly wrong to anyone who reads physics or
    linear algebra, the papers Folio is for.
  - Before this range all of them were right.
- **Also:**
  - Two-letter runs stay italic, so one formula mixes the two styles: "*KE* = ½mv², Power =
    Work/Time, *SE* = s/√n, BIC = k ln n".
  - What counts as upright is the length of the run, not whether it is a word.
- **Fix direction:**
  - Set a run upright only when it is a word: in a dictionary or list of names (softmax, Attention,
    Precision, Loss, max, eff, model, data, CLIP…), or a capitalised word of four or more letters
    (`Attention`, `Recall`, `CrossEntropy`).
  - Leave all-lowercase or all-capital runs of three or four letters italic (`abc`, `ijk`, `nRT`,
    `PDP`, `LDL`, `ABC`), except known names (`ReLU`, `GELU`, `BIC`, `AIC`, `ELBO`, `IoU`,
    `FFN`).
  - Leave index positions alone (a subscript or superscript of three or more single letters).
  - Add my 15 cases above to `words_are_set_upright` as unchanged.

### M-2 (Medium, newly exposed by the M-2 fix): a copied matrix, `aligned` or `cases` becomes `beginpmatrix … endpmatrix`

- **Where:** `md::plain` copies every formula as `math::tex(…)`, a Unicode reading. That reading
  drops each command's backslash and keeps its name, so the environments come out mangled.
  - DECISIONS ("a formula is its TeX") and `md.rs`'s doc ("formulas in their plain reading") disagree.
  - Before this range a selection copied the same reading, through the view's plain format. The
    M-2 fix makes it the documented path for every selection, and its tests and check-copy cover
    only simple formulas (σ₈, E = mc²).
  - `texmath.rs:280` uses the same reading as the formula's accessibility label, so VoiceOver
    would read "beginpmatrix".
- **Repro:** the answer below, served by `#adv`. Drag with the pointer from "The fit" to "Done.",
  then press ⌘C.
  ````
  > Quoted: the matrix $\begin{pmatrix} a & b \\ c & d \end{pmatrix}$ is diagonal.

  $$
  \begin{aligned} x &= 1 \\ y &= 2 \end{aligned}
  $$
  ````
- **Clipboard** (`m2-copy-drag-whole-answer.png` is the answer):
  ```
  Quoted: the matrix beginpmatrix a & b ;  c & d endpmatrix is diagonal.
  beginaligned x &= 1 ;  y &= 2 endaligned
  ```
  - Also `f(x) = begincases x² & if  x ≥ 0 ;  -x & otherwise endcases` (probe).
  - `N_{eff}` copies as `N_(eff)`.
  - Simple formulas read well: `∑ᵢ₌₁ⁿ xᵢ²`, `∫₀¹ f(x) dx`, `softmax(QKᵀ/√(dₖ))`.
- **Fix direction:** copy a formula as its TeX, in `$…$` or `$$…$$`, which is what DECISIONS
  says and what the Copy button does. Or keep the Unicode reading only when it is complete (no
  `\begin` and no command it can't read), and fall back to TeX otherwise. Either way, add a
  matrix and an `aligned` to check-copy.

### L-1 (Low, new, from N-6): with no provider and Ask open, the title is squeezed to "p…"

- **Where:** `app.rs:1329`, `toolbar()`.
  - `let ask_w = if self.ai_provider().is_some() { 43. } else { 0. };` still counts the Ask
    button only when a provider is set.
  - N-6 also shows the button while the panel is open, so the centring padding is 43 pt too
    generous. The title loses that width.
- **Repro:**
  1. A 600 × 700 window with no key connected.
  2. Select text on page 5, press ⌘↩, then press the sidebar button.
- **Seen** (`l1-title-squeezed-no-key-vs-key-600pt.png`): "p…" with no key. With a key
  connected, the same toolbar with the same buttons fits "paper.pdf". The builder's own
  `clean5/after/n6-narrow-connect.png` shows the same "p…".
  - On macOS the title column starts 66 pt further right (the traffic lights), so a Mac window
    squeezes at a wider size.
- **Judgement on N-6:** the extra button is right: it is the only way back to a hidden connect
  card besides ⌘↩. But a title of one letter is worse than none.
- **Fix direction:** count the button whenever it shows
  (`ai_provider().is_some() || ai.panel.open`).

### L-2 (Low, new, from M-2): a selection over two answers runs them together

- **Where:** the kit joins the selected text of separate answer views with a single `\n`
  (`gpui-base` `resolve_copy_items`). `md::plain` then parses the whole selection as one Markdown
  document, so that `\n` is a soft break or a lazy continuation.
- **Repro:**
  1. Ask, then ask a follow-up.
  2. Drag from the first answer's last line ("Done.") into the second answer's list, then
     press ⌘C.
- **Clipboard:** `Done. Second answer, first line with bold text p. 5.` on one line
  (`l2-copy-across-answers.png`).
  - A probe of `plain()` shows worse cases: when the first answer ends in a list or a quote,
    the second answer's first line joins that item or quote:
    - `1. Last item of answer one. Second answer, first line.`
    - `quoted end of answer one Second answer, first line.`
  - The follow-up question between them is not copied.
- **Fix direction:** read each answer's selection separately and join the results with a blank
  line: read `copy_items` per view, or put a blank line between the views.

### L-3 (Low, M-1 residual): formulas whose words are separated by spaces

- **Repro:** serve
  ```
  $$ Net Income = Revenue - Total Expenses $$
  $$ tokens per second = \frac{batch \cdot seq}{time} $$
  $$ Learning Rate = 3 \times 10^{-4} $$
  ```
- **Seen** (`l3-worded-formulas-and-prices.png`):
  - The first two are prose to `prose()` (two pairs of spaced words), so they show as raw
    `$$ Net Income = … $$ $$ tokens per second = \frac{batch \cdot seq}{time} $$`, run together
    on one line.
  - The third is typeset, but `upright()` wraps each word on its own, and TeX drops the space
    between them: "LearningRate = 3 × 10⁻⁴".
- **Fix direction:**
  - In `upright()`, wrap a run of words and the spaces between them as one `\text{…}`
    ("Learning Rate", "Net Income").
  - In `prose()`, don't count a pair of words that a TeX operator (`=`, `-`, `\times`, `\frac`)
    sits right next to as prose.

### L-4 (Low, pre-existing, the kit): a drag inside a table stays in its first cell, and a drag over one display copies nothing

- **Repro:**
  1. In an answer with a table, press on the header "Param" and drag to the last row's "0.965".
     Then ⌘C.
  2. Drag across a display formula alone, then ⌘C.
- **Seen** (`l4-table-drag-stays-in-cell.png`):
  1. Only "Param" is highlighted and copied. Starting at "H₀" copies "H₀".
  2. The clipboard is unchanged.
- A drag that starts above the table copies it whole, with tabs.
- Preview and Safari select across cells.
- **Fix direction:** this is the kit's. Report it upstream, or note it in DECISIONS as known.

### Nits

- **N-1 (pre-existing):** ⌘4 toggles.
  - Pressing Two Pages again (⌘4 or the menu row) goes back to One Page. The menu reads like a
    radio group, and One Page now has its own ⌘3.
  - Preview's ⌘3 is Two Pages. Folio's ⌘3 is One Page, so Preview's habit lands one off.
- **N-2:** the notices and the menu name things differently:
  - The notice says "Two pages with a cover", the menu "Two Pages with Cover".
  - "Page by page" beside "Continuous scroll" is fine.
- **N-3:** the passage quote's × sits 40 pt under the header's ×, in the same column. Two
  identical marks stacked, one closing the panel and one dropping the passage. The tooltip
  separates them, but only on hover.
- **N-4 (pre-existing):** wide displays shrink to fit.
  - GAN's minimax and PPO's L^CLIP come out at about 60 % size.
  - `MultiHead(…) … where head_i = Attention(…)` is shrunk and still cut, with a fade
    (`m1-own-corpus-typeset.png`).
  - The cut with a fade is acceptable. The shrink makes some formulas hard to read.
- **N-5 (pre-existing):**
  - When one table in an answer has long cells, every table's cells may wrap. A cut table's
    hidden column then makes its visible rows tall for no visible reason (the first table in
    `tables-light-dark-l1-l2.png`).
- **N-6:** `From $$20 to $$30.` becomes a display, "20 to" (with an italic "to").
  - Escaped `\$\$` can break across a line between its two dollars ("use $ ⏎ $ to delimit").
- **N-7:** copied text has no links and no inline HTML.
  - A link copies as its words, and the URL is lost. That is fine for plain text, but a native
    app also puts rich text on the pasteboard.
  - Inline HTML such as `<br>` is copied as written.
- **N-8:** a "table" whose delimiter row has more cells than its header shows as raw pipes. This
  is GFM-correct, but it looks broken.

## My formula corpus (M-1)

These are 30 formulas from papers, outside the builder's corpus, all served in one answer
(`#advmine`):
- **Displays:**
  - Transformer MultiHead with `\text{ where }`; PPO's L^CLIP with `\operatorname{clip}`;
    DDPM's L_simple with `\mathcal`, `\text{simple}` and `\left\|`; GAN's minimax.
  - Lorenz in `aligned`; ReLU in `cases` with "otherwise" as a bare word, and `f(x)` in `cases`
    with `\text{if }`.
  - A rotation `pmatrix` and a 2 × 2 inverse in `bmatrix`.
  - Christoffel symbols; Schrödinger; Maxwell; Bayes with `\mathcal{D}`.
  - `\operatorname*{arg\,max}`; Planck's H₀, T_eff and N_eff with `^{+0.34}_{-0.33}`; BLEU with
    `\text{BLEU}`.
- **Inline:** η, ‖x‖₂, a set, Var, x_max, d_model, O(n log n), ∇_θ𝓛, softmax(z)_i, σ₈ and
  `$n = 5$`.
- **Prose and prices:** sentences between stray `$$`, `$5 and $10`, `$5M to $10M`,
  `$3.50, $4.25 and $10`, `$$$`, and `$$20 to $$30`.

**Results:**
- The `math` dev step: 27 drawn, 0 shown as source, 0 failed.
- Every display and inline formula is typeset and reads right (`m1-own-corpus-typeset.png`).
  - Bare words come out upright, as they should: "otherwise", the subscripts eff, model and
    data, and CLIP.
  - `\text`, `\operatorname` and the environments' specs are left alone.
- Every prose and price negative stays text, except `$$20 to $$30` (nit N-6).
- The M-1 regression above comes from my own 15 italic cases.

## Fresh pass, with the owner's eye

- **Clean, and better than Preview:**
  - The empty Ask panel is one quote, one ×, and a field whose placeholder follows the quote.
  - A cut table now looks open, not boxed in.
  - The View menu reads as two plain groups, with keys in order.
  - Bookmarks say "Page 2" once.
  - Try Again stays still.
  - The toolbar holds at 520 pt with a key connected (`n2-toolbar-520-600-key.png`).
- **What reads unfinished, in order:**
  1. M-1: `e^{ikx}`, `ε_ijk` and `PDP⁻¹` in roman. A physicist sees it at once.
  2. M-2: "beginpmatrix … endpmatrix" pasted into notes.
  3. L-1: "p…" as the title in a narrow window with Ask open.
  4. L-3: raw `$$ Net Income = … $$` and "LearningRate".
  5. L-2, L-4 and the nits.

## Screenshots (`docs/shots/verify-clean5/`)

| File | What |
|---|---|
| `m1-italic-products-set-roman-2x.png` | M-1: abc, ijk, nRT, e^ikx, ε_ijk, R_abcd, PDP⁻¹, dxdydz in roman; KE italic beside Power |
| `m1-own-corpus-typeset.png` | My corpus, three scroll positions: all typeset (and N-4's shrunk displays) |
| `m2-copy-drag-whole-answer.png` | M-2: the answer dragged over and copied |
| `l1-title-squeezed-no-key-vs-key-600pt.png` | L-1: "p…" with no key; "paper.pdf" with a key, same width |
| `l2-copy-across-answers.png` | L-2: the drag across two answers |
| `l3-worded-formulas-and-prices.png` | L-3: raw `$$ Net Income … $$`, "LearningRate", and the prices staying text |
| `l4-table-drag-stays-in-cell.png` | L-4: a drag from "Param" highlights only "Param"; beside it a drag from above the table |
| `tables-light-dark-l1-l2.png` | VERIFY-CLEAN4 L-1 and L-2 fixed: setext heading, quoted table, listed table, narrow table, light and dark |
| `l3-fade-open-edge-light-night-2x.png` | VERIFY-CLEAN4 L-3 fixed: no right border under the fade |
| `l4-passage-quote-x-before-hover-after.png` | VERIFY-CLEAN4 L-4 fixed: the quote, its × and tooltip, and the panel after × |
| `l6-keys-5-4-4-3-1-2-4.png` | VERIFY-CLEAN4 L-6: real ⌘5, ⌘4, ⌘4, ⌘3, ⌘1, ⌘2, ⌘4 |
| `n2-toolbar-520-600-key.png` | The toolbar at 520 and 600 pt with a key connected |
