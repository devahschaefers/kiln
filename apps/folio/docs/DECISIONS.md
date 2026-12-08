# Folio: decisions and deviations

Calls made while building, where the spec left room or couldn't be met as written. Newest last.

## M0 / M1

**100 % zoom.** Zoom is logical pixels per PDF point. 100 % is 1 px/pt on macOS (a logical pixel
is a point there, as in Preview) and 96/72 px/pt elsewhere (a CSS pixel; what browsers and pdf.js
call 100 %). Fit width is the default on open.

**Cancellation.** The spec asks for a generation id checked by pdfium's pause callback. One
counter for the whole view would cancel too much (a page still visible after a scroll would be
thrown away mid-render and asked for again), so each request has its own id and the app cancels
exactly the requests that left the plan. Cancelled ids go into a 16-entry ring in each worker's
shared control block; the pause callback checks the running id against the ring, so a stale
render stops within one pdfium pause step (no socket round trip).

**Workers: 4, each with the whole document.** Every worker opens the document (pdfium parses it
four times, in parallel; it costs memory, not time). Page sizes are split between the workers
and streamed back in chunks; until a page's size is known it is assumed to be page 1's size, and
the view keeps its anchor (page + fraction) when real sizes arrive. Each worker holds at most two
requests (one rendering, one queued) so the queue never goes stale.

**Shared memory.** One memfd per worker: a control block and two 64 MiB bitmap slots. The app's
reader thread copies a finished bitmap out of the slot (≈5 ms for a 2048 px page, into a
huge-page-backed buffer) and frees the slot, so GPUI owns plain memory. The first slot is
prefaulted while the document opens, and idle slots are trimmed (hole-punched) after 2 s.

**Tiers and sizes.** Previews are 192 px wide (≤320 px tall for odd shapes), kept for ±500 pages
around the reader (`FOLIO_PREVIEW_WINDOW`). A page is rendered whole at device resolution up to
8 megapixels; beyond that it is drawn as the largest whole-page render ≤3 MP stretched, with
512 px tiles for the visible part on top. Budgets: previews 192 MB, sharp pages 320 MB, tiles
160 MB (`FOLIO_PREVIEW_MB`, `FOLIO_SHARP_MB`, `FOLIO_TILE_MB`). Eviction drops what is farthest
from the reader first, then the least recently used, down to 90 % of the budget; every evicted
bitmap's texture is released with `Window::drop_image` at the next paint.

**Fling.** Above 2500 px/s the planner asks for no tiles: first a preview for any visible page
without a picture, then previews ahead in the scroll direction, then sharp whole pages for
what is visible. Above 20 view heights a second (~20,000 px/s in a 1,000 px window) it asks for
previews only: a page is in view for less time than a sharp render takes, and uploading it
after it has gone cost frames. The velocity reads 0 once nothing has moved for 35 ms, so a
scroll that stops dead is sharp ~50 ms later.

**Screenshots.** GPUI's X11 backend can't render a window to an image, so there is no
`FOLIO_SHOT`; screenshots are X grabs by `tools/linux-render/render.sh`, which now knows `folio`
(it passes the steps as `FOLIO_OPEN` and gives each run a private single-instance folder). Flint
and Markify runs are unchanged.

**Forms.** Form-field appearances are drawn from their appearance streams (`FPDF_ANNOT`); the
interactive form layer (`FPDF_FFLDraw`) isn't used yet.


**Speculative first page.** Before GPUI starts, worker 0 is asked to render page 1 at the size a
fit-width window would want (`ToWorker::RenderFit`, sized by the shared `protocol::fit_first`).
The worker knows the page size as soon as it has parsed the file, so the first sharp bitmap is
usually waiting by the time the window exists. A wrong guess (another scale, a resized window)
costs one wasted render.

**Cold open is GPUI's window.** On Xvfb, creating GPUI's first window (fonts, Vulkan/EGL) takes
280–320 ms on its own, so "first page sharp < 300 ms from a cold launch" can't be met there: Folio's
own share (process start to first sharp, minus the window) is ~10 ms for every corpus file but
map.pdf. The bench reports both numbers. On macOS with Metal, window creation is far cheaper;
that needs measuring on a Mac.

**Warm opens of heavy files.** The handoff path is <100 ms for ordinary files. Three corpus
files can't meet it, because pdfium alone takes longer: huge.pdf (~150 ms: ~120 ms is
`FPDF_LoadDocument` walking 8 500 object streams; linearized loading and `FPDFAvail` didn't help),
scan.pdf (~280 ms: the page is one big JPEG 2000 image) and map.pdf (~740 ms: ~600 ms of page
content parsing at any output size). For those the window shows the page frame at once, then the
preview, then the sharp page, never a blank window.

**Zoom gestures.** While a pinch or ctrl/⌘-scroll is running the planner asks only for missing
previews; bitmaps stretch on the GPU. Sharp pages and tiles are asked for when the gesture ends
(the pinch's end phase, or 160 ms after the last step), so a long gesture doesn't queue renders
for zoom levels it passed through.

**Benchmarks focus the window.** GPUI throttles an unfocused X11 window to ~30 fps. Xvfb has no
window manager, so the scroll and open benchmarks focus Folio's window with xdotool, as a
desktop would.

**Scale 2 on Xvfb.** At 2x, Xvfb's software present of a ~4 MP frame takes longer than 16 ms, so
flings drop frames there (CPU per frame stays 0.5–4 ms). A small window at 2x doesn't drop
frames, so this is the X server, not Folio. Budgets are measured at scale 1; scale-2 numbers are
in PERF.md for reference.

**HUD frame numbers.** The app paints only when something changes, so only gaps between frames
of an animation (scrolling, a fling, a zoom) count as dropped frames or appear in the HUD's frame
gap row; idle gaps are grey in the sparkline.

## After the M1 verification

**Planning runs on deadlines, not frames.** The planner's inputs change with time alone: a fling
stops counting as one, a zoom gesture settles, a failed request's backoff ends, a request
becomes overdue. `Viewer::next_wake` gives the earliest of these and the app arms one timer for
it; when it fires, the viewer pumps (and re-arms) without a redraw. The hung-worker watchdog
is part of every pump, so it runs while the app is idle (`script/check-watchdog`).

**Failures are retried.** A failed request (or one whose worker died under it) is asked for
again after 300 ms, then 900 ms, and given up after the third failure. Only given-up tiles
count as "done" when deciding whether a page is sharp.

**The hand-off socket is private.** It lives in `$XDG_RUNTIME_DIR/folio` (or `/tmp/folio-<uid>`),
checked to be our own 0700 folder and not a symlink; both ends check the peer's uid
(SO_PEERCRED, getpeereid on macOS); the first copy acknowledges each request, and a launch
that gets no acknowledgement within a second opens the file itself. Its name is an FNV hash of
the instance folder (the std hasher may change between Rust releases).

**Paths are bytes.** File names travel to the workers as bytes; a name that isn't UTF-8 is
opened by the worker and handed to pdfium as `/proc/self/fd/N` (`/dev/fd/N` on macOS), since
pdfium-render only takes `&str`.

**Page geometry.** Pages sit 36 px from the window's sides and 24 px apart. Going to a page
shows a gap of desk above it and nothing of the page before. Fit Page sizes the page to leave
a gap above and below and centres it, so its neighbours stay out of view (unless the page is
fitted by width).

**Type.** Folio bundles Inter 4.1 (SIL OFL; Regular, Medium, SemiBold, 1.2 MB, licence in
`assets/fonts/`) and registers it at startup, so the UI looks the same everywhere and Linux
doesn't fall back to whatever is installed. It costs nothing measurable at startup.

**Dark chrome.** The chrome follows the system's appearance (re-installing the theme when it
changes); `FOLIO_APPEARANCE=light|dark` overrides it (Xvfb has no desktop portal to ask).
The pages stay paper.

**Menus.** File, View and Go menus name the actions with their keys (macOS shows a menu bar;
elsewhere the keys are the same).
