# Now Playing (full window), night run 2026-12-05 (Opus)

Branch: `night/2026-12-05-nowplaying-opus`, from `night/2026-12-05` (merged up to `b9411e5`, the library mirror in the app)
Build: passing. Tests: 149 passed, 0 failed (workspace). Clippy: no warnings (workspace, all targets).

## Round 2, after the judged comparison

An independent judge compared this view (A) with the Gemini 4 Neon version of the same brief (B).
Its report is in [2026-12-05/judge-np-report.md](2026-12-05/judge-np-report.md). Only three of its
images were kept, so its other image links are broken. The verdict was to take A as the base and port
six pieces from B. All of this is done on this branch:

- **Merged the latest integration branch.** It brought the page's back/forward chevrons, the draggable sliders,
  the cross-fading wash and `PlayQueued`. There were two conflicts, in `dev.rs` and `root.rs`, both kept from both sides. The
  page's chevrons stand down while the view is open, because they'd otherwise draw over it.
- **Bug fixed: navigation closes the view.** `navigate`, `go_back` and `go_forward` each call
  `dismiss_now_playing`, and the view hands the keyboard back to the root on its next frame. Before,
  ⌘F, ⌘L, ⌘1 and the palette's "go to" left the view covering the new page while that page
  took the typing. `reload_page` doesn't close it.
- **Drag to scrub,** using the bar's own slider (`sliding` and `progress_bounds`). The view's seek
  line draws its bounds after the bar's, so while the view is up the slider measures it. While you drag,
  the clock shows where the song will land, the knob stays visible, and ambient holds off. It seeks on release,
  including a release outside the window (the root's `on_mouse_up_out`). There's no second
  mechanism. The view only forwards pointer moves, because it covers the root that listens for them elsewhere.
- **The toast floats over the view,** 24 pt from the window's foot.
- **Right-click the cover:** Go to album, Go to artist (each artist when there are several), Copy song link,
  Lyrics `L`, Close `F`. It uses the app's context menu. Going somewhere closes the view through `navigate`.
- **"Playing from" hides** when it would only repeat the song's own album (and when nothing plays).
- **Pointer jitter under 2 pt doesn't wake ambient.** Unlike B, distance is measured from where the pointer
  last woke the view, so a slow, steady move still wakes it.
- **When the queue runs out with the view open,** the last cover stays at full strength, and the title becomes
  "Nothing playing" with the bar's **Resume "…"** under it. `F` with nothing playing still
  only shows the toast.
- **The list keys stand down while the view is open:** `j`, `k`, the arrows (and with ⇧), `↩`, `⌥↩`, `⇧↩`, `q`,
  `tab`, `⌫`, `⌘A` and `⌥↑`/`⌥↓`. They're bound in the view's key context to an action that does nothing.
  Space, ⌘→/⌘←, ⇧→/⇧← and ⌘K still work.
- **Not ported, as asked:** B's background colour treatment, layout and frame loop.

Round 2 screenshots (each one checked):

![Right-click the cover](2026-12-05/nowplaying-opus-r2-menu.png)
![Scrubbing: the clock shows where it will land](2026-12-05/nowplaying-opus-r2-scrub.png)
![A toast over the view](2026-12-05/nowplaying-opus-r2-toast.png)
![⌘F then "x y z" with the view open: the Search page, with the typing in it](2026-12-05/nowplaying-opus-r2-cmdf.png)
![The queue ran out with the view open](2026-12-05/nowplaying-opus-r2-ended.png)
![q j j ↩ with the view open, then esc: no queue panel, and the playing row didn't change](2026-12-05/nowplaying-opus-r2-swallow.png)

The judge's three most telling images:
![A's old bug: ⌘F with the view open](2026-12-05/judge-np-cmdf-while-open.png)
![B's ambient transition: the title slides through the artist line](2026-12-05/judge-np-b-ambient-midtransition.png)
![A dark cover: A's ground keeps the purple, B's goes gray](2026-12-05/judge-np-dark-cover.png)

## Round 1

## What it is

The whole window given to the song that plays. It's meant to be the screen you leave up while listening.

- **Opening and closing.** `F` opens it from anywhere (it stands down while you type in search or the palette).
  Hovering the bar's cover shows a small expand button in its corner (tooltip "Now Playing F").
  `F`, `esc` or the chevron top right close it. With nothing playing, `F` shows a quiet
  "Nothing is playing" toast instead of an empty view. Opening fades the view in over the page
  with an 18-point rise; closing fades it out.
- **Layout.** The cover is large and centred (498 pt in a 1440×900 window, sized from the window
  between 160 and 620 pt). It uses the app's 8 pt art radius, with no border and no shadow. Under it, in the cover's
  column and left-aligned like every Flint page:
  - the title (26 pt semibold, `INK`),
  - the artist (`BODY`) · the album (`DIM`), both of which open their page,
  - a thin seek line in the accent with a knob on hover (click to seek), and the times under its ends,
  - the transport: shuffle, previous, a 56 pt accent play button, next and repeat.

  Top left, quietly: "Playing from" and the context (album, playlist, Liked Songs or artist, which opens it).
  Top right: lyrics and close.
- **Ground.** It's made from the cover. The cover is cut down to a 12×12 color grid, toned in linear light
  (each color keeps its hue and is mapped under a hard luminance ceiling, over Flint's ink, so a
  black cover gives `BG` exactly), blurred, and dithered so the very dark gradient shows no banding.
  The GPU then stretches it far past the window. Two copies (one turned and mirrored) drift on slow,
  out-of-step paths, and the turned copy breathes in opacity. The colors wander but nothing repeats
  visibly. An ink shade comes back at the top (the drag band) and the bottom (the controls).
  Tests check that white keeps at least 9:1, `BODY` at least 6:1 and `META` at least 3:1 against the
  brightest point the ground can reach, for any cover.
- **Next three.** Bottom right: "Next" and three rows (36 pt art, title, artist), each quieter than
  the one before (90/70/50 %). Clicking a row plays it. They're left out when the window is too
  narrow to hold them beside the cover.
- **Track change.** The cover cross-fades in 0.75 s and the ground in 1.8 s. The words fade
  in and rise 6 pt in 0.55 s. The next song's cover and ground are prepared while the current one
  plays, so a change never waits on a decode. If a cover fails to load, the view stops waiting
  after 1.5 s and shows the cover's quiet placeholder tile.
- **Ambient (hidden power, plain surface).** After 3 s with no mouse movement, scrolling or key, every control
  fades out over 1.4 s. That covers the seek line, transport, artist line, corner labels and queue. The
  cover and title glide down to the centre of the window together. Moving the mouse brings
  everything back in 0.22 s. Controls that have faded out are hidden, so they can't be clicked or hovered by
  accident. Ambient waits while the palette or a menu is open.
- **Lyrics.** `L` (or the mic button) closes the view and opens the existing lyrics view
  (`lyrics_open`). When the lyrics branch merges, its view takes over from there.
- **Keys while it's open:** `space`, `⌘→`/`⌘←`, `⇧→`/`⇧←` and `⌘K` all still work (the view
  sits in the app's key context). `F`/`esc`/`L` are bound in a `NowPlaying` context that
  takes precedence.

### Cost

While it's open and nothing changes, the ground drifts at 24 redraws a second (the drift is slow
and has no edges, so more frames would only cost power). Fades run at the display's rate. While
the view covers the window, the page under it isn't built at all. Per cover, the ground takes a
few milliseconds on a background thread, with a small cache (8 covers).

## Screenshots (Linux renderer, Helvetica-metric stand-in font)

![The view](2026-12-05/nowplaying-opus-view.png)
![Ambient: only the cover and the title, centred](2026-12-05/nowplaying-opus-ambient.png)
![A green cover's ground](2026-12-05/nowplaying-opus-view-green.png)
![A bright cover stays on ink](2026-12-05/nowplaying-opus-view-sunset.png)
![Mid cross-fade, held at 50 % (MARKIFY_NP_FADE=0.5)](2026-12-05/nowplaying-opus-crossfade.png)
![1000×680 window](2026-12-05/nowplaying-opus-small.png)
![Opened with the real F key, then left alone: ambient](2026-12-05/nowplaying-opus-keys-f.png)
![F with nothing playing: a quiet toast](2026-12-05/nowplaying-opus-nothing-playing.png)
![The expand button on the bar's cover (shown on hover; forced visible for this shot)](2026-12-05/nowplaying-opus-bar-expand.png)

I also checked through the real key dispatcher that `f` then `esc` returns to the album page,
`f` then `l` lands in the lyrics view, and `f` on Home with nothing playing shows the toast.

## Files

New, all mine:
- `crates/markify/src/views/now_playing.rs`: the view, its state (a GPUI global, so `MarkifyApp`
  gained no fields), actions, key bindings, the bar's expand button, the dev hook and layout tests.
- `crates/markify/src/views/now_playing_backdrop.rs`: blur, toning, drift paths and contrast tests.

Hooks elsewhere (one line each, or close to it):
- `views/mod.rs`: `pub mod now_playing;`
- `keys.rs`: `crate::views::now_playing::bind_keys(cx);` plus a line in the key table.
- `views/root.rs`: draw the view (`.children(now_playing)`), add its actions to the root, skip
  building the page while it covers the window, and put the expand button on the bar's cover.
- `dev.rs`: one match arm, `nowplaying[:<album>]`, `nowplaying-ambient[:<album>]` and `nowplaying-menu[:<album>]`.
- `app.rs` (round 2): `dismiss_now_playing(cx)` in `navigate`, `go_back` and `go_forward`.
- `views/root.rs` (round 2): the toast over the view, and the page's chevrons hidden while it's open.

Dev hooks:
- `MARKIFY_OPEN=nowplaying[:n]`: if nothing plays, play saved album n (or the next one with at least 5
  songs) from its second song, 37 % in. Then open the view with the controls held up and the drift
  held still, so renders are stable.
- `MARKIFY_OPEN=nowplaying-ambient[:n]`: the same, held in ambient.
- `MARKIFY_OPEN=nowplaying-menu[:n]`: the same, with the cover's right-click menu open.
- To show a scrub, the integration branch's `scrub:<per-mille>` step works with the view as well (`nowplaying:6,scrub:720`).
- `MARKIFY_NP_FADE=<0..1>` (with those screens): holds a song change's cross-fade at that point, for
  screenshots of the fade itself.

## Limits and open questions

- **No volume control in the view.** The bar is covered, so volume needs the bar (close the view)
  or a key. A quiet volume line could sit in the bottom-left corner; I left it out to keep the view
  plain. Owner's call.
- ~~The toast doesn't show over the view.~~ Fixed in round 2.
- **The cursor isn't hidden in ambient.** GPUI 0.3.11 has no public way to hide it
  (`hide_cursor_until_mouse_moves` is internal to the platform). The cursor stays where you left it.
- ~~"Playing from" repeats the album name.~~ Hidden in that case since round 2.
- **The cover is capped at 640 px** by the art cache's largest bucket (Spotify's largest image is 640
  too), so on a Retina screen a 498 pt cover is upscaled about 1.5×. It's soft but fine. Fetching
  Spotify's original-size art would need the artwork cache's help (core).
- ~~`j`/`k`/`↩` act on the hidden page.~~ They stand down since round 2.
- **Resume in the "Nothing playing" state** plays the recently played list, as the bar's Resume does. It doesn't replay
  the song that just ended. That seems right for "resume", but it's the owner's call.
- The lyrics branch has its own drifting ground (`lyrics_backdrop.rs`). The two are separate
  implementations of the same idea, and once both merge they could share one module.
- Not seen on a Mac. The Linux renderer has no Medium weight, so the 26 pt semibold title renders
  as Bold here. Spacing was tuned on these renders.
- I merged `origin/night/2026-12-05` (the live-data, library and states merges) into this branch
  so it lands cleanly. The merge commit itself (`598d232`) doesn't build, because the art cache
  moved to `hearth::art::Cover` and `play_tracks` gained `cx`. The next commit (`6f65ba0`) adapts
  the view. The view, ambient, cross-fade and toast shots were rendered again from the merged head.
- One commit on the branch is a temporary "show the expand button" commit, reverted right after.
  It was needed for the bar screenshot, because the renderer can't hover. The net diff is zero.
