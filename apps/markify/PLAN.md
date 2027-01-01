# Markify plan

A native Spotify client for macOS (Linux builds come free with GPUI). It should fully replace the
Spotify app for its owner, who pays for Premium, and share one design language with Flint.

## Product spec (from the owner, binding)

The bar is "amazing": nothing half done, nothing placeholder-looking. Powerful features sit behind
a plain, quiet UI that doesn't push itself at you.

- **Music only.** No podcasts, audiobooks, videos or shows anywhere.
- **The owner's library comes first, not Spotify's advertising.** Home is *their* stuff: recently
  played (from their own listening), Liked Songs, their playlists, saved albums, followed artists.
  Personalized playlists (Daily Mixes, Discover Weekly, Release Radar, other "Made for you" mixes)
  are welcome in one quiet section. Never show editorial or promoted playlists, browse
  categories, "trending", charts, ads or upsells. Search is Spotify's catalog; the Library's
  own search (its search button, `⇧⌘F`) looks only in the owner's library (instant, local).
  The Library's filter (`/`) only narrows the tab on screen by name.
- **Queue in one gesture, front or back.** Everywhere a track, album or playlist appears:
  - `⌥↩` / "Play next" puts it at the **front** of the queue, `⇧↩` / "Add to queue" at the
    **back**, `↩` plays now.
  - Right-click menu with the same actions. Hovering a row shows small, quiet buttons.
  - Multi-select (⇧-click, ⌘-click, ⇧j/k) queues many tracks at once. Dragging onto the queue
    panel also works.
  - The queue panel reorders by drag and by `⌥↑/⌥↓`, removes with `⌫`, and has "Clear".
  - A short, quiet confirmation ("Playing next: …") with undo (`⌘Z`).
- **Lyrics as good as Spicetify's "Beautiful Lyrics" or better.** A full-window lyrics view:
  - Background from the album art, blurred and slowly moving, still dark enough for Flint's ink
    feel.
  - Large type. The active line is bright, with word-by-word (or syllable) highlighting when the
    data has it, and smoothly interpolated otherwise. Past and future lines fade.
  - Spring-smooth scrolling. Clicking a line seeks to it. Instrumental gaps show as softly
    breathing dots. Background vocals are smaller. Duets align left and right when the data
    supports it.
  - Opens with `L` or a small button in the now-playing bar. When lyrics are open the rest of the
    UI gets out of the way.
- **Hidden power, plain surface.** A ⌘K command palette that reaches everything (go to any
  playlist, album or artist, every queue action, every setting). Full keyboard navigation.
  Context menus. Hover-revealed actions. No permanent clutter or badge noise.

## Who owns what tonight

Parallel agents work in separate worktrees and branches. Stay inside the files you own, so
merging stays easy. If you need something from another area, write it down in your report or
add a small, clearly named function to your own crate.

| Workstream | Branch | Owns |
|---|---|---|
| UI lead (integration branch) | `night/2026-12-05` | `crates/markify` (views, app, dev hooks), `crates/hearth`, merging the other branches |
| Playback + Spotify data | `night/2026-12-05-core` | `crates/markify-core/src/{session,live_player,api,token,artwork}*` and the live backend behind the existing player/library traits |
| Lyrics | `night/2026-12-05-lyrics` | new crate `crates/markify-lyrics` (fetch, parse, timing) and `crates/markify/src/views/lyrics*.rs` |
| Library store + search (on lemonstuff) | `night/2026-12-05-library` | new crate `crates/markify-library` (local SQLite mirror of the owner's library, incremental sync, instant search) |

## Architecture

```
crates/
  hearth/         shared GPUI design kit: tokens + widgets taken from Flint, plus music pieces.
                  Written so it can move to its own repo and Flint can depend on it later.
  markify-core/   no UI: librespot session, player, Web API client, artwork cache, fixtures
  markify-local-files/  no UI: the owner's own music files, found, read and decoded
  markify/        the GPUI app: views, dev hooks (fixture / open / screenshot)
```

- **Stack:** `gpui-kit = "0.9.0"`, `gpui-pre`/`gpui-pre-platform = "=0.3.11"` behind a
  `screenshots` feature, exactly as in `~/Dev/Flint/crates/flint/Cargo.toml`.
  `librespot = "0.8.0"` (core, playback, metadata; the `connect` part comes later).
- **Login:** librespot's cached credentials in `~/Library/Application Support/markify`
  (`credentials.json`). If they're missing, or Spotify stops taking them, the app's Sign in runs
  the OAuth flow of `librespot --enable-oauth` itself (`markify-core/src/sign_in.rs`).
- **Data:** a Web API access token comes from the librespot session (login5 / token provider),
  so no developer app is needed. Use it for library, playlists, albums, artists and search, and
  fill any gaps with librespot's metadata. Respect `Retry-After`.
- **Audio:** the librespot player with the sink picked at startup: null unless `MARKIFY_AUDIO=1`.
  Player events drive the UI through a channel into GPUI.
- **Artwork:** downloaded once and kept in a disk cache (`~/Library/Caches/markify/art`),
  decoded at display size. Copy Flint's `images.rs` approach.

## Design brief

The source of truth is `~/Dev/Flint/crates/flint/src/theme.rs` and `views/widgets.rs`. Copy them
into `hearth` (credit Flint in the module docs) and don't invent a second palette.

- **Flint's language, unchanged:** one ink ground (`BG 0x151515`), whitespace instead of rules,
  the Flint text ramp (`INK`…`HINT`), Helvetica Neue, the same page rhythm (`DRAG_BAND`,
  `PAGE_TOP`, `TOP_ROW`, `ROW_HEIGHT`, button sizes), the same popovers, pills, toggles,
  text actions and key hints.
- **One accent: Flint's blue** (`ACCENT 0x6f9df0`) for controls, the active track, progress and
  focus.
- **Album art replaces avatars as the only ornament.** Square, small corner radius, no borders
  or drop shadows. Rows: 40 px art. Album and playlist headers: about 200 px. Now-playing bar:
  56 px.
- **Art tint:** album, playlist and artist pages, and the now-playing bar, get a faint wash
  from the cover's dominant color, desaturated and darkened so the ground still reads as Flint's
  ink and text contrast never drops. A vertical fade into `BG` over the header, nothing beyond it.
  Controls stay blue.
- **Layout:** left sidebar (Home, Search, Library; then playlists) → main page → a full-width
  now-playing bar at the bottom. The queue opens as a right-hand panel.
- **Track rows** follow Flint's conversation rows: number or art, title (STRONG) over artist
  (META), album (DIM), duration right-aligned (QUIET, tabular figures). The playing row shows
  the title in the accent. Hover = `HOVER`.
- **Keyboard first, like Flint:** space play/pause, ⌘→/⌘← next/previous, ⌘F search, ⌘L
  library, j/k move through rows, enter plays.

## Milestones

Each one ends with passing tests, a commit, and screenshots for anything visible.

1. **Workspace.** Three crates build. The window opens with Flint's background and drag band.
   Dev hooks: `MARKIFY_FIXTURE`, `MARKIFY_OPEN`, `MARKIFY_SHOT`, `MARKIFY_AUDIO`.
2. **hearth.** Flint's tokens and widgets ported, plus `artwork(...)` (image or generated
   placeholder), `art_tint(...)` (dominant color → safe wash) and `track_row(...)`. Unit tests
   for the tint math: contrast against `BODY` text stays readable.
3. **Fixture library + UI shell.** Generated library (playlists, albums, artists, ~300 tracks)
   with procedurally generated cover art (gradients and shapes, nothing copyrighted). Screens:
   home, library, album, playlist, artist, search, queue panel, now-playing bar. Every screen
   reachable with `MARKIFY_OPEN`. Iterate on each screen with screenshots until it matches
   the brief.
4. **Playback core.** `markify-core::Session` from cached credentials. `Player`: load URI, play,
   pause, seek, next, previous, volume, queue. Events: track changed, position, paused,
   ended. Test behind `MARKIFY_LIVE=1`: play 10 s of one track into the null sink and assert
   the position advanced. A small `markify-cli` binary (`play <uri>`, `whoami`) for checking by hand.
5. **Real data.** Token from the session, then the Web API: the owner's playlists, saved albums,
   followed artists, playlist and album tracks, search. Artwork cache. Read-only.
6. **Wire it up.** The app runs on real data without `MARKIFY_FIXTURE`. Playback controls,
   double-click or enter on a row plays it, the now-playing bar follows player events.
7. **macOS polish** (stretch). Now Playing info + media keys (`MPNowPlayingInfoCenter` /
   `MPRemoteCommandCenter` through objc2), `script/app` that bundles and installs
   `/Applications/Markify.app` like Flint's (build and bundle only; don't launch it with sound).
8. **Later:** Spotify Connect (show up as a device, control others), lyrics, radio and
   recommendations, offline mode (encrypted cache only), Linux packaging.

## Night runs

Night runs happen on the owner's MacBook (plugged in, lid open, kept awake with `caffeinate`).
Work through the milestones in order. If one is blocked, write down why in the report and move
to the next thing that isn't blocked. Leave the branch building.

### Report template (`reports/YYYY-MM-DD.md`)

```
# Night run YYYY-MM-DD
Branch: night/YYYY-MM-DD @ <sha>   Build: passing/failing   Tests: n passed

## Done
## Screenshots   (one line each: ![album](YYYY-MM-DD/album.png))
## Not done / blocked (and why)
## Questions for the owner
## Next run should start with
```
