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

## 2. Full-screen Now Playing view (a hard standalone build)

Started 03:05, identical brief. Neon (xhigh) on the Mac → `night/2026-12-05-nowplaying-neon`, screenshots
with the Mac's `script/shot`. Opus 5.5 (high) on lemonstuff → `night/2026-12-05-nowplaying-opus`,
screenshots with the Linux renderer. Neon runs on the Mac because its runtime modes on lemonstuff
would have stopped to ask for approvals overnight.

**Harness note:** Neon's first edit (03:11) got stuck on the same approval problem until 03:40.
Its worktree has moved to inside its workspace (`~/.t3/scratch/…/markify-nowplaying-neon`) and it was restarted.
When comparing the two, count Neon's working time from 03:40.

**Gemini 4 Neon:** _pending_

**Opus 5.5:** _pending_

**Verdict:** _pending_ (an independent Opus verifier will build, test and screenshot both before
one is chosen or the best of both merged)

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
- The lyrics agent (Fable) is checking each bug claim against the code and will report which hold up.

**Opus 5.5:** done first: 4 P0, 9 P1, 8 P2, with values GPUI can draw (it knew GPUI has no
text blur or shadow and specified ring-repaint fakes). One suggestion couldn't apply: breathing
with the song's loudness needs decoded audio, which Soloist won't provide. Forwarded to Fable
right away.

**Verdict:** _pending_
