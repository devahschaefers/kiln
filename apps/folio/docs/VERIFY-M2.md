# Folio M1 fixes + M2 (Navigation): independent verification

Verified 2026-12-08 on lemonstuff, branch `folio` (`8f871a4..d59baf4`), against SPEC §2, §4 (M2)
and §5. Release build, Xvfb `:96` (render.sh), NVIDIA Vulkan, scale 1, 960×1040, corpus only,
throwaway stores/HOME/XDG dirs. I drove the app with xdotool (clicks, keys, wheel, mouse
buttons 8/9) as well as the builder's scripts. Screenshots: `docs/shots/verify-m2/`.

## Verdict: pass with fixes

M2 is functionally complete. Navigation, restore and recents all work by real input, and §2
performance holds with the sidebar open. Two medium bugs should be fixed before M3:
- a non-UTF-8 file name still crashes the app at launch (M1 #9 isn't really fixed);
- every store write blocks the UI thread for up to 5 s when the database is locked.

The lows can ride with M3.

## Build hygiene

- Build ok. `cargo test --workspace`: **94 passed, 0 failed** (folio 20, folio-core 55,
  folio-engine 12, pool 7, against real workers). `cargo clippy --workspace --all-targets`:
  **0 warnings**.
- `crates/` unchanged vs `main` (0 diff lines). `AGENTS.md` and `tools/` are unchanged since
  VERIFY-M1.
- Inter 4.1 is bundled with its SIL OFL licence (`assets/fonts/Inter-LICENSE.txt`). No secrets,
  stores or PDFs are committed. The largest files are the builder's M2 PNGs (0.6–0.9 MB each),
  which are big but harmless.

## VERIFY-M1 findings

| # | Verdict | How I checked |
|---|---|---|
| 1 tiles after a fast scroll | **Fixed** | `zoomed-map` (800 %, 3,000 px/s): settle→sharp 48/56 ms. A real 50-tick wheel burst at 800 %: the frame differs from the final one by 260 px about 0.2 s later and is identical at 0.7 s. |
| 2 idle watchdog | **Fixed** | `check-watchdog` passes (4 stuck workers killed while idle). My own run: external SIGSTOP of all workers, then End, then Ctrl G 300, then no input. The 2 workers holding requests were killed and page 300 went sharp. |
| 3 hand-off socket | **Fixed** | A same-uid squatter pre-bound the exact socket path. The first Folio unlinked it and bound its own, the squatter received nothing, and the hand-off took 28 ms. With the owner SIGSTOPped, a second launch timed out (1 s) and opened the file itself. After a `kill -9`, the stale socket file was replaced on the next start. Different uid (no second user available, so by reading the code): the socket sits in a checked 0700, uid-owned, non-symlink folder, and both ends check `SO_PEERCRED`. A foreign pre-made `/tmp/folio-<uid>` only disables hand-off. FNV name. |
| 4 6 px sliver | **Fixed** | Ctrl G 40 shows a desk gap above the page. Fit Page centres the page with no neighbours. |
| 5 retry | **Fixed** | `kill -9` of all workers twice during map.pdf's first render: 8 respawns, then sharp. Given-up tiles only count as "done". |
| 6–8, 10, 11 | **Fixed** | Bad bitmap size drops the worker (`pool.rs:265`). Per-id in-flight set. `PDEATHSIG` set in `pre_exec`. The fling gap counter starts at the fling. Docs corrected. |
| 9 non-UTF-8 names | **Not fixed** | The engine, hand-off and store carry bytes (unit and pool tests). But `folio "café ü.pdf"` with a Latin-1 byte panics in `std::env::args()` before anything opens, and so does a second launch (see M-1). |

## Findings (by severity)

| # | Sev | Where | Finding |
|---|---|---|---|
| M-1 | **Med** | `main.rs:49` | `std::env::args()` panics on any non-UTF-8 argument, so a file manager opening such a file crashes Folio, first launch or hand-off. The M1 bytes plumbing is unreachable from the CLI. Use `args_os()`. |
| M-2 | **Med** | `app.rs:226,512,571,620,633`, `store.rs:176` | **All store writes run synchronously on the UI thread** with kiln-sqlite's 5 s busy timeout. Repro: another process holds `BEGIN EXCLUSIVE` on `folio.sqlite`. Ctrl D froze the UI until "database is locked", a place save took 3,533 ms, and Ctrl Q took 9.9 s to exit. In normal use a save costs 0.1–14 ms. Fix: a writer thread or channel, or a ~50 ms busy timeout on the main connection. (The task brief's "write path off the main thread" is not met.) |
| L-1 | Low | `store.rs:232–253` | Identity matching makes duplicate rows. (a) The "copy" branch wins over "edited in place". Repro: d.pdf (spec.pdf at page 150) is overwritten with paper.pdf's bytes, which another row already holds. It reopened at the *other* file's page 30, and a second `d.pdf` row was added. The start screen now shows two d.pdf cards, one "756 pages" for a 73-page file (`recents-stale-duplicate.png`). (b) The "moved" branch sets `path` without checking for an existing row at that path, so `mv new.pdf old.pdf` leaves a stale card. |
| L-2 | Low | open path | **A fling started right after huge.pdf's first sharp page drops 2–3 frames** (gaps 30–54 ms, 5/5 runs, with or without the sidebar). After `wait:600` it drops 0. Every bench scenario waits ≥300 ms plus a jump before flinging, so this window is never measured. The cause isn't pinned down: sizes, links or outline arriving. |
| L-3 | Low | `app.rs:1248` | The recents "forget" button is an empty circle: the `icons/x.svg` asset doesn't exist (log: `could not find asset`). |
| L-4 | Low | `app.rs:857–866`, `pdfium.rs:157` | The scheme allow-list holds (`javascript:`, `file:` and `-o…` are refused; `HTTP://` and leading spaces are accepted). There is no injection: one argv, no shell. But URIs reach `xdg-open` unnormalised: an embedded newline, spaces and backticks pass verbatim, and so does `mailto:?attach=/etc/passwd` (some mail clients honour `attach`). Parse with `url`, reject control characters, drop `attach`. Refused links still show a pointer and their address, and clicking them does nothing silently. |
| L-5 | Low | `app.rs:276–285` | A corrupt or unreadable store (random bytes, a truncated header, a future schema) means Folio silently remembers nothing on every launch. There is no move-aside and recreate, and no notice. Ctrl D says nothing either. |
| N | Nit | — | Socket files stay in `$XDG_RUNTIME_DIR/folio` after a clean quit. After an outline jump to a heading near a page's foot, the indicator, outline and thumbnails show the *next* page (5.4 on p. 25 reads "26"). |

Checked and fine:
- History: browser semantics, and jumps within ¼ page merge. Ctrl [/], Alt ←/→ and mouse buttons 8/9 all work. History is per document.
- Migrations: v1→v2 is tested, kiln-sqlite is bundled, and the thumbnail split works.
- The WAL checkpoint is on a thread.
- Content key: FNV over length plus 2×64 KB, `{hash}-{len}`.
- Pruning (500 docs, 48 pictures) keeps bookmarked docs.
- Moved, copied, edited-in-place (+6 bytes) and shrunk-in-place (756 pp to 73 pp, clamped to 73) all behave as designed, apart from L-1.
- Idle: 0.67 % CPU over 30 s with huge.pdf and the outline open (app plus 4 workers).
- Wake-ups: ~175/s on two GPUI threads, the same on the empty start screen, so that's the GPUI/Xvfb baseline. Folio's deadline timer adds nothing measurable.
- No orphaned workers after `kill -9` of the app, SIGSTOP/CONT, or any quit.

## Benches (mine; 3 scroll runs, 5 open runs) vs PERF.md

| measure | mine | PERF.md | Δ |
|---|---|---|---|
| cold spec / paper / images | 320 / 307 / 309 | 315 / 321 / 305 | ≈ |
| cold huge / scan / map | 355 / 341 / 837 | 353 / 315 / 830 | ≈ / +8 % / ≈ |
| warm spec / paper / images | 85 / 78 / 59 | 88 / 77 / 62 | ≈ |
| warm huge / scan / map | 161 / 267 / 741 | 160 / 247 / 757 | ≈ / +8 % / ≈ |
| warm flings 20k↓ / 20k↑ / 60k: dropped, blank | 0 / 0 / 0, 0 | 0, 0 | ok |
| settle→sharp 20k↓ / 60k | 41–51 / 51–56 ms | 32 / 51 | **+28–59 %** / ≈ |
| long 150k ↓↑ (108↔1130): dropped, blank, settle | 0, 0, 31–44 ms | 0, 0, 44–48 | ok |
| zoomed spec 400 % / map 800 %: settle | 29–41 / 48–56 ms | 30–40 / 56 | ok |
| sidebar 20k / 60k / 150k↑: dropped | 0 / 0 / 0 | 0 | ok |
| sidebar 150k↓: dropped, blank | 0–1, 0–2 | 0, 0–2 | ok |
| sidebar slide out / in: dropped, sharp | 0, 8–26 / 0–4 ms | 0, 19 / 4 | ok |
| pinch 2.5× / 0.4×: dropped, sharp | 0, 173–201 / 1–2, 158–165 ms | 0, 173 / 1, 162 | ok |
| check-nav (paper, spec) | 9/9 ok each | pass | ok |

One metric is >30 % off: the warm 20k↓ settle runs 41–51 ms against 32, still around the 50 ms
budget.

What flatters the numbers:
- **"Settle 0 ms" on the up-flings** comes from warm ground: those pages are already sharp in
  the cache.
- **Flings never start near open**: see L-2.
- Flings still step once per frame from `render()` and stop dead. My real wheel bursts (800 %
  map, huge.pdf) agree with the scripted results.
- **The open bench uses an empty store per launch**, so recents and place lookups are measured
  on 1 row. The store's queries are indexed, so I don't expect much difference.

## Functional (driven by xdotool on :96)

| Feature | Result |
|---|---|
| Recents with pictures, click to open | ok. Opens at the saved place. "Not found" cards are greyed. Forget icon missing (L-3). |
| Thumbnails | ok. Virtualised (visible range ±2). Track the current page while scrolling. A click jumps and is recorded in history. |
| Outline | ok. A click lands on the heading. huge.pdf's 4,106 entries arrive in ~1.6 s ("Reading the outline…"), top level collapsed. Expanding and wheeling through it showed no visible stall. |
| Links, internal | ok. Hover shows "Go to page 67"; the click jumps. |
| Links, external | ok. One argv to `xdg-open` (a fake one on PATH). Scheme filter holds. See L-4. |
| Back / forward | ok. Ctrl [/], Alt ←/→, mouse buttons 8/9. |
| Restore across restarts | ok. Page, offset, zoom (incl. 150 % free), panel and night were pixel-identical after relaunch. |
| Moved / copied / edited / shrunk | ok, except L-1. |
| Bookmarks | ok. Ctrl D shows a toast, the sidebar list is labelled by outline section, there's a ribbon on the page, and they persist. |
| Dark chrome | ok via `FOLIO_APPEARANCE=dark`. Pages stay paper. |
| Night mode | ok. Ctrl Shift N; persisted as a setting. |
| Idle timer | ok (see above). |

## UX against "better than Preview"

1. **Outline rows are hard-clipped** at the fixed ~230 px panel. Titles are cut mid-word with
   no ellipsis, the page numbers of long rows vanish, and the panel can't be resized
   (`outline.png`, `dark-outline-hover.png`). Preview's sidebar resizes and wraps.
2. Thumbnails and outline have **no scrollbar**. Reaching page 4,000 of huge.pdf's thumbnails
   means wheeling.
3. **Links have no hover mark on the page.** Only the pointer and a chip in the bottom-left
   corner show them, far from the link (`link-hover.png`).
4. **Night mode is a grey veil.** Pages turn mid-grey at reduced contrast while the sidebar
   and toolbar stay bright light (`night-bookmarks.png`). It reads as a dimmer, not a night
   mode. Pair it with dark chrome at least; ideally invert.
5. Recents:
   - five cards leave a lone orphan on a second row;
   - the forget button is blank;
   - the path tooltip covers the neighbouring card (`recent-missing-hover.png`);
   - the 192 px pictures look soft at 2×;
   - there's no Open Recent menu.
6. Dark: "Choose a File…" (white on light blue) is about 2.5:1 contrast.
7. No back/forward or bookmark buttons in the toolbar. These features are keyboard- and
   sidebar-only, so hard to discover.

## Scope (M2)

Present: everything in §4 M2.

Gaps:
- Documented in DECISIONS: no page labels; outline shows titles only; no Open Recent menu;
  Fit Page is restored without refitting.
- Ctrl O and drag-and-drop are still unverified (no portal on Xvfb).
- Pinch is exercised only by the dev step.
- §2 cold (GPUI window) and heavy-file warm budgets remain unmet, as documented.
