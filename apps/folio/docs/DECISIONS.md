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

**Fling.** Above 2500 px/s the planner asks for previews only (in the scroll direction first);
sharp renders and tiles wait for the scroll to slow. A zoom gesture counts as "fast" for 160 ms
after its last step: the current bitmaps stretch, and sharp renders follow when it settles.

**Screenshots.** GPUI's X11 backend can't render a window to an image, so there is no
`FOLIO_SHOT`; screenshots are X grabs by `tools/linux-render/render.sh`, which now knows `folio`
(it passes the steps as `FOLIO_OPEN` and gives each run a private single-instance folder). Flint
and Markify runs are unchanged.

**Forms.** Form-field appearances are drawn from their appearance streams (`FPDF_ANNOT`); the
interactive form layer (`FPDF_FFLDraw`) isn't used yet.

**Leftover file.** `crates/folio-core/src/document.rs` was written by an earlier, stopped run. It
isn't part of the build (not in `lib.rs`); this run couldn't delete it. Remove it.
