# Working on Markify

Markify is a native desktop Spotify client in Rust with GPUI (via `gpui-kit`, the same stack as
Flint in `~/Dev/Flint`). Playback and the Spotify protocol come from librespot. It is for the
owner's personal use with their own Premium account. Read PLAN.md before starting.

## Hard rules

- **Silent by default.** Every run an agent starts uses the null audio sink. Sound only plays
  when `MARKIFY_AUDIO=1` is set or in the installed app (`/Applications/Markify.app`, which
  plays sound because Finder can't pass it variables). Agents never set `MARKIFY_AUDIO=1` and
  never launch the installed app. The owner may be asleep.
- **Never take over the owner's playback.** Don't transfer playback away from their other devices
  through Spotify Connect, and don't change their queue, volume or devices. Keep live playback tests
  short (at most 15 seconds of one track) and few, because they show up in the owner's listening history.
- **No ripping.** Never write decrypted audio to disk outside librespot's own cache. No export or
  download-to-file features.
- **Don't change the owner's library** (playlists, saved tracks, follows) in tests. Read-only
  calls only, unless the owner asks for something specific.
- **Credentials** live in `~/Library/Application Support/markify` (the librespot credentials cache).
  Never print, commit or copy them anywhere else.
- **Flint is read-only.** Look at `~/Dev/Flint` for patterns (theme, widgets, dev hooks,
  `script/app`), but never edit, build into or run anything there, and never touch its mail
  database.
- **Clean up processes.** Quit every Markify or librespot process you start. Check with
  `pgrep -fl "markify|librespot"` before you finish.
- **No library syncs from agents.** A live run starts a library sync, about 420 requests against
  the owner's account the first time. Agents set `MARKIFY_NO_SYNC=1` on every live run unless the
  owner asks for a sync. `script/shot` sets it for you.

## Workflow

- Work in a git worktree under `~/.worktrees/Markify/<branch>`, never directly on `main`.
  Commit small and often, push your branch, and never merge into `main` (the owner decides).
- `cargo test` must pass before each commit. `cargo clippy` warnings in new code get fixed.
- Track defects in ISSUES.md: add them as you find them, and strike an item through (with the
  fixing commit) instead of deleting it. Features and ideas go in TODO.md.
- When you finish a session, write a report in `reports/YYYY-MM-DD.md` (template in PLAN.md)
  with the screenshots you took in `reports/YYYY-MM-DD/`.

## Looking at the UI

Do this after every visible change. Don't commit UI you haven't looked at.

No explainer text in the UI. Don't add sentences that explain a section ("Similar songs Spotify plays when this ends"), and don't add how-to hints in empty states ("Double-click a song…"). Titles and labels are enough: an empty state gets a short title at most. Errors may still say what went wrong and offer an action.

```bash
# Fake library with generated cover art: no network, no account, no sound
MARKIFY_FIXTURE=1 MARKIFY_OPEN=album:0 MARKIFY_SHOT=/tmp/markify-album.png \
  cargo run -p markify --features screenshots
```

Then open the PNG and check it against the design brief in PLAN.md. `MARKIFY_OPEN` takes a
screen name (see `crates/markify/src/dev.rs`), and `MARKIFY_SHOT` saves the window's frame and
quits. This needs no screen-recording permission (the same approach as Flint's `FLINT_SHOT`).
