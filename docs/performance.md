# Frame time

How to see whether Markify drops frames, and what was found when Liked Songs scrolled badly
(2026-12-05).

## Measuring

Two hooks, both off unless asked for:

- **`MARKIFY_FRAME_STATS=1`** logs a line every two seconds that had frames: how many frames
  the window drew, the CPU time of each from the app's `render()` to the end of its paint
  (p50 / p95 / max, and how many went over 8.3 ms and 16.7 ms, the budgets at 120 Hz and
  60 Hz), how much of that was `render()` itself (building the elements; the rest is
  layout, prepaint and paint), and the gaps between frames that came back to back.
  It costs nothing when unset (`crates/markify/src/frame_stats.rs`).
- **The `scrollbench[:<pt per frame>]` step** of `MARKIFY_OPEN` scrolls the page down,
  40 pt a frame by default (a brisk trackpad flick at 60 Hz), for 150 frames or to the
  bottom, and back up the same way. It draws each frame itself and times all of
  `Window::draw` (render, layout, prepaint, paint; not the GPU's part). It logs the wall
  time and the main thread's CPU time per frame. The `quit` step ends the run.

`MARKIFY_FIXTURE_BIG=<n>` makes the fixture library big: Liked Songs and the first playlist
hold `n` songs, with `n / 4` saved albums and `n / 20` playlists in the sidebar.

`script/frame-bench-remote` runs all of this on lemonstuff, so no window opens on the Mac.
It builds the ref in release (as `/Applications/Markify.app` is), runs the fixture app on a
private headless X server, and prints the stats lines:

```bash
git push
script/frame-bench-remote scroll-perf liked,wait:500,scrollbench MARKIFY_FIXTURE_BIG=1323
script/frame-bench-remote scroll-perf liked,play,wait:6500 MARKIFY_FIXTURE_BIG=1323    # idle, playing
script/frame-bench-remote scroll-perf library:albums,wait:800,scrollbench MARKIFY_FIXTURE_BIG=3000
```

The first run of a ref that changes `Cargo.lock` takes about five minutes; after that a
build is about a minute. lemonstuff is shared, so wall times swing with whatever else is
compiling there. Compare the `draw cpu` lines, and run before and after in the same sitting.

On the Mac, a dev or installed run with `MARKIFY_FRAME_STATS=1` in the environment logs the
same lines while you use the app (`RUST_LOG=info`, the default).

### What carries over to the Mac

lemonstuff is a Ryzen 5 2600X (2018) drawing through Vulkan (lavapipe). The numbers here are
CPU time on the main thread, before anything reaches the GPU, so they don't depend on
Vulkan versus Metal. Text shaping differs (cosmic-text there, Core Text on the Mac), but the
layout cache makes shaping a small share of a frame. Expect an Apple Silicon Mac to run
the same work roughly twice as fast. Its display asks for a frame every 8.3 ms at 120 Hz.

## Liked Songs, 2026-12-05

The owner's Liked Songs holds 1,323 songs. Measured with `MARKIFY_FIXTURE_BIG=1323` on
lemonstuff, main thread CPU per frame:

| | before (`scroll-perf-baseline`) | after (`scroll-perf`) |
|---|---|---|
| Scrolling Liked Songs, p50 / p95 / max, on main at `b7abad2` (rows carry links) | 290–305 ms a frame; the 300-frame bench didn't finish in 5 minutes | 11.0 / 13.7 / 14.6 ms |
| The same on main at `e3780ac` (before the links) | 200 / 279–319 / 355–362 ms | 8.3 / 12.8 / 15–23 ms |
| Playing from Liked Songs, idle on the page (`b7abad2`) | frames back to back at 270–310 ms: the main thread never rests | 5.5–5.9 ms a frame |
| Scrolling the default fixture (120 songs) | 22 ms | 6–9 ms |
| Scrolling 3,000 songs | 452 ms | 6.6 ms |

Before, a frame cost about 0.14 ms per song on the page (more since the rows' artist and
album names became links: each link line adds a hitbox and three window mouse listeners),
plus about 50 µs per playlist in the sidebar. After, it doesn't grow with either: only the
rows on screen and 200 pt around them are built, links and all.

### Causes, by impact

1. **Every row of the page was built, laid out and painted on every frame.** `page_frame`
   (`views/root.rs`) put each track row in one scroll container, and GPUI redraws the whole
   window on every scroll event: the app is one view, and a scroll notifies it. Liked Songs
   is the longest list, so it was the one that hurt. Now `plan_rows` works out which rows
   are within 200 pt of the view, `track_rows` (`views/pages.rs`) builds only those, and
   `page_frame` stands in one spacer for each run of the others, as tall as they are. The
   page keeps its height, the scroll bar and offsets don't change, and the look is
   pixel-identical (checked against the baseline with `shot-remote`, at the top and at
   row 600). Albums and an artist's liked songs page use it too. A jump made during layout (the bar's title revealing a row, j/k) is planned
   for, and if layout still moves the view past the rows built, the frame asks for
   another one.
2. **The playing row's level bars redraw the window on every display frame.** Their
   `with_animation` asks for the next frame, and that redraws everything. With every row
   built, playing from Liked Songs kept the main thread busy all the time (155 ms frames
   back to back), so scrolling queued behind it. With rows windowed, those frames cost
   5–7 ms. They still run at the display's rate while the playing row is on screen.
3. **The sidebar built every playlist on every frame,** about 50 µs each (cover, drag
   handler, text). It is windowed the same way (`sidebar_rows`). 150 playlists cost 7 ms a
   frame before.

Ruled out: per-frame sorting, filtering or summing on Liked Songs (the total duration is a
sum over the songs, which is cheap); the Liked Songs mosaic (it stops after four covers);
mirror queries during render (none); cover fetches starting again while scrolling (an entry
is marked loading once); hover churn (only the hovered row changes). Every frame's
`render()` takes about 1 ms. Layout, prepaint and paint are the rest.

### "Scrolling is inverted, only in Liked Songs"

No code inverts the wheel. GPUI's macOS backend passes `scrollingDeltaY` through as is, and
the page's scroll container and GPUI's axis lock (`gestures.rs`) only add it up. Markify's
own wheel handlers belong to the lyrics view and are registered only while lyrics are
painted. Nothing merged into main since `fa29ef4` touches the page's scroll path. The
lyrics wheel clamp (`3f945c4`) is the lyrics view's own.

What the owner saw is the wagon-wheel effect. At about 5 frames a second, a flick moves
the list several 56 pt rows between two frames. Every row has the same layout (a cover,
two lines of text, a time on the right), so the eye pairs each row with the nearest
similar row in the next frame. When the jump is more than half a row past a whole number
of rows, that nearest match lies above, and the list seems to move backwards. At 200 ms a
frame this happens from about 140 pt/s up, which is any ordinary scroll. Only Liked
Songs was slow enough for it. At 8 ms a frame, the list would have to move faster than
3,500 pt/s, and at that speed it blurs anyway. "Now" most likely means the list grew past
the point where frames got that slow (for example once a sync brought in all 1,323 songs).
No commit made it worse.

## Still open

- **Library grid:** every card is built on every frame (`grid`, `library_list` in
  `views/library.rs`). 750 saved albums: 76–85 ms a frame. 24 albums: 5 ms. It would
  window the same way, by grid row. It was left alone because `library.rs` is being
  changed on another branch, and the owner's complaint was Liked Songs.
- **Queue panel:** builds all its rows (up to 50 coming up, plus everything queued by
  hand). With it open, a frame costs about 7 ms more on lemonstuff.
- **Animations redraw the whole window:** level bars, toasts and loading ghosts all ask
  for the next frame, and the app is one view, so every frame draws everything. Frames
  are now cheap, so this costs battery more than smoothness. A cached child view for the
  page would let an animation redraw only itself.
