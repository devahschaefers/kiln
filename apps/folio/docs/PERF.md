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

| scenario | pages | dropped | gap p95 / max ms | blank frames | settle → sharp |
|---|---|---|---|---|---|
| warm: huge.pdf 20,000 px/s ↓ | 2146→2214 | 0 | 16.2 / 18.2 | 0 | 32 ms |
| warm: 20,000 px/s ↑ | 2214→2146 | 0 | 16.2 / 19.1 | 0 | 0 ms |
| warm: 60,000 px/s ↓ | 2146→2248 | 0 | 16.2 / 16.5 | 0 | 51 ms |
| long: huge.pdf 150,000 px/s ↓, 8 s | 108→1130 | 0 | 16.2 / 18.7 | 0 | 44 ms |
| long: 150,000 px/s ↑, 8 s | 1130→107 | 0 | 16.1 / 19.9 | 0 | 48 ms |
| zoomed: spec.pdf at 400 % (tiles), 3,000 px/s | 3→4 | 0 | 16.1 / 20.6 | 0 | 40 ms |
| zoomed: spec.pdf at 400 %, −4,000 px/s | 4→3 | 0 | 16.2 / 16.2 | 0 | 30 ms |
| zoomed: map.pdf at 800 %, 3,000 px/s | 1 | 0 | 16.1 / 16.4 | 0 | 56 ms |
| sidebar open: huge.pdf 20,000 px/s ↓ | 2146→2238 | 0 | 16.7 / 18.2 | 0 | 32 ms |
| sidebar open: 20,000 px/s ↑ | 2238→2146 | 0 | 16.4 / 17.4 | 0 | 0 ms |
| sidebar open: 60,000 px/s ↓ | 2146→2283 | 0 | 16.4 / 16.5 | 0 | 36 ms |
| sidebar open: 150,000 px/s ↓, 8 s | 108→1481 | 0 | 16.2 / 18.8 | 2 | 32 ms |
| sidebar open: 150,000 px/s ↑, 8 s | 1481→108 | 0 | 16.2 / 16.6 | 0 | 32 ms |
| sidebar slides out / in | — | 0 / 0 | 16.0 / 16.3, 16.4 / 16.4 | 0 | 19 / 4 ms |

M2 run. The sidebar scenario opens the thumbnail sidebar first, so its flings also scroll the
panel and keep its thumbnails' previews. At 150,000 px/s (170 pages a second) 0–2 frames per
run show a page still blank (three runs: 0, 1, 2); none drop. Sliding the panel takes 13–15
frames and drops none; the pages are sharp 4–27 ms after it stops.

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
