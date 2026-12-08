# Folio VERIFY-M2 fixes + M3 (Text): independent verification

Verified 2026-12-08 on lemonstuff, branch `folio` (`bc6fdd9..bc48c2b`), against SPEC §2, §4 (M3)
and §5. Release build, Xvfb `:96`, NVIDIA Vulkan, scale 1, 960×1040, corpus plus crafted probe PDFs
(links, rotation, dense glyphs) in a scratch dir, throwaway HOME/XDG/store/instance dirs. I drove
the app with real XTEST input (xdotool drags, clicks and keys) and read the real CLIPBOARD with
xclip; the builder's dev steps were used only for renders and benches.
Screenshots: `docs/shots/verify-m3/`.

## Verdict: pass with fixes

Every VERIFY-M2 finding is fixed; L-5 is only partly fixed. M3 is complete:
- drag, double and triple click, shift-arrows, ⌘A and copy all work;
- find is incremental, with case and whole-word options, counts, next/previous and a background index;
- §2 holds while the index reads.

Plain prose copies as well as `pdftotext`, often better: it joins split words and lines, and
reads two columns in order. **Text is not yet "better than Preview" on technical documents:**
- stacked sub- and superscripts and fraction bars are scrambled;
- tables come out column by column;
- `χ2` can't be found in the paper that uses it 59 times.

Fix M-1 to M-3 before calling M3 done; none of them blocks M4.

## Build hygiene

- `cargo build --release`: ok.
- `cargo test --workspace`: **143 passed, 0 failed** (folio 25, folio-core 80, folio-engine 31,
  pool 7).
- `cargo clippy --workspace --all-targets`: **0 warnings**.
- `crates/`: 0 diff lines vs `main`. `AGENTS.md` and `tools/`: unchanged since bc6fdd9.
- New dependency: `url`.
- Nothing secret is committed. The largest new files are the builder's M3 PNGs (0.3–1.1 MB).
- `indexpause` and the other dev steps run only from `FOLIO_OPEN` (env). A normal run can't
  reach them.
- Nit: `TextUi::copied` keeps the last copy only for the dev steps, so after ⌘A on huge.pdf a
  normal run holds 13 MB for nothing (`text.rs:233`).

## VERIFY-M2 findings

| # | Verdict | How I checked |
|---|---|---|
| M-1 non-UTF-8 names | **Fixed** | `café ü.pdf` (Latin-1 bytes) at first launch, then `s§cond ÿ.pdf` by hand-off (14 ms). Both opened, no panic, the right title shown. |
| M-2 locked store | **Fixed** | Another process held `BEGIN EXCLUSIVE`. Ctrl D and PageDown responded at once and **Ctrl Q took 292 ms** (it was 9.9 s), with the writes "given up" in the log. With the lock released 3 s later, the bookmark was written by the retry. |
| L-1 duplicate rows | **Fixed** | d.pdf (spec at p. 150) overwritten with paper's bytes kept one row and reopened clamped to p. 73. After `mv new.pdf old.pdf`: one row, new.pdf's place. |
| L-2 early fling | **Fixed** | `bench-scroll early` 5 runs: plain and outline-open, 0 dropped each, gap max ≤ 20.4 ms. |
| L-3 x.svg | **Fixed** | The recents card shows its ×. |
| L-4 links | **Fixed** | A crafted PDF with real clicks and a fake `xdg-open`: newline, U+202E, `user:pw@`, `user@` and `javascript:` were refused, saying why on hover ("Won't open (a name before the host)"). `mailto:?attach=` lost `attach`. `x y\`z` was percent-encoded, one argv. Nits are in L-7. |
| L-5 corrupt store | **Partly** | Random bytes or a truncated header: set aside as `store-unreadable-<ms>.sqlite` (DECISIONS says `folio-unreadable-…`), and a fresh store made. A future schema is left alone and logged. But the notice is a 1.1 s pill, shown **only if a document is open**: on the start screen the reader is told nothing. |
| N socket / UX | **Fixed** | The socket is removed on quit. There's a hover wash on links, a resizable sidebar with scrollbars, ellipsised outline rows, and night mode as a real inversion. |

## Findings (by severity)

| # | Sev | Where | Finding |
|---|---|---|---|
| M-1 | **Med** | `folio-engine/src/text.rs:254–273` | **Stacked scripts and fraction bars interleave.** Runs that overlap 40 % vertically join one line, which is then sorted by x-centre, so a subscript under a superscript, or a fraction bar under its numerator, is merged letter by letter. paper χ²_eff → `χ e 2ff` (pp. 11–51, 49 times) and `m e ν,ffsterile`. spec p. 134 → `m---i-t---e--r---L---e---n---g--t--h- = --------- 1---------`, and pp. 102, 155, 218, 311–312, 320, 347. Find then misses them ("miterLength": 0 vs 1). pdftotext reads all of these correctly. |
| M-2 | **Med** | `text.rs:367` | A superscript after its base gets a space (`χ 2 val`), so **find "χ2" on paper.pdf gives 0; pdftotext has 59**. The same goes for `h2`, `σ8`, `Mpc−1` and so on: the token diff shows 46 `h2` and 38 `σ8` missing. |
| M-3 | **Med** | `text.rs:186–233` (X-Y cut) | **Tables read column by column.** A table's column gap passes the gutter test, so spec's Key/Type/Value tables (p. 104 and hundreds like it) copy all Key/Type cells, then all Value cells. Table 1 (p. 20) puts its Name column after every number. pdftotext's raw order keeps rows. |
| L-1 | Low | `folio/src/text.rs:91–98` | **Shift-click after a plain click doesn't extend.** Release drops the empty (caret) selection, so a later shift-click starts a new one. Repro: paper p. 1, click, then shift-click 8 lines down, then Ctrl C copies nothing. Only a non-empty selection can be extended. |
| L-2 | Low | `pdfium.rs:351`, `text.rs:403–425` | **The compound guard never runs on pdfium-flagged hyphens.** pdfium reports line-end hyphens as code 2, so they become soft hyphens and always join. paper p. 5 copies "polarizationsensitive" two lines above its own "polarization-sensitive"; also "parityviolating" and "mapmaking" (pdftotext does the same). The key is built only from the letters around the break, so "end-\|of-line" looks up `end-of`: spec p. 20 copies "endof-line". |
| L-3 | Low | `pdfium.rs:357–362` | **/Rotate 90 pages read last line first** (crafted page, upright text drawn sideways). Find's "1 of 20" is the last line, and a drag from "line 5" selects lines 5–19. Highlights do align (`rotated-page-order.png`). |
| L-4 | Low | `text.rs:392` | **Ragged-right paragraphs don't run on:** each printed line is a line break (images.pdf p. 10, the Foreword). Letter-spaced caps get a space ("E ARTH AS ART"). |
| L-5 | Low | `pdfium.rs:113,345` | `TEXT_CHARS` counts pdfium's generated spaces, so a page holds ~33k glyphs: a crafted 100k-glyph page gave 33,334, and the rest is silently unselectable and unfindable. map.pdf p. 1 has 28,917 chars and costs **456 ms in a worker** after its render. |
| L-6 | Low | `folio/src/text.rs:196–227` | A copy waiting for text has no timeout and keeps the selection from when ⌘C was pressed. If a page's text never comes (a worker dies on it), "Copying…" never ends. Code only. |
| L-7 | Low | `folio-core/src/links.rs:42–52` | mailto subject and body are re-encoded form-style (`subject=Hi+there`), but RFC 6068 clients show the `+` literally. `%0A` in the address passes through untouched (`mailto:a@example.com%0Abcc:evil@x.com`). |
| L-8 | Low? | `folio/src/text.rs:104–115` | Dragging past the window's bottom edge: during a 2 s hold on Xvfb, **the view didn't move**, yet the copy ran ~13 lines past what was visible. On a maximised window the pointer can't leave the canvas downward, so autoscroll can never start. Recheck on a real WM. |
| N | Nit | — | bench-find's header says `first_match_ms` is "on screen", but it is "found": `current` is still 0 at that moment on huge. No X11 PRIMARY selection. A footer page number is glued to the line before ("…info 1"). Find has no diacritic folding ("Universite" ≠ "Université"). |

Checked and fine:
- IPC: `Text` decode bounds-checks counts, line ranges and every offset. The worst case stays under the 4 MB frame cap: with pdfium's own spaces, about 2.6 MB.
- Index cancellation: hand-off huge→spec at 433 of 5,364 pages read. Afterwards, spec "stream" gave 1,462 and "interrupt" 3, both exactly `pdftotext` (no stale pages). Close drops queued Index ranges in the worker.
- Dead workers' chunks are re-queued (unit test). Highlights are shapes from char boxes.
- The I-beam is set over lines (`app.rs:1486`; code-checked, Xvfb grabs show no cursor).

## Text quality (copy via the real clipboard, and probe dumps; vs pdftotext)

| doc, page | Result |
|---|---|
| paper p. 1 abstract (drag 7 lines) | Exact. "signifi-cant" → "significant", ligatures spelled out, lines run on. |
| paper p. 5 two columns (drag across) | Left column, then the right, in order. Footnote 7 sits between them (as in pdftotext). "polarizationsensitive" (L-2). |
| paper p. 2 contents | Rows kept with dot leaders, and the wrapped entry ("…between / the 2015…") breaks as printed. |
| paper whole (73 pp.) | 69,828 tokens vs 70,248; sequence similarity 0.88. Differences are mostly math (M-1, M-2). Spaced accents ("Universit e ´", pp. 70, 73) are no better than pdftotext. |
| paper p. 1→2 (drag across the page break, 50 %) | Joined with a newline. Shift+Down extends across the page. |
| spec pp. 20, 104, 134 | Tables split by column (M-3). Formula scrambled (M-1). "endof-line" (L-2). |
| huge p. 809 pseudo-code | Lines kept but indentation lost (pdftotext raw loses it too). A comment line joins the line before it. "Flags Affected None." runs the heading into its body. |
| huge p. 3000 opcode map | Scrambled grid. pdftotext only reads it with `-layout`; a hard case for everyone. |
| images p. 10 | Words right; one line per printed line (L-4). |
| scan p. 50 | The OCR layer is found; highlights sit roughly on the words (`find-scan.png`). Text-less pages show "No matches". |
| zoom 50 / 112 / 400 %, night | Bands align with glyphs at every zoom. At 400 % hairline gaps between line bands read as stripes (`selection-400.png`). Night: a brighter accent, fine. |
| ⌘A + copy on huge.pdf | **4.9 s** behind "Copying…": 13,116,930 chars reached CLIPBOARD (xclip paste 96 ms), and the UI stayed live. RSS 332 → 379 MB, then 380–422 MB, stable over 6 repeated copies. |

## Find (app counts after every page is searched; reference = pdftotext, dehyphenated)

| query | Folio | reference | query | Folio | reference |
|---|---|---|---|---|---|
| paper "field" / "ﬁeld" | 35 / 35 | 35 | paper "multipole" (split across lines too) | 159 | 159 |
| paper "efficien" (ﬃ) | 62 | 62 | paper "ΛCDM" | 312 | 312 |
| paper "cosmic microwave" (across lines) | 23 | 23 (18 raw) | paper "Planck", any case / match case | 872 / 869 | 875 / 872 |
| paper "the", any / whole words | 5,120 / 4,362 | 5,131 / 4,371 | paper **"χ2"** | **0** | **59** |
| spec "stream" / "cross-reference" | 1,462 / 220 | 1,462 / 220 | spec "white-space" / "end-of-line" | 13 / 19 | 13 / 19 |
| spec **"miterLength"** | **0** | **1** | scan "the" / "qqqzzx" | 2,049 / 0 | — |

- **Typing:** incremental by real keys.
- **Stepping:** Enter and ⇧Enter step in document order.
- **Esc** closes the bar and gives the pages the keyboard (PageDown then scrolls).
- **Reopening:** ⌘F after Esc shows an **empty** field; the query is forgotten.
- **Memory:** huge.pdf's full index adds **+16 MB** to the app (332 → 348 MB).
- **Flinging while indexing:** 0 dropped (bench-find, below).

## Benches (mine: bench-find ×3, bench-scroll warm/early/zoomed/long ×2, early ×3 more) vs PERF.md

| measure | mine | PERF.md | Δ |
|---|---|---|---|
| huge: first match found / all searched | 117–119 ms / 5.04–5.14 s | 116–132 ms / 4.90–5.08 s | ≈ / +2 % |
| huge: fling while indexing: dropped, p95, max | 0, 16.3–16.5, 18.6–20.7 ms | 0, 16.3, 18.6–22.6 | ≈ |
| typing: first match / all searched; fling | 0.3–14.9 ms / 4.37–4.41 s; 0 dropped | 0.2–13.7 / 4.26–4.36; 0 | ≈ |
| paper phrase: first match / all searched | 584–692 / 812–972 ms | 554–624 / 849–891 | +6–11 % / ≈ |
| paper "the"→whole words; "Planck"→case | 4.7–5.4 → 16 ms; 5.2–5.4 → 6 ms | 4–10 → 12–16; 5 → 6–7 | ≈ |
| scan index | 1.8–2.3 s | 2.1–2.3 s | ≈ |
| warm 20k↓ / 60k↓ settle (fresh); 20k↑ | 44–47 / 40–47 ms; cached 0 | 40 / 51; 0 | ≈ |
| early / early + outline: dropped, settle | 0 / 0 (5 runs each); 42–52 / 58–68 ms | 0 / 0; 42 / 54 | ≈ / **+7–26 %** |
| zoomed spec 400 % / map 800 % settle | 29–37 / 42–68 ms | 33–40 / 58 | ≈ |
| long 150k ↓ / ↑: dropped, settle | 0, 49–56 / 0, 43 ms or cached | 0, 59 / 0, 36 | ≈ |

Nothing is >30 % off. All flings dropped 0. The up-flings sometimes land on "cached" ground; the
benches now label that honestly. The only flattering point is the "on screen" wording (Nit).

## UX against "better than Preview"

1. **Formulas and tables** (M-1 to M-3) are where Preview and pdftotext copy better today.
2. **Find forgets its query** on Esc. Preview keeps it.
3. **Selection at high zoom** is striped by hairline gaps between line bands. Preview fills one
   block.
4. **The find bar floats over the page's top-right corner** and covers headers there
   (`find-matches.png`). Matches in night mode are a muddy olive next to the bright current match.
5. **The context menu ships a disabled "Ask about This… Soon"** teaser (`context-menu.png`).
   Hide it until M4.
6. **Shift-click from a caret** (L-1) and **drag-autoscroll** (L-8) are basic text-editing moves
   that people expect to work.
7. **The corrupt-store notice** is a 1.1 s pill, and absent on the start screen.

## Scope (M3)

Present: everything in §4 M3. Gaps:
- no diacritic-insensitive find and no regex/"starts with" options (not asked for);
- no PRIMARY selection on Linux;
- the Ctrl shortcuts are checked on X11 only;
- the I-beam is code-checked, not seen.
