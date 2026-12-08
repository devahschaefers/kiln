# Folio: performance

Measured 2026-12-08 on lemonstuff (Linux, Xvfb on :96, NVIDIA Vulkan, release build), with the
corpus in `~/Dev/.worktrees/pdf-spike/corpus/`. Window 960×1040, scale 1 unless noted.
Reproduce with `script/bench-open`, `script/bench-scroll`, `script/bench-engine`,
`script/check-watchdog`.

## Open (ms to the first page sharp on screen; median of 5 runs)

| file | cold | of it, GPUI window | warm (handoff) | budget cold < 300 / warm < 100 |
|---|---|---|---|---|
| spec.pdf | 315 | 294 | 88 | cold ✗ (window), warm ✓ |
| paper.pdf | 321 | 299 | 77 | cold ✗ (window), warm ✓ |
| images.pdf | 305 | 284 | 62 | cold ✗ (window), warm ✓ |
| huge.pdf | 353 | 330 | 160 | cold ✗ (window), warm ✗ (pdfium parse) |
| scan.pdf | 315 | 294 | 247 | ✗ / ✗ (JPEG 2000 decode) |
| map.pdf | 830 | 290 | 757 | ✗ / ✗ (600 ms page parse) |

M2 run. Folio's own share of a cold open (everything but creating GPUI's window) is 19–23 ms
for every file but map.pdf, with the store opened on a thread meanwhile (on the main thread it
cost up to 125 ms on a spinning disk). On a hand-off, Folio's work between the request and
asking for the first page is ~1 ms (saving the old place 0.1 ms, looking the new file up in
the store 0.5–1.5 ms); the rest is pdfium's parse (huge.pdf: 60–140 ms) and the first render.
Warm opens vary ±15 ms between runs (spec.pdf: 70–95 ms; pre-M2 run: 74). Two M2 costs were
found and removed: the outline was asked for at once and raced the first page (huge.pdf's
first sharp page took 30 ms to come back instead of 16), and every ninth hand-off paid a
130 ms WAL checkpoint on the main thread (see DECISIONS.md, M2).

The window's share varies by ±50 ms between identical runs on this machine
(284–399 ms in three traced runs of the same file); in the M1 run it was 278–319 ms. Scale 2
(M1 run, 3 runs), cold / window / warm: spec 338/317/118, paper 325/304/113, images 319/301/102,
huge 361/339/207, scan 712/360/728, map 1223/337/1111.

## Outline (folio-engine-probe outline)

| file | entries | read |
|---|---|---|
| huge.pdf | 4,106 | 1,579–1,636 ms |
| spec.pdf | 823 | 64 ms |
| paper.pdf | 52 | 4–6 ms |

Read in 6 ms slices between render jobs, so a render waits at most one slice behind it.

## Scrolling (bench-scroll)

Flings step the scroll once per frame and stop dead (no deceleration, the hardest case for
"sharp after settling"); gap statistics come from the fling's own frames only.

| scenario | pages | dropped | gap p95 / max ms | blank frames | lands on | settle → sharp |
|---|---|---|---|---|---|---|
| warm: huge.pdf 20,000 px/s ↓ | 2146→2214 | 0 | 16.2 / 18.5 | 0 | fresh | 40 ms |
| warm: 20,000 px/s ↑ | 2214→2146 | 0 | 16.1 / 19.1 | 0 | cached | 0 ms |
| warm: 60,000 px/s ↓ | 2146→2248 | 0 | 16.2 / 16.5 | 0 | fresh | 51 ms |
| long: huge.pdf 150,000 px/s ↓, 8 s | 108→1131 | 0 | 16.2 / 18.7 | 0 | fresh | 59 ms |
| long: 150,000 px/s ↑, 8 s | 1131→110 | 0 | 16.2 / 18.8 | 0 | fresh | 36 ms |
| zoomed: spec.pdf at 400 % (tiles), 3,000 px/s | 3→4 | 0 | 16.2 / 23.1 | 0 | fresh | 33 ms |
| zoomed: spec.pdf at 400 %, −4,000 px/s | 4→3 | 0 | 16.1 / 16.2 | 0 | fresh | 40 ms |
| zoomed: map.pdf at 800 %, 3,000 px/s | 1 | 0 | 16.1 / 17.8 | 0 | fresh | 58 ms |
| early: huge.pdf flung as page 1 turns sharp, 20,000 px/s, 2 s | 1→35 | 0 | 16.2 / 16.4 | 0 | fresh | 42 ms |
| early, outline panel open: 20,000 px/s, 3 s | 1→70 | 0 | 16.5 / 17.2 | 0 | fresh | 54 ms |
| sidebar open: huge.pdf 20,000 px/s ↓ | 2146→2238 | 0 | 16.7 / 17.8 | 0 | fresh | 37 ms |
| sidebar open: 20,000 px/s ↑ | 2238→2146 | 0 | 16.2 / 16.5 | 0 | cached | 0 ms |
| sidebar open: 60,000 px/s ↓ | 2146→2284 | 0 | 16.4 / 16.6 | 0 | fresh | 41 ms |
| sidebar open: 150,000 px/s ↓, 8 s | 108→1480 | 0 | 16.2 / 18.2 | 0 | fresh | 32 ms |
| sidebar open: 150,000 px/s ↑, 8 s | 1480→107 | 0 | 16.2 / 16.8 | 0 | fresh | 32 ms |
| sidebar slides out / in | — | 0 / 0 | 16.0 / 16.3, 16.1 / 16.1 | 0 | — | 8 / 4 ms |
| Ask panel open, an answer streaming: huge.pdf 20,000 px/s ↓ (3 runs) | 2146→2264 | 0, 0, 0 | 17 / 18.3–19.2 | 0 | fresh | 33–52 ms |
| Ask, streaming: 20,000 px/s ↑ | 2264→2146 | 0, 0, 0 | 17 / 17.0–17.5 | 0 | cached | 0 ms |
| Ask, streaming: 60,000 px/s ↓ | 2146→2323 | 0, 0, 0 | 17 / 17.0–17.9 | 0 | fresh | 35–53 ms |
| Ask, streaming: 150,000 px/s ↓, 8 s | 108→1880 | 0, 0, 0 | 17 / 18.6–18.8 | 1, 1, 1 | fresh | 32–52 ms |
| Ask, streaming: 150,000 px/s ↑, 8 s | 1880→108 | 0, 0, 0 | 17 / 16.6–17.9 | 0 | fresh | 36–47 ms |

M3 round. "Lands on" splits the sharp times honestly: **fresh** means at least one page in view
had never been drawn sharp in the current look when the fling stopped, so the time includes
rendering it (32–59 ms, median 40); **cached** means every page in view already had its sharp
picture (0 ms, nothing to wait for). Earlier tables mixed the two. The two worst fresh landings
(long ↓ 59 ms, map.pdf 58 ms) are a little over the ~50 ms aim; map.pdf's tiles take ~0.6 s each
from scratch, so 58 ms there means its tiles were already rendering from the slow pass.

The early scenario is the verifier's case (L-2): a fling the moment huge.pdf's first page is
sharp, while its 4,106-entry outline, links and previews are still arriving. Plain, it drops
none (the outline and links are asked for once the first page is sharp, not raced against it).
With the outline panel open it used to drop 1 frame every run (a 27 ms gap ~20 ms after the
outline arrived): the list's first layout shapes the text of ~35 rows, ~10 ms on the main thread,
all inside GPUI's layout and paint (our render() and event handling take < 2 ms, measured).
The panel now says "Reading the outline…" until the view has been still for 150 ms and lays
the list out then; 0 dropped in 5 of 5 runs.

The sidebar scenario opens the thumbnail sidebar first, so its flings also scroll the
panel and keep its thumbnails' previews. At 150,000 px/s (170 pages a second) 0–2 frames per
run show a page still blank (three runs: 0, 1, 2); none drop. Sliding the panel takes 13–15
frames and drops none; the pages are sharp 4–27 ms after it stops.

The ask scenario (M4) flings with the Ask panel open (384 pt, so the pages are narrower and
more of them are in view) while a long answer streams into it from script/mock-openai
(about 20 words a second; 9,500 characters by the end). It drops none. The two blank frames in
the fast fling down didn't come back in four more runs of the same fling (0 each, streaming or
not). The first version dropped frames, and more as the answer grew (51 in the last fling;
a finished 39,000-character answer: 96 and 250): GPUI laid out and painted the whole thread on
every frame, though Folio's own frame work stayed under 1.5 ms. The thread is now a cached
view, redrawn only when it changes (DECISIONS, M4). Streaming adds ~0.7 ms of frame CPU (p50
1.2–1.6 ms against 0.6–0.8 ms without the panel).

VERIFY-M4 still saw 0–6 dropped frames in the 150,000 px/s flings while the answer streamed.
Here, before this round: 1–7 per fast fling. The same flings with no answer streaming: 0. Each
streamed token re-parsed the whole answer (`set_text`), and its new words faded in, redrawing
the thread every frame. New words now reach the view at most every 120 ms, and wait while the
pages are flung (they catch up as it slows). Three runs: 0 dropped in every fling, max gap
≤ 19.2 ms. The one blank frame in the fast fling down is the preview window being outrun, as
without the panel.

The long flings cross ~1,000 pages each way, well past the ±500-page preview window, so most
pages are met for the first time mid-fling. Before this round they dropped 12–16 frames on the
way up (sharp pages uploaded after they had left the view); now flings faster than 20 view
heights a second ask for previews only. Tiled views used to stay blurry after a fast scroll
stopped (nothing redrew to ask for the tiles); the wake timer now asks within ~35 ms of the
last movement.

| pinch (huge.pdf) | dropped | blank | sharp after the gesture |
|---|---|---|---|
| 2.5× over 500 ms | 0 | 0 | 173 ms |
| 0.4× over 500 ms | 1 | 0 | 162 ms |

"Sharp after" includes the 160 ms a scripted pinch waits for the gesture to settle; a real
trackpad pinch reports its end, which ends that wait at once.

Scale 2 on Xvfb drops frames during flings because the X server's software present of a 4 MP
frame takes longer than a frame (CPU per frame stays ~1 ms); see DECISIONS.md.

## M5: motion and the new modes (bench-scroll motion; release, scale 1, nvidia)

Each of M5's animations is timed from the action until it has stopped and its crossfades are
done; gaps count only frames drawn while something moved. Eight runs of the scenario:

| motion (paper.pdf) | ms to still | frames | dropped | gap p95 / max ms |
|---|---|---|---|---|
| zoom step in / out (190 ms, log-space) | 410–420 | 14–18 | 0 | 16.2–16.4 / ≤ 16.4 |
| Fit Page, Fit Width (animated) | 400–420 | 13–15 | 0 | 16.3–17.1 / ≤ 17.1 |
| glide to page 9 (near) | 640 | 27 | 0 | 16.2 / 16.3 |
| glide to page 60 (far: cut, then glide) | 640 | 27 | 0 | 16.1 / 16.2 |
| Back, twice (glides) | 640 | 27 | 0 | 16.2 / 16.4 |
| single-page turn (slide + crossfade) | 375–383 | 11–22 | 0 (7 runs), 2 (1 run, the third turn) | 16.3 / 17.6 (47.7 in that run) |

"ms to still" includes the 140 ms crossfade and 60 ms of margin after the last movement. The
one run with drops is written down rather than explained away: a 48 ms frame as the third turn's
page arrived sharp. It didn't recur in seven runs since.

The M4 scenarios were run again with all of M5 in (the crossfade layers, the page indicator, the
scrubber, the toolbar):
- warm, long, zoomed, early and early-outline: 0 dropped, 0 blank. Same as M4.
- sidebar and ask: 0 dropped. In the full run they dropped 4+4 and 6 in the 150,000 px/s
  flings, but another agent's `cargo clippy --workspace` was running (load average ~6). Run
  again on a quieter machine: 0 and 0, one blank frame in the Ask fling, as in M4.
- pinch: 0.4× over 500 ms drops 1, exactly as in M4 (2.5×: 0).

Open (bench-open, same machine, load average ~4), cold / of it window / warm in ms:

| file | cold | GPUI window | warm |
|---|---|---|---|
| spec.pdf | 341 | 319 | 82 |
| paper.pdf | 319 | 301 | 85 |
| images.pdf | 342 | 318 | 62 |
| map.pdf | 894 | 333 | 783 |
| huge.pdf | 329 | 303 | 166 |
| scan.pdf | 346 | 323 | 294 |

Folio's own share of a cold open (cold minus the window) is 19–26 ms, as in M2. That includes
reading the document's title from its metadata. Warm opens are within M2's run-to-run spread,
except scan.pdf (294 vs 247): its first page is a JPEG 2000 decode whose time swings with the
machine's load.

bench-find was checked against the build just before M5 (9d5959e), interleaved on the same
machine: huge.pdf indexed whole in 6.0–6.8 s (M5) against 5.8–7.0 s (before), first match
124–248 against 131–203 ms. paper.pdf indexed whole in 0.93–1.06 s both. So M5 changed nothing
here. Both are slower than the M3 table below (4.9–5.5 s), which was measured on a quieter
machine: today other agents' builds kept the load average at 3–6.

## Find (bench-find; 3 runs, release, scale 1, nvidia)

The index reads each page's text in two workers (a page after each render, and freely when
idle), from the reader's page on, in chunks of 4, 8, 16 then 32 pages. Matches stream in as
pages arrive; pages already read are searched in the background in batches of 192.

| scenario | what | result |
|---|---|---|
| huge (5,364 pages), find "interrupt" from p. 1,610 as the index starts | first match found | 116 / 119 / 132 ms |
| | read by 300 ms | 122–138 pages |
| | fling 20,000 px/s × 3 s while the index reads | 0 dropped (3 × 190 frames), gap p95 16.3 ms, max 18.6–22.6 ms, sharp 41–45 ms after landing (fresh) |
| | every page searched | 4.90 / 4.95 / 5.08 s, 4,617 matches |
| typing (a letter every 80 ms, each restarts the search) | first match after the last letter | 0.2–13.7 ms |
| | fling after | 0 dropped, gap p95 16.3 ms, sharp 31–55 ms |
| | every page searched | 4.26–4.36 s |
| paper (73 pages), "cosmic microwave background" from p. 5 | first match | 554–624 ms: the next one is 60 pages on (p. 65); paper's pages cost ~9–14 ms each to read |
| | every page searched | 849–891 ms, 22 matches |
| paper, "the", then whole words | first match; whole words re-searched | 4–10 ms; 5,120 → 4,362 in 12–16 ms |
| paper, "Planck", then match case | first match; case re-searched | 5 ms; 872 → 869 in 6–7 ms |
| scan (142 pages, OCR layer; 9 pages have no text) | "the"; nonsense | 2,049 matches, index 2.1–2.3 s; 0 and "No matches" 2–7 ms after it |

After the M3 verification fixes (words clustered per line, tables, hyphen rules): the index
reads huge.pdf at ~1,030 pages/s in folio-engine-probe (was ~1,180, ~10 % slower) and 1,573/s
in a later warm run; huge "interrupt": first match found 117 ms, first shown 427 ms (the
current match waits until every page before it has been searched), every page searched 5.5 s,
4,621 matches, fling 0 dropped; typing: shown 8.6 ms after the last letter; paper phrase: found
631 ms, shown 894 ms. "χ2" on paper.pdf: 61 matches (was 0; pdftotext 59).

Before the index shared workers with renders (it read only when a worker's queue was empty),
huge's first match took 536 ms: preview prefetch around the reader held it up.

Copying (check-text): a paragraph 0.1 ms; ⌘A on paper (429,430 characters, through the
index) 973 ms from cold.

## Watchdog (check-watchdog)

Every worker is stopped (SIGSTOP) with requests in flight, the view jumps so they are cancelled,
and the app is left idle for 2.5 s: all 4 workers were killed 1.5 s in and restarted, and the
page went sharp before the workers were continued. Before this round nothing happened until
something redrew.

## Engine alone (bench-engine, 4 workers, sharp = 2048 px wide; M1 run)

| file | open → page 1 | previews/s | sharp p50 / p95 |
|---|---|---|---|
| paper.pdf | 102 ms | 169 | 38 / 127 ms |
| images.pdf | 48 ms | 343 | 33 / 41 ms |
| huge.pdf | 155 ms | 2 163 | 22 / 34 ms |
| scan.pdf | 560 ms | 99 | 344 / 552 ms |
| map.pdf | 1 209 ms | 1.6 | 1 184 ms |
