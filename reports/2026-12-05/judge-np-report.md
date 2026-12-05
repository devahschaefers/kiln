# Judge: full-window Now Playing, A (Opus) vs B (Neon)

- **A:** `origin/night/2026-12-05-nowplaying-opus` @ `f6ae911`. Merge base with the integration branch is `e5d170d`, because A merged the integration branch itself.
- **B:** `origin/night/2026-12-05-nowplaying-neon` @ `67207bf`. Based on the older integration commit `67be8fb`, 41 commits behind.
- **Integration branch:** `origin/night/2026-12-05` @ `0391725`.

Judged on lemonstuff (Linux) with Xvfb `:99`, lavapipe, the render system's private fontconfig, `GPUI_X11_SCALE_FACTOR=2` and the fixture library. Frames were grabbed from the X server with `xwd`, the same method `script/linux-render/render.sh` uses, because `render_to_image` isn't implemented on X11.

## Verdict

**Take A as the base, and port six small pieces from B** (listed at the end).

A is the better-looking, better-moving and far cheaper one to land: one trivial conflict, and it builds, tests and renders on the integration branch as-is. B has several good interaction details that A lacks, and A has one real bug (navigation doesn't close the view) that B already solves.

| | A (Opus) | B (Neon) |
|---|---|---|
| Visual quality | **8** | 7 |
| Motion design | **8** | 6 |
| Spec fit | 7.5 | **8** |
| Code quality and safety | **8** | 7 |
| Integration cost (10 = free) | **9** | 5 |

## 1. Build checks (each in its own worktree, `CARGO_BUILD_JOBS=6`)

| | A @ f6ae911 | B @ 67207bf |
|---|---|---|
| `cargo build --workspace` | pass, 0 warnings | pass, 0 warnings |
| `cargo test --workspace` | **124 passed**, 0 failed (14 test binaries). 9 are A's own: 4 view + 5 backdrop | **41 passed**, 0 failed (older base). 8 are B's own: 4 view + 4 backdrop |
| `cargo clippy --workspace --all-targets` | 0 warnings | 0 warnings |

**After merging the current integration branch locally (not pushed):**

- **A:** one conflict, resolved by keeping both sides. Build passes. **125 tests pass.** Clippy shows 1 warning, `items after a test module` in `views/pages.rs`, which comes from the integration branch, not A. The view renders correctly on the merged tree.
- **B:** three conflict hunks, resolved by hand. **The build fails with 4 errors:**
  - 3 come from the art cache API: `self.cover()` now returns `(hearth::art::Cover, Option<u32>)`, but B treats it as `(Option<Arc<RenderImage>>, …)` (`cover.as_ref()` at lines 619 and 620, and the `(None, None)` arm at 1348).
  - 1 is `Command::PlayUpcoming`, which is now `PlayQueued`, in the dev hook.

  An 8-line patch fixes them. After it the build passes, **124 tests pass**, clippy shows the same pre-existing warning, and the view renders.

  A faithful port should also keep the `Cover::Pending` and `Cover::Missing` distinction. My quick patch collapses both to `None`, so B's hero would show the "missing" tile while the cover is still loading.

## 2. Merge check: `git merge-tree --write-tree origin/night/2026-12-05 <head>`

- **A:** 1 conflict, in `crates/markify/src/dev.rs`. A's `nowplaying` match arm landed where the integration branch added a comment above the `lyrics` arm. Keeping both sides takes 30 seconds. `keys.rs`, `views/mod.rs` and `views/root.rs` auto-merge.
- **B:** 2 files and 3 hunks:
  - `keys.rs`, `register_actions`: B's `capture_key_down` poke against the new `FilterLibrary` action. Easy.
  - `keys.rs`, the esc handler: B's "close Now Playing" against the new "clear the library filter". Easy; keep both, with Now Playing first.
  - `views/root.rs`: B's `bar = (!full_np).then(…)` and its `page_tint.filter(… && !full_np)` against the integration branch's new cross-fading **wash** (`self.wash.set(...)`, `wash.layers()`). This one needs thought: the `!full_np` condition has to move into the wash target.
  - App.rs auto-merges, but B adds a `now_playing_view` field to `MarkifyApp` next to the integration branch's new, unrelated `now_playing: Option<NowPlaying>`, the macOS media remote. The names are confusingly close.

## 3. Scope: changes outside `views/now_playing*.rs` (against each branch's merge base)

**A:** 4 files, +16 / −4.

| File | + | − | What |
|---|---|---|---|
| `views/root.rs` | 10 | 3 | Skips the page while covered, renders the overlay, wires the actions, adds the expand button on the bar's art |
| `dev.rs` | 3 | 1 | The `nowplaying` arm and its doc line |
| `keys.rs` | 2 | 0 | `now_playing::bind_keys(cx)` and a line in the key table |
| `views/mod.rs` | 1 | 0 | |

A keeps its state in a GPUI global, so `MarkifyApp` gains no fields.

**B:** 5 files, +72 / −11.

| File | + | − | What |
|---|---|---|---|
| `views/root.rs` | 40 | 7 | Swaps main for the view, hides the bar, puts the toast over the view, gates the tint, adds a 20-line inline expand button |
| `keys.rs` | 21 | 3 | A new `ToggleNowPlaying` action, the `l` and esc branches, the key-capture poke |
| `app.rs` | 5 | 0 | The `now_playing_view` field, its init, and `close()` plus `cx.notify()` in `navigate` |
| `dev.rs` | 5 | 1 | Dev arms, and the shot waits for backdrops |
| `views/mod.rs` | 1 | 0 | |

## 4. Screenshots

Window 1440×900 unless noted, scale 2. Every image was looked at. Steps were the same for both: `album:<n>,play:1,seek:60000,nowplaying`.

- B goes ambient after 3 s on its own in a live run, so its "controls" shots wake it with a pointer move at the window's left edge first.
- A's dev hook holds the drift and ambient still.

![default](judge-np-default.png)
**Default (album 0, a teal cover).** Both are calm and clearly Flint.

- **A:** a left-aligned column under a cover of about 500 pt, the Flint page rhythm. "Playing from" sits top left, and the next three songs are stacked bottom right, each quieter than the last. The ground visibly carries the cover's blue.
- **B:** a centred column with a cover of about 410 pt (capped at 420). The ground is more neutral, with vignettes at the edges and a three-column "Up next" strip along the floor, with durations.

![dark cover](judge-np-dark-cover.png)
**Dark cover (album 5, deep purple).** A's room is clearly purple but still ink-dark. B's grading flattens it to a near-neutral dark gray: safe, but the cover barely shows in its own background. The brief asks for a background "from the album art", and A delivers it better without breaking the ink feel.

**Vivid and bright covers (album 4 hot pink, album 2 pale cream; images not kept).** A stays dark and keeps the hue: a wine room, an olive room. B is similar but more muted. Neither one blows out.

**Small window, 1100×700 (not kept).** Both shrink the cover to about 316–320 pt and keep the whole column, with no clipping or overlap. Album 0's last song has no queue, so neither showed its next-songs list here.
- A hides its "Next" stack whenever it won't fit beside the cover (`w ≥ side + 2·(260 + 40)`).
- B's layout is unit-tested down to 900×600 with the queue strip included.

![ambient](judge-np-ambient.png)
**Ambient.** Both keep only the cover and the title, settled to the middle. A keeps the title left-aligned under the cover. B centres it and grows the cover a little.

![crossfade](judge-np-crossfade.png)
**Cross-fade held at 50%** (A: `MARKIFY_NP_FADE=0.5`; B: `nowplaying:crossfade`). Both blend old over new with no dip to black, and both cross-fade the ground too. A also fades the title in, rising 6 pt.

![B mid-transition](judge-np-b-ambient-midtransition.png)
**B, caught between ambient and controls.** The title is sliding through the artist line. This is a real motion flaw, not a renderer artifact:

- B moves the hero (cover and title) between `active_hero_top` and `ambient_hero_top`, and grows the cover by up to 44 pt.
- The meta, seek and transport block moves only `ambient * 10` pt, and its opacity is `1 − ambient`.
- So for most of the 0.9 s fade-out, and the 0.24 s wake, the title is drawn over a half-visible artist line.

A has no such problem: its subtitle lives in the same column as the title, the whole column glides together, and the controls fade faster than the column moves.

**Nothing playing (not kept).**
- A: `F` refuses to open and shows a quiet "Nothing is playing" toast over Home.
- B: opens an empty state with the last-played cover at 55% opacity, "Nothing playing", a blue **Resume "Tide"** button and "esc to close". B's is more useful. A's is plainer, and the dimmed art in B's reads a little like a disabled control.

![cmd-F while open](judge-np-cmdf-while-open.png)
**⌘F then typing "x y z" with the view open.**
- **A: bug.** The view stays up, while search opened underneath and took the typing invisibly. ⌘L, ⌘1 and the palette's "go to" behave the same way. Only the view's own links close it.
- **B:** `navigate()` closes the view, so you land on Search with "xyz".

**Also checked, with screenshots:**
- In both, `L` hands over to the lyrics view and esc returns to the album page.
- In both, `q` while open toggles the queue panel hidden underneath. It shows up after closing. Same leak in both.

## 5. Code read

| | A | B |
|---|---|---|
| **Blur off the UI thread** | Yes. `background_executor().spawn(Backdrop::from_render)` on the **bar-size (56 pt)** decode, which is tiny. Pipeline: 12×12 grid, tone in linear light, mirror-pad, Gaussian blur at 192, upscale to 512, triangular dither. The next song's cover and ground are prepared **ahead of time**. Cache of 8. | Yes. `background_executor().spawn(build_backdrop)`. The hero-size BGRA is copied on the UI thread first, about 1–2 MB, which is cheap. Pipeline: 48² Gaussian at σ 5.2, upscale to 256, HSL grade with a contrast loop, IGN dither. No preloading: a track change waits for the decode, holding the old cover meanwhile, so nothing goes blank. LRU of 6. |
| **Frames only while open** | Yes. A `spawn_in` loop at **42 ms (24 fps)** while open or fading out. It ends when `!open && shown == 0`. `request_animation_frame` runs only during fades. | Yes. A task at **80 ms (12.5 fps)** idle and 16 ms while transitioning. It's dropped in `close()`, and disabled under `MARKIFY_SHOT`. |
| **Drift rate** | Sane. Bed layer ≈ 8 pt/s, twin layer up to ≈ 26 pt/s at the peak. The code comment's "about ten" understates the twin. Periods 43–131 s. The twin's opacity breathes. | Sane. ≈ 16–18 pt/s at the peak. Periods 60–90 s. At 12.5 fps that's about 1.4 pt steps, invisible on a blur. |
| **Page skipped while covered** | Yes, once fully shown (`now_playing_covers` makes main an empty div). The bar is still built under the overlay, which is cheap. | Yes. Main is replaced and the bar isn't built. |
| **Keys** | `F` toggles, in the root context, standing down while typing. `F`, `esc` and `L` are bound in a `NowPlaying` key context on a focused element. Space, ⌘→ and ⌘K still reach the app. **Leaks:** j/k/↩/q act on the hidden page, and ⌘F, ⌘L and palette navigation leave the view covering the new page (seen above). | `F` toggles, `L` switches, esc closes first, and any key resets the ambient timer via `capture_key_down`. Navigation closes the view. **Leaks:** j/k/↩/q act on the hidden page (the same as A). |
| **Panic risk** | None found. The only indexing is `[0.9, 0.7, 0.5][i]` with `i < 3` from `take(3)`. `from_raw` is checked. Every `clamp` has min below max. | None found. `UP_NEXT_GROUPS[i]` with `i < 3`, a checked `bytes[..need]`, and `as_chunks_mut`, which is safe. |
| **Seek** | Click to seek through a bounds probe. No drag. | Click **and drag to scrub**, with a live time readout. It commits on mouse-up, including mouse-up outside the window. Better. |
| **Fits the integration branch's `Artwork` / `Cover` API** | Yes. It uses `Cover::Ready`, `Pending` and `Missing`, and `artwork(Cover, …)`, and waits 1.5 s before showing the placeholder. | **No.** It's written against the old `Option<Arc<RenderImage>>` return: 4 compile errors (above). |

**Other differences**

- **Ambient:**
  - A: 3 s idle, fade-out 1.4 s, back in 0.22 s, waits while menus are up. Faded controls are made `invisible()`.
  - B: the same 3 s, fade-out 0.9 s, back in 0.24 s, waits while menus are up or you're scrubbing. It ignores pointer movement under 2 px. Faded controls are unmounted.
- **Things only B has:**
  - a right-click menu on the cover (Go to album/artist, Copy song link, Lyrics, Close)
  - the toast shown over the view
  - "Playing from" hidden when the context is the song's own album
  - the explicit mark
  - "Up next" opening the queue panel
- **Things only A has:**
  - the next cover and ground preloaded
  - the words fading and rising on a track change
  - the ground cross-fading slower (1.8 s) than the cover (0.75 s), which feels right
  - an 18 pt rise and fade when opening and closing
  - zero new `MarkifyApp` fields
- **Tokens:** B's expand button uses raw `0x000000` washes. A uses `ca(BG, …)`.

## Judging against the brief

Flint's restraint calls for one ink ground, whitespace instead of rules, one blue accent, and art as the only ornament.

- **Ground:** both keep one ink ground and the blue accent only on the play button, progress line and active toggles. A's ground carries more of the cover while staying under a hard luminance ceiling (its tests: white at least 9:1, `BODY` at least 6:1, `META` at least 3:1). That's closer to "background from the album art, still dark enough for Flint's ink feel". B is safer, and on dark covers flatter.
- **Layout:** A's left-aligned column and corner labels match Flint's page language. B's centred layout and full-width queue strip are a bit more "media player" and a bit busier, though still quiet.
- **Motion:** A is coherent throughout. B has the overlapping title and artist line during every ambient transition.
- **Features:** B has more "hidden power" (scrub, context menu, empty-state resume, toast over the view, navigation closes the view). Those are worth taking.

## Recommendation: take A as the base, and port from B

1. **Close the view on navigation.** This fixes A's bug where ⌘F, ⌘L, ⌘1 or the palette's "go to" leave the view covering the new page and swallow typing. B does it with one line in `MarkifyApp::navigate`. For A, close the global `NpState` there, or have the view close itself when `self.route` changes.
2. **Drag to scrub on the seek line,** with a live elapsed time. Take B's `scrub_fraction` and its `on_mouse_move`, `on_mouse_up` and `on_mouse_up_out` handlers. Also hold ambient off while scrubbing.
3. **Show the toast over the view.** In `root.rs`, B's toast branch at 24 pt from the bottom when the view is open. A's report already flags this as missing.
4. **The right-click menu on the cover.** B's `open_now_playing_menu`: Go to album, Go to artist, Copy song link, Lyrics `L`, Close `F`. Each entry closes the view first.
5. **Hide "Playing from" when the context is the song's own album.** B's early return in `playing_context`.
6. **Ignore pointer jitter under 2 px when waking ambient.** B's `pointer_moved_enough`.

Optional: B's empty state ("Nothing playing" and **Resume**), only for the case where a song ends with the view open. A then shows a titleless view. Keep A's toast for `F` with nothing playing, but drop the 55% dimmed cover.

Don't port B's backdrop grading, its layout, or its 12.5 fps loop.

**Fix in either case:** j/k/↩/q still reach the hidden page while the view is open. The fix is to swallow those actions in the view's key context.

---
Worktrees `judge-np-{a,b,i}` and their copied target directories were removed after judging. No Markify processes are left running. The render system's Xvfb `:99` wasn't started by the judge and was left alone.
