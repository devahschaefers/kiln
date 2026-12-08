# Folio M0+M1: independent verification

Verified 2026-12-08 on lemonstuff, branch `folio` (`ef62e43..4506505`), against SPEC §2–§5.
Renders on `:96` (`tools/linux-render`, nvidia Vulkan, real clock), benches with the builder's
`script/bench-*` (release, scale 1, 960×1040), corpus only. Screenshots: `docs/shots/verify-m1/`.

## Verdict: pass with fixes

The engine, pipeline and caches are solid and the §2 numbers reproduce within ~10 %. One
high-severity bug has to be fixed before M2 builds on top of it: a zoomed-in (tiled) view can stay
blurry indefinitely after a fast scroll. Fix that, the timer-less watchdog and the hand-off
socket, then M2 can build on this.

## Build hygiene

- `cargo build` ok; `cargo test --workspace`: **53 passed, 0 failed** (folio 4, folio-core 34,
  folio-engine 11, pool integration 4, against real workers); `cargo clippy --workspace
  --all-targets`: **0 warnings**.
- `crates/` unchanged vs `main`. `AGENTS.md`: intro paragraph only.
- `render.sh`: purely additive (a `folio` case in `app_env`/`check_wt`, the app regexes, comments);
  the Flint/Markify paths are byte-identical, `bash -n` clean. I did not run a Flint/Markify render
  (not needed for an additive diff).
- No binaries or secrets committed; `vendor/` (pdfium) is gitignored; the largest file is a 384 KB
  PNG. Housekeeping, not this branch: `~/Dev/.kiln-target` is 31 GB (AGENTS limit 25 GB).

## Findings (by severity)

| # | Sev | Where | Finding |
|---|---|---|---|
| 1 | **High** | `viewer.rs:472`, `scheduler.rs:292`, `app.rs:670` | **Tiles never arrive after a fast scroll stops.** While `fast` (velocity > 2500 px/s) the planner asks for no tiles. Velocity decays to 0 100 ms after the last movement, but nothing redraws or pumps then (idle app, no events), so tiles are never requested. Repro: `map.pdf`, `zoom:800`, `fling:3000:2` → "not sharp after 15 s" *and* 20 s more; toggling the HUD (any redraw) made it sharp within 1 s. Hits any tiled view (zoom ≥ ~250 % on letter pages) after a scrollbar-thumb fling, or after a trackpad scroll that stops without lifting the fingers. Full-page views escape it only because fast mode still asks for sharp full pages. Fix: a timer like the zoom `settle_timer` that pumps once velocity drops below the fling threshold. |
| 2 | Med | `viewer.rs:721-746` | **The watchdog only runs inside `pump()`**, i.e. on worker events or redraws. A hung worker (pdfium loop, SIGSTOP) is never killed while the user is idle, and its requests stay "in flight" (`have()` true), so they're never re-asked. Repro: SIGSTOP all workers for 3 s just after zoom changes that cancel requests: no "stuck" kill. Needs a periodic tick while flights are outstanding. |
| 3 | Med | `handoff.rs:66-82, 136` | **The hand-off socket can be squatted, and nothing checks who connects.** Abstract sockets have no file permissions: any local user can (a) connect and make the owner's Folio open any path, and (b) bind the deterministic name first. Repro: a Python listener bound `@folio-<hash>`. The real first Folio logged "can't listen … Address already in use" and ran without hand-offs. A second launch then handed `open - …/paper.pdf` to the squatter and exited 0, so the file never opened. Fix: check `SO_PEERCRED` uid on accept and verify the listener's uid before handing off, or use a filesystem socket in the 0700 `$XDG_RUNTIME_DIR/folio`. Also `DefaultHasher` output isn't stable across Rust releases, so two builds won't find each other. A stale socket is no problem (abstract names vanish with the process; the lock is advisory). |
| 4 | Low | `viewer.rs:463, 265` | Go-to-page and Fit Page leave a **6 px sliver of the previous page** under the toolbar (`pad_y` 20 > `gap` 14). Fit Page also shows the next page's top edge; it neither isolates nor centres the page (see `spec-fitpage.png`). |
| 5 | Low | `viewer.rs:33,495` | `failures` is never cleared: a key that failed twice (including a worker killed mid-render) is never re-asked for the session, and a preview failure marks the page "broken" for good. `all_sharp`/`first_page_sharp` also count failed tiles as sharp. |
| 6 | Low | `pool.rs:250-256`, `viewer.rs:593` | A `Rendered` whose `w*h*4` exceeds the slot is clamped silently, `Pic::new` then returns `None`, and the request vanishes and is re-asked forever. Only a buggy or compromised worker can trigger it; validate and kill the worker instead. |
| 7 | Low | `engine.rs:154`, `app.rs:211` | `done()` decrements `inflight` for events of a closed document's requests (after `close()`/`open()` reset it), so a worker can briefly hold more than `DEPTH` requests. |
| 8 | Low | `worker.rs:63` | `PR_SET_PDEATHSIG` is set after exec; if the app dies between fork and the prctl, a worker busy loading or rendering outlives it until its next socket read. Set it in `pre_exec`. |
| 9 | Low | `main.rs:101`, `app.rs:225` | Paths go to pdfium via `to_string_lossy`: non-UTF-8 file names fail as "isn't there any more". |
| 10 | Low | `dev.rs:282` | Bench: `seen` starts at 0, so the fling's `gap_*` / `gaps_over_1_5x` include frames from before the fling (the idle `wait:200` gap shows up as `gap_max` ≈ 200 ms). `dropped` is unaffected and is the number to trust. |
| 11 | Nit | `DECISIONS.md` | Says flings ask for "previews only": the code asks for sharp full pages after the previews ahead (which is why settle→sharp is 0 ms). The `document.rs` "leftover file" note is stale (it's gone). `common.sh` says `BENCH_SCALE` defaults to 2; it's 1. |

Checked and fine: frame length cap, tag and trailing-byte checks, slot ownership verified before the
copy, copy-then-free (GPUI never reads shared memory, so no reuse-while-reading race), the worker
writes only slots it claimed, trim punches only free slots, the per-request cancel ring plus
socket `Cancel`, and evictions handed to `drop_image` at the next paint (HUD counts them).
Lifecycle: `kill -9` of a worker → respawned and the document reopened within 1 s, and page 30
then went sharp. `kill -9` of the app during a map.pdf render: all 4 workers were gone within
0.5 s; SIGTERM the same. No orphaned workers at the end of this run. Errors: missing, not-PDF and
password-protected files each get a calm, specific screen. `tricky-truncated` says "doesn't look
like a PDF" (pdfium can't repair it). `tricky-badxref` and `tricky-pagetree` open.

## Reproduction (§2), mine vs PERF.md

| measure | mine | PERF.md | Δ |
|---|---|---|---|
| cold spec / paper / images | 318 / 316 / 313 | 323 / 288 / 292 | −2 % / +10 % / +7 % |
| cold huge / scan / map | 302 / 329 / 836 | 328 / 302 / 855 | −8 % / +9 % / −2 % |
| of it, GPUI window | 292–317 | 278–319 | ≈ |
| warm spec / paper / images | 72 / 80 / 55 | 73 / 76 / 55 | ≈ |
| warm huge / scan / map | 145 / 291 / 736 | 150 / 284 / 744 | ≈ |
| fling ±20k, 60k px/s: dropped (2 runs) | 0,0 / 0,0 / 1,0 | 0 / 0 / 0 | ok |
| blank frames, all flings | 0 | 0 | ok |
| settle → sharp (huge) | 0 / 0 / 0–4.1 ms | 0 / 0 / 4.1 | ok |
| pinch 2.5× / 0.4×: dropped, sharp after | 0, 189–193 / 2, 173 ms | 0, 189 / 1, 177 | ok |

Nothing is more than 30 % off. The cold (< 300) and warm (< 100 for huge/scan/map) misses are real,
and PERF/DECISIONS say so honestly.

My extra runs:
- huge.pdf at 150k px/s for 8 s (996 pages, past the ±500 preview window): 6 dropped, 0 blank.
- huge.pdf at −300k px/s: 6 dropped, 0 blank.
- scan.pdf at 20k: 0 dropped, settle 94 ms. At −60k: 4 dropped (gaps up to 111 ms), settle 136 ms.
- spec/paper flings: 0 dropped, 0 blank.

**What flatters the numbers:**
- (a) The builder's flings cover only 67–100 pages, all inside the preview window that fills at
  ~2 000 previews/s during the 300 ms wait. "Never blank" was therefore shown only on warm
  ground; my 1 000-page runs show it also holds beyond.
- (b) The fling step calls `Viewer::scroll_by` once per frame from inside `render()`. That is the
  trackpad's own call, but it skips GPUI event dispatch, and it stops dead with no deceleration.
- (c) "Settle → sharp 0 ms" is real, but only for huge.pdf's cheap full pages. For tiled views
  the same measurement never completes (finding 1); the bench never scrolls while zoomed.
- (d) "First page sharp" is honest: it is stamped on the frame after the one that drew page 1 at
  exactly the planned device size, from `FOLIO_T0` set just before exec, and the warm figure
  includes the second process's start.
- (e) Only scale 1 meets the frame budget. At 2× the HUD shows ~32 fps mid-fling (Xvfb present;
  documented).

## UX against "better than Preview"

1. Fit Page and go-to-page slivers (finding 4) look like a layout bug at a glance.
2. Pages look flat: the shadow barely separates white from the #e7e6e4 desk, and at fit width the
   page sits 18 px from the window edges. Preview gives more air.
3. The toolbar page number ("12") has no field affordance until clicked. The zoom % label is a
   hidden "go to 100 %" button. On Linux the % reads high (scan.pdf fits at 259 %) because 100 %
   = 96/72 px/pt; fine, but surprising next to Preview.
4. Start screen: the toolbar holds a lone folder icon and no title, a wide empty bar. The "Ctrl O"
   hint is low-contrast and has no keycap frame. Otherwise calm and well composed.
5. HUD: translucent, so page text shows through and collides with the numbers
   (`huge-flinging.png`). Give it an opaque or blurred backdrop.
6. The theme font "Helvetica Neue" (and ".SystemUIFont") is missing on Linux. GPUI warns and
   falls back. Name a Linux fallback.
7. map.pdf: an empty white page frame for ~0.9 s on cold open, with no progress cue. The preview
   arrives after the sharp page.
8. Error screens are good. They could show the path and an "Open Another…"-style recovery for
   truncated files, which pdf.js and Preview partly recover.

## Scope (M0/M1)

Present:
- workspace and crates, theme, shell window, CLI open, single-instance hand-off, empty state
- fetch script, workers and handshake, full pipeline with three tiers and cancellation
- continuous variable-height scroll, fit width / fit page / actual size, zoom keys, Ctrl-scroll
  and pinch handlers with stretch-then-sharp
- page indicator, go to page (Ctrl G or click), HUD (F12), bounded caches, bench scripts, unit
  tests for layout, scheduler, cache, protocol and shm

Gaps / partial:
- **App menu** is the bare app menu: no File/View items (Open, zoom, fit, go to page).
- **Ctrl O dialog and drag-and-drop** have code but are unverified here: Xvfb has no portal, and
  logs show the `org.freedesktop.portal.Desktop` activation timing out, so on a portal-less Linux
  the dialog may silently do nothing. **Pinch** is exercised only by the dev step.
- **"A stuck worker is killed"** holds only while something else redraws (finding 2).
- **§2 cold/warm budgets** are unmet as documented. The cold-open claim needs a macOS measurement.
