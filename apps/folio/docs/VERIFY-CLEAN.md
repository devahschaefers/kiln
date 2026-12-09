# Folio clean-up round: independent verification (VERIFY-CLEAN)

Verified 2026-12-08 on lemonstuff, branch `folio`, range `056235b..6845881`.

Setup:
- Release build; tests and clippy in the shared target `~/Dev/.kiln-target/folio`.
- Display `:96` through `tools/linux-render` with NVIDIA Vulkan at scale 2. The screen was
  3840×2400, then 2940×1912 (a 13″ MacBook Air's 1470×956 pt). Stopped with `render.sh --stop`.
- Every Folio launch and every check ran in a `bwrap --unshare-net` namespace with loopback only.
  `curl https://auth.openai.com` fails there.
- `FOLIO_LIVE` was never set. Keys were made-up `sk-mock…` strings.
- Sign-in and API calls only reached `script/mock-openai` and `script/fake-browser`, or a
  scratch copy of the mock that serves my own answers (`#adv…`).
- Only corpus PDFs were opened.

I drove the app with real XTEST input (xdotool): pointer clicks on the Ask pill, the model
switcher, menu items and the panel edge; typed questions; Return; Esc; window resizes. Dev steps
were used only to set up state (a selection, a key, a sign-in) and to read counters.
Screenshots: `docs/shots/verify-clean/`.

## Verdict: BLOCKERS

The composer is now genuinely clean: one field, a model switcher and a send arrow, with no prose.
Display math is typeset well and follows the theme. Prices stay text. The window fits a MacBook's
screen. Every VERIFY-M5 fix checks out. Two of the owner's explicit asks still fail on their own
terms:

- **B-1:** Inline formulas that are a single symbol or a simple power (`$x$`, `$\sigma$`,
  `$\alpha$`, `$x^2$`) show as Unicode in the UI font, not typeset. That is the "Unicode
  approximation" the owner rejected. In one sentence, `$\sigma$` is plain and `$\sigma_8$` next to
  it is typeset.
- **B-2:** The Ask panel's width ignores the window's width. A width the reader can drag to
  overflows the window: the close and send buttons go off-screen and the document area collapses
  to nothing.

The lapsed-sign-in panel is the cluttered kind of screen this round was meant to remove (M-1).

## Gates

| Gate | Result |
|---|---|
| `cargo test --workspace` | **236 passed, 0 failed, 1 ignored** (folio 36, folio-core 146, folio-engine 42, pool 7, folio-math 5) |
| `cargo clippy --workspace --all-targets` | **0 warnings** |
| check-ask | 35/35 (first run failed only because my sandbox moved `$HOME`: its analysis reads the corpus from `Path.home()`, ignoring `FOLIO_CORPUS`, see N-5) |
| check-signin | pass (39 ok lines; slow-loris: "with 6 slow clients… the page in 0.105 s", "Cancel takes effect in 18 ms") |
| check-clipboard | 5/5 (offers `image/png`, a real PNG; with no tool, says so and leaves the clipboard alone) |
| check-files | 6/6 · check-install 6/6 · check-math 5/5 · check-panels 7/7 · check-typing 13/13 |
| check-text 18 · check-nav 9 · check-names 6 · check-store-corrupt 6 · check-store-lock 6 · check-secrets ok · check-watchdog pass | all pass |

## VERIFY-M5 items

| # | Verdict | How checked |
|---|---|---|
| M-1 slow callback clients | **Fixed** | `loopback.rs`: each connection gets its own thread with a 2 s deadline, and cancel/timeout are polled every 20 ms. check-signin's slow-loris runs: page in 0.105 s, Cancel in 18 ms |
| M-2 Copy Page as Image on X11 | **Fixed** | `clip.rs` uses wl-copy/xclip. check-clipboard: TARGETS `image/png`, a 1.1 MB 888×1256 PNG. With no tool: an honest message, and the old clipboard is kept |
| L-1 check-typing | **Fixed** | 13/13 |
| L-2 401 after refresh | **Fixed** | `session.rs:190`, `Account::end` revokes under the lock. check-signin "refused" run |
| L-3 lock fails open | **Fixed** | `auth.rs` `lock()` retries 5× with 80–640 ms backoff, then errors; never refreshes unlocked. Unit test |
| L-4 Open Recent on Linux / silent chooser | **Fixed** | The toolbar's Open menu and the "No file chooser could open…" messages (check-files) |
| L-5 unknown 400/401 erases tokens | **Fixed** | Now `RefreshFailed::Other`, which keeps the session. Unit test |
| N-1, N-3, N-4, N-5 | **Fixed** | By reading (`auth.rs:765`, `jwt.rs`, AGENTS/SPEC, MACOS.md) |
| UX: welcome over Settings | **Not fixed** | L-2 below |
| UX: status line repeating the card | **Partly** | "Connected." / "Signed in as…" are now hidden. But with the plan not shared, "Signed in, but Folio isn't allowed to use your ChatGPT plan, so questions can't use it yet." (`signin.rs:315`, shown because it is a problem) still sits under the "This account's plan isn't shared with Folio." row (`signin.rs:650`). That is the same fact twice (by reading; L-1b) |

## The five asks

| Ask | Verdict | Evidence |
|---|---|---|
| 1. Clean composer | **Yes** | `composer-light.png`: the passage chip, the field, "GPT-6.2 Astra ⌄" and a round send arrow, nothing else. Real Space keys reach the field ("What does this mean for the noise" arrived byte for byte, mock log `question_raw`). Two flaws: M-2 (menu placement) and M-3 (placeholder) |
| 2. No other unneeded strings | **Mostly** | Start screen, Settings and panels are quiet now. What remains is in the string inventory below, plus M-1 |
| 3. Good LaTeX | **No (B-1)** | Displays, fractions, sums, matrices, `aligned`, `\(…\)`, `\[…\]` are all good and themed (`math-adversarial.png`, `ask-plan-math-themes.png`). Single-symbol inline math isn't typeset. Prices: "$5 and $10", "$3.50", "between $5 and $10, i.e. …", "US$20–$30" and `\$7` all stay text. Code keeps `$HOME`, `$PATH $x$`. Broken formulas show their source. 1,500-deep braces and 800 nested `\sqrt` fail cleanly (no crash; `failed: 2`) |
| 4. Model switcher | **Works** | A real click opened it, and I picked "GPT-6.2 Sol". The next request carried `"model": "gpt-6.2-sol"`. On the plan it lists the account's models (Sol, Astra). Placement: M-2 |
| 5. Resizable, fits the screen | **Fits; B-2 on panel width** | On a 1470×956 pt screen the window opened at 960×932 pt, at x 256, y 12 pt, all edges on screen (`window-fits-1470x956.png`). Resizes to 520×380 and 1900×1180 redraw correctly. The Ask edge drag works and is remembered (`ask_w` 584 in the store) |

## Findings, by severity

### B-1 (Blocker): single-symbol inline formulas aren't typeset
- **Where:** `crates/folio/src/texmath.rs` (InlineMath) with gpui-base's Markdown inline flow.
- **Repro:** Ask with a mock answer of
  `One: $x$ and $\sigma$ and $\alpha$. Two: $x^2$ and $\sigma_8$.` (my scratch mock's `#adv`,
  question "single #advsingle").
- **Seen:** "x", "σ", "α" and "x²" in Inter, upright, the `$` gone. Only σ₈ is in KaTeX's italic.
  `mathstat` then reports `drawn: 5, failed: 0, drawing: 0`, so all five pictures exist but four
  aren't used.
- It isn't a timing issue: scrolling the thread to force a redraw changes nothing.
- The builder's own `docs/shots/clean/after/light-math.png` shows the same: "Greek and operators
  inline: α," is upright while "β_i" next to it is typeset.
- check-math can't catch this. It counts pictures in the cache, not what is drawn.
- Screenshots: `single-symbols.png`, `math-adversarial.png` ("i.e. x dollars").
- **Fix direction:** find why the inline plugin's `Ready` element isn't used for these nodes. A
  guess: the paragraph keeps the plain-text fallback it got while `Drawing`. Then make check-math
  compare what's on screen, or the layout's inline objects, with the cache.

### B-2 (Blocker): the Ask panel can be wider than the window allows
- **Where:** `ask.rs:31-32` (`PANEL_MIN` 300, `PANEL_MAX` 760), `ask.rs:1241`, `app.rs:668`. The
  clamp is absolute; nothing relates it to the window's width or the sidebar.
- **Repro (default 960×932 window):**
  1. Open thumbnails.
  2. Drag the Ask edge to its 760 pt maximum (`ask_w=760`).
- **Seen:** sidebar 232 + Ask 760 is more than the window. The page area is gone (zoom shows
  **4%**). The Ask header's close and new-thread buttons and the composer's send button are
  **past the right edge** (`ask-760-sidebar-default-window.png`).
- Shrink that window to 520×380 and only the left third of the Ask panel is visible
  (`ask-760-sidebar-min-window.png`).
- Without the sidebar, a 760 panel leaves the page 200 pt wide at 16%
  (`ask-760-default-window.png`).
- Even the default 384 pt panel takes 74% of a minimum window and leaves a ~65 pt-wide page
  (`window-min-ask.png`).
- **Fix direction:** clamp the panels against the window every frame, keeping the document at
  least ~320 pt wide. Below that, shrink the Ask panel toward its minimum, then hide the sidebar.

### M-1 (Medium): the lapsed sign-in screen repeats every action twice, in different words
- **Where:** `ask.rs` `connect_card` (lapsed) and the error card (`ask.rs:1340-1380`).
- **Repro:**
  1. Sign in with ChatGPT.
  2. Quit, and restart the mock so the session is forgotten. This is the "ChatGPT forgot the
     session" case.
  3. Relaunch, select, and ask.
- **Seen (one screen, `lapsed-dark.png`):**
  - An error card: "Sign in to ChatGPT again" / "The sign-in ended. Your question is still here."
    with the buttons **Continue with ChatGPT** (accent blue), **Ask with the API Key**, and
    **Try Again**.
  - "Try Again" is **clipped** at the panel's right edge at the default 384 pt width; the button
    row doesn't wrap.
  - Below that: "Signed out of ChatGPT", the black/white brand **Continue with ChatGPT** button,
    and the link **Ask with your API key**.
- So there are two "Continue with ChatGPT" in two styles, and "Ask with the API Key" next to "Ask
  with your API key". "Your question is still here." states what is visible just above it.
- **Fix direction:** one place for the actions. Either the error card (title plus one line plus
  the brand button plus an API-key link) or the bottom card, not both.

### M-2 (Medium): the model menu opens at the pointer, not at the control
- **Where:** `ask.rs:1115-1118` stores `ev.position()`. `model_menu_el` puts the menu at
  `x − 12`, `y − h − 62`.
- **Repro:** Click "GPT-6.2 Astra ⌄" near its right end, Esc, then click near its left end.
- **Seen:**
  - The menu jumps about 84 px sideways and 12 px vertically between the two clicks
    (`model-menu-a.png`, `model-menu-b.png`).
  - It never lines up with the button, and it covers the passage chip and the start of the
    question.
- A Mac pop-up menu puts the checked item over the control, or opens flush with it.
- **Keyboard:** the switcher has no focus handle or tab stop, so it can't be reached without a
  pointer. The rest of the app was made Tab-navigable in M5.
- **Fix direction:** anchor the menu to the button's bounds (above it, left edges aligned), and
  give the switcher a tab stop with Enter/Space and arrow keys.

### M-3 (Medium): the placeholder says "Ask about the selection…" when nothing is selected
- **Where:** `ask.rs:341`. It is set once, when the field is made.
- **Repro:** Ask once and wait for the answer. The chip is gone and follow-ups ask about the
  thread. Or remove the passage with its ×.
- **Seen:** "Ask about the selection…" under an answer, with no selection (`answer-sol.png`,
  `math-adversarial.png`).
- A string that is wrong at that moment doesn't earn its place. Use "Ask a follow-up…" when the
  thread has turns, "Ask…" with no passage, or just "Ask…" always.

### L-1 (Low): Settings → Ask AI
- **a. A dead control.** With a key connected, the "API key" disclosure can't close: `key_open`
  includes `|| self.ai.connected` (`settings.rs:313`). Clicking it gave a pixel-identical frame
  (AE 0). Drop the disclosure when a key is connected, or let it close.
  `settings-plan-and-key-light.png`.
- **b. Plan not shared:** the same fact twice (see the table above).
- **c. Buttons with no shape.** "Sign Out" and "Disconnect" (Secondary) look like bold labels
  until hovered (`secondary-button-hover.png`). Mac push buttons always show a bezel.
- **d. Off toggles** have a black knob on a grey track (`settings-signed-out-themes.png`). The
  native off switch is a white knob, and the black reads as heavy, almost "on".

### L-2 (Low): the welcome modal still opens on top of Settings (VERIFY-M5, not fixed)
- **Repro:** In Settings, Continue with ChatGPT. When it comes back, "You're using your ChatGPT
  plan" opens over the open Settings sheet.
- It is offset downward, with no scrim between the two sheets. Settings' rows ("Disconnect",
  "Ask with … API key") show around its edges (`welcome-over-settings.png`).
- Close Settings first, or show the welcome inside the Settings sheet.

### L-3 (Low): citations look like plain text in dark and night
- **Repro:** Get any answer in dark appearance.
- "p. 5" is drawn in the text colour with a faint underline. In light it is accent blue
  (`citation-light-vs-dark.png`). The builder's `clean/after/dark-math.png` shows the same.
- They are the main way back into the document, and in dark they don't read as links.

### L-4 (Low): math edge cases
- **a. Clipped wide display.** A display wider than the panel is cut at the right edge with no
  cue that it scrolls ("a₁ + … + a₁₀ +", `math-adversarial.png`). Add a fade at the edge, or
  shrink it to fit down to ~70%.
- **b. Clipped failed source.** A long formula that fails shows its source on one line, clipped,
  with the rest unreachable (`math-failed-long.png`). Wrap it.
- **c. Rewritten broken display.** A broken `$$\begin{pmatrix} a$$` shows as three centred mono
  lines `$$` / `\begin{pmatrix} a` / `$$`, the rewritten form rather than what the model wrote.
  Show it inline and as written.

### L-5 (Low): the Ask edge drag ends on the next pointer move, not on release
- **Where:** `app.rs:2586-2590`. The root's `on_mouse_up` doesn't get the release over the
  `occlude()`d Ask panel, so `drag` stays `Some` until a move with no button calls
  `end_ask_drag`.
- **Seen:** after a real drag and release, the 2 px accent line stays on the edge
  (`edge-after-release.png`: left after release, right after the next move). It goes on the next move.
- Width and persistence are correct. Handle `on_mouse_up` on the edge and the panel too.

### L-6 (Low): the same action in different case and format
- "Manage usage" (Settings, welcome) vs **"Manage Usage"** (limit card).
- "Use an API key" (link) vs **"Use an API Key…"** (button).
- "Ask with your API key" vs **"Ask with the API Key"** (M-1).
- Tooltips: the pill's "Ask (Ctrl+Enter)" (`ask.rs:942`) vs the composer's "Ask  ↩" and
  "Stop  Esc".
- Pick one form per action. For tooltips, follow the toolbar's "Name  Shortcut".

### Nits
- **N-1** `ask.rs:1196-1198`: `model_menu_el`'s doc comment still promises the "Using ChatGPT
  plan, Manage usage" line, which was removed.
- **N-2** macOS Window menu (by reading): it has Minimize (⌘M) and Zoom. GPUI never sets
  `NSApp.windowsMenu`, so there's no window list or "Bring All to Front". It is fine with one
  window.
- **N-3** `install-linux --uninstall` removes the entry but leaves the `--default` association in
  `mimeapps.list`, which then points at a missing file.
- **N-4** `texmath.rs` keeps every formula ever drawn (two `HashMap`s, no bound). Fine for a
  session; bound it if threads get long.
- **N-5** `check-ask:193` reads the corpus from `Path.home()/Dev/…`, ignoring `FOLIO_CORPUS`.
- **N-6** Sign-in error wording repeats itself: "Sign-in didn't check out. The ID token didn't
  check out: …. Nothing was saved; try again." (check-signin).

## macOS-only code (by reading)

- **`path_of_file_url`** (`main.rs:213-240`) is right for what Finder, the Dock and `open -a`
  send:
  - `file:///…` and `file://localhost/…`;
  - percent-escapes decoded to raw bytes (non-UTF-8 kept, a lone `%` kept);
  - other hosts and schemes refused;
  - unit-tested.
  `%2F` decodes to `/`, harmless because a file name can't contain it.
- **`on_open_urls`** is registered before `run` and feeds the single-instance handoff channel.
  An open that arrives during launch is buffered until the window takes `ho_rx`. A file opened
  while Folio runs reaches the same process.
- **Info.plist** (`script/app`):
  - `CFBundleDocumentTypes` declares `com.adobe.pdf`, role Viewer, rank Alternate, so Folio is
    offered in Open With without taking over PDFs.
  - The bundle id `dev.kiln.Folio` matches `APP_ID` and the Linux entry.
  - `lsregister -f` runs after install.
  - No `NSDocumentClass`, so AppKit routes opens to `application:openURLs:`.
  - There is no `CFBundleIconFile` (the Dock shows a generic icon). That was already the case.
- **`find_pdfium`** (`folio-engine/src/lib.rs:30-43`): `exe/../Frameworks/libpdfium.dylib`
  matches `Contents/MacOS/folio` → `Contents/Frameworks`, and workers get the resolved path as an
  argument. Order: `FOLIO_PDFIUM`, next to exe, Frameworks, `../lib` (Linux install), vendor.
- **Window menu** (`app.rs:186-188, 318, 2399-2400`): ⌘M is bound only on macOS, and Zoom has no
  key, as on the Mac. See N-2.
- **Window fit** (`place.rs`): the fit uses `visible_bounds` (menu bar and Dock excluded) with a
  24 pt margin, then clamps the origin into the visible area. A remembered size from a bigger
  screen is fitted the same way. It is skipped under `FOLIO_SIZE`, so dev runs are unaffected.
- **Linux entry:**
  - `dist/dev.kiln.Folio.desktop` validates.
  - `install-linux` rewrites Exec to the absolute path.
  - `app_id` matches `StartupWMClass` (check-install, WM_CLASS `dev.kiln.Folio`).

## Every string a user sees here, and what should go

**Ask panel**
- Header "Ask"; tooltips "New thread", "Close": keep.
- Quote block "p. 5" and the passage: keep.
- "Copy", "Copied", "Stopped.": keep.
- Waiting: "Reading the PDF…", "Sending the PDF…", "Thinking…", "Waiting for the keyring…": keep.
- Notes: "The PDF is 55 MB, over the 50 MB limit, so the text of the nearby pages went
  instead." and its two siblings: keep the fact, but **shorten** ("Sent the nearby pages' text:
  the PDF is over 50 MB.").

**Composer**
- Chip "p. 5 "…"" with tooltip "Ask without this passage": keep.
- Placeholder "Ask about the selection…": **fix** (M-3).
- The model name with ⌄: keep.
- Tooltips "Ask  ↩" and "Stop  Esc": keep; align the pill's "Ask (Ctrl+Enter)" (L-6).

**Model menu**
- Model names with a check: keep. Nothing else is there, which is right.

**Signed out / signing in**
- "Continue with ChatGPT", "Use an API key", "Waiting for your browser…", "Cancel": keep.
- Lapsed: "Signed out of ChatGPT", "Continue with ChatGPT" and "Ask with your API key": **merge
  with the error card** (M-1).

**Error cards (titles keep)**
- **Cut "Your question is still here."** from "The sign-in ended…" and "Check the connection…":
  the question is on screen.
- **Cut "OpenAI asked Folio to slow down."**: the title "Too many questions at once" says it.
- **Cut "It may have been revoked or mistyped."** from the bad-key detail: "Check it in Settings."
  is the action.
- Buttons: "Manage Usage", "Use an API Key…", "Ask with the API Key", "Continue with ChatGPT",
  "Open Settings…", "Unlock…", "Try Again". **Unify case** (L-6), and **show at most one
  sign-in action** (M-1).

**Settings**
- "Settings", "READING", "Dim pages at night", "Reduce motion", "ASK AI": keep.
- "Ask with your ChatGPT plan. Folio has no charges of its own." and "Continue with ChatGPT":
  required, keep.
- "Not {email}?": keep.
- Account row (name, email, "Manage usage", "Sign Out"): keep.
- "This account's plan isn't shared with Folio." and "Allow Plan Use…": keep, but **drop the
  second red line** that says the same (L-1b).
- The "API key" disclosure: **drop it when a key is connected** (L-1a).
- "sk-…", "Connect", "…abcd", "Disconnect": keep.
- "Ask with" / "ChatGPT plan" / "API key": keep.
- Busy: "Checking the key with OpenAI…", "Saving the key…", "Removing the key…",
  "Signing out…": keep.
- "Waiting for the keyring… It may be asking for its password.": **cut the second sentence**.
- Results: "Key removed from {keyring}.", "Signed out, and Folio's access was revoked.",
  "Sign-in cancelled.": keep.
- "Signed out of Folio, but ChatGPT didn't confirm it (…). To be sure, disconnect Folio in
  ChatGPT → Settings.": keep (it tells the reader to act).
- Key validation ("That doesn't look like an OpenAI API key: they start with "sk-"." and two
  more): keep; they're shown only on a mistake.

**Sign-in welcome (required words)**
- "You're using your ChatGPT plan", "Eligible usage in this app uses your ChatGPT plan. Manage
  usage in your ChatGPT settings.", "Manage usage", "Got it": keep. Fix where it opens (L-2).

**Start screen**
- "Open a PDF…": keep. Nothing else is there.

## Design notes ("better than Preview?")

- **The composer** is now the best part of the panel. It is calm, the send arrow dims when
  there's nothing to send, and the chip is compact. Typography and the 12 pt radius look right.
- **Display math** looks like a real typeset paper, crisp at 2× and tinted correctly in light,
  dark and night (`ask-plan-math-themes.png`). Once B-1 is fixed it beats any PDF reader's
  assistant.
- **The empty Ask panel** is a tall blank column above the composer. That's acceptable under the
  no-hint rule, but the 44 pt header plus a blank body reads unfinished at 384 pt. Consider
  showing the passage quote at the top before the first question, as it appears after.
- **Settings** is quiet now. Its right edges line up (toggles, Sign Out, Disconnect). The left
  column aligns. L-1c/d keep it from looking native.
