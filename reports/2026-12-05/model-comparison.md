# Neon vs Opus, 2026-12-05 night

The owner's policy: Opus 5.5 is effectively unlimited. Gemini 4 Neon is limited, gets only
genuinely difficult tasks, and always runs alongside an Opus 5.5 doing the identical task. Each
pair is logged here.

## 1. Design review round 1 (17 screenshots vs PLAN.md spec + Flint design)

Started 02:42 at the same time, same brief, read only. Neon at thought_level xhigh, Opus at effort high.

**Opus 5.5:** finished first (about 02:55). 5 P0, 15 P1, 11 P2, plus a spec-violation table.
- Concrete, measured fixes in points and Flint tokens.
- Caught real bugs, not just style: the toast didn't match the queue state, idle1/idle2 were
  identical files, the owner field fell back to "Markify".
- Its top 5 went to the UI lead right away (02:56).

**Gemini 4 Neon:** finished its reading and drafted the review in about 9 minutes (02:40 → 02:49), about as fast as Opus.
But its file write sat waiting for an approval until 03:40. Antigravity in `auto` mode still asks for approval
when editing files outside its workspace root, and nobody was awake to grant it. That was the harness, not the
model. Fixed at 03:40: Neon now writes inside its workspace, and the review was restarted.

Delivered at 03:40, after the restart: 8 P0, 15 P1, 11 P2, plus a per-screenshot audit table and a list
of missing states for round 2 (305 lines, about 46 KB).
- It overlaps heavily with Opus on the big items: ⌘K doesn't filter, the toast disagrees with the queue,
  multi-select has no feedback or bulk action, there's no queue gesture on headers or cards, and the bottom
  edge is cut mid-glyph.
- **It found real defects Opus missed.** I checked two of them in the screenshots myself and both are real:
  - EP and Single cards in Library drop the artist name entirely.
  - The queue panel's "Clear" button is missing when two tracks are queued, but shown when the queue is
    empty.
- It also claims, not yet checked: search puts the owner's own tracks under "Songs on Spotify", ⌘K icons
  change when filtering, there's a blue sliver on the scrubber at 0:00, and tabular figures aren't used.
- Style: very concrete, with Flint token names and widget calls (`pill()`, `text_action`, `section_label`)
  and exact sizes. It's more verbose than Opus, and some fixes are over-specified (for example hairline
  rules, which Flint's "whitespace instead of rules" brief argues against).
- Speed: the work itself took about 9 minutes, the same as Opus. The total time on the clock was much worse
  only because of the harness approval stall.

**Verdict:** Opus and Neon are about equal on the core findings. **Neon added more unique, real bugs.** Opus
was tighter, with a better sense of what to leave out. Both reviews went to the UI lead, which reports
back which of Neon's claims hold up.

**The UI lead's check (04:0x, head 12e3163):**
- **None of Neon's claims turned out wrong.**
- Five were still real and were fixed tonight because of Neon's review:
  - Clear visibility (72cbaf1)
  - search putting the owner's own liked songs first (29ec80b)
  - the scrubber sliver at 0:00
  - back and forward navigation (b8a67c7)
  - the Popular list on artist pages (ef2121f)
- The rest had already been fixed between the screenshots and the review, mostly from Opus's earlier review.
- What Neon got wrong was taste, not facts: hairline rules (against Flint's whitespace style), and a
  suggestion to drop a Home row.
- **Updated verdict:** for design review, Neon was at least as accurate as Opus and had more unique finds.
  Opus was more concise and more in tune with Flint's restraint. Running both was worth it.

## 2. Full-screen Now Playing view (a hard standalone build)

Started 03:05, identical brief. Neon (xhigh) on the Mac → `night/2026-12-05-nowplaying-neon`, screenshots
with the Mac's `script/shot`. Opus 5.5 (high) on lemonstuff → `night/2026-12-05-nowplaying-opus`,
screenshots with the Linux renderer. Neon runs on the Mac because its runtime modes on lemonstuff
would have stopped to ask for approvals overnight.

**Harness note:** Neon's first edit (03:11) got stuck on the same approval problem until 03:40.
Its worktree has moved to inside its workspace (`~/.t3/scratch/…/markify-nowplaying-neon`) and it was restarted.
When comparing the two, count Neon's working time from 03:40.

**Gemini 4 Neon:** done at about 04:40, about 60 minutes of real work after the 03:40 restart. Head `67207bf`.
- **Layout:** symmetric and centred. A 408 pt cover, centred title, then artist · album, a seek line and
  the transport.
- **Up next:** a horizontal row of three songs along the bottom.
- **Top right:** a "Lyrics" label with its key hint `L` (very Flint) and a collapse icon.
- **Background:** dithered and two-layered, with a WCAG contrast clamp. In the vivid-cover shot it reads
  almost neutral: the cover's tint barely shows.
- **Track change:** a 650 ms cross-fade.
- **Ambient mode:** after 3 s.
- **Checks:** 8 new unit tests (contrast, hue, blur, drift overscan, geometry, easing). Build, tests and
  clippy are clean.
- **Instruction-following:** it did **not** merge the latest integration branch (still based on 67be8fb),
  so landing it costs more. It touched 5 shared files (+72/−11), the same as Opus.

**Opus 5.5:** done at 03:52, about 47 minutes in. Head `f6ae911` on `night/2026-12-05-nowplaying-opus`.
- **Layout:** a large centred cover (498 pt) with title, artist · album, a seek line and the transport.
  "Playing from" sits top left and the next three songs bottom right.
- **Background:** made from the cover and drifting. A test checks that text stays readable on any cover.
- **Track change:** the cover cross-fades in 0.75 s and the background in 1.8 s, and the next song's art
  is loaded ahead of time.
- **Ambient mode:** after 3 s without input the controls fade out. `F`/esc toggle the view, `L` hands
  over to lyrics.
- It merged the latest integration branch itself, so the build, tests and clippy pass on the merged result.
- It touched only a few lines outside its own files and listed 8 honest limits and questions.
- I checked its view and ambient screenshots myself (Linux renderer): clean, calm, Flint-like.

**Verdict (independent Opus judge on lemonstuff, built and rendered both): Opus won this one.**

| | Opus (A) | Neon (B) |
|---|---|---|
| Visual quality | **8** | 7 |
| Motion design | **8** | 6 |
| Spec fit | 7.5 | **8** |
| Code and safety | **8** | 7 |
| Integration cost (10 = free) | **9** | 5 |

- **Opus:** it lands with one trivial conflict and passes all 125 tests on the current integration branch.
  - Its background carries more of the cover while staying dark.
  - Its whole column moves together in ambient mode.
  - One real bug: navigating (⌘F, ⌘L, ⌘1) leaves the view covering the new page.
- **Neon:** it **doesn't compile** on the current integration branch, with 4 errors from the changed cover
  API and a renamed command. That's because it never merged the integration branch, which was an
  instruction-following miss.
  - Its background goes nearly grey on dark covers.
  - Its title slides through the artist line in every ambient transition.
  - But it had **more of the spec's "hidden power"**: drag scrubbing, a right-click menu on the cover,
    toasts over the view, navigation that closes the view, hiding "Playing from" when it's the song's own
    album, a jitter threshold, and a Resume state.
- **Result:** Opus's view is the base. Six of Neon's interaction details are being ported onto it by the
  Opus agent. Takeaway: on a large build, Opus was the more reliable engineer, and Neon the better
  source of product ideas.
- **Outcome:** Opus ported all six Neon ideas (fe0704b). The Mac verifier passed it with every claim
  holding up and real macOS renders. The lead merged it into night/2026-12-05 as **08e3acb**, with
  merge-time fixes in 40d6b25.

## 3. Lyrics design critique (10 lyrics screenshots vs Beautiful Lyrics + spec)

Started 03:3x, identical brief, read only. Neon (xhigh) → `_reviews/lyrics-round-1/critique-neon.md`,
Opus 5.5 (high) → `critique-opus.md`. The result goes to the lyrics agent (Fable 5.2) for a second
polish pass.

**Gemini 4 Neon:** delivered at 03:40, after the same approval stall (the work itself took about 9 minutes):
5 P0, 6 P1, 6 P2, a table of constant and token tuning values, and a top-5 list.
- **It read the code more deeply than Opus.** It cites `lyrics_paint.rs` lines and claims concrete bugs:
  - **inverted contrast:** the unsung part of the active line (`UNSUNG` 0.40) is darker than the next
    inactive line (`REST_NEAR` 0.46)
  - **a jump in lift and glow** on the frame a held word ends (`u = 1.0`)
  - **a performance problem:** text is re-shaped for every glow ring, up to 300 `shape_line` calls per
    word per frame
  - **letter fill on held words** has no overlap between letters
  - **a scaling bug** in background-vocal lift and glow
- Agreed with Opus on the backdrop and letterbox, the bar staying visible, depth falloff, the dev label,
  the empty state, unsynced lyrics shouting, and apostrophes and tracking.
- **The lyrics agent (Fable 5.2) checked each bug claim against the code: all six were real, one only
  half.** All are fixed in bf0a65e.
  - The contrast inversion was real: 0.40 against 0.46, now 0.58 against 0.46.
  - The jump when a held word ends was real: lift dropped from 0.032 to 0.016 em and glow from 0.40 to
    0.25 in one frame. It's now continuous.
  - Text re-shaped for every glow ring was **half right**. There were about 300 calls per word, but they
    hit a layout cache, so the performance cost was overstated. It now uses 3 rings with one shaped line
    each.
  - The letter fill on held words was real.
  - The background-vocal lift and glow scaling was real.
  - The boolean hover snaps were real; hover is now a spring.

**Opus 5.5:** done first: 4 P0, 9 P1, 8 P2, with values GPUI can draw (it knew GPUI has no
text blur or shadow and specified ring-repaint fakes). One suggestion couldn't apply: breathing
with the song's loudness needs decoded audio, which Soloist won't provide. Forwarded to Fable
right away.

**Verdict:** **Neon won this one.** Opus's critique was earlier and stronger on what GPUI can and can't draw.
But Neon read the paint code and found **six concrete bugs, 5½ of them real**, that Opus's critique didn't
name. They are now fixed. Neon was a better code-reading critic than Opus on this task.

## 4. Design review round 2 (34 current screenshots at 26310cc, after the round-1 fixes)

Started at about 04:15 with an identical brief (`/private/tmp/claude-501/round2-brief.md`), read only. Neon (xhigh) →
`neon-reviews/round-2-neon.md` inside its workspace, so no approval stall this time. Opus 5.5 (high) →
`_reviews/round-2/review-opus.md`. The real-data screenshots with friends' names in playlist titles were
kept out; only the cropped live album page was included.

**Gemini 4 Neon:** done at 04:13, **before Opus** (about 04:30). No harness stall this time.
- Its 8 regressions overlap with Opus on the "E" gap, the duplicated song counts in the library list and
  the floating "/" hint.
- **It found functional bugs by reading the code that Opus missed:**
  - **P0-1:** the new back/forward chevrons sit mostly *under* the window drag band (`root.rs:95-110`),
    so clicking them drags the window. They also scroll away with the page.
  - **P0-2:** "Resume ‘Tide’" in the idle bar plays the row under the cursor instead of Tide, because
    `resume()` prefers `sel.cursor`.
  - **P0-3:** the progress and volume bars are click-only, with no drag.
  - The Liked Songs mosaic loses its rounded corners, because GPUI's overflow clipping doesn't round
    child images.
  - The unfocused queue panel lost its bottom fade.
  - The sidebar loading ghosts are offset 4 pt from the real rows.
- It also covers Home density, ⌘K alignment, the states audit, and time estimates for each top-5 item.
- **The lead checked its claims against the code: all three functional bugs were real** and are fixed in
  c2a9088. The other items were real too and are fixed in 6f12df7: mosaic corners, facts truncation,
  queue fade, ghost offset, ⌘K alignment and Home density. **Again, none of Neon's claims were wrong.**

**Opus 5.5:** done at about 04:30 (about 15 minutes).
- Verdict: every round-1 P0 is really fixed, and the main screens read as Flint.
- It lists 6 regressions or new seams:
  - a gap in the header facts line
  - a hard top edge on the playing bar
  - two different Liked Songs covers
  - the "E" mark drifting away from short titles (it found the cause in the code)
  - the library toolbar shifting between tabs
  - a `quiet_button` name clash with Flint's widget
- Also dead ends in the states and 5 motion ideas that GPUI can do.
- It was careful about what it couldn't see in the shots, and it skipped items fixed after the screenshot
  head. Forwarded to the lead right away.

**Verdict:** **Neon won round 2.** It was faster (04:13 vs about 04:30) and found three real, user-facing
functional bugs that Opus missed: back/forward buttons that drag the window, Resume playing the wrong
song, and sliders that can't be dragged. Every claim held up. Opus contributed the state-screen dead
ends and the Liked Songs cover inconsistency. Both were worth running, but Neon carried the round.

## 5. Code review of the spec-audit fixes (9078eba, 44 commits)
- **Opus** finished first. Its review found 9 issues: 2 high, 2 medium, 1 medium-low and 4 low.
  - I checked both highs against the code and both are real:
    - ⌥↩ in the queue with nothing picked underflows (dev panic, release hang).
    - ⌘K ⌥↩ on one queue row runs "Play now", because placement is chosen by position.
  - It also checked that the FTS escaping and undo for the atomic queue ops are sound.
- **Neon** finished at about 06:20, about 15 minutes after Opus.
  - It found 23 issues: 1 critical, 5 high, 10 medium and 7 low.
  - All 7 of Opus's real issues are in Neon's list, including both highs. Neon also found about 14 more.
  - I checked 3 of the new ones against the code, and all 3 are real:
    - `NoEngine` sends Error then Paused, so the first-launch setup error gets wiped.
    - `stored_playlist` doesn't check `is_ready`, so Liked Songs shows a fake empty page offline before the first sync.
    - `record_play` is never called, so Recently played lags.
  - It ran clippy; Opus skipped it.
  - Its findings are denser and sometimes bundle several claims into one line, which makes them harder to act on one by one.
- **Verdict:** Neon wins this round on coverage. Opus was faster and its findings were tidier, but it missed the first-launch engine bug, which is the most important new one. Both reviews were sent to the lead. After the lead's triage, Neon's findings all turned out to be real. The lead acted on every one and dropped none. An independent verifier re-checked every fix.

## Summary

| # | Task | Winner | Why |
|---|---|---|---|
| 1 | Design review round 1 | Even | Both found the big items. Neon found more real defects that Opus missed. The approval stall was a harness problem, not Neon's. |
| 2 | Full-screen Now Playing build | **Opus** | Opus's build compiled, scored higher with the judge, and was merged. Neon's didn't compile on the integration branch. Six of Neon's ideas were ported onto Opus's build. |
| 3 | Lyrics critique | **Neon** | Sharper code-level bug claims, and 5½ of 6 held up. |
| 4 | Design review round 2 | **Neon** | Finished first, with 3 real functional bugs Opus missed. |
| 5 | Code review of 44 audit commits | **Neon** | 23 findings against Opus's 9. It caught all of Opus's, plus the important first-launch engine bug. Opus was about 15 minutes faster and its write-up was easier to act on. |

**Score: Neon 3, Opus 1, 1 even.**

- Neon (Gemini 4 Neon, xhigh) is the better critic. It reads code more deeply, and its claims hold up when checked.
- Opus 5.5 is the more dependable builder on large, multi-file work. It follows the brief more closely, merges the branch it's told to, and reports more tidily.
- Neon's weak spots tonight:
  - Harness friction: Antigravity's approval prompts outside its workspace cost it about 50 minutes in round 1.
  - On the one build task, it didn't integrate with the branch it was told to build on.

Suggested split from here: Neon for reviews and critiques (cheap, and high value per call), Opus for building and verifying. Pair them only on builds that are both hard and high-stakes.
