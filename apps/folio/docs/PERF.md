# Folio: M1 performance

Measured 2026-12-08 on lemonstuff (Linux, Xvfb on :96, NVIDIA Vulkan, release build), with the
corpus in `~/Dev/.worktrees/pdf-spike/corpus/`. Window 960×1040, scale 1 unless noted.
Reproduce with `script/bench-open`, `script/bench-scroll`, `script/bench-engine`.

## Open (ms to the first page sharp on screen; median of 5 runs)

| file | cold | of it, GPUI window | warm (handoff) | budget cold < 300 / warm < 100 |
|---|---|---|---|---|
| spec.pdf | 323 | 312 | 73 | cold ✗ (window), warm ✓ |
| paper.pdf | 288 | 278 | 76 | ✓ / ✓ |
| images.pdf | 292 | 280 | 55 | ✓ / ✓ |
| huge.pdf | 328 | 319 | 150 | cold ✗ (window), warm ✗ (pdfium parse) |
| scan.pdf | 302 | 290 | 284 | cold ≈, warm ✗ (JPEG 2000 decode) |
| map.pdf | 855 | 291 | 744 | ✗ / ✗ (600 ms page parse) |

Scale 2 (3 runs), cold / window / warm: spec 338/317/118, paper 325/304/113, images 319/301/102,
huge 361/339/207, scan 712/360/728, map 1223/337/1111.

## Scrolling huge.pdf (bench-scroll)

| | scale 1 | scale 2 |
|---|---|---|
| fling 20 000 px/s: dropped, gap p50/p95 | 0, 16.0/16.3 | 76, 17.9/… |
| fling −20 000 px/s | 0, 16.0/16.8 | 145, 32/… |
| fling 60 000 px/s | 0, 16.0/16.5 | 71, 35.8/… |
| blank frames in all flings | 0 | 0 |
| settle → sharp | 0 / 0 / 4.1 ms | 0–4.2 ms |
| pinch 2.5× (500 ms): dropped, sharp after the gesture | 0, 189 ms | 16, 260 ms |
| pinch 0.4× (500 ms) | 1, 177 ms | 15, 197 ms |

"Sharp after" includes the 160 ms settle wait that a dev pinch gets (a real trackpad pinch
reports its end, so that wait goes away).

## Engine alone (bench-engine, 4 workers, sharp = 2048 px wide)

| file | open → page 1 | previews/s | sharp p50 / p95 |
|---|---|---|---|
| paper.pdf | 102 ms | 169 | 38 / 127 ms |
| images.pdf | 48 ms | 343 | 33 / 41 ms |
| huge.pdf | 155 ms | 2 163 | 22 / 34 ms |
| scan.pdf | 560 ms | 99 | 344 / 552 ms |
| map.pdf | 1 209 ms | 1.6 | 1 184 ms |
