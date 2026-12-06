# Remote playback ("Playing on Pixel 9"), 2026-12-05

Branch: `remote-playback` (off main d823f74). Build: passing. Tests: workspace passing, clippy clean.

## Done

When the account plays on another device and Markify isn't playing, the app shows that song:

- **Bar:** cover, title and artists, all linked like the local bar. The progress runs forward between polls. Under the artists sits a third line in the accent: the device glyph and "Playing on Pixel 9". Below 1100 pt of width it shows just the glyph and "Pixel 9", because the narrow column would otherwise cut the name off.
- **Now Playing:** the song, its progress, and "Playing on Pixel 9" where the transport would be.
- **Lyrics:** the remote song at the remote position. Clicking a line doesn't seek, because a seek would move the local player.
- **Queue panel:** "Now playing" shows the remote song plus a note. `/me/player` doesn't say what plays next on that device. The local queue would play here, not there, so the panel hides it until Markify plays.
- **Local playback wins.** The moment Markify plays or loads a song, the bar shows Markify's song and drops the remote one. While Markify plays, nothing is polled.

Where the pieces live:

- `markify-library/src/player.rs`:
  - the `/me/player` model;
  - `parse_player`, which reads 204 as "nothing anywhere";
  - `Remote`, which ignores Markify's own Soloist device ("Markify"), inactive devices and episodes, and extrapolates the position;
  - `Poller`, which decides when to ask: every 5 s with focus, at once on focus, every 60 s in the background, and nothing after 10 min in the background. It also asks 1 s after Markify stops or after the remote song should end. It never asks while Markify plays. Errors back off by doubling up to 5 min, at least as long as `Retry-After`. A 403 stops polling for the run.
  - Fixtures: `tests/fixtures/me_player*.json`.
- `markify-core`: `Live::player_state` is a GET of `/me/player*` only, through the session's HTTP client with a client token. A 401 retries once with a fresh token. `PlayerState::with_position` is also new.
- `markify/src/elsewhere.rs` is the app glue: conversion to the app's `Track`, `shown_now()`, the transport gate and the fixture.

## Controls: read-only, and why

- **The token.** `SessionTokens` uses the login5 token by default. That's the one Spotify's own clients use, and it carries the account's full scope. It almost certainly covers `user-modify-playback-state`, but the token is opaque, so the scope can't be confirmed offline, and I didn't ask Spotify. The keymaster fallback asks for `READ_SCOPES` only, which has no modify scope, and Spotify answers keymaster with 403 anyway.
- **Why it's still read-only:**
  1. Markify's transport is GET-only by design (`api/http.rs`, `token.rs`).
  2. The public Web API has answered this client id with 429 and `Retry-After: 59` around the clock (`api/mod.rs`, docs/lyrics-research.md).
  3. Remote commands can't be tested without touching the owner's account.
  4. The other route is connect-state player commands. They need Markify registered as a Connect device, which TODO.md already holds for the owner's OK.
- **What I built instead.** While the remote song shows, the transport rests:
  - The shuffle, previous, next and repeat buttons are grey, and the play disc is grey with the remote's play or pause glyph.
  - The seek line ignores clicks.
  - Space, the media keys and the play button show a toast: "Playing on Pixel 9. Control it there, or play a song here."
  - The bar's right-click menu drops Play next and Add to queue, because queueing with nothing loaded would start the song here.
  - `MarkifyApp::send` also drops transport commands as a backstop, so a paused local song can never resume and take over the account's playback.
  - Double-clicking a song still plays it here. That's the owner's explicit choice, and local playback then takes over.
- **No automatic transfer anywhere.**

## Risk: `/me/player` may always say 429

It lives on `api.spotify.com`, the host that rate-limits this client id. I send the same `client-token` and `app-platform: WebPlayer` headers as the pathfinder calls, which may help, but I haven't verified it. Per the brief, I made no live call. If it 429s, the poller asks about once a minute while the window has focus, and the bar just never shows a remote song. To check: run the app with a song playing on the phone. If nothing shows, `RUST_LOG=debug` logs `[elsewhere] rate limited …`.

## Skipped

- Podcast episodes, so `additional_types=track`.
- The remote device's queue, which would be one more request per poll.
- The remote device's volume. The volume slider stays Markify's own.
- macOS Now Playing and Control Center for the remote song. Taking it would capture the media keys.

## Testing

- `MARKIFY_REMOTE_FIXTURE=playing|paused|none` (fixture runs only) stages a fixture song on "Pixel 9", 37% in. The answer applies before the first frame, so shots are deterministic.
- Unit tests: 12 in `markify-library` (parsing, own device, inactive device, episode, extrapolation, schedule, backoff, `Retry-After`, 403) and 7 in `markify` (local wins, stale answers, fixture).
- Renders on lemonstuff are in `reports/2026-12-05-remote/`: the bar playing and paused at 1440×900 and 900×600, Now Playing, the queue panel, lyrics (by step and by the `l` key), the bar menu, and `none`.

Examples:

```
script/shot-remote remote-playback home out.png MARKIFY_REMOTE_FIXTURE=playing
script/shot-remote remote-playback nowplaying out.png MARKIFY_REMOTE_FIXTURE=paused MARKIFY_SIZE=900x600
script/shot-remote remote-playback album:0,queue out.png MARKIFY_REMOTE_FIXTURE=playing
```
