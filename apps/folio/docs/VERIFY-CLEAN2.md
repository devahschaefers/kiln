# Folio clean-up round 2: independent verification (VERIFY-CLEAN2)

Verified 2026-12-08 on lemonstuff, branch `folio`, range `de63101..64b72a2` (the fixes for
VERIFY-CLEAN plus the clutter sweep).

## Verdict: BLOCKERS

Single-symbol formulas are now typeset, and every other VERIFY-CLEAN finding is fixed, most of
them well. The panels fit the window. The lapsed sign-in is one quiet line. The model menu sits
at its button and works fully from the keyboard. Settings looks like a Mac sheet.

One blocker is left, on the bar the lead set for B-1: **inline math doesn't line up with the
text baseline.** Each formula's position is rounded separately, so it lands up to a full device
pixel above or below the line, in both directions, at 1× and at 2×. "1" hangs below the line,
x̂ drops, and ℝ, n and H ride high (B-1 below, measured).

Two answer-rendering faults are new to this review and matter nearly as much:
- A lone `$$` swallows the rest of the answer, citations included (M-1).
- Tables are white boxes with near-invisible text in the dark looks (M-2).

## Setup

- **Builds:** debug `--features screenshots` and release, in `~/Dev/.kiln-target/folio`, with the
  AGENTS.md flags.
- **Display:** Xvfb `:96` started by `tools/linux-render/render.sh` (2940×1912, NVIDIA Vulkan,
  scale 2; some runs at scale 1). The last check reruns used a plain 3840×2400 Xvfb on `:96`.
  Both were stopped, the first with `render.sh --stop`.
- **Network:** every Folio launch, mock and check ran in `bwrap --unshare-net`, with loopback
  only. The exceptions are the check-text and check-store-lock reruns (below), which make no AI
  or network calls. `FOLIO_LIVE` was never set, and keys were made-up `sk-mock-verify-…` strings.
- **Mocks:** sign-in and API calls reached only `script/mock-openai`, `script/fake-browser`, or a
  scratch copy of the mock. The copy adds two things:
  - `#adv<name>` serves an answer from a file, for the adversarial Markdown.
  - A one-shot "forget" file makes ChatGPT forget the session on the next request only, so a
    lapse can be followed by a successful re-ask.
- **Documents:** corpus PDFs only.
- **Input:** real XTEST input (xdotool) for clicks, drags, typing, Tab, arrows, Return, Space and
  Esc, plus `xdotool windowsize` for resizes. Dev steps were used only to set up state and to
  read counters.
- **Measurement:** baselines were measured on raw `xwd` grabs, from each glyph's bottom ink rows.

## Gates

| Gate | Result |
|---|---|
| `cargo test --workspace` | **238 passed, 0 failed, 1 ignored** (folio 37, folio-core 147, folio-engine 42, pool 7, folio-math 5) |
| `cargo clippy --workspace --all-targets` | **0 warnings** |
| check-ask, check-clipboard, check-files, check-install, check-math, check-names, check-nav, check-panels, check-secrets, check-signin, check-store-corrupt, check-typing, check-watchdog | all pass (exit 0, every line `ok`), in `bwrap --unshare-net` |
| check-text, check-store-lock | **pass outside the sandbox** ("holding a drag past the bottom scrolls on: page [1, 2]"; "a fling while locked dropped 0 frames"). Inside `bwrap --unshare-net` both fail, see below |

**The sandbox's effect on two checks (environment, not a finding):**
- Inside a `--unshare-net` namespace, Folio's frames come about 48 ms apart (~20 Hz). The fling
  drops 85 frames and autoscroll never moves.
- `de63101`'s build fails identically there, under NVIDIA and lavapipe alike, and on a fresh
  3840×2400 Xvfb.
- The same HEAD binary passes both checks outside the sandbox. Neither check makes a network
  call.
- Future verifiers: run these two outside `bwrap`.

`check-math` passes ("17 painted; not: []"). It still can't see B-1 below: it checks that a
picture is painted, not where.

## VERIFY-CLEAN items

| # | Verdict | How checked |
|---|---|---|
| B-1 single symbols typeset | **Typeset: yes. Aligned: no (B-1 below)** | The single-symbol answer below, 31/31 painted |
| B-2 Ask wider than the window | **Fixed** (one gap: M-3) | Real edge drag and resizes, below |
| M-1 lapsed sign-in repeats actions | **Fixed** | Mock "forget" and `#refuse` 401s, both ways out clicked |
| M-2 model menu at the pointer | **Fixed** | Clicks at both ends of the button give pixel-identical frames (AE 0). Full keyboard path |
| M-3 placeholder | **Fixed** | "Ask about the selection…" with a chip, "Ask a follow-up…" under an answer, "Ask…" after a real click on the chip's × |
| L-1 Settings controls | **Fixed** | Light, dark and night (`l1-settings-*.png`). Bezelled Sign Out / Disconnect, white knobs, no disclosure with a key, plan-not-shared said once |
| L-2 welcome over Settings | **Fixed** (nit N-3) | Clicked Continue with ChatGPT in Settings: Settings closes, the welcome shows alone (`l2-welcome-after-settings.png`) |
| L-3 citations in dark | **Fixed** | "p. 5" is the accent in dark (`m1-lapsed-then-resumed.png`) |
| L-4 math edge cases | **Fixed for displays** (inline: M-4) | A wide display shrinks to 70%, then fades. A long failed formula wraps in a code span. `$$\begin{pmatrix} a$$` shows as written (`m-inline-wide-clipped.png`) |
| L-5 edge drag ends on release | **Fixed** | The accent line is on while held and gone at release, with no further move (`l5-edge-held-vs-released.png`) |
| L-6 one form per action | **Partly** (L-1 below) | |
| Clutter sweep (COPY.md round 2) | **Good** | Every changed string checked on screen where reachable. Each one is shorter and says one thing |

### B-1 in detail: what works

I sent this answer (`b1-single-symbols.png`):

```
Let $x$ be real and $n$ an integer, with $\pi$ and $\infty$ nearby [p. 5].
Prime: $a'$ and $f''$. Sets: $\mathbb{R}$, $\mathbb{N}$. Hats: $\hat{x}$, $\bar{y}$, $\vec{v}$.
Operators alone: $\sum$, $\int$, $\prod$. Signs: $-1$, $+$, $=$, $0$, $1$.
Greek: $\alpha$, $\beta$, $\gamma$, $\sigma$ beside $\sigma_8$, $x^2$ and $x_i$.
Money: it costs $5 and $10, or costs $3.50 per page; $20 to $30 total.
Mixed: a fee of $5 while $x$ grows, then $10 more.
Tall then flat: $\frac{a}{b}$ then $y$ then $\sqrt{2}$ then $q$ then $g$.
```

- Every formula is typeset in Computer Modern (31 drawn, 31 painted, none unpainted).
- Every price stays text, including the mixed line.
- Formulas inside a heading, a list, bold, a quote, a table cell, and a one-symbol `$$x$$`
  display are typeset too. `\(y\)` works.
- `$x$` in a code span and `\$5` stay literal.

### B-2 in detail

- **Default 960 pt window, thumbnails open:** a real drag of the Ask edge to the far left stops
  at 408 pt, leaving the pages exactly 320 pt (`b2-ask-max-960.png`).
- **Resizes:** to 520×380 (the minimum), 300×900, 1450×250, 300×200 and back to 960×932.
  - Nothing overflowed and no control left the window.
  - At 520 pt the side panel steps aside and Ask takes 260 pt (`b2-min-window-520x380.png`).
  - Grown back, both panels return at their chosen widths (`b2-grown-back.png`).
- The window's minimum (520×380, `main.rs:180`) is set. My below-minimum sizes need a window
  manager that ignores it, so I don't count them.

### M-1 in detail

- **Plan and key, then ChatGPT forgets the session:**
  - The turn shows only "Signed out of ChatGPT". The one set of actions sits at the panel's foot
    (`m1-lapsed-then-resumed.png`, left).
  - A real click on Continue with ChatGPT signs in through the fake browser and **asks the
    question again on its own** (right). No second welcome.
  - A second lapse, then a click on "Ask with your API key", re-sends with the key and the key's
    model (`gpt-6.2-astra` in the mock log).
- **Plan only, mock 401 (`#refuse`):** one card, "ChatGPT refused this sign-in / Folio signed
  out and revoked its access.", and the connect card below (`m1-refused-plan-only.png`).

### M-2 in detail

- **Mouse:** clicks near the right and left ends of "GPT-6.2 Astra ⌄" open the same menu, with
  its left edge flush with the button's and 4 pt above it (`m2-menu-click-right-vs-left.png`).
- **Keyboard** (`m2-keyboard.png`):
  - Tab from the field lands on the switcher, with a focus ring.
  - Return opens the menu with the current model lit.
  - Down moves and wraps. End and Up work.
  - Space picks "GPT-6.2 Sol", the button updates, and focus returns to the field: typing
    continued "hello" → "hello world".
  - Esc from the menu returns focus to the button.
  - Tab from the switcher goes on to the toolbar. The send button isn't a tab stop; Return
    sends, so that's fine.

## Findings, by severity

### B-1 (Blocker): inline formulas sit up to a device pixel off the baseline, differently each
- **Where:** `texmath.rs` `InlineMath::render`.
  - The inline box's baseline is `with_baseline(px(height * size))`, a fractional offset.
  - The SVG is drawn at the box's top-left, and GPUI rasterises it on the device-pixel grid.
  - So each formula's ink is rounded on its own. Whether it lands on, above or below the line
    depends on the fractional part of its own height.
- **Repro:**
  1. Ask with a mock answer of
     `Hxe $x$ Hxe $n$ Hxe $\pi$ Hxe $a$ Hxe $e$ Hxe $1$ Hxe $H$ Hxe $\infty$ Hxe $-1$ Hxe $\sigma$ Hxe $x^2$ Hxe $\mathbb{R}$ Hxe $\hat{x}$ Hxe.`
  2. Grab the window. Compare each glyph's bottom ink row with the flat-bottomed "H" of Inter
     beside it.
- **Seen (device pixels, the text's baseline = 0):**

| Formula | 2× (Retina) | 1× |
|---|---|---|
| `x`, `x²` | 0 | 0 |
| `H` | 0 | **−1** (high) |
| `π`, `n` | 0 | **−1** (high) |
| `1` (alone) | **+1** (hangs below) | 0 |
| `1` in `−1` | +½ (a half-covered row below) | 0 |
| `x̂` | **+1** (below) | 0 |
| `ℝ` | **−1** (high) | **−1** (high) |
| `σ`, `e` (round, vs Inter's round `e`) | **−1** | **−1** |
| `∞`, `a` (round) | **−1** | 0 |

- At 2× a pixel is half a point, and "1" and x̂ visibly hang below their neighbours. At 1× it
  is a full point, and "n", "H" and "ℝ" visibly float.
- Screenshots: `b1-baseline-2x.png` and `b1-baseline-1x.png` (zoomed, with the text baseline
  drawn in red).
- **Fix direction:**
  - Snap the baseline offset to the device grid:
    `with_baseline(round(height·size·scale)/scale)`.
  - Shift the SVG down by the difference, so the formula's own baseline lands on a whole
    device pixel. Then the text's baseline and the formula's coincide exactly.
  - Make check-math measure this, as above, not just count paints.

### M-1 (Medium): a lone `$$` swallows the rest of the answer, citations included
- **Where:** `folio-core/src/ai/math.rs` `render_checked`. A line with `$$` and no closing `$$`
  on the same line opens a multi-line display. That display runs to the next line holding `$$`
  anywhere later in the answer, across paragraphs.
  - While the answer streams, everything after the `$$` is held back ("a display not yet
    closed is left out").
  - When it ends, `readable` refuses the prose, and `source()` turns all of it into **one code
    span**. Newlines become spaces, paragraphs merge, and citation links show as raw
    `[p. 5](folio://page/5)`.
  - With no later `$$`, the whole rest of the answer becomes that code span.
- **Repro:** a mock answer with paragraphs
  1. `One: adjacent $x$$y$ here.`
  2. `Two: a cite after it [p. 5].`
  3. `Three: …`
  4. `Four: …`
  5. `Five: a lone $$ in prose, then a cite [p. 5].`
- **Seen:** "One: adjacent" and then a single monospace run from `$x $$y$ here.` through
  `Two … [p. 5](folio://page/5). Three … Four … Five: a lone $$` (`m-dollar-swallow.png`).
  Paragraph 2's citation is dead text.
- **Fix direction:**
  - A display opener only counts at the start of a line (as the view's own parser requires) or
    when closed on the same line.
  - A display never crosses a blank line.
  - A failed formula's code span never swallows Markdown structure. Fall back to the escaped
    `\$\$` text instead.

### M-2 (Medium): tables in answers are unreadable in dark and night
- **Where:** the answer view's table style. `theme::text_views` sets ink, links and code, but
  not table cell/header backgrounds, so they stay the kit's light ones.
- **Repro:** dark appearance, a mock answer with a Markdown table (`| Quantity | Value |`, two
  rows with `$\sigma_8$` and `$H_0$`).
- **Seen:** white and near-white cells with the dark look's light ink on them. "Quantity",
  "Value", "0.811" and the formulas are barely visible. Light is fine (`m-table-dark.png`, light
  left, dark right).
- Models answer with tables often. I didn't check whether this predates the range.

### M-3 (Medium): the sidebar button does nothing in a narrow window with Ask open
- **Where:** `app.rs` `fit_columns` / `Sidebar::squeezed`. When the window can't fit both
  panels, the side panel is hidden but stays "open".
- **Repro:**
  1. Thumbnails and Ask both open.
  2. Resize the window to its 520×380 minimum. The side panel steps aside, as designed.
  3. Click the toolbar's sidebar button. Click it again.
- **Seen** (`m-sidebar-dead-520.png`: before, first click, second click):
  - Before, the button shows *on* with no panel.
  - The first click turns it off, and nothing on screen changes.
  - The second turns it on again, and still no panel.
  - With thumbnails at 232 pt and Ask at 384, the same happens in any window narrower than
    ~770 pt.
- A button that lights up and shows nothing is a dead control.
- **Fix direction:**
  - A click while squeezed should show the panel. Narrow Ask further, or close it, as Preview
    gives the sidebar priority.
  - Or the button shouldn't read as *on* while the panel is hidden.

### M-4 (Medium): an inline formula wider than the panel is cut off at the window's edge
- **Repro:** a mock answer with
  `An inline formula wider than the panel: $a_1 + a_2 + … + a_{14}$ ends here [p. 5].`
  at the default Ask width.
- **Seen:**
  - The formula runs past the column's padding and off the window, clipped mid-"+" after a₁₁.
  - a₁₂…a₁₄ can't be reached, and there's no fade or scroll.
  - The next line starts with a stray space (" ends here").
- This is the inline twin of VERIFY-CLEAN L-4a, which was fixed only for displays
  (`m-inline-wide-clipped.png`, bottom).
- **Fix direction:** cap an inline formula at the column width (shrink to 70% like a display,
  then show it as a scrollable display), and drop the leading space after a wrap.

### L-1 (Low): button case is still mixed (VERIFY-CLEAN L-6, partly fixed)
COPY.md round 2 says "one form per action (sentence case…)", but the labels on screen split two
ways:
- **Sentence case:** "Manage usage", "Use an API key", "Ask with your API key", "Got it".
- **Title case:** "Sign Out", "Try Again", "Open Settings…", "Allow Plan Use…", "Open
  Another…".

The usage-limit card puts "Manage usage" beside "Try Again" style. Settings puts "Manage usage"
beside "Sign Out" in one row (`l1-settings-light-dark.png`).

Also, by the round's own "…" rule, "Use an API key" opens Settings, so it would take "…" as
"Open Settings…" does.

Pick one. Mac push buttons and menu items use title case: "Manage Usage", "Use an API Key…".

### L-2 (Low): the context menu names Ask a third way, with a stray capital
The text menu's item is "Ask about This…" (`text.rs:301`), while the pill says "Ask" and its
tooltip "Ask  Ctrl+Enter" (`l6-case-rate-card-and-menu.png`).

"about This" is neither sentence nor title case. "Ask About Selection" or just "Ask" would match
the rest.

### L-3 (Low): the rate-limit card says wait, then offers to try now
The card reads "Too many questions at once / Try again in 12 seconds.", followed by an enabled
**Try Again** button (`l6-case-rate-card-and-menu.png`). Pressing it at once just hits the
limit again.

Either count down and enable it when the time's up, or retry automatically after the wait and
drop the button.

### L-4 (Low): the model menu's lit row is hard to see
The keyboard's place in the model menu is `hover_bg` on the popover's fill. In light it's a
barely different off-white band (`m2-keyboard.png`), so arrowing through three items is guesswork.

Mac menus show the selected item filled with the accent and white text, inset with rounded
corners. The band also runs edge to edge, flush under the menu's rounded top.

### Nits
- **N-1** `theme.rs:268`: the comment "Room for 'Ask about This…  Ctrl+Enter'…" now sits above
  the inserted Mac-controls block, away from the `ContextMenuLook` line it explains.
- **N-2** `texmath.rs` `painted()`: `if !contains { insert }` is just `insert` on a `HashSet`.
- **N-3** Signing in from Settings now closes Settings for the welcome. That's fine, but "Got it"
  then leaves the reader in the document, not back in Settings where they were choosing "Ask
  with".
- **N-4** Settings' connected key row is a key icon and "…0000" with no word. Beside "Rea Der /
  reader@example.com" it reads as a stray code. "API key …0000" would say what it is.
- **N-5** With no way to ask set up, asking about a selection opens a panel showing only the
  connect card. The selection's chip/quote isn't shown, so nothing says what will be asked
  about once connected.

## Design pass: whole app, with the owner's eye

What's good, and better than Preview:
- **The start screen** is just the document icon and "Open a PDF…", and becomes a calm grid of
  covers with "N pages · just now".
- **The composer:** field, model switcher, send arrow, nothing else.
- **The lapsed sign-in** is now one line.
- **Display math** reads like a typeset paper in every look.
- **Settings** has real Mac controls, aligned right edges, and no prose beyond the plan's one
  required line.
- **Find** highlights in soft yellow with "9 of 45" and compact toggles.
- **The View menu** has check marks and right-aligned shortcuts.

What still reads as unfinished:
- The four Medium findings above: a stray `$$`, dark tables, the dead sidebar button, and a
  clipped inline formula.
- The baseline wobble (B-1). These are exactly what a careful reader notices first in an
  "AI answer" view.
- **The empty Ask panel** is still a tall blank column above the composer (unchanged since
  VERIFY-CLEAN's note). Under the no-hint rule I'd leave it, but the passage quote could sit at
  the top before the first question, as it does after.
- **The pill** hangs half off the page, in the grey gutter at the selection's last line
  (not committed; any selection ending at a line start shows it). Acceptable, but it reads detached.

## Every string the range changed, seen on screen

- "Ask a follow-up…", "Ask about the selection…", and "Ask…" once the chip's × is clicked: all
  seen.
- "Ask  Ctrl+Enter" (pill tooltip): by reading.
- "Signed out of ChatGPT" (alone) and "Try again in 12 seconds.": seen. "Check the
  connection.": by reading.
- "Manage usage", "Use an API key", "Ask with your API key": seen (see L-1).
- Settings with the plan not shared: one line (the builder's `l1-plan-not-shared`; by reading,
  `signin.rs:312`).
- "Waiting for the keyring…": by reading.
- "Folio can't keep your place or bookmarks this time.": check-store-corrupt.
- Unreadable formula as a code span, exactly as written: seen (`m-inline-wide-clipped.png`).
