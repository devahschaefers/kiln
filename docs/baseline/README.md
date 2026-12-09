# Baseline: Flint and Markify as imported

The "before" state every extraction into `crates/` is checked against. Measured on
lemonstuff (Ubuntu 26.04, Ryzen 5 2600X, 15 GB, shared with other agents compiling; load
average 12–44 during the runs) on 2026-12-05, branch `baseline` from Kiln main `1626c0d`,
no app code changed. rustc/cargo 1.99.1, Mesa 26.0.8 (lavapipe).

To reproduce or check a branch:

```bash
tools/cargo-checks.sh <worktree>               # build, test, clippy; both apps, one cargo at a time
tools/linux-render/baseline.sh <worktree>      # re-render the screens below and pixel-compare
```

## Checked 2026-12-08 (branch `markify-2ca6504`, after the Markify sync of 2ca6504): 3 screens added

Markify took in 23 upstream commits, mostly Spotify Connect and Soloist fixes
([docs/sync/markify-2ca6504.md](../sync/markify-2ca6504.md)). **No screen changed:** all 30
screens above were byte-identical on the branch. Three new screens cover the bar states upstream
added (`MARKIFY_REMOTE_FIXTURE`, a pretend Spotify Connect): `remote-none` (nothing plays
anywhere), `remote-offline-queue` (the queue while Spotify Connect can't be reached) and
`remote-offline-900x600` (the bar's offline line in a narrow window). Each was rendered six
times, three from upstream's own tree at 2ca6504 (built alone, no `kiln_*` code in the binary)
and three from Kiln's, and came out the same every time.

Left out: `=here`, `=playing` and `=episode` never settle (the seek line moves). `=paused` and
`=offline` on Home flip between two frames that differ in 90 pixels by 1/255 in the cards' fade
(y 1382–1614), in upstream's tree as well. `=offline` at `MARKIFY_ZOOM=3` sometimes differs in
single rows at cover images' edges, like album-300. Upstream's tree gave one frame in 6 of 6
runs, and Kiln gave the same frame in 4 of 6.

The 3 new PNGs are in `~/.local/share/kiln-render/markify-2ca6504/baseline/markify/` until the
branch merges. After the merge, copy them into the store
(`cp ~/.local/share/kiln-render/markify-2ca6504/baseline/markify/*.png ~/.local/share/kiln-render/baseline/markify/`).
Until then, `baseline.sh --app markify` from the merge commit on stops at `remote-none`
("no stored baseline").

## Re-recorded 2026-12-08 (branch `markify-ee8c109`, after the Markify sync of ee8c109)

Markify took in 39 upstream commits (zoom caps and scopes, the queue drawer, menus that
fit the window, rows that give way; plan and as-built notes in
[docs/sync/markify-ee8c109.md](../sync/markify-ee8c109.md)). Every Markify screen was
first checked against upstream's own tree at ee8c109 (apps/markify replaced by upstream's,
rendered the same way): all of them byte-identical. Of the 10 screens here before, only
**palette** changed (upstream dropped the active row's key hints); the other nine kept their
sha256. 14 screens were added, at other zooms and window sizes (`MARKIFY_ZOOM`, now
kiln-dev's `<P>_ZOOM`): 300% home, library, palette, queue with its menu; 110% and 50%
album; 900×1400 at 300% (library list, search, album) and at 100% (queue); 900×600
(palette, album, liked; the album's menu at 300%). Each was rendered five times (twice from
upstream's tree, three times from Kiln's) and came out the same every time.

Left out, though Kiln matches upstream on them: `album:0` at 1440×900 zoomed to 175% and
up (album-175, album-200 / `zoom:2`, album-300, menu-300, queue-300). One device-pixel row
at the sidebar's foot (y = 1616 of 1800, 120–130 px wide, up to 18/255) differs now and
then, in upstream's own renders too, so they can't be hashed.

The PNGs for this record are in `~/.local/share/kiln-render/markify-ee8c109/baseline/markify/`
until the branch merges: the shared store still holds main's palette.png, which main's
manifest checks. After the merge, copy them over the store
(`cp ~/.local/share/kiln-render/markify-ee8c109/baseline/markify/*.png ~/.local/share/kiln-render/baseline/markify/`).

## Re-recorded 2026-12-06 (main `dfa70a6`, after the Markify sync of 0156e2d)

Markify took in 21 upstream commits (Spotify Connect devices, playing elsewhere), so the
baseline was re-recorded from a clean main checkout (`baseline.sh <main worktree> --record`).
**No screen changed:** all 16 new PNGs are byte-identical to the previous baseline, and
`screens.tsv` kept every sha256. Counts on main at `dfa70a6` (same build settings as below):

| | Flint | Markify | `crates/` |
|---|---|---|---|
| build (`--features screenshots`) | 0 warnings | 1 warning (`SearchScope::route`, as before) | n/a |
| `cargo test --workspace` | 329 passed | 423 passed, 3 ignored | 21 passed, 1 ignored |
| clippy | 0 warnings | 0 warnings | 0 (`-D warnings`) |

The tables below are the original 2026-12-05 measurements (Flint 330 then; Markify 409).

## Build, test, clippy

Every command ran in the app's own workspace with `CARGO_BUILD_JOBS=3 nice -n 5`,
`CARGO_TARGET_DIR=~/Dev/.kiln-target/<app>`, debug profile. All pass on Linux.

| | Flint (`apps/flint`) | Markify (`apps/markify`) |
|---|---|---|
| `cargo build -p <app> --features screenshots` | pass, 0 warnings; 33m13s cold | pass, **1 warning** (pre-existing: `SearchScope::route` never used, `crates/markify/src/app.rs:105`, dead only with `screenshots` on); 17m46s cold |
| `cargo test --workspace` | pass: **330 passed**, 0 failed, 0 ignored; 3m02s | pass: **409 passed**, 0 failed, **3 ignored**; 9m04s (part of it waiting on another cargo's lock in the same target dir) |
| `cargo clippy --workspace --all-targets` | pass, **0 warnings**; 4m07s | pass, **0 warnings**; 1s in the run (another clippy with the same flags had just checked that target dir), 14s rechecked after touching every crate root: still 0 |

Tests per crate:

- Flint: `flint` 20, `flint-core` 260, `flint-html` 49 + `known_cases` 1, `xtask` 0, doc-tests 0.
- Markify: `hearth` 15, `markify` 108 (+1 ignored), `markify-cli` 0, `markify-core` 115 + `live` 4,
  `markify-library` 8 + `bench` 1 + `fixtures_sync` 5 + `open_concurrently` 2 + `queries` 6 +
  `search` 11 + `sync_incremental` 21 + `typed_sync` 13, `markify-lyrics` 82 (+1 ignored) +
  `hostile` 13, `markify-macos` 4, doc-tests 1 (+1 ignored).

Tests that don't really run here (they pass or are ignored without doing their work):

- Network / account: `markify::views::lyrics::tests::session_lyrics_live` (ignored: needs the
  owner's Spotify session), `markify_lyrics::source::tests::lrclib_live` (ignored: needs the
  network), the `hearth` caret doc-test (ignored). Flint's `imap_live` tests return early
  unless `FLINT_IMAP_TEST` points at a GreenMail server (README), so they count as passed.
- Mac-only: `markify-macos` is a no-op with the same API off macOS (its 4 tests cover the
  portable parts); everything behind `cfg(target_os = "macos")` (Flint's `applog`, menus;
  Markify's Now Playing and media keys) isn't compiled or tested here. The demo mailbox's
  accounts have no credentials, so Flint logs a sync error for each (expected).

## Baseline renders

16 screens, 2880x1800 (1440x900 at 2x), lavapipe, rendered with
`tools/linux-render/render.sh`. The manifest with each PNG's sha256 is
[`screens.tsv`](screens.tsv); the PNGs are in `~/.local/share/kiln-render/baseline/<app>/`
(not committed).

| App | Screen | Steps |
|---|---|---|
| Markify | home | `home` |
| | album | `album:0` |
| | liked | `liked` |
| | library | `library` (playlists) |
| | library-albums | `library:albums` |
| | artist | `artist:0` |
| | search | `search:tide` |
| | palette | `palette` (command palette) |
| | menu | `album:0,menu:0` (a song's context menu) |
| | queue | `album:0,play,pause,queue` |
| Flint | list | (none: the inbox) |
| | thread | `thread:0` |
| | search | `search:garden` |
| | compose | `compose` |
| | settings | `settings` |
| | context | `context` (a conversation's context menu) |

With the final tooling, each was rendered at least five times (record plus four checks;
`menu` five, the others six) and came out pixel-identical every time.

Not in the set, because they don't reproduce:

- **Markify lyrics** (`album:0,play,lyrics:30,pause` and variants): whether the lyrics view is
  up when the frame settles, the playback position and the slowly drifting ambient
  background all depend on how the 150 ms steps race the fixture player.
- **Markify Now Playing** (`nowplaying`, `nowplaying,wait:600,pause`,
  `album:0,play,pause,nowplaying`): the same race; sometimes the album page is grabbed
  instead, and the ambient background differs by up to 230/255 between runs.

Known quirks that are in the baseline as they are (deterministic, but worth knowing):

- Flint's `thread` screen shows "1 change couldn't sync to Gmail" (the demo accounts have no
  credentials; the sync error is logged on every run).
- gpui-component asks for `.SystemUIFont`, which Linux doesn't have, and falls back (logged).

### What makes the renders reproducible

- **The clock.** `seed_demo.py` dates every message relative to `time.time()`, and Flint
  formats dates against `chrono::Local::now()` ("10:00 AM", "Yesterday", "Tue"). Neither app
  has a clock override, so `render.sh` preloads `tools/linux-render/fakeclock.c`: the wall
  clock starts at 2026-11-04 10:30:00 UTC (a Wednesday) in every process, `TZ=UTC`, and
  monotonic clocks are left alone. The seed script runs under the same clock. No app code
  changed. (The seed's Message-ID headers use `uuid4`, which the UI doesn't show.)
- **One llvmpipe thread** (`LP_NUM_THREADS=0`). With worker threads, the same frame came
  out with ±1 differences in blended areas (the fade over Home's saved albums).
- **A private, empty HOME, no session D-Bus,** so nothing from the desktop (dark-mode
  setting, a11y bus, caches, Markify's recents) leaks in.
- **Settling:** 2 s after the window maps, then a grab every 250 ms until the frame has held
  for 1.5 s. The first version (two grabs 0.5 s apart) grabbed Flint's search before its
  results came in, compose before it opened, and Markify's palette before covers loaded.
- PNGs are written without timestamps (`convert -strip`), so equal pixels give equal sha256.
