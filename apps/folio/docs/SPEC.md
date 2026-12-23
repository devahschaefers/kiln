# Folio: product and build spec

Folio is a PDF viewer built with GPUI on the Kiln crates. The owner's bar: **better than Preview,
better than any PDF viewer on the market**. Opening and scrolling must feel instant, the UI must be
calm and beautiful, and every detail must feel considered. "Works" is not done; "delightful" is.

## 1. Product principles
- **Instant.** A file is readable before the user notices it loading. Scrolling never shows a blank
  page and never stutters. Zoom responds on the same frame.
- **Content first.** Chrome is minimal and quiet; the page is the hero. Panels slide in only when
  asked for, and go away cleanly.
- **Keyboard and trackpad native.** Every action has a key. Smooth, inertial, pixel-precise scroll
  and pinch zoom. Standard shortcuts work as people expect (⌘O, ⌘F, ⌘+/−/0, Space/Shift-Space,
  Home/End, ⌘[ ⌘], ⌘C, ⌘A, Esc). Use Ctrl on Linux where GPUI maps it.
- **Remembers.** Reopening a file restores its page, scroll offset, zoom and open panels.
- **Never loses the user.** Errors are calm, specific and recoverable; a broken page never breaks the
  document; a crashed render worker is invisible to the user.
- **Private by default.** Nothing leaves the machine unless the user explicitly asks the AI something.

## 2. Speed budgets (measured, not hoped for)
On lemonstuff (Linux, 12 threads), corpus in `~/Dev/.worktrees/pdf-spike/corpus/` (`huge.pdf` 5,364 pp,
`spec.pdf`, `scan.pdf`, `map.pdf`, `paper.pdf`, `images.pdf`; see `corpus/SOURCES.md`):
- Warm open (app running, file sent via single-instance handoff): first page sharp < 100 ms.
- Cold open (app launch + file): first page sharp < 300 ms, including for `huge.pdf`.
- Scroll: no dropped frames at display refresh during a full-speed fling through `huge.pdf`.
- During a fling a page may show a soft preview, **never a blank**. Sharp within ~50 ms of the
  scroll settling (scans may take longer, but must show the preview meanwhile).
- Zoom: the existing bitmap stretches the same frame; sharp tiles follow when the gesture ends.
- Memory: bounded and configurable; previews kept for a window around the viewport (e.g. ±500
  pages), not the whole document; GPU textures released with `drop_image` when evicted.
A built-in perf HUD (hidden, toggled by a dev key) shows frame times, queue depth, cache sizes.
Benchmarks are reproducible scripts in `apps/folio/script/`.

## 3. Architecture
Engine chosen by benchmark (`~/Dev/.worktrees/pdf-spike/results/`): **pdfium** (prebuilt
bblanchon/pdfium-binaries `chromium/8179`, via `pdfium-render` 0.9.x). The spike harness
`~/Dev/.worktrees/pdf-spike/bench/src/eng_pdfium.rs` shows working calls (open, page sizes, render,
tiles with a matrix, text with char boxes).

- **Workspace:** `apps/folio` is its own Cargo workspace with its own `Cargo.lock` (like
  `apps/flint`, `apps/markify`). It depends on Kiln crates by path (`../../crates/...` adjusted per
  crate depth). It must resolve the same `gpui-kit` 0.9.0 / `gpui-pre` 0.3.11 as kiln-ui.
- **Crates (suggested):** `folio` (app, views), `folio-engine` (the `PdfBackend` trait, pdfium
  worker process, IPC protocol, worker pool), `folio-core` (document model, page layout with
  variable heights, render scheduler, caches, store, AI client). Keep the engine behind
  `PdfBackend` so hayro could replace pdfium later.
- **Workers:** pdfium is not thread-safe. The app re-executes its own binary with a worker flag;
  2–4 pre-spawned workers, each opening the document. Small messages over a Unix socket; bitmaps
  through shared memory (memfd on Linux, shm_open on macOS) in BGRA (no swizzle for GPUI).
  Requests carry a generation id; pdfium's pause callback (`IFSDK_PAUSE` / progressive render)
  checks it to abort stale renders mid-page. A stuck or crashed worker is killed and respawned.
- **Render tiers:** (1) previews: small (~160–256 px wide), rendered early in visibility order,
  kept for a window around the viewport; (2) sharp: visible pages at device resolution once scroll
  velocity drops; (3) tiles: 512 px tiles at high zoom for the visible rect only. Priority:
  visible → next in scroll direction → previews further out. Cancel everything that leaves scope.
- **Layout:** continuous vertical scroll with variable page sizes (prefix sums over page heights,
  binary search for the visible range). Kiln's `windowing` assumes equal rows; write the
  variable-height version in the app (candidate for Kiln later).
- **pdfium binary:** a script (`apps/folio/script/fetch-pdfium`) downloads the pinned release,
  verifies its checksum, and installs to a gitignored location; the app finds it next to the binary,
  in the app bundle on macOS, or via `FOLIO_PDFIUM`. Never commit the binary.
- **Persistence:** `kiln-sqlite` for recents, per-document state (keyed by content hash + path),
  bookmarks, settings. `kiln-core` for `AppDirs`, atomic writes, log, single-instance lock (a
  second launch hands its files to the running instance and exits).
- **Documents:** one window, a tab for each document (`tabs.rs`); caches are bounded across all of
  them, and only the one in front renders (DECISIONS.md, Tabs).
- **Theme:** Folio installs its own `kiln_ui::Theme` once at startup (see `docs/theme-api.md`);
  no Folio look goes into `crates/`. Use kiln-ui components (buttons, popovers, toasts, modal,
  tooltips, motion, shell) before writing new ones.
- **Text input:** Kiln has no shared text input yet; use gpui-kit's input component in the app.

## 4. Features, by milestone
Each milestone ends with an independent verification (see §6). Commit small and often.

**M0 Scaffold.** Workspace, crates, theme, window via `kiln_ui::shell`, app menu, open a file
(CLI arg, ⌘O dialog, drag and drop onto the window), single-instance handoff, empty state that
invites dropping a file, pdfium fetch script, worker spawn and handshake, render page 1.

**M1 Fast viewing.** The full render pipeline (§3), continuous scroll, fit-width / fit-page /
actual size, zoom by keys, ctrl/⌘-scroll and pinch with stretch-then-sharp, page indicator,
go to page, perf HUD, bounded caches, benchmark scripts meeting §2 on the corpus.

**M2 Navigation.** Thumbnail sidebar (virtualized, current page tracked), outline sidebar,
internal and external links, back/forward history, recents (with thumbnails) on the start screen,
per-document restore, bookmarks, dark mode for the chrome and an optional dimmed-page mode for
reading at night.

**M3 Text.** Selection with pdfium char boxes: drag, double-click word, triple-click line, shift
extend, ⌘A, copy with sensible spaces and line breaks. Find (⌘F): incremental, all matches
highlighted, next/prev, match count, background text index for large documents, case and
whole-word options.

**M4 Ask AI.** Hidden unless wanted: a section in Settings (⌘,) to connect OpenAI.
- **Sign-in:** first research whether OpenAI officially offers a "Sign in with ChatGPT" / OAuth
  flow that third-party desktop apps may use. Use it only if it is official and documented for
  third parties. Never reuse another product's OAuth client (e.g. Codex CLI's). Otherwise: the
  user pastes an API key. Store tokens/keys only in the OS secret store (`kiln_core::secrets`:
  macOS Keychain exists; write the Linux Secret Service store in the app, falling back to a
  sealed file under `AppDirs`). Never log or print secrets.
- **Flow:** select text → a small floating "Ask" affordance (and a key) → a side panel opens with
  the selection quoted, a text input, and a streamed answer. The request includes the PDF itself
  (OpenAI Responses API file input; upload once per document and reuse the file id), the selected
  text, its page numbers, and nearby context. Follow-up questions keep the thread. Answers render
  Markdown, cite pages as clickable links that jump to the page, and can be copied.
- **Model:** default to OpenAI's current best general model (look it up at build time); make it a
  setting. Streaming, cancellable, with clear errors (no key, quota, offline, file too large).
- **Network:** `kiln_net::client` has GET and streaming GET only; add POST/streaming POST in the
  app (move to Kiln later). Use `kiln_net` redaction for logs.
- Nothing is sent until the user asks a question; the panel says what will be sent.

**M5 Delight.** A full polish pass judged from renders: motion (panels, page transitions, zoom),
typography, spacing, iconography, empty and error states, presentation mode, print/export if
feasible, accessibility (keyboard focus, contrast), and anything that makes it feel better than
Preview. Compare side by side with Preview screenshots and fix every gap found.

## 5. Machine and repo rules (binding; also read `AGENTS.md` at the Kiln root)
- Work only in the worktree `~/Dev/.worktrees/Kiln/folio` (branch `folio`). Never push: the lead
  pushes Kiln's `origin`. Don't touch `~/Dev/Kiln` (main checkout), `~/Dev/Flint`, `~/Dev/markify`, or other apps'
  code, except adding small, clearly needed generic pieces to `crates/` (then Flint and Markify
  must still build, test and clippy: `tools/cargo-checks.sh`).
- Build with `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_BUILD_JOBS=3 nice -n 5`
  and `CARGO_TARGET_DIR=~/Dev/.kiln-target/folio`. Run `df -h /` before big builds; stop if a build
  would leave < 40 GB free. At most 2 concurrent cargo builds on the machine.
- Renders and screenshots: use `tools/linux-render` with `RENDER_DISPLAY=:96` (Folio's own display;
  never :97–:99), and `render.sh --stop` at the end. Build a small dev harness in the app
  (`FOLIO_OPEN` scripted steps, `FOLIO_SHOT` screenshots, modeled on Markify's), to be replaced by
  `kiln-dev` once it merges.
- Quit every process you start. Never open the owner's own PDFs; use the corpus.
- Tests: unit tests for layout, scheduler, cache eviction, IPC protocol, text assembly, store.
  `cargo test` and `cargo clippy` clean in `apps/folio`.
