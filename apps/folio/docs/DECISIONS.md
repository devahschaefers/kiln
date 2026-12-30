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

**PDFs rebuilt in place.** For a regular file up to 8 MiB, each worker keeps the bytes it
opened until it closes the PDFium document. This costs at most 32 MiB across the default four
workers. A later render can still use the original object offsets if a compiler overwrites
the PDF after its preview appeared. Reopening shows the new version. Larger files keep
streaming from disk so that opening a book doesn't read the whole file four times. The
snapshot is for rendering and text extraction only. Saving still checks for external changes.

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

## M2: navigation

**The store** (`folio-core::store`, kiln-sqlite, `folio.sqlite` in the data folder or
`FOLIO_STORE`) holds documents, places, first-page pictures, bookmarks and settings. A document
is its content key (FNV-1a of the length and the first and last 64 KB) plus its path, matched
in this order: the same key and path; the same key at a path that no longer exists (moved or
renamed: the row follows it); the same key at a path that still exists (a copy: it starts
from the original's place, as its own row); the same path with another key (edited in place:
the place is kept and clamped to the new page count); else new. Two different files that
share their length and both ends would share a place; that is accepted. At most 500
documents are kept (bookmarked ones always), and pictures only for the newest 48.

**The store stays off the open path.** At startup it opens (and looks the first file up) on a
thread while GPUI makes the window. Pictures live in their own table: in the documents row,
each place save rewrote the 200 KB picture into the WAL and every ninth open paid a 130 ms
checkpoint on the main thread. The main connection never checkpoints; leaving a document
starts a thread with its own connection that checkpoints (and makes a sharp first page small
for the start screen when no preview exists). A place is saved every 2 s when it changed, but
not while the view is moving, and on leaving and quitting.

**Places.** A place is the top page, the fraction of it above the view's top, the horizontal
offset, the zoom mode and zoom, and the open panel. It is applied once the page sizes are
known. A link's destination y on a page whose size isn't loaded yet is taken as the page top.

**History** is a browser's: jumps (links, outline, thumbnails, Go to Page, bookmarks) record
where the reader was; scrolling records nothing. Places within a quarter page are the same
place. ⌘[ / ⌘], Alt+←/→ and the mouse's back/forward buttons. 100 places back at most.

**The outline is read in slices.** huge.pdf's outline has 4,106 entries and takes 1.6 s in
pdfium. Read in one go it held a worker past the cancel grace, the watchdog killed it, and the
respawn cost the first fling 3 dropped frames. Each worker now reads 6 ms of outline between
jobs, so a render asked for meanwhile waits at most one slice (`tests/pool.rs`). The outline
and the links are asked for only once the first page is sharp (or after 500 ms). Outlines over
80 entries start with only the top level showing.

**Thumbnails** are the pages' previews at a fixed small zoom, so the sidebar costs no extra
renders: the planner keeps previews for the thumbnails in sight (after the previews ahead of
the reader) and pages in view get a preview too (spec.pdf's first page used to go straight to
sharp and leave the start screen without a picture). The panel scrolls on its own and follows
the current page.

**Panels** slide in and out over the theme's normal duration (EaseOutQuint), clipped by an
animated container so their content never re-lays out. The page column's width changes as
they slide, which the viewer treats as a zoom gesture: previews scale meanwhile and sharp pages
come when it stops. With the sidebar open, flings drop no frames (PERF.md).

**Icons.** gpui-kit's icon set has no outline, bookmark or sidebar icons; Folio draws its own
five (`assets/icons/`) rather than adding Folio-specific ones to the shared kit.

**Night mode** (⌘⇧N): see "After the M2 verification" (the veil was replaced).

**Links** open http, https and mailto in the browser (other schemes are ignored); hovering
one shows its address, or "Go to page N" for an internal one.

**Benches use a fresh store per launch,** so one scenario's zoom or panel can't leak into
the next (the sidebar bench once inherited the pinch scenario's 109 %).

**Gaps.** A worker respawn still costs ~50 ms on the main thread. The outline shows titles
only, and page labels (roman numerals) aren't read. There is no Open Recent menu yet. At
150,000 px/s with the sidebar open, 0–2 frames per run show a blank page. Restoring a Fit Page view
uses the saved page and offset rather than refitting first.

## After the M2 verification

**Arguments are `OsString` end to end** (`args_os`, the worker's command line, the hand-off
message), so a file name that isn't UTF-8 opens instead of panicking. `script/check-names`
proves it for a first launch and a hand-off.

**The store lives on its own thread** (`folio_core::store_thread`). The UI sends commands and
never waits for SQLite: answers (the place to restore, recents, settings) come back as
messages. Saves of the reading place are coalesced (only the latest per document is written).
A write that meets a locked database (busy timeout 200 ms) is put aside and retried each
second, with everything sent after it, so the order holds. On quit Folio waits at most 50 ms
for the queue and then gives up with a log line; `script/check-store-lock` holds an exclusive
lock from outside and shows bookmarks and flings unaffected (0 dropped) and quit taking ~50 ms.

**One row per path** (schema 3, `UNIQUE` path). Opening a file looks it up in this order:
same bytes at the same path; same bytes whose old path is gone (a move, which also drops any
row the new path had); same path with new bytes (edited or overwritten with another known
file: the row is kept, its fingerprint and thumbnail replaced); same bytes elsewhere still
present (a copy, which starts from the original's place); new. Migration 3 keeps the most
recently opened row of each path.

**An unreadable store** (not a database, or a failed migration) is renamed aside as
`<name>-unreadable-<ms>.sqlite` beside it (`store-unreadable-…` for the app's store) (with its -wal/-shm) and a fresh one made; the reader is told
once, calmly. A store from a newer Folio, or one locked by another process, is left alone and
Folio runs without memory that session.

**Links** pass `folio_core::links::check` before `xdg-open`: http, https and mailto only; no
control or bidirectional-override characters, no user:password@, at most 8 KB; mailto keeps
only to, cc, bcc, subject and body (no `attach=` and the like). A refused link says so on
hover and on click. Openable links show a light accent wash and underline on hover, and the
pointer cursor.

**Night mode** turns each page over in the worker: lightness is inverted along a curve
(exponent 1.5) between warm off-white ink `#e6ded0` and warm dark paper `#23201c`, and three
quarters of each colour's chroma is kept, so links stay blue and figures keep their hues. Greys
keep or gain contrast (#777 text: 4.5:1 by day, 6.3:1 at night; ink on paper 12.1:1). It costs
~1 ms per megapixel in the worker, none on the main thread; a picture carries its look, and old
pictures are drawn until the new ones come, so switching never shows a blank page. The chrome
goes dark with it; the desk and page edges are tuned to the night paper. Thumbnails aren't
saved from a night view.

**Sidebar** width is dragged at its right edge (180–480 pt) and remembered. The outline and
thumbnail lists get slim overlay scrollbars that show while scrolling or hovering. Outline
titles end in an ellipsis with the full title in a tooltip.

**The outline list waits for a still view** before its first layout: shaping ~35 rows of text
costs ~10 ms inside GPUI, which dropped one frame when it landed mid-fling (PERF.md, early).

**The hand-off socket is removed on quit** by the copy that made it, so a stale socket never
makes the next launch wait for a dead listener.

**Benches** report each fling's landing as fresh (a page in view never drawn sharp in this
look) or cached, since a cached landing's 0 ms flattered the averages.

## M3: text

**Text comes from the workers.** pdfium's text page is read in the worker that has the
document (`ToWorker::Text`, ~1 ms a page on huge.pdf, ~9–14 ms on paper.pdf), each character
with its loose box, and turned there into a `PageText`: characters in reading order, lines,
the copyable string and a map between them. The app keeps the last 48 pages' text and asks
for pages in view after their renders; it never touches pdfium. Highlights (selection,
matches) are drawn as shapes over the page from those boxes, so they are crisp at any zoom
and a new selection never re-renders a page.

**Reading order is an X-Y cut.** Runs of glyphs become bands at horizontal gaps of half a
line; bands that share a gutter join again; a gutter (a vertical gap ≥ 0.65 line high with at
least 4 lines' width of text either side) splits a band into columns, recursively. So two
columns read left then right, a centred title above them stays first, and a table of
contents' page-number column isn't a column.

**Spaces and line breaks.** A space where pdfium marks one or where the gap is wider than
0.15 of the line's height. Lines in a paragraph join with a space when the line reaches the
region's right edge and the next is the same size of type (within 12 %; within 6 % when the
next is below a gap in another region, so a footnote a point smaller stays apart) and isn't a
list item, a dot-leader line or a sentence's end before an indent. A paragraph that runs from
the foot of one column to the head of the next joins too. Ligatures copy as their letters.

**De-hyphenation where safe.** A soft hyphen always joins. A hyphen at a line's end joins the
word without a space; it is dropped only when the next letter is lower case and the page
doesn't write the same pair hyphenated elsewhere ("mis- sion" → "mission"; a compound the page
also writes whole with its hyphen keeps it). (Refined after the M3 verification: see below.)

**Selection** is an anchor and a focus, both (page, character). Double-click selects a word,
triple a line, and dragging on grows by words or lines; shift-click and shift-arrows move the
focus only, across pages. ⌘A selects every page; copying pages wholly selected uses the
index's strings, so ⌘A on a long book reads it in the workers (showing "Copying…") instead of
holding every page's boxes.

**The find index starts with the first find** (or a copy that needs it), not at open: it is
5 s of two workers' time and 13 MB on huge.pdf, wasted on the many documents nobody searches.
Two workers read at once, from the reader's page on and then from the start, in chunks of 4,
8, 16 and then 32 pages (small first, so both read near the reader). A worker reads one index
page after each render and freely when idle: reading only when idle let preview prefetch hold
the first match back half a second.

**Matches** are searched in folded text: whitespace runs are one space (a phrase crosses a
line), ligatures are letters, curly quotes straight, and case folds the Unicode way (ß = ss,
final sigma = sigma). Pages already read are searched off the main thread in batches of 192;
pages read later are searched as they come (a few µs each). The current match is the first at
or after the reader's page, chosen only once every page between has been searched (the second
reader can find a later one first). The count says "12 of 340+" while reading.

**Keys.** ⌘F opens the bar (it slides in, 180 ms); Enter / ⇧Enter and ⌘G / ⇧⌘G step; Esc
closes and gives focus back to the pages. Go to page moves to ⌥⌘G, and ⌘G still opens it when
there is nothing to find. The whole-word toggle's icon is Folio's own (gpui-kit has none).

**The right-click menu** has Copy and Select All, a divider, and a disabled "Ask about This…"
marked "Soon" where M4's question will go. A right-click outside the selection selects the word
under it first, as text editors do.

**`indexpause`** is a dev step that stops the index asking for more pages, only so a
screenshot can show find part way through (the render tool waits for a still frame).

## After the M3 verification

**Lines are ordered by words, not runs.** A run is cut into words (at pdfium's spaces or a gap
over 0.15 of the band); words are sorted by x and those overlapping by more than half the
narrower one form a cluster read top to bottom. So a stacked superscript and subscript
("χ²ₑ"), or a fraction's numerator over its bar over its denominator, stay together in place
instead of interleaving letter by letter ("χ e 2ff"). pdfium's generated spaces count only when
there is a visible gap (over 0.1 of the height): it puts them between a base and its exponent,
which hid "χ2" from find (0 → 61 matches on paper.pdf; pdftotext finds 59).

**Tables copy row by row.** A band split by a gutter is a table, not two columns, when the
content stream crosses the gutter back and forth (at least 4 switches, and at least half the
smaller side's runs) and its narrowest column is under 15 lines wide. Two-column prose draws a
whole column, then the next; a table draws a row's cells, then the next row. Rows are emitted
with tabs between cells, a cell's wrapped lines stay in its row (joined like a paragraph), and
a one-line header just above joins the table. The band cut also follows the page's leading
(1.4 × median, within 0.5–0.9 of a line), so a caption stays out of a table under it.

**Compound hyphens.** A hyphen at a line's end goes when the page writes the joined word
(also in capitals, and the last part of a compound: "user-inter- rupt" → "user-interrupt");
it stays when the page writes the pair hyphenated, or when both halves (3+ letters each) occur
on the page as words of their own at least twice and the joined word doesn't
("polarization- sensitive" → "polarization-sensitive", where pdftotext gives
"polarizationsensitive"). Otherwise it goes ("mis- sion"). On huge.pdf, "interrupt" is found
4,621 times (pdftotext 4,622; before: 4,611).

**Ragged paragraphs.** Lines that don't reach the region's right edge still run on when the
next line's first word would not have fitted on them: that is why they broke. A short line
followed by one whose first word would have fitted is a real break.

**Rotated pages** (/Rotate 90, 180, 270, or text drawn sideways) are laid out in the text's
own frame and mapped back, so they read from their first line, not bottom to top.

**No silent cap.** A page keeps up to 200,000 drawn characters (pdfium's generated ones
don't count); past that the rest is counted, and the reader is told once ("Page N has more text than
Folio reads … the last M can't be selected or found"). Boxes go over IPC as 16-bit fractions of
the page (under a hundredth of a point on any real page) with varint offsets, about 14 bytes a
character, so a page at the cap fits the 4 MB frame (a test sends one).

**Messages** are one card at the window's foot, shown for 5 s plus 60 ms a character, kept while
hovered, with a close button. The corrupt-store notice uses it and shows on the start screen as
well as over a document.

**Clicks and drags.** A plain click leaves a caret (an empty selection) that shift-click
extends. A drag held within 28 px of the window's top or bottom edge (or past it) scrolls at a
speed growing toward and beyond the edge, driven by a timer, not by further mouse events, so
it works whatever the window manager does with the pointer outside the window.

**mailto** links follow RFC 6068: spaces are %20 (not +), `to` addresses keep `@` and `,`, and
an encoded CR or LF in any header but `body` is refused.

**Find remembers** its last query and options; ⌘F opens with it selected. Find's progress is a
hairline under the bar while the index reads. bench-find now reports two times: "first match
found" (anywhere) and "first shown" (the current match picked and brought into view).

## M4: Ask AI

**Sign in with ChatGPT: not used; an API key instead.** *(Superseded once the owner open-sourced
Folio: see "Sign in with ChatGPT" at the end. Kept for the record.)* OpenAI does document a "Sign in with
ChatGPT" OAuth flow for third parties (developers.openai.com/siwc), so we read it closely
(December 2026):
- **Identity sign-in for apps and sites** ("Sign in with ChatGPT"): "currently available to
  selected commercial partners through a limited trial". A client id is requested through a form
  and registered under OAuth apps in the Platform after review
  (/siwc/quickstart, /siwc/request-client-id, /siwc/ui-ux-guidelines).
- **"ChatGPT plan usage"**, which lets a user's ChatGPT plan pay for model calls, is the part a
  reader app would want. It is "available to all open-source partners and selected private
  clients" (/siwc/token-sharing-open-source). Open-source and locally hosted apps register
  dynamically, with no client secret:
  - `client_id=dynamic_agent_client` plus `ext_agent_host_id` and `agent_name_hint`;
  - a loopback redirect (`http://127.0.0.1:<port>/auth/callback`) and PKCE;
  - scopes `openid profile email offline_access resource.invoke chatgpt.tokens.use.direct`;
  - resource `https://api.openai.com/v1`;
  - tokens from `https://auth.openai.com/api/accounts/oauth/token`
    (/siwc/token-sharing-open-source/sign-in, /token-reference).
  - Access tokens last an hour; refresh tokens last 30 days and rotate.
  - Paid or remotely hosted apps go through an interest form.
- The preview's limits (/siwc/preview-limitations, /models-and-inference,
  /profiles-and-sessions): `store: false` and `stream: true` are required; there is no Files
  API, so a PDF goes inline as `file_data`; there is no `previous_response_id`; and many request
  fields are refused.

Folio is private: no public repository and no open-source licence. So it is neither an "open-source
partner" nor a selected private client, and the dynamic path's terms don't clearly cover it.
Reusing another product's client (Codex CLI's, say) is ruled out. So M4 asks for an **API key**
pasted in Settings. The client is shaped so the other path can be added if the owner qualifies
(open-sourcing Folio, or applying as a private client):
- each request is self-contained (`store: false`, the thread resent);
- `session` can already send the PDF inline (`Doc::Inline`) instead of uploading it;
- the key is just a bearer token.

**Model.** The default is **GPT-6.2 Astra** (`gpt-6.2-astra`), OpenAI's current flagship and its
recommendation for long-document questions; Settings also offers Sol (`gpt-6.2-sol`, about a
quarter of the price) and Luna (`gpt-6-luna`, the cheapest)
(developers.openai.com/api/docs/models, /api/docs/guides/latest-model, /api/docs/models/gpt-6.2-astra,
/api/docs/models/gpt-6.2-sol). An unknown model id (`model_not_found`) says "That model isn't
available" and points to Settings.

**The request** (Responses API, `POST /v1/responses`, `stream: true`, `store: false`;
/api/docs/guides/file-inputs, /api/docs/guides/streaming-responses):
- a developer message with the instructions, first and the same every time, so OpenAI's prompt
  cache can reuse the prefix;
- a user message with the document, then each turn:
  - the question, with the selection, its page numbers and ~1,500 characters around it on the
    first turn;
  - for earlier turns, the answer as an assistant message.
- **The PDF goes once.** `POST /v1/files` with `purpose=user_data` and `expires_after` 30 days
  (/api/reference/resources/files/methods/create). The file id is kept per document with its
  expiry and a tag of the key (8 bytes of its SHA-256, so another key never reuses it).
  - A later question, even in a later launch, sends only the id.
  - If OpenAI has lost the file ("No such File object"), Folio uploads once more and asks again.
- **Too large or refused.** Over 50 MB (the per-file and per-request limit), or when the upload
  fails for any other reason (refused as too large, a server error), the question carries the text of the pages around the passage instead
  (three either side, at most 120,000 characters). The answer then says so in a line under the
  question.
- Errors that would fail the question anyway (bad key, quota, region, offline, rate limit) end
  the upload at once, with that error.

**Errors are said plainly**, each with what to do (/api/docs/guides/error-codes):
- `invalid_api_key` / 401: "OpenAI didn't accept the key" → Settings;
- `insufficient_quota`, `credit_balance_exhausted`, spend limits: "out of credit";
- 429 `rate_limit_exceeded`: "Too many questions at once — try again in N seconds", from
  `Retry-After`;
- overloaded or 5xx: "OpenAI is busy";
- `unsupported_country_region_territory`: not available here;
- `context_length_exceeded` and too-large files: "too large";
- `response.incomplete`: "stopped early";
- no connection or a timeout: "Can't reach OpenAI".

The stream is cancellable: Stop sets a flag that the reading thread checks after every chunk.
The connection is dropped and the words that came stay.

**Networking in the app.** kiln-net has GET only, so `folio-core::ai::net` adds POST, multipart
upload and streaming POST on the same ureq agent. Timeouts: 15 s to connect, 300 s between
reads, since a long answer can pause. It uses kiln-net's error kinds, `Retry-After` parsing and
redaction. `ai::sse` is a small server-sent-events parser (LF/CR/CRLF, a CR split across
chunks, comments, a BOM, a 16 MB line cap). Moving these into kiln-net is left for later, as the
spec says.

**Secrets.** Only the OS store holds the key:
- **macOS:** `kiln_core::secrets::KeychainStore`. Not built or tested here: this machine is
  Linux.
- **Linux:** the Secret Service over D-Bus (zbus, blocking): items in the default collection,
  created if missing, with attributes `service=Folio` and `account=openai-api-key`. Settings
  names the store it found ("GNOME Keyring", from the service's process name).
  - **A locked keyring** (VERIFY-M4 M-1) is reported as locked, never as "no key":
    - items are searched by `service` and `account` alone, because GNOME Keyring doesn't match
      `xdg:schema` on a locked item;
    - a locked match is an error of its own (`secrets::is_locked`);
    - asking then shows "The keyring is locked" with **Unlock…** (the service's `Unlock` and
      its prompt, run only when the reader presses it, then the question is asked again) and
      Try Again;
    - Disconnect on a locked keyring says the key is still there, and "not found" counts as
      removed only when there is truly no item.
  - `script/check-secrets` locks its private keyring and checks all of this; the prompt itself
    can't be seen there (no prompter on a private bus), so the test unlocks the keyring with
    GNOME Keyring's own interface instead.
  - The session uses the `plain` algorithm: the secret crosses the user's own session bus
    unencrypted, as with most Secret Service clients. Adding `dh-ietf1024-sha256-aes128-cbc-pkcs7`
    is a possible hardening.
- **Without a Secret Service** (a bare window manager), a sealed file in Folio's data folder:
  ChaCha20-Poly1305 (ring), 0600 in a 0700 folder, the item's name bound as associated data.
  The key isn't stored anywhere (VERIFY-M4 L-3: it used to sit in `secrets.key` beside the
  sealed file, so a folder backup carried both). It is derived with HKDF-SHA256 from:
  - this machine's id (`/etc/machine-id`), the user's uid and home;
  - a random 16-byte salt kept in the sealed file.

  Older files are sealed again with the derived key on first read, and `secrets.key` is deleted.

  **Threat model (VERIFY-M4b N-3):**
  - The derivation adds no secret: `/etc/machine-id` is world-readable, and the uid and home
    are public. The crypto only defeats a copy of the home folder (or of Folio's data folder)
    alone: a dotfiles sync, a copied or synced folder, a home-only backup, a `grep` or a screen
    share.
  - It does not defeat a backup or disk image of `/` (it holds `/etc/machine-id` too), anyone
    with both the file and the machine's id, or code running as the same user. Other local
    users are kept out by the file mode (0600 in a 0700 folder), not by the crypto; root is not
    kept out at all.
  - That is the Secret Service's job; this store is only the fallback, and Settings names it
    ("a sealed file in Folio's data folder").
- A development run (any `FOLIO_` setting, no `FOLIO_LIVE=1`) with no `FOLIO_SECRETS` keeps the
  key in memory for that run: it never reads or writes the reader's keyring or sealed file
  (VERIFY-M4b N-2). Settings names that store too.
- `FOLIO_SECRETS=memory|file:<dir>|slow:<ms>:<store>` picks a store for tests and scripted runs, so
  they never touch the owner's keyring (`slow:` holds each call, as a keyring waiting on its own
  prompt does: check-ask uses it to see "Waiting for the keyring…"). `script/check-secrets` tests the Secret Service store against a private
  gnome-keyring-daemon in its own `dbus-run-session`.
- The key is never logged. The dev steps that set or type a key log `aikey:…` / `xtype:…`, and
  check-ask and check-typing grep every log and output for the key.
- **OpenAI's own error text** is never shown raw (VERIFY-M4 L-2). `openai::tidy`:
  - replaces anything key-like (`sk-…`, `sess-…`, `Bearer …`, any long run of key characters
    with a digit) with `[key]`;
  - removes a URL's user part and query (kiln-net's `redact` keeps the user part; it is a shared
    crate, so Folio strips it itself);
  - flattens whitespace and cuts the text to 160 characters at a sentence or word, so an echo
    of the request's contents doesn't come through.

**Connecting** checks the key with `GET /v1/models` before keeping it, so a refused key is never
stored. Settings shows "Connected with an API key ending in …abcd, kept in GNOME Keyring" (the
last four characters, kept in the settings to recognise it), the model and a plain note on what
is sent. Disconnect deletes the key. Uploaded copies are not deleted from OpenAI: they expire on
their own after 30 days, and deleting them would need the key we were asked to forget.

**Hidden unless wanted.** Until a key is connected there is no Ask button, no pill and no
toolbar icon. The context menu's "Ask about This…" and ⌘↩ open the panel with a card to connect.
Nothing is sent before a question:
- opening the panel, selecting and typing are all local;
- the first time the panel opens, it says what a question will send, including the file's
  size;
- check-ask checks the mock server sees no request until the question.

**The Ask affordance.** A small "Ask" pill sits beside the selection's end. It appears
320 ms after the selection settles and fades in over 140 ms, so it never flickers during a
drag. Clicking it, ⌘↩ (Ctrl+Enter), the context menu's "Ask about This…" or the Edit menu's "Ask
About Selection" open the panel.

**The panel** slides in from the right (384 pt) like the sidebar: the pages stretch while it
moves, sharp after. A thread holds:
- the quoted passage with its pages;
- the question, and the streamed answer, rendered as Markdown (gpui-component's TextView with its
  stream fade);
- under the answer, Copy (the Markdown as written).

Follow-ups keep the thread; New thread starts over; Stop stops; Esc stops, then closes. If you
scroll up while an answer streams, the panel stops following the end; scrolling back to the
bottom resumes it.

**Citations** `[p. 12]`, `[pp. 3–5]` and `[p. 12: "exact words"]` become links:
- following one jumps to the page (with Back remembering where you were);
- when words are given, they are found on the page and glow for 1.8 s; without words, the whole
  page glows faintly.

Links outside the document go through the same check as links in a PDF. Code spans, fenced code
and existing links are left alone.

**Math** in answers: `$…$` and `$$…$$` are turned into Unicode (Greek, operators, super- and
subscripts, `\frac`, `\sqrt`, accents), inline in italics and a display on its own line.
TextView has no math layout, and a raw `$\chi^2$` reads worse than "χ²". Prices like "$5" and
code are untouched.

**Performance.** The answer thread is its own GPUI view, drawn cached. Before that, a long answer
was laid out and painted again on every frame of a page fling (a 39,000-character answer
dropped 96 and 250 frames). It is now redrawn only:
- when the thread changes shape (`ask_frame` keeps a hash);
- when an answer's markdown view notifies (it's observed);
- on interaction inside it.

The network and parsing run on their own thread; the UI gets updates over a channel.

New words reach the answer's view at most every 120 ms, and not at all while the pages are being
flung (the viewer's own "fast" test); they catch up when the fling slows. Each `set_text`
re-parses the whole answer, and its new words fade in, redrawing the thread every frame for a
moment. Per token, at 150,000 px/s that cost 0–7 dropped frames (VERIFY-M4). bench-scroll's `ask`
scenario now drops 0 at every speed (PERF.md).

**Typing goes to the field** (VERIFY-M4 H-1): the reading keys (Space, Page Up/Down, Home/End,
arrows, ⌘A, ⌘C, digits with ⌘…) are bound in `FolioDoc && !Input`, the document column's key
context, and never while a text field has focus anywhere in the stack. Window-wide keys (⌘O, ⌘W,
⌘Q, ⌘F, ⌘,, Esc…) stay on the root. Unit tests run every key a field uses against both
context stacks. check-typing types into every field with real key events (xdotool, XTEST):
Settings' key, the Ask field, the find bar and Go to Page. check-ask types every question the
same way and checks it arrives at the mock byte for byte.

**Testing without OpenAI.** `script/mock-openai` is a local server for the three endpoints:
- it streams the Responses API's real event sequence;
- it checks the request's shape (model, `stream`/`store`, message order, a document);
- scenarios are chosen by words in the question: refused key, quota, rate limit with
  Retry-After, server error, lost file, failing stream, slow, long or stalled answer.

**Where calls may go** (`ai::net::base`, VERIFY-M4 L-1 and the verifier's accidental real
calls):
- `FOLIO_OPENAI_BASE` is parsed as a URI. It must be `http://` with host exactly `127.0.0.1`,
  `::1` or `localhost`, and no user part (`http://localhost:1@127.0.0.2` is refused).
- A refused address sends nothing ("Folio won't call OpenAI from here"); it never falls back to
  the real API.
- OpenAI itself (`https://api.openai.com/v1`) is reached only from a reader's ordinary launch
  (no `FOLIO_*` setting at all), or with `FOLIO_LIVE=1`. A unit test, a script or a dev run
  (any `FOLIO_` variable: the dev steps, `FOLIO_STORE`, `FOLIO_SECRETS`, `FOLIO_INSTANCE_DIR`…)
  can't reach it.
- check-ask proves both: one launch without a base, one with `http://127.0.0.1@example.com`,
  and no request leaves either.

**Stop, silence and limits** (VERIFY-M4 M-2, M-3). Each call has its own connection, with a
watchdog thread beside it. The watchdog shuts the connection down (ureq `Agent::shutdown`, which
wakes a blocked read) when:
- the reader presses Stop;
- no words have come for 3 minutes before the first, or 1 minute between words (keep-alive
  comments don't count);
- the answer has run 15 minutes in all.

A reasoning model "thinking" in silence is therefore never left generating, and billed, after
the reader has given up. The limits end in a calm "The answer took too long", keeping what came,
with Try Again. `FOLIO_ASK_LIMITS=first,idle,total` (seconds) shortens them for tests. Unit tests
use a silent server and check that it sees the connection close well within a second of Stop.
check-ask does the same against the mock, which watches its socket.

**Fallbacks.**
- Over 50 MB, or when an upload fails, the text of the pages around the passage (±3) goes
  instead. Before the job starts, those pages are asked of the workers and waited for (up to
  3 s), not only taken from those already in memory (VERIFY-M4 M-4).
- A document too long for the model (`context_length_exceeded`) falls back the same way, with
  its own note, not the 50 MB one.
- Uploads are streamed from the file, so the PDF isn't held in memory, let alone twice.
- An answer is capped at 60,000 characters: what came first is kept, with a note. A 4 MB
  one-line answer used to freeze the panel.

**The thread as sent** (L-5): a failed question isn't resent in follow-ups (its passage goes
with the next question), and an answer stopped part way is resent marked "[This answer was cut
short.]". `script/check-ask` drives twelve launches end to end on :96 (31 checks). Unit tests cover SSE parsing, request building, error
classification, the upload body, citations, math, the sealed file and the session's
upload/reuse/re-upload/fallback logic against an in-process fake server. The real API was not
called; the owner's live check is still to come.

## M5: delight

The plan, with its critique of M4 from fresh renders, is `M5-PLAN.md`; screenshots are in
`shots/m5/` (a `before/` set beside the after).

**Reading modes.**
- `Layout` now lays out *rows*: one page, two facing pages, or two after a cover page. Facing
  pages meet at a spine: the left page's right edge is against the right page's left edge, as in
  a book. Pages of different widths line up on the spine, not on the row's middle. A cover sits
  alone on the right; a last odd page sits alone on the left.
- An `Anchor` is still a page and a fraction. In a two-up row, "the page" is the row's first
  page, and the fraction is of the row's height, so the place survives a mode change.
- *Single page* is paged mode over the same rows: the view holds one row, keys and wheel scroll
  within it, and a step past either end turns the page. That step is a key press, a click in
  presentation, or 140 px of overscroll (`TURN_PUSH`), so a trackpad fling doesn't turn three
  pages at once. A turn slides the new row in 48 px over 170 ms.
- *Rotation* is the view's, never the file's: pdfium renders turned (its `rotate` argument;
  `RenderSpec.rotation` on the wire) and the layout swaps width and height. Selection, links,
  find, the Ask pill and marks go through one pair of transforms, `layout::turn`/`unturn`,
  between the PDF's page fractions and the turned page. A rotation change throws the cached
  pictures away: they're the wrong shape, and a preview arrives within a frame or two.
- *Presentation* goes full screen, paged and Fit Page, on a near-black surround with no chrome.
  Arrows, Space and Page keys turn; a click turns forward, Shift-click back; Esc leaves and puts
  back the mode and fullscreen state it found. A pill at the foot (back, "N of M", forward,
  leave) shows on pointer movement and goes 1.8 s after.
- Each document remembers its mode, spread and rotation (`DocState::view`, store schema v4; an
  added column, so older stores migrate in place).
- The View button in the toolbar holds these with their keys: ⌘1 continuous, ⌘2 single, ⌘3 two
  pages, ⌘4 with cover, ⌘L/⌘R rotate, ⇧⌘F presentation (Ctrl on Linux).

**Motion.** Everything is timed from `Instant`s and drawn by the frame that wants it: no
timers that could pile up behind a busy frame.
- A sharp page fades over its preview (140 ms ease-out) instead of popping. It fades only when
  no older sharp picture is under it, so re-renders after a zoom don't flash. Tiles always fade.
  GPUI's `paint_image` takes no alpha, so a fading page is an absolutely placed div with
  `.opacity()` holding its image; the marks canvas sits above those layers.
- Zoom steps, Fit Width/Page and Actual Size animate over 190 ms. The zoom moves evenly in its
  logarithm (a 50→200% step feels as even as 100→400%) about the point that stays put. The
  view's offset is corrected each frame toward where the jump would end, so the end state is
  exactly the unanimated one (tests compare them).
- Links, the outline, find, Back/Forward and Go to Page glide (`travel_to`). From farther than
  three screens, the view cuts to three-quarters of a screen short and glides the rest, so a
  long jump is a short, followable move, not a crawl.
- The scrollbar, the page indicator (top right, "N of M" while scrolling) and the zoom pill fade
  out over 260 ms instead of vanishing. A two-stage timer wakes once at the start of the fade
  and once at its end.
- *Reduce motion* (Settings ▸ Reading, remembered; `FOLIO_REDUCE_MOTION=1` for scripts) makes
  all of these instant, including page turns and the panels' slide. GPUI doesn't expose the
  system's reduce-motion setting on Linux, so it's Folio's own switch.

**Scrubber.** Hovering the scrollbar shows the page a click would go to: its preview and
"Page N of M". Dragging the thumb shows the page it's on. The hovered page's preview is asked for
even when it's far from the view: the planner treats it like the thumbnail sidebar's pages
(`View::thumbs`, the scrubber's page first).

**Toolbar.**
- The groups sit in a row: sidebar and open; the title; page, zoom and view controls. The title
  is padded toward the window's middle as far as the room allows. A long title gives up the
  centring before it is truncated, its width estimated from its length (about 7 px a
  character). On a window narrower than the full set needs, the zoom group goes; the keys still
  zoom.
- The title is the document's own (PDF metadata `Title`), with the file name as its tooltip and
  in the window's title. Titles that are no titles are dropped by `text::tidy_title`:
  - tools' placeholders ("Untitled", "Microsoft Word - x.docx");
  - file names, one word with an extension ("PDF32000.book");
  - paths and runs of symbols.

  Those fall back to the file name. Long titles are cut at 160 characters.
- Every control has a tooltip with its keys in one format per platform ("⌥⌘S" / "Ctrl+Alt+S").
  Every control has a pressed state and is a Tab stop with a focus ring (an inset 2 px accent
  ring; an outer shadow filled borderless controls). Enter or Space presses it; Esc returns to
  the pages. GPUI's own `tab_index` and `focus_visible` do the work: the ring shows only when
  the keyboard moved the focus.
- Fit Width stops at 250%: on a 2400 px window a letter page otherwise reached ~290%, lines too
  long to read. Past the cap the page sits on the desk; ⌘+ still zooms further.

**Start screen.** A drop card holds the app's mark (a page with a bookmark ribbon), "Open a PDF"
and the button with its key. While a file is dragged over the window the card lights up ("Drop
to open"). Over an open document a dashed accent frame with a "Drop to open" pill shows instead.

**Recents without pictures (a bug).** Switching documents faster than the store answered (open
A, then B within ~100 ms, while the store was still writing A's thumbnail) left B's key unknown
when B was left, so its place, page count and picture were dropped. paper.pdf and images.pdf
showed blank cards. `Cmd::SaveOpened`/`ThumbOpened` now name the document by the id it was opened
with. The store resolves the id in order: its `Open` is always ahead in the queue. Tested in
`store_thread`.

**Small things.**
- File ▸ Open Recent lists the recents that are still on disk, refreshed when a document opens.
  Its items are a data action (`OpenRecent { index }`, `no_json`).
- File ▸ Save a Copy… (⇧⌘S) copies the file as it is; Folio never writes to a PDF. It refuses to
  copy a file onto itself.
  *(Superseded by "Marking up (M1)" below: Folio now writes edits into a PDF when the reader
  saves, ⇧⌘S is Save As…, and Save a Copy… is gone from the menus.)*
- Copy Page as Image (⇧⌘C) puts the current page on the clipboard as a PNG, at the resolution
  it's drawn (the sharp picture; the preview if that's all there is). That's crisp at scale 2.
  At scale 1 it's screen resolution: a high-resolution render for the clipboard is left for
  later.
- The window's size, place and maximised state are kept in a small file beside the store
  (`<data>/window`). It is read before the window opens, because the store answers too late. A
  place no longer on any screen is ignored. Scripted runs (`FOLIO_SIZE` or `FOLIO_OPEN`) neither
  read nor write it.
- Keyboard scrolling already glided (M2); the page indicator now shows for arrow keys too.
- **Print: not in M5.** GPUI has no printing, and Linux has no system print dialog an app
  can call without a toolkit. GTK's `GtkPrintUnixDialog` would bring GTK into the process;
  xdg-desktop-portal's Print needs a rendered PDF/PostScript stream and a portal not every
  desktop runs. Sending the file to `lp` would print to the default printer with no choice of
  printer, pages or copies, which is worse than nothing. On macOS, `NSPrintOperation` over a
  PDFView would work, but GPUI doesn't expose it either. So: Save a Copy and print from another
  app for now; a portal-based Print is the most promising later route.

**Accessibility.**
- The `theme::contrast` test measures WCAG 2 contrast for the chrome's text on the desk, the
  toolbar and a field, in light and dark (night's chrome is dark):
  - ink, ink_muted and ink_subtle at 4.5:1 or more;
  - the accent, the focus ring and pill text against their grounds;
  - ink on a selected row.
- ink_subtle was 2.6–3.2:1 in light and 3.2–4.3:1 in dark. It and ink_muted are now as light as
  AA allows.
- Every toolbar control, the page field and the start screen's button are Tab stops.

## Sign in with ChatGPT

The owner is open-sourcing Folio, so the open-source **ChatGPT plan usage** path
(developers.openai.com/siwc/token-sharing-open-source) applies. We re-read it in December 2026:
its sign-in, token-reference, preview-limitations, models-and-inference and profiles-and-sessions
pages, plus /siwc/ui-ux-guidelines. Folio follows them; where they leave a choice, the choice is
recorded here.

**What changed in the docs since M4.**
- The approved button is now **"Continue with ChatGPT"**: black #000 with the white ChatGPT mark
  (21 px); 45 px tall, 12 px corners, Inter Medium 15/18, 12 px gap, 20 px side padding, 242 px
  wide. A white variant, with the black mark, is allowed on dark grounds. Folio draws it with
  its bundled Inter: black in light looks, white in dark looks.
- New: a one-time **welcome** ("You're using your ChatGPT plan" / "Eligible usage in this app
  uses your ChatGPT plan. Manage usage in your ChatGPT settings." / "Got it").
- New: an in-use mark ("Using ChatGPT plan" with **Manage usage** →
  `https://chatgpt.com/settings/usage`).
- New: the usage-limit state has **Manage usage** as its first action.
- Re-consent: `force_reconsent=true` only once OpenAI confirms deployment for an integration.
  Until then, OIDC's `prompt=consent` "remains supported". Folio sends `prompt=consent` only when
  the reader asks to allow plan use after declining it, never on an ordinary sign-in. It then
  re-checks the granted scopes.
- `earliest_refresh_at` now comes back with tokens; Folio honours it, see "Tokens".
- Errors are listed by code:
  - `subscription_sharing_*`: usage limit, not eligible, unavailable, unsupported capability,
    route not supported, invalid user;
  - `chatpass_v2_*`;
  - `{"detail": …}` bodies;
  - the refresh-token codes (`invalid_grant`, `refresh_token_reused`, …) and `invalid_client`.

**The flow** (folio-core `ai::auth`, `ai::loopback`, `ai::jwt`).
- **Discovery:** `GET {issuer}/.well-known/openid-configuration`. The issuer in the document must
  equal the one asked. Every endpoint must be https on an openai.com host; a development issuer
  may be loopback instead.
- **Host id:** `urn:uuid:<v4>`, made once per install and kept in Folio's settings before the
  first sign-in. Signing out keeps it. The docs recommend a JWK thumbprint but allow a UUID; a
  UUID needs no key to keep.
- **First sign-in:**
  - `client_id=dynamic_agent_client`, `agent_name_hint=Folio`, `ext_agent_host_id`;
  - `response_type=code`, the docs' scopes, `resource=https://api.openai.com/v1`;
  - 32-byte random `state` and `nonce`; PKCE S256.
  - The redirect is `http://127.0.0.1:<random port>/auth/callback`, never `localhost`. The
    listener binds 127.0.0.1:0 for this attempt only.
  - The callback must carry the issued `client_id`.
- **Signing in again** (after signing out, or to allow plan use):
  - the saved `oaiapp_…` client id, with `login_hint`; no `agent_name_hint`;
  - `id_token_hint` only while the old session is still held (never after sign-out, as the docs
    require);
  - a callback naming another `client_id` is refused;
  - the subject must match the saved registration's.
- **The browser:** Folio opens the system browser (`cx.open_url`: NSWorkspace on macOS,
  xdg-open on Linux). The URL is never logged, since it can carry the ID token as a hint.
- **The callback:** a wrong path gets 404. A wrong `state` gets a 400 "This sign-in link is out
  of date" page, and Folio goes on waiting for the right one. A good callback gets a small page,
  "You're signed in … You can close this tab": no scripts, a strict CSP, `no-store`, light and
  dark.
- **Limits:** 5 minutes, then "Sign-in timed out". Cancel in Settings or the Ask panel ends it
  at once.
- **Code exchange:** a form POST to the token endpoint with `code_verifier`, the same
  `redirect_uri` and the `resource`. There is no client secret.
- **The ID token:**
  - RS256 only, by a key from the discovery document's JWKS, matched by `kid`;
  - `iss`, `aud` = client id, `exp` and `iat` with 5 s leeway, `nonce`, `sub`;
  - `sid` when present.
  - Name and email come from it, for "Signed in as Name (email)".
- **Plan use** needs `chatgpt.tokens.use.direct` in the granted scopes. If it was declined,
  Folio keeps the sign-in, says questions can't use the plan, and offers "Allow plan use", which
  re-consents as above.

**Tokens.**
- **Storage:** Folio keeps access, refresh and ID tokens only in the OS secret store: the macOS
  Keychain, or the Secret Service, or a sealed file when there is neither (the same store as the
  API key). They are kept as one record, the docs' fields plus `expires_at`. That record also
  remembers up to 8 registrations (client id, subject, name, email), so Continue signs back into
  the same client. One account is active at a time.
- **When to refresh:**
  - when fewer than 5 minutes of the hour are left (unless `earliest_refresh_at` hasn't come and
    30 s or more are left);
  - and once when a request is refused with 401.
  - The refresh sends `grant_type=refresh_token`, the issued client id, the refresh token and the
    resource, and never `scope`.
- **Rotation:** refreshes are serialised, so two requests never spend one rotating refresh
  token.
  - Within the process, one mutex covers the read, the refresh and the write.
  - Across processes, a file lock (`std::fs::File::lock`) in the secret store's folder.
  - Under the lock, the record is read again, so a refresh another window or process already
    made is used rather than repeated.
  - Tested: 2 accounts × 8 threads make exactly 1 refresh.
- **When a refresh fails:**
  - A refresh token that can't be used (`invalid_grant`, `refresh_token_reused`, …) ends the
    session: "Sign in to ChatGPT again".
  - `invalid_client` also forgets that registration, so the next sign-in registers anew.
  - A 5xx or a network failure keeps the session and says it plainly.
- **Sign out:**
  - POST to the discovery document's `revocation_endpoint` with the refresh token,
    `token_type_hint=refresh_token` and the client id.
  - Up to 4 tries on network errors and 5xx, 0.5, 1 and 2 s apart.
  - The tokens are deleted locally either way. If revocation wasn't confirmed, Folio says so and
    points to ChatGPT → Settings to disconnect.
  - The registration and the host id are kept, as the docs say.

**Requests on the plan** (session `run_plan`).
- The bearer is the access token.
- The request has `store: false` and `stream: true`, and none of the refused fields. Folio sends
  none of them on either path: no temperature, max_output_tokens, metadata, user or
  safety_identifier.
- There is no `system` role (Folio's instructions are a `developer` message) and no
  `previous_response_id`: the whole thread is resent each time.
- **No Files API.** The PDF goes inline as base64 `file_data` with every question, the same way
  the thread is resent.
  - At 50 MB or more, or when the API says the file is too large or the context too long, Folio
    sends the pages' text instead, as on the key path.
  - This makes each plan request larger than a key request (which sends a file id). It is the
    price of the preview's limits.
- **Models:** the account's own list (`GET /v1/models` with the access token, in its order).
  Settings offers those, and the first is the default; the key path keeps its fixed three.
- **Errors, said calmly:**
  - `subscription_sharing_usage_limit_exceeded`, including mid-stream via `response.failed`:
    "Your ChatGPT plan's limit is reached". **Manage Usage** comes first, then "Ask with the API
    Key" (or "Use an API Key…").
  - Not eligible, unavailable, route or capability refused, `chatpass_v2_*` and `{"detail"}`:
    "ChatGPT plan use isn't available" with the reason.
  - A 401 refreshes once and retries. A second 401 means the session has ended.

**Who pays.**
- Settings → Ask AI leads with Continue with ChatGPT. The API key moves into a "Use an API key
  instead" disclosure. When both are set up, a "Questions are paid for by" choice appears.
- Signing in picks the plan. Connecting a key picks the key.
- An explicit Sign out moves questions to the key, if there is one, and says so.
- **When the plan's sign-in ends without the reader** (ChatGPT forgot it, or the refresh token
  expired), Folio does *not* quietly switch to the key: questions would start costing money
  without the reader choosing it. The Ask panel says "You're signed out of ChatGPT" and offers
  Continue with ChatGPT, or "Ask with your API key instead".

**Privacy and development guards.**
- **Before asking:** nothing goes to OpenAI until the reader signs in or asks.
- **Logs:** they name endpoints, statuses and request ids, never tokens, codes or the
  authorization URL. Error text from servers is scrubbed of JWT-like and key-like strings.
- **`FOLIO_AUTH_BASE`:** a development run (any `FOLIO_` setting, without `FOLIO_LIVE=1`) signs
  in nowhere unless `FOLIO_AUTH_BASE` names a loopback stand-in. Like `FOLIO_OPENAI_BASE`, it
  must be loopback.
- **`FOLIO_BROWSER`:** honoured only in development runs. It names a program to run with the
  authorization URL instead of the system browser (script/fake-browser). A development run
  without it opens no browser.
- **`FOLIO_SIGNIN_TIMEOUT`:** seconds, development runs only.
- **The stand-in:** `script/mock-openai` serves ChatGPT's sign-in too:
  - discovery and a JWKS (an RSA-2048 key made per run);
  - an authorize endpoint that checks every parameter;
  - a token endpoint with one-time codes, PKCE, refresh rotation and reuse detection;
  - revocation;
  - the plan's API, with its preview checks and error codes.
- **`script/check-signin`** drives all of it end to end on a display, with script/fake-browser
  following the authorization URL. It covers:
  - nothing sent beforehand;
  - declining, a forged signature, a wrong nonce and a missing client id;
  - plan use declined, then allowed;
  - plan questions inline;
  - a refresh on 401, proactive refreshes with rotation, and a forgotten session;
  - limits, a stale state, timeout and cancel;
  - sign-out with revocation, signing in again, another account, and a revocation that failed;
  - both payers;
  - the guards;
  - that no token or code handed out appears anywhere in the clear.
- The real auth.openai.com was never contacted while building this. The first live sign-in is
  the owner's, on their Mac.

## Copy: the clean-up pass

The owner ran Folio on a Mac and struck out "What is sent", "Esc stops" and the "Using ChatGPT
plan · Manage usage" line under the composer: "make it clean, make it nice". That overrides the
earlier "say what gets sent" wording in the spec. Every string must earn its place, and the
default is to delete. The full before and after list is in `docs/COPY.md`.

- **No hint lines.** There are no explanatory paragraphs in Settings, no first-time disclosure
  card, no "what is sent", and no keyboard hints in sentences. Shortcuts live in tooltips and
  menus only.
- **Status shows once.** Settings shows the account or key in its row. It shows no status line
  repeating it ("Connected.", "Signed in as …"): only problems, and the sign-out outcome.
- **The model is picked in the composer.** The model name under the input opens a compact menu:
  the account's own list on the ChatGPT path, the API list on the key path. It is remembered per
  reader, as before. Settings no longer lists models, which also settles "hide the API model list
  until a key is connected".
- **What the guidelines require, and where it went.** /siwc/ui-ux-guidelines says:
  - "When requests use the user's ChatGPT plan, display **Using ChatGPT plan** near the composer
    or model selector. Include a **Manage usage** link to ChatGPT usage settings." The owner
    removed the line by the composer, and the menu doesn't carry it either. The minimum, a
    **Manage usage** link, sits in the Settings account row beside the signed-in account. This
    departs from the guideline's "near the composer" at the owner's explicit word. The one-time
    welcome below still says "You're using your ChatGPT plan".
  - The welcome modal uses the guideline's own words ("You're using your ChatGPT plan" / "Eligible
    usage in this app uses your ChatGPT plan. Manage usage in your ChatGPT settings." / "Got
    it"). It shows once. Over Settings it no longer adds a second dimming layer.
  - The Settings card must "Explain that users can use their ChatGPT plan in your app.
    Distinguish ChatGPT plan usage from your app's own subscription or charges." That is one line
    above the button: "Ask with your ChatGPT plan. Folio has no charges of its own."
  - A usage limit keeps **Manage Usage** as its first action.
- **The send control** is a round button: an arrow while there is text, a filled square while an
  answer streams. It is accent-coloured when it can send and dimmed when the field is empty. The
  old stop icon (an outlined square) read as an empty checkbox.

## Mathematics in answers

The owner asked for real typesetting: "Unicode approximation is not acceptable". The suggested
route was mitex (LaTeX to Typst) plus Typst rendered to SVG. Folio uses **RaTeX** instead
(crates `ratex-parser`, `ratex-layout`, `ratex-svg`; MIT; KaTeX fonts, OFL):
- It is a Rust port of KaTeX. It parses LaTeX itself, so there is no conversion step to lose
  constructs in. KaTeX's coverage is what models write: `aligned`, `pmatrix`/`bmatrix`,
  `cases`, `\left…\right`, accents, `\mathbb`, `\operatorname`, `\text`.
- It is far lighter than Typst: no compiler, no package to vendor for mitex's scope, and a
  0.6 MB font crate.
- `ratex-svg` with `standalone` + `embed-fonts` writes every glyph as an outline (`<path>`),
  so the SVG needs no fonts to draw.

How it is drawn (`crates/folio-math`, `crates/folio/src/texmath.rs`):
- `folio_core::ai::math::render` rewrites `\(…\)` to `$…$`, and `$$…$$` / `\[…\]` to a `$$`
  block on lines of its own. It escapes a `$` that isn't math, using Pandoc's rule ("$5 and
  $10" stays text). While an answer streams, a display not yet closed is held back.
- gpui-base's Markdown view parses `$…$` (InlineMath) and `$$` blocks (Math). Two
  `MarkdownPlugin`s take them:
  - inline: an `InlineElement` with its baseline, so a formula sits on the line like a word;
  - display: centred, scrolling sideways when wider than the panel.
- Each formula is drawn once on the background executor and kept, per formula and kind. It is
  served to GPUI as an asset `math/<n>.svg`. GPUI rasterises an SVG at its on-screen size and
  draws it as a mask in the element's text colour. So formulas are crisp at every zoom and
  scale, and match the text in light, dark and night.
- Until a formula is ready (well under a millisecond, but off the main thread), its plain
  reading shows. A formula RaTeX can't read shows its TeX source.
- Sizes: Computer Modern has a lower x-height than Inter. Inline formulas are drawn at
  1.15 em and displays at 1.2 em, close to KaTeX's own 1.21.
- The instructions ask the model to write all mathematics as LaTeX (`$…$`, `$$` blocks,
  environments allowed), never as Unicode or in code blocks.
- Proof: `cargo test -p folio-math` renders a corpus of 25 tricky formulas, all as outlines,
  with sane metrics. `script/check-math` checks 12 formulas drawn, the broken one not, and Copy
  keeping the TeX. Screens: `docs/shots/clean/after/*-math.png`.

## Resizing the window

The owner couldn't resize the window on a Mac. GPUI's macOS window has the resizable style
whenever `is_resizable` is set (the default), so the style wasn't the cause. The cause was the
default size: 960×1040 pt is taller than a 13–14″ MacBook's visible area. The window opened
with its bottom edge, and its resize corner, below the Dock and off screen. Now:
- the first size is fitted to the display's visible bounds, less a margin (`place::fit`);
- a remembered size and origin are clamped into the display they're on.
Linux's client-side decorations resize from gpui-component's window border, as before. The
Ask panel's width is dragged at its left edge (300–760 pt) and remembered, like the sidebar's
(`check-panels`).

## VERIFY-M5 lows and opening from the system

- **A second 401 ends the session (L-2).** Refused with a token fresh from a refresh, the
  tokens are no good: `Account::end` revokes the refresh token and forgets the tokens (under the
  refresh lock, so no refresh races it), and the reader is told in the Ask card and in Settings
  ("ChatGPT refused this sign-in"). Leaving the tokens would only have them refused again.
- **The refresh lock is never skipped (L-3).** Two processes refreshing at once would spend
  the same rotating refresh token and one would be signed out. A lock that can't be taken is
  retried five times (80, 160, 320, 640 ms) and then is an error; the tokens stay.
- **Only a definite refusal ends a session (L-5).** `invalid_grant` and the other known codes
  end it (`invalid_client` forgets the registration too); a 400/401 without a code Folio knows
  keeps the tokens, says the renewal was refused, and the next request tries again. The reader
  can always sign out.
- **N-1:** a refresh's ID token has no nonce to check it against, so it isn't stored; the
  token checked at sign-in stays (it is only ever an `id_token_hint`).
- **N-2 left as is:** when a new registration's code exchange fails, Folio doesn't know the
  account yet (no checked ID token), so the client id can't be filed under one. Reusing it
  blind could tie another account's sign-in to it; a new sign-in registers anew instead.
- **N-3:** an `aud` with several audiences needs `azp` to be Folio's client id, and an `azp`
  present must be (OpenID Connect Core 3.1.3.7).
- **Open Recent on Linux (L-4).** There is no menu bar on Linux, so the toolbar's Open button
  opens a menu of "Open…" and the recent documents (on every platform; with none it goes
  straight to the chooser). When no file chooser can open (Linux's comes from the desktop
  portal, which a bare window manager may not run), Open and Save a Copy say so in one line,
  and the reason goes to the log (`check-files`).
- **Opening from Finder.** The Info.plist declares PDF (`com.adobe.pdf`) as a document type Folio
  views, ranked `Alternate`: Folio is in Open With and can be made the default, without taking
  PDFs from Preview on install. GPUI's open-URLs event (Open With, a double-click, a drop on the
  Dock icon) goes the same way as a second launch's handoff. `script/app` registers the new
  copy with Launch Services so Open With lists it at once.
- **Opening from a Linux file manager.** `dist/dev.kiln.Folio.desktop` offers Folio for
  `application/pdf`; `script/install-linux` installs the program with its pdfium under
  `~/.local/lib/folio`, the entry, and an icon, and `--default` makes it the default for PDFs.
  The window's app id is `dev.kiln.Folio` (WM_CLASS on X11, the xdg app id on Wayland), so docks
  match it to the entry (`check-install`, in a sandboxed prefix and XDG dirs).

## VERIFY-CLEAN fixes

- **A formula is checked where it's painted (B-1).** gpui-base's inline flow takes a plugin
  element only when its baseline is within its height; a formula with no depth (x, σ, x²)
  rounded past that and fell back to its TeX. The inline box is now a pixel taller than the
  formula, so every formula passes, and each one records the frame it is painted in.
  `check-math` asks for drawn = painted with nothing unpainted, so a formula that measures but
  never reaches the screen fails it.
- **A formula that can't be typeset shows as written (B-1).** Before an answer is shown,
  `folio-math::readable` parses and lays out each formula (no SVG); one that fails comes out as
  a code span holding its TeX exactly, delimiters and all, never half-typeset. Copy keeps the
  TeX either way.
- **A display wider than the column (L-4)** is scaled down to 70% at the least; if it still
  doesn't fit, its right edge fades into the panel rather than clipping mid-symbol.
- **Panels give way to the pages (B-2).** Each frame, `fit_columns` sizes the side panel and
  Ask from the window: Ask shrinks to 300 pt so the pages keep 320; then both give
  way together, the pages to 240 and Ask to 260; past that the side panel hides. The width the reader chose is kept and
  comes back when the window grows; a drag can't pass what the window allows.
- **The edge drag ends on release (L-5)**, wherever the pointer is: the Ask panel hears the
  release too, as the window can't through it.
- **One place for a lapsed sign-in's actions (M-1).** When ChatGPT ends the session, the turn
  says "Signed out of ChatGPT" and nothing else; the panel's own connect card below offers
  "Continue with ChatGPT" and "Ask with your API key", and whichever works asks the question
  again. The card doesn't repeat the title when the turn already says it.
- **The model menu is a popover at its button (M-2):** it opens just above the model name with
  its left edge flush, in the shared `PopoverPanel`, above everything else; arrows, Home/End,
  Return/Space and Esc work, focus goes to the menu and back to the button (or to the field
  after a choice).
- **The field says what a question will be about (M-3):** the selection, a follow-up, or
  neither.
- **Mac controls in Settings (L-1).** Secondary buttons have a bezel (field fill, hairline
  border, a faint shadow) and toggles a white knob, as AppKit's do; the theme sets only those
  fields and leaves the rest to the tokens.
- **The welcome closes Settings (L-2)** instead of stacking a second sheet over it; it never
  opens while Settings is open.
- **Answer text follows Folio's look (L-3).** Folio installs its own text-view defaults (ink,
  muted ink, accent links, dark or light) so a citation in a dark answer is the accent, not a
  colour derived from the text.

## VERIFY-CLEAN2 fixes

- **Inline formulas sit on the text's baseline to the device pixel (B-1).** GPUI rounds a
  glyph's baseline to the device row `round_half_toward_zero(y · scale)`, but an `svg()`
  element's box separately (snapped corners, a rasterised height truncated from the width's
  aspect, then centred), so each formula landed up to a device pixel off, depending on its own
  height. Two changes put them on one rule:
  - the baseline handed to the line is a whole number of device pixels down the formula's box
    (`round(height · size · scale) / scale`). Layout puts the box's top on the device grid, so
    every formula's baseline is the line's own row;
  - the picture is painted by hand (`texmath::inline_picture`), not by an `svg()` element: at
    paint it knows the scale, so it pads the SVG's viewBox (`inline_svg`) to whole device
    pixels across, the baseline on a pixel edge, a quarter pixel spare below so the truncated
    height stays whole, and paints that at the baseline row the text uses. Nothing is stretched
    and nothing is rounded twice.
  `script/check-baseline` measures it on screen, at 1× and 2×: for x, σ, n, H, ℝ, 1, x̂, x², α, ∞
  (and π, a, e, −1) it finds the bottom edge of the formula's ink and of the text beside it in
  an `xwd` grab, and fails on any offset. Before the fix the same check failed by a row at 2×.
- **A stray `$$` can't swallow an answer (M-1).** A display that spans lines opens only with
  `$$` or `\[` at the start of a line (as the view's own parser requires), closes on a later
  line, and never crosses a blank line; one never closed is text, as written. `$x$$y$` is two
  formulas. While an answer streams, only the line still arriving waits for an unclosed `$$`,
  `\[` or `\(`; a test renders every prefix of a streamed answer and checks nothing before the
  current line is ever held back.
- **Tables are on the panel (M-2):** clear cells with a hairline frame and the code fill on the
  header, in every look (the kit's light surface showed through in dark and night); a table
  wider than the panel scrolls sideways.
- **The panel asked for last wins a narrow window (M-3).** When the window can't hold the side
  panel and Ask, the one the reader asked for last shows and the other steps aside, as Preview
  gives its sidebar the room; it comes back when the window grows or its button is pressed. A
  toolbar button is lit only while its panel shows, so no button lights up with nothing to show.
- **A wide inline formula stays reachable (M-4):** shrunk to fit the column (less a space, so
  the words after it don't start the next line with one), down to 70%; past that it sits in a
  column-wide strip that scrolls sideways, its cut edge fading, as a display does.
- **Title Case for buttons and menu items (L-1, L-2):** see COPY.md, round 3. One name for the
  Ask action: "Ask".
- **A rate limit's wait is counted down (L-3)**, a second at a time, and Try Again is pressable
  once it's over; then the line goes. Retrying on its own was rejected: the reader chose when to
  ask, and may have moved on.
- **The model menu's lit row is a Mac menu's (L-4):** inset with rounded ends, filled with the
  accent, white text and check. The pointer moves the same highlight the arrows do, so there's
  never a second, fainter one.
- **Nits:** the context menu's width comment sits on its line again (N-1); `painted` just
  inserts (N-2); after "Got It", Settings opens again if the sign-in began there (N-3); the key
  row says "API key …0000" (N-4); with no way to ask yet, the passage's quote shows above the
  connect card (N-5).

## VERIFY-CLEAN3 fixes

- **The rate limit's wait lives on the button (M-1).** "Try Again in 0:12" counts down in the
  button's own label, greyed, and reads "Try Again" once the wait is over; no line above it
  comes and goes, so the card keeps its height and the button never moves under the pointer
  (the first click had landed on the stale, disabled hitbox of a button that then jumped). The
  countdown's tick notifies the cached thread view itself, not only the app, so it redraws each
  second without the pointer's help. Retrying on its own is still rejected (round 3).
- **"Connect OpenAI to ask" with a key connected (M-1).** The store's thread waits out another
  process's lock as long as it takes, so its settings can arrive after the reader has connected
  a key; loading them reset the connection. Settings changed before the store answers now win
  over what it remembered. `script/check-retry` covers both: the label read each second, the
  button's box steady, one real click asking again, and a key connected while another process
  holds the store (it fails without the fix).
- **A sidebar remembered too wide for the window narrows to fit (M-2)**, down to the panel's
  minimum, leaving the pages their 240 pt; below that it steps aside as before. Its remembered
  width is kept, so a wider window gets it back. The button shows and hides what it shows, so
  it always does something. `script/check-panels` clicks it in a 660 pt window.
- **What isn't a formula stays as written (L-1..L-3).** A run between `$$`s that reads as prose
  (two or more words of four letters outside commands, or one with no TeX in it) is text, as is
  `\[1\]` and other bracketed numbers. A display never closed shows as its source in a code span,
  so Markdown can't eat its stars. Citations inside `$…$`, `$$` blocks and after a backslash are
  never made into links.
- **Title Case (L-4):** "Match Case", "Whole Words", "Leave Presentation" (COPY.md, round 4).
- **Wide tables (L-5).** The view gives a table's scroller no hook, so each row's last cell ends
  with an invisible one-pixel marker and the header starts with one; painting, they note where
  the table's text starts and how far its rows reach, and the row the view draws under each
  table lays a 28 pt fade over the frame's right edge when a row runs past it (`tables.rs`). A
  table whose values are all short (32 characters; headers 48) keeps each cell on one line, so
  a long header over short values widens its column instead of doubling the row; a table of
  sentences still wraps. The answer is drawn by the kit's base text view, which takes Folio's
  own style per answer (the component view would swap Folio's colours for the kit theme's).
- **White on the accent reaches AA in the dark (L-6).** Fills under white text (the model menu's
  lit row, the thumbnail badge, the drop pill) use `accent_fill`: the accent in light, a deeper
  blue in dark (5.6:1; the dark accent itself gave 2.5:1). The accent stays as it was for links
  and outlines.
- **Each reading layout has its own icon, and every one is in the menu bar (L-7):** Continuous
  (two half pages, stacked), Single Page (a page), One Page Wide (a narrower page in its column),
  Two Pages, Two Pages with Cover (a dashed page beside it).
- **Nits.** A display in a blockquote is drawn in the quote: the quote's lines are made ready on
  their own and quoted again (N-1). Prose after a stray `$$` shows while the answer streams; a
  test holds it (N-2). The icon's dark tile has a lit rim and a slightly lighter ground, so its
  edge holds on a dark Dock (N-3; `docs/shots/clean4/n3-icon-before-after.png`).
- **Design pass.**
  - With no way to ask yet and nothing asked, the Ask panel is the passage's quote, then the
    connect card centred in the space below; with a way to ask and nothing asked, the thread is
    a faint sparkle, centred. No prose in either.
  - When a key is connected and no ChatGPT account is, Settings leads with the key; the
    ChatGPT plan, and its big button, follow under a hairline.
  - The welcome keeps exactly one mention of managing usage: the guideline's own sentence
    ("Eligible usage in this app uses your ChatGPT plan. Manage usage in your ChatGPT
    settings."), which /siwc/ui-ux-guidelines requires word for word. The Manage Usage link
    beside it said it twice and is gone; Settings' account row keeps the link the guidelines
    require.
- **Checks no longer leave Xvfb behind.** check-math and check-clipboard set their own exit
  trap, which replaced common.sh's cleanup; now they add to it.

## VERIFY-CLEAN4 fixes

- **A formula with words in it is a formula (M-1).** The prose test no longer counts long
  words; it counts *adjacent* words: two words of letters with nothing but spaces or sentence
  punctuation between them (one of them three letters or more). `Attention(Q, K, V) =
  softmax(…)`, `Precision = \frac{TP}{TP + FP}` and `Loss = CrossEntropy(y, \hat y)` have none,
  so they typeset; "twice", "not math" and "Area = width times height" read as words and stay
  text. Two such pairs are prose whatever else is there; one pair, or a lone word of three
  letters or more, is prose only when the run has no TeX at all (no `\ ^ _ = { } + * / < > | ( ) [ ]`).
  The corpus behind it is `folio-core/src/ai/corpus/`: 52 display formulas from ML, physics and
  statistics papers and 12 prose negatives. Unit tests hold both, `texmath.rs` checks every
  formula typesets, and `script/check-math` asks the mock for all of them in four wrappings
  (`$$` lines, `$$` inline, `\[ \]`, multi-line) and fails unless all 52 are drawn.
- **Words are set upright (M-1, typography).** A run of three letters or more outside a command
  is set `\mathrm`, as papers set named functions and quantities (`folio-math::upright`); shorter
  runs (`QK`, `TP`, `dx`) stay italic variables, and what a command takes as text or a name
  (`\text`, `\operatorname`, an environment's spec) is left alone.
- **A stop after a display joins it (N-4).** A lone `.`, `,`, `;` or `:` right after `$$…$$` or
  `\[…\]` goes inside the display, as papers print it, instead of on a line of its own.
- **Copying an answer never carries markup (M-2, N-5).** The answer view selects in Source
  format, and Folio catches Copy in the thread before the kit does: it parses the selected
  Markdown with the same parser the view uses (markdown-rs, GFM and math) and writes plain text.
  Headings and paragraphs are their text, a list keeps "1. " or "• " per item (nested items
  indented by a tab), a table is cells split by tabs and rows by newlines, a formula is its TeX,
  and the fade's markers are dropped before parsing, so none can reach the clipboard.
  `script/check-copy` drags across a mock answer with a list, quote, tables and a heading with
  a `|`, presses ⌘C and reads the clipboard; it fails on any `<folio-edge/>`, `<`, pipe row,
  `**`, `$` or `#`, and on a missing number, bullet or tab.
- **Tables are found by the parser (L-1, L-2).** The fade's markers go only where markdown-rs
  finds a GFM table, so a setext heading with a `|` in it is no table and nothing fades under
  it; tables in quotes and lists are found too, so they fade and keep short cells on one line.
- **A cut table looks open (L-3).** The fade covers the frame's right border as well as the
  text, and stops just short of the background colour, so the table reads as running on past
  the edge rather than ending at a solid line.
- **The passage stays put (L-4).** Before the first question the passage's quote sits at the
  top of the thread in both states, with no way to ask yet and once connected; the connect card
  sits under it. The centred sparkle repeated the header's icon and is gone. The composer's
  passage chip shows only for a follow-up; before the first question the quote's own × drops it
  ("Ask Without This Passage").
- **Bookmarks are named when drawn (L-5).** A row's title comes from the outline when the panel
  draws (so a bookmark made before the outline loaded gets its heading later), else from its
  label; its "Page n" line shows once, never twice.
- **One name for one page wide (L-6).** The paging pair is "Continuous Scroll" / "Page by Page", and the
  spreads are "One Page", "Two Pages", "Two Pages with Cover". Shortcuts follow the menu's
  order: ⌘1 Continuous Scroll, ⌘2 Page by Page, ⌘3 One Page, ⌘4 Two Pages, ⌘5 Two Pages with Cover.
- **Try Again keeps its width (N-1).** The countdown uses tabular figures and is sized by an
  invisible "Try Again in 0:00" behind the centred label, so it neither twitches each second
  nor shrinks when the wait ends. `script/check-retry` fails unless its box is the same every
  second.
- **The least window (N-2).** The 520 × 380 pt minimum already existed; it is now one constant
  (`ask::WINDOW_MIN`) that a test holds against both panels plus the page floor. A window
  narrower than that (a zoomed interface) still shows a side panel asked for, at its least width,
  so the sidebar button never does nothing.
- **The icon's rim matches the family again (N-3).** Ground `#2a2c31 → #121315` and rim stops
  0.16 / 0.03 / 0.06, as Flint's and Markify's; `script/app-icon` rebuilt the icns
  (`docs/shots/clean5/n3-icon-before-after-flint.png`).
- **Ask is always in reach (N-6).** The toolbar's Ask button shows while the panel is open even
  with no provider, so a connect card hidden by the sidebar in a narrow window can be brought
  back without ⌘↩.
- **Not changed:** an escaped `\[prose\]` stays Markdown's escaped brackets; the fade's noted
  bounds are already cleared after each paint (`SEEN.take()`).

## VERIFY-CLEAN5 fixes

- **Upright only what is surely a word (M-1, L-3).** The CLEAN4 rule set every run of three
  letters upright, which made italic products (`abc`, `nRT`, `e^{ikx}`, `R_{abcd}`) roman.
  `folio-math::upright` now sets upright only:
  - TeX's own operators, as their commands (`log`, `sin`, `max`, `det`, `arg`, … → `\log`);
  - curated function names as `\operatorname{…}` (`softmax`, `ReLU`, `Concat`, `MultiHead`,
    `LayerNorm`, `Attention`, `KL`, …; `argmax`/`argmin` as `\operatorname*{arg\,max}`) and
    curated quantity names as `\mathrm{…}` (`Loss`, `Precision`, `BLEU`, `ELBO`, `otherwise`, …);
  - a capitalised word of four letters or more with a lowercase vowel (`Revenue`, `Income`;
    not `PDP`, `ABC`, `Bx`);
  - words a writer set apart with spaces, as one `\text{…}` with the spaces kept (L-3:
    `Net Income`, `tokens per second`, `Learning Rate`), when each has two letters or more and
    a vowel and one is capitalised or four lowercase letters or more (`dx dy`, `a b c` are not).
  Never inside a sub- or superscript, never an all-lowercase run of two to four letters, and
  never what a command takes as text or a name. In doubt it stays italic: italic is never wrong
  the way a roman product is. The model is also asked to write words as `\text{…}` and names as
  `\operatorname{…}` (`openai::INSTRUCTIONS`), which no rule can guess. The verifier's corpus is
  an answer of its own (`folio-core/src/ai/corpus/verify5.md`, mock `#verify5`): unit tests
  hold its 15 italic cases unchanged and every display typeset (22 displays, 19 inline).
- **A copied formula is its TeX (M-2).** `md::plain` writes inline math as `$…$` and a display
  as a `$$` block, the TeX as written: no plain reading survives a matrix, `aligned` or `cases`.
  `math::tex` (the screen-reader reading) now consumes `\begin{…}`/`\end{…}` and reads `&` as a
  space, but it no longer feeds the clipboard. check-copy copies a matrix, an aligned block,
  cases, a link and a `<br>`.
- **A dollar sign is marked as one.** Every `$` that isn't a formula's is written `\$` plus a word
  joiner (`math::DOLLAR`; two as `DOLLARS`). The view hands a selection back as source where it
  copies a block whole and as shown, escapes gone, where it rebuilds part of one; the joiner
  survives both, and `md::plain` escapes the dollar it follows, so "a price of $5, and $x$"
  never pairs the price with the formula. The joiner also keeps `$$` in prose on one line (N-6).
- **Two answers copy a blank line apart, with the question between (L-2).** Copy reads each
  turn's views in order, question then answer, and joins what each holds with a blank line. The
  question is a TextView of its own (its marks escaped, medium weight), so the window's selection
  runs through it in paint order with the answers; a `SelectableText` took a fixed order and was
  never between two answers.
- **The title keeps its room (L-1).** The toolbar's centring pad is a spacer that gives way
  first (`flex_shrink` 1000), and it counts the Ask button only when the button shows. With no
  provider and Ask open, a 600 pt window reads "paper.pdf".
- **A display copies alone; a drag in a table stays in its cell (L-4).** The kit copies a
  display only between text it selected. Folio notes where each display was painted and where
  a drag over the thread went (`texmath`): a display the drag sweeps is tinted as selected and
  copied as its `$$` block, first if the drag starts in it, last if it ends in it. A drag that
  starts in a table cell is confined to that cell by the kit, by design (`confine_to_cell`);
  a drag that starts above a table copies it whole, with tabs. Known, not changed.
- **Layouts are a choice (N-1).** Two Pages and Two Pages with Cover set the spread; pressed
  again they stay. Keys follow Preview: ⌘3 Two Pages, ⌘4 Two Pages with Cover, ⌘5 One Page,
  and the menu lists One Page last to match. This replaces CLEAN4's L-6 order.
- **One name (N-2).** The notice reads "Two pages with cover", as the menu.
- **The passage's × sits by its page (N-3).** It closes up beside "p. 5" in the quote's label
  row, smaller, instead of under the header's × in the same column.
- **A display shrinks only to the text's size (N-4).** `LEAST_FIT` is 0.87 (was 0.7): past that
  a wide display keeps a readable size and scrolls sideways with its fade.
- **Each table wraps as its own cells need (N-5).** Cells never wrap in the view (nowrap is the
  kit's view-wide style); Folio breaks a cell longer than 48 characters into lines of about 40
  with a marked `<br>` (`tables::WRAP`), never inside a formula, code or a link. A sentence
  table wraps; a wide table of short values stays one line a row and scrolls. A copy reads the
  marked break as the space it replaced.
- **`From $$20 to $$30.` stays prose (N-6).** A `$$` followed by a digit is a price, not a
  display's end (Pandoc's rule), on a line or at a line's start; `$$2^n$$` is still a display.
- **Links keep their address; tags go (N-7).** A copied link is its words and, unless it is a
  citation or its words are the address, ` (url)`. `<br>` copies as a line break; any other tag
  is dropped. GPUI's clipboard carries plain text only, so there is no rich text to add.
- **A mismatched table is repaired (N-8).** A delimiter row with more cells than its header gets
  empty header cells; one with fewer is padded. Quotes, list indents and code fences are
  respected (`tables::repair`).
- **Shots:** `docs/shots/clean6/before/` (e655670 plus the `askscroll` dev step) and
  `docs/shots/clean6/after/` (`script/shots clean6`). `askscroll` redraws the cached thread
  view; without it a scroll set from a dev step showed only when something else redrew.

## Ask: questions as bubbles, a new document's empty panel, chats kept and searched

The owner, from the Mac: a question and its answer ran together; the Ask panel couldn't be made
narrower once widened; opening another document still showed the old one's thread; and there was
no way to find an earlier chat.
- **The reader's question is a bubble.** The question (with its passage's quote) sits at the
  right in a bubble a step darker than the panel (`theme::question_bg`, in the contrast test's
  grounds), at most 88% of the column and as narrow as a short question; the answer stays plain
  text across the column, and turns are further apart (26 pt). No accent on the bubble: the
  passage's blue rule and the citations stay the only blue.
- **The panel shrinks again.** The window's mouse-move handler only hears the pointer over it,
  and the panel occludes it, so a drag to the right, over the panel, was never heard. The panel
  hears moves during a drag itself, as it already did the release (VERIFY-CLEAN L-5).
  `check-panels` drags the edge back right, over the panel (504 → 344): the build before fails
  there, stuck at 504.
- **Another document, an empty panel.** Opening another file (or closing the document) stops an
  answer still coming, keeps what came of it, and empties the thread, the passage, the citation
  glow and the list of chats. The panel stays open or shut as it was. The same file opened again
  keeps its thread.
- **Chats are kept.** Each answer is kept as it finishes, stops or fails part way (an empty one
  isn't), with its question, passage (selection, pages, nearby text) and model: store v5,
  `chats` and `chat_turns`. A chat's id is its start in µs, chosen by the app, so a turn is kept
  before the store has answered anything; a turn before the document's key is known goes by the
  open request's id, as a place does. A chat keeps its document's title and path of its own, so
  it outlives the document's entry (forgotten from the recents, or past `KEEP_DOCS`); documents
  with chats aren't pruned. A retried question replaces its turn.
- **The list and its search.** The header's history button (Lucide `history`) shows the chats in
  place of the thread, newest first: first question, a line around the match, the document and
  how long ago. Every word of the query must be in a question, passage, answer or the document's
  title (`LIKE`, any case for Latin letters; `%` and `_` are literal). ↑ ↓ and Return pick one;
  Esc or the back arrow return to the thread. A chat about the open document opens in the panel;
  one about another opens that document first; one whose file is gone says so. A follow-up goes
  on in the same chat. Delete is in the store (`delete_chat`) but not yet in the list.
- **Store v4 fixed on the way.** v4 (`docs.view`) was added while `LATEST` stayed 3: a store made
  before it said 3 without the column, so every place save and lookup failed on it, and one made
  after said 3 with it. `LATEST` is 5; step 4 adds the column only where it's missing.
- **Proof:** `script/check-chats` (two launches on one store against the mock: an empty panel on
  another document, the list, searches, a chat reopened with its document, a follow-up in the
  same chat, an answer cut off by another document kept); store tests for the chats and both
  kinds of v3 store; `script/check-panels`. Shots: `docs/shots/chats/before/` (e7ed50c) and
  `docs/shots/chats/after/` (`script/shots chats`).

## Marking up (M1): text boxes, signatures, undo, saving

The owner: "add some editing features… make sure they don't overwhelm the UI. I need to be able
to add text and signatures most of all." Design: `docs/EDITING.md` (its "As built" section says
where M1 differs from the plan).
- **One toggle, one strip.** The toolbar's Markup button (Lucide `square-pen`, tinted while on;
  ⇧⌘A, Edit ▸ Markup) shows a pill under the toolbar over the pages: Select, Text, Signature ▾ |
  Undo, Redo. Off, nothing of it shows and reading is as before; the edits stay on the pages. The
  toolbar's right group is 34 pt wider (title centring and the compact threshold count it). The
  button is dimmed, and a press says why, for a document whose permissions forbid changes, a
  turned view, presentation, or a document still opening.
- **Every edit is a Stamp annotation**, its appearance our own page objects (paths for text and
  strokes, an image with alpha), with `/NM (folio-…)`, `/FolioEdit (<JSON>)` and the words in
  `/Contents`. Not FreeText: pdfium draws nothing for a FreeText it didn't build and, given a
  `/DA`, adds a broken `/AcroForm` to the catalog. Stamps render the same in poppler.
- **Text is written as Inter's outlines**, laid out by Folio (explicit lines, 1.25 em lines,
  0.2 em padding, no kerning), so it looks the same in every viewer and no font is embedded.
  Other apps can't edit or select the words (they're in `/Contents`); Folio can edit them.
- **Signatures are annotations, not flattened.** Flattening would rewrite page content streams
  Folio didn't author and make signatures uneditable after saving; it protects nothing (a
  picture can be lifted either way). Preview and Acrobat's Fill & Sign do the same by default.
- **Typed signatures** are Dancing Script (SIL OFL 1.1, `folio-core/fonts/`) outlines made when
  the signature is; drawn ones are smoothed (Catmull–Rom as Béziers); imported pictures have
  their paper made clear (from the 70th percentile of lightness), are cropped to the ink and
  kept at most 1200 px long.
- **Saved signatures live in the store** (v6, `signatures`: kind, the description, a PNG for a
  picture, size, made and last used), newest-used first, at most 24. v3/v4/v5 stores migrate
  with every row kept (tests dump both and compare).
- **Drawing.** The workers draw the edits into the pages' pictures (`ToWorker::Markup`: a page's
  whole list, which hides the file's own Folio stamps on that page in the worker's copy only),
  so previews, thumbnails, night mode and Copy Page as Image all show them. A page's markup
  revision makes its older pictures stale; they stay on screen until the new ones come (as night
  mode's do), and the app draws the page's edits over a stale picture meanwhile. The app also
  draws the item being dragged or typed in, which the workers leave out while that lasts. A big
  message (an image signature) goes to a worker through its own writer thread, in order, so the
  window never waits on a socket.
- **Undo** is a list of steps (add, change, remove), each with an id; "Edited" is "the last step
  isn't the one saved", so undoing back to the save clears it. ⌘Z / ⇧⌘Z / Delete are document
  keys: a text box being typed in keeps its own.
- **Saving** (⌘S): a worker (one of its own, below) opens the file afresh, replaces the Folio stamps on the touched
  pages, writes an incremental update when the cross-reference table is valid (else the whole
  file), fsyncs, and reads it back (page count, each page's stamps). The app then renames it over
  the original (permissions copied, folder fsynced). The write goes to a hidden file beside the
  original; any failure removes it and leaves the original as it was (`FOLIO_SAVE_FAULT=truncate`
  proves it: `check-edit`, `save_fault.rs`). Before writing: a document whose permissions forbid
  changes is refused; a read-only file or folder is said to be so and Save As… opens; a file
  changed on disk since it was opened (size, mtime, inode) asks Save Anyway / Cancel / Save As….
- **Save As… (⇧⌘S)** writes the same way to the chosen file, which the document then is (the
  workers keep their copies; a respawned one opens the new path), with a new store entry.
  Choosing the open file itself is Save.
- **Unsaved edits ask before they'd be lost**: closing the document, quitting (⌘Q, the menu's
  Quit), the window's close button (Folio quits with its window), and opening another document
  ask Save / Don't Save / Cancel in Folio's own sheet. Saving first, then doing what was asked.
- **What a rename loses** is put back or asked about (after the verification, below).
- **Proof:** `script/check-edit` (35 items: placing, undo/redo, saving, poppler showing the
  edits, reopening and editing again, Don't Save, Save then close, Save As, a cut-short write, a
  read-only file, a file changed on disk, a locked document, an imported picture); engine tests
  (`tests/edit.rs`, `tests/save_fault.rs`: drawing, lifting, incremental and whole saves,
  encrypted files that allow or forbid changes, never writing over an existing output, a big
  message keeping its place); core tests (the edits and undo, layout, store v6 migrations, the
  safe swap).

## Marking up (M1): after the verification

- **A save marks what it wrote.** It records the undo step it starts from and marks that step
  saved when it's done (`Edits::generation`, `mark_saved_at`). Step ids are never reused and a
  new step drops the redo list, so one id names one state: an undo made while the file was
  written stays "Edited", redo walks back to "saved", and quitting asks. What was to follow the
  save (close, quit, open) asks again if there are such edits.
- **The document is held open from the start** (`save::Source`, read-only). A file moved,
  renamed or deleted while open is saved with Save As from the version shown; one replaced by
  another app's save asks Save Anyway / Cancel / Save As…, and both save the version shown,
  not the other app's (whose pages the edits weren't placed on). The worker opens by name, so
  the version shown is copied from the handle to a private `0600` file in the temporary folder
  first (on a background thread; removed when the save ends). `/proc/self/fd` would spare the
  copy on Linux, but not on macOS. A file written in place (the handle's own size or time
  changed) has no version shown left anywhere: the question says the edits go onto the file
  as it is now. Messages about a document that can't be read name it, not the new file.
- **Save As without ".pdf"**: GPUI's `prompt_for_new_path` takes no file types, so the panel
  can't add the extension or ask about the file it then names; Folio adds ".pdf" and, if that
  file exists, asks Replace / Cancel itself.
- **Metadata across the rename** (kept: temp + rename stays, for crash safety). Chosen: Folio
  puts it on the new file itself before the rename rather than `NSFileManager
  replaceItemAtURL`: one code path on both platforms, testable on Linux, no Objective-C
  bridging, and the rename and fsyncs stay Folio's (replaceItemAtURL's handling of the
  modification time and of other volumes is less pinned down). macOS: `fcopyfile(orig_fd,
  temp_fd, NULL, COPYFILE_XATTR)` onto the new file opened (not `copyfile` by name: it creates
  a missing destination, and a save whose new file had gone put an empty file over the
  original; not `COPYFILE_STAT`: it would copy the old modification time, hiding the change
  from Time Machine, sync and Folio's own check), the creation date with
  `fsetattrlist(ATTR_CMN_CRTIME)`, BSD flags (`fchflags`, never immutable or append-only), and
  the ACL last (`COPYFILE_ACL`; on failure `acl_set_fd` with an empty ACL takes it off so the
  new file can be removed). Before the rename the new file must be the length written and still
  under its name. A deny-delete ACL forbids the rename over the file on macOS, so such a file is
  treated like a read-only one (Save As…). Linux: `user.*` attributes. Both: owner and group via `chown` (EPERM ignored;
  then the group alone), then the mode. A hard-linked file or another user's file asks first
  (Save Anyway / Cancel / Save As…), since the rename can't keep the link or the owner.
- **Left-overs**: a save cut short by a crash leaves `.x.pdf.folio-save-<pid>-<n>.pdf`. Opening
  or saving the document removes those for its own name only, only when that pid isn't running
  and the file is ten minutes old (a Folio still running may be writing it); private copies in
  the temporary folder likewise.
- **The system's quit asks.** GPUI's macOS delegate has no `applicationShouldTerminate:` and
  its `applicationWillTerminate:` can't refuse, so the Dock's Quit and a logout went straight
  through `on_app_quit`. Folio (now `kiln_ui::quit`, for Flint too) adds `applicationShouldTerminate:` to GPUI's delegate class
  (`class_addMethod`, before the app runs: AppKit reads the delegate's methods when it's set):
  with edits it answers Cancel and asks in the window, then quits itself once answered. The
  same entry is the dev step `quitsys`. Can't be guarded: Force Quit, SIGKILL, and on Linux a
  session ending by SIGTERM or a lost display connection.
- **Signature photos** follow their EXIF orientation (`image`'s `apply_orientation`).
- **Proof:** `check-edit` grows to 59 items (an undo during a slow save, `FOLIO_SAVE_FAULT=slow`;
  the system's quit; a moved, a deleted and a replaced file; Save As without ".pdf"; left-overs;
  a turned photo; xattrs and mode kept; a hard link asking); core tests (`a_save_marks_what_it_
  wrote_not_what_came_after`, `the_version_opened_is_kept_when_its_file_goes`,
  `a_save_keeps_the_files_attributes_and_mode_but_not_its_time`, `hard_links_are_asked_about`,
  `only_folios_own_stale_leftovers_are_swept`) and `sign::tests`. The macOS code is
  type-checked for aarch64-apple-darwin only; it has never run.

## Marking up (M2): marks on words, the pen and shapes, notes

Design and as-built details: `docs/EDITING.md` ("As built (M2)").
- **Three grouped buttons, not eight.** Highlight ▾, Draw ▾, Note; the kinds, colours and widths
  are in each group's menu and in the selected item's popover. The strip stays one short row.
- **Real annotation types**, not stamps, for everything M2 adds (Highlight, Underline,
  StrikeOut, Ink, Square, Circle, Text): other readers list them as the reader's highlights and
  notes. Folio writes their appearances itself (pdfium's `GenerateAnnotAP` isn't public), so
  they look the same everywhere. `/FolioEdit` keeps what Folio needs to edit them again.
- **Lines and arrows are Ink**: pdfium 8179 can't create `/Line` annotations.
- **No `/Popup` for notes**: pdfium can't link one; readers make their own from `/Contents`.
- **Highlights blend Normal at 40 %**, not Multiply: pdfium's appearance `/GS` has no blend
  mode setting. Dark text under them stays dark enough to read in day and night.
- **Fills are an opaque tint** (30 % of the colour on white), so a filled shape reads the same
  in every reader, whatever its blending support.
- **Other apps' annotations can only be deleted.** Changing them would mean rewriting
  appearances Folio didn't author; deleting is what's most needed (a stray highlight), and a
  save that doesn't delete them leaves them as they were. Their key (index, subtype, rect) is
  checked again before deleting, and the save's verify counts every annotation on the page.
- **A press on a mark still selects text**: marks belong to their words, so they don't move,
  and the words stay selectable and copyable through them.
- **A mark across pages is one item per page** (one undo step per page), as each page's
  annotations are its own.
- **Tool keys only with Markup on** (V T H U S P R O L A N, in a `FolioMarkup` key context):
  reading keeps every letter free, and fields always get their keys.

## PDFs that need a password

- **The question takes the pages' place**, in the document's own tab: a masked field, Cancel and
  Open. Return opens; a wrong password is said under the field, which keeps the keyboard with
  its text selected. Esc or Cancel closes that tab (the start screen after the last).
- **The password is in memory only**, while its document is open: in `Doc::password` and the
  app's list of open documents, so whatever opens the file again (a worker that's replaced, a
  save, a tab that was put away) can. It goes to the workers over their private socket, never as
  an argument or in the environment. `folio_engine::Password` wipes itself when dropped and
  prints as dots, so no log line can hold it. GPUI's text field and the message buffers keep
  their own copies, which aren't wiped.
- **No picture of it in the recents**: a document that asked for a password never has its first
  page saved for the start screen. (A picture saved before the file had a password went when the
  store saw that the file had changed: entries are known by their content.) Its name, place and
  bookmarks are remembered as any document's are, and so are the Ask chats about it, which hold
  what was asked and answered. A file with only an owner's password opens for everyone, so it's
  treated as any other.
- **Saving keeps the protection or refuses.** An update (pdfium's incremental save) keeps the
  file's own encryption, whichever password opened it. A damaged file has to be written whole,
  and keeps it too, except one with no `/ID`: pdfium would make one up and new keys from the one
  password it was given, so the other would stop working. That's refused. After every save the
  copy is opened and its security handler, permissions and whether it asks are compared with the
  original's; any difference and nothing is saved.
- **What pdfium writes is put right before it counts** (`folio-engine/src/finish.rs`; unprotected
  files too). pdfium's writer leaves faults it doesn't notice when it opens the file again: XMP
  metadata goes back unencrypted into an encrypted file, so title, author and keywords could be
  read without the password; packed metadata loses its `/Filter`, so no reader could read it; a
  file with a cross-reference stream gets one with no `/Type` and no `endobj`, which qpdf calls
  damaged and Ghostscript can't open; an object whose number has been used before gets the wrong
  generation. And it writes again whatever it happened to read. So:
  - **A save never does worse by a file than pdfium's own update did**, and a fault the file
    already has is healed or left, never a reason to refuse (`tests/no_worse.rs` holds what the
    old save did with each kind).
  - An update holds only Folio's work: the new objects, the touched pages, and the annotation
    lists they point at. Everything else, metadata and signatures included, stays in force where
    it lies in the original's bytes. Folio writes the cross-reference itself, a table or a stream
    as the original has.
  - Where the original's cross-reference is one other readers stumble over (a stream with no
    `/Type` or `endobj`, as Folio's own saves used to leave; no `/Size`; hostile sizes), the
    update lists the whole file itself and leads to no older section. Every byte stays, and
    nobody reads the faulty part again.
  - Metadata that lies open though the file says it's encrypted (Folio's saves did that too): if
    the file still holds an encrypted copy from before that says the same, that one counts again;
    else it's left as it is (another program may have written newer metadata). The open copy stays
    in the older bytes either way.
  - **Only a file pdfium had to repair is written whole**, or one with an object that can't be
    updated in place (RC4 or AES-128, its number used before, with text in it: pdfium encrypts for
    the wrong generation). It gets its metadata's original bytes back, still encrypted, and its
    `/Info` (title, author) with whatever that points at, which pdfium drops. That needs no
    cryptography of Folio's own: the key and the object's number and generation haven't changed.
  - **A signed file is never written whole.** A signature holds only for the very bytes it was
    made for, so everything in the file stays, what comes before its header too; if pdfium could
    make nothing of its cross-reference, the file is read through and listed anew in the update.
    Signed means `/ByteRange` anywhere in the bytes, or a signature field. If nothing right can be
    added, the save is refused and says why.
  - The original can say anything, so nothing is sized by what it says: rows, object numbers
    (pdfium's limit, 4 M, and what it adds past that), what a stream unpacks to, how deep and how
    many values. A place past the end of the file is nothing, and no rows are written for objects
    that don't exist (a false `/Size` made a few KB 84 MB).
  - **An object is known by its number alone**, as pdfium knows it: its own generation needn't be
    the one its cross-reference gives. A list of the whole file gives the object's own (its key is
    made from that). If the file asks for generation 0 and the object says another, strict
    readers can't find it: it's written once more as 0, unless the file is signed or that object is
    encrypted by its generation. Words that don't belong in a dictionary are read past, as pdfium
    does.
  - pdfium's own copy, with its open metadata, stays in memory (only an unprotected damaged file
    of over 256 MB goes by way of the disk).
  - The check before a save counts reads the bytes by their structure, not through pdfium
    (`finish::check`). pdfium's raw output fails it (`tests/save_raw.rs`).
  - **Then a second check that shares nothing with the writer** (`seen.rs`), because the first
    once missed what the writer missed, and a page came out blank. pdfium writes a whole copy of
    the document with the edits in it, and one of the saved file opened again; every object that
    can be reached in the first (contents, fonts, fields, attached files, annotations) has to be in
    the second, the same byte for byte, and the title, author and dates too. If not, the next way
    of saving is tried, and in the end the save is refused. The copies are unprotected, so they're
    only hashed as they go by, never kept. `tests/save_drop.rs` breaks the writer on purpose.
  - What that costs: huge.pdf (5,364 pages) saves in 0.45 s, not 0.04; a 420 MB scan in 1.2 s, not
    0.6. While it's checked pdfium holds the document in memory, up to the file's size. Data that
    isn't packed is slow, as pdfium packs it: 420 MB of raw pictures took 20 s.
  - Refused, the original untouched: a signed file as above; a damaged protected file with no
    `/ID` (above); and whatever fails the check every way it's tried, as a file whose `/Size` hides
    an annotation did before.
  - Known: of a damaged file whose objects have no `endobj`, pdfium loses some, and so the file
    it writes whole does. Metadata of a damaged protected file that can't be made out is left out
    rather than left open.
- **Saves have a worker process of their own** (`saver.rs`), which nothing of the viewer's reaches.
  They used to go to one of the render workers, which the viewer went on sending pages: turning
  pages cancelled those, a worker busy saving couldn't answer in 1.5 s, and the watchdog killed
  it as stuck, and the save with it.
  - It's started once the first page is there (launch to first page is as it was: 285 ms and 290
    for spec.pdf, 307 and 299 for huge.pdf, medians of 10 in a debug build) and kept for the next
    saves. Started at each save instead, it couldn't be once Folio had been moved or updated while
    open: nothing at the path, or a build that speaks another protocol, and the edits couldn't be
    kept at all.
  - So another is only ever started from the very file Folio was started from (device, inode, size,
    time): for a second save while the first is busy (4 at most), or after one has died. If that
    can't be, the save waits for the busy one; with none left, a render worker is lent for it. The
    viewer sends that one nothing more, it gets the save once it has answered everything, and the
    others go on showing pages. (With one render worker, the pages then wait for the save.)
  - A save's time, 2 minutes and a second for each MB of the file, counts from when it's given to
    its worker. After that the worker is killed. A worker that dies fails its save: it's told, and
    the file is as it was. One that takes 20 s to get ready is given up.
  - After a save a worker gives its memory back (`give_back`): it kept 408 MB after a 400 MB scan,
    and 3 MB now. (Measured on Linux; macOS has its own call for it, not tried on a Mac.)
  - The title says "— Saving…" once a save has taken half a second, also while closing or
    quitting waits for it.
  - A save asked for while one is under way (a Save As chooser left open) waits its turn; it used
    to take the other's place, whose hidden file was then left behind.
  - `script/check-slow-save` holds the saver up and turns pages, zooms, finds, quits and
    kills it; and moves and replaces Folio while it's open.
- **Two tabs are never one file**: opening the file a tab is being saved as goes to that tab, and
  a Save As asks again just before it replaces anything.
- **Ask sends nearby pages' text, not the file**: OpenAI couldn't open it, and the password isn't
  Folio's to pass on. The answer's note says so.
- **Proof:** `tests/protected.rs` on samples made by `tests/fixtures/make-protected.py` (RC4 40
  and 128, AES 128 and 256, user and owner-only, a password that isn't ASCII, a damaged one),
  cross-checked with poppler; `script/check-password`. `tests/structure.rs`: every cipher with
  every layout (tables, object streams, linearized, both; made by `make-structures.py`), each
  saved three times over, and damaged; what's written is read byte by byte, then by qpdf and
  Ghostscript where they're installed (`FOLIO_GS` names a Ghostscript).

## Tabs: several documents in one window

- **`Doc` is one document's whole state** (its view, find, selection, edits and undo, panels, Ask
  thread, password). The front one is `FolioApp::doc`, the others wait in `others`; all the code
  that works on "the document" works on the front one, and what comes in for another (a save, an
  answer's words, find's matches) runs with that one standing in (`in_doc`).
- **Opening never replaces a document**: it goes to the tab that has that file (by its real
  path), or gets a new one after the front tab. A tab whose document didn't open is reused. Of
  several files opened at once the first is in front, and the rest are read when first shown.
- **The strip shows only with two or more**, in its own row under the toolbar, so one document
  looks as it always has. Tabs share the row down to 112 pt each, then it scrolls, and a button at
  its end lists them all. Two files of the same name also show their folders.
- **Keys:** ⌘W closes the tab, or the window with the last one (it used to go back to the start
  screen); ⇧⌘W closes the window; ⌃Tab, ⌃⇧Tab, ⌘{ and ⌘} move. ⌘1 to ⌘5 stay the reading modes, so
  tabs have no number keys; the Window menu lists them.
- **What a tab behind costs.** Nothing of it is rendered. It keeps the pictures of the pages it
  was showing, which is why going back shows them at once; all tabs together may keep 128 MB, taken
  out of the front document's 320 MB for sharp pages, and the ones left longest ago give way
  first (sharp pictures, then previews). Their textures are freed on leaving. The two last used
  stay open in the render workers; the others are closed there and opened again when shown,
  unless they have unsaved edits, a save or an answer under way.
- **A file that changed while its tab was put away**: a new version is read, at the same place; a
  deleted one is read from the handle held since it was opened, through a private copy removed
  when the tab closes.
- **One document that keeps stopping the workers doesn't take the others along**: it's taken out,
  the reader is told, and going back to its tab tries again.
- **Save As onto a file open in another tab is refused**: two tabs would be the same file.
- **Quitting asks about each document with edits**, bringing it forward. Don't Save on one lets
  go of it only if the quit goes through; Cancel at any of them stops it, with nothing lost.
- **Proof:** `script/check-tabs`; `tabs::tests` (the row's arithmetic, names, widths).

## Updates

Kiln's updater (`docs/updates.md` at the root, `crates/kiln-update`) does the work, and
`crates/kiln-app-updates` what is the same in each app: when to look, being up, the notices.
`updates.rs` is Folio's side of it.

- **Only a packaged build updates.** `script/app` and `script/install-linux` build in
  `KILN_BUILD_NUMBER`, the number of commits. Without it, or anywhere but where an install puts
  Folio, there is no updater, so `cargo run`, tests and checks never ask anywhere.
- **Quiet:** the first check is 20 s after Folio is up, then every 4 hours, on a thread of its own.
  Nothing shows until a build is downloaded and checked; then "Update ready" takes some of the
  title's room, so no button moves. A failed check is only logged. An update that failed, or that this
  Mac can't sign, is said once, in one line (docs/COPY.md).
- **Restarting is quitting:** the same questions about edits, the same wait for saves. Cancel, and
  Folio goes on with the pill still there. The helper starts only when nothing can stop the quit.
- **The same documents come back** in the same order, from `documents-to-reopen`, written as Folio
  quits and removed once a build is up. It isn't among the data the updater restores, so it's
  there for the old build too if the new one fails. A PDF with a password asks for it again.
- **What the updater keeps to put back:** the store (with its -wal and -shm) and `window`. Not the
  locks and socket, and not the sealed secrets: an older ChatGPT sign-in may have been renewed
  since, and putting it back would sign the reader out.
- **A build is up** once its store is open and its window has been drawn, or has been open for 1 s
  where macOS asks for no frames (a locked screen). Until then it leaves a
  store it can't read as it is and ends, so the old build finds it; any other time such a store is
  set aside as before.
- **A PDF opened while the helper works** waits for the Folio that comes up (60 s at most) and is
  handed to it. On a Mac, Finder sends an event instead, which is lost at that moment.
- **Proof:** `script/check-update`, with real builds, a real click, and a build that spoils the
  store. Opening wasn't slower when this was first built: 384 ms before, 382 ms with an updater, 393 ms with an update
  waiting (paper.pdf, debug builds, medians of 12 taking turns; runs vary by more than that).
