# Todo

Features and ideas. Milestones live in PLAN.md.

- ~~Playback while Spotify refuses audio keys~~: decided, playback goes through Spotify Soloist (`crates/markify-core/src/soloist`).
- Soloist as a Spotify Connect controller: transfer, `set_queue`, insert next and `skip_to` through connect-state (librespot-core has `put_connect_state_request` and `transfer`; player commands go to `/connect-state/v1/player/command/from/{from}/to/{to}`). Spotify would then see the real queue and context. Needs the owner's OK, because Markify registers as a Connect device on their account. Trade-offs are in reports/2026-12-05-core.md.
- Soloist: once it's run live, check the real event shapes against `soloist/protocol.rs` (`MARKIFY_SOLOIST_TRACE=1`) and turn the mock into a replay of a recorded session.
- Soloist: offer `playback update` in the app when fewer than 14 days are left (the CLI already warns).
- Playlist covers: prefetch covers for the next screen of playlists while scrolling (`Live::playlist_cover` is cached for a day).
- Live player: retry the key check on a timer and tell the UI when keys come back (today it asks again on the next load after 5 minutes).
- Pathfinder: ship the scraped query hashes in a small file the app can update, and show "search is updating" while it refreshes them.
- Queue: undo for play now and new contexts (needs the previous track and position), and editing of tracks that are only upcoming because repeat wraps around.
- Artwork: let the UI pass its scale factor and prefetch the next screen of covers while scrolling.
- Recently played: per-track history (spclient gives 50 contexts with their last track; the Recents shelf may give more).

## From design review round 1 (still open)

- Like / unlike the playing song from the bar (⌘S), "Save to Liked Songs", "Add to playlist ▸" and "Remove from this playlist" in row menus, Follow / Following and Save / Saved on headers. These change the owner's library, so they need a write API in `Source` (core) and can't be exercised in tests (AGENTS.md). Read-only for now.
- ~~Library: a sort (Recently added, Recently played, A–Z, Artist), a list/grid toggle, and a local filter on `/` (P1-11).~~ Done (sort per tab, grid/list, `/` filter).
- ~~Dragging a multi-selection: a stacked ghost of up to three covers with a count badge (P0-5); it drags the right songs already, with a text label.~~ Done: a stack of up to three covers, the count on its corner, "First song and n more".
- ~~⌘K with nothing typed: open on context ("Play next: <selected thing>"), then recent destinations, then commands (P2-6).~~ Done (selection or page, then Recent, then commands).
- ~~Crossfade the wash (about 400 ms) when the page or song changes (review "wow" list).~~ Done: page and bar, eased, frames only while fading; a loading page keeps the old wash.
- The idle bar resumes the last played *song*; resume its *context* once the source says where a recent song was played from.
- ~~Sidebar alignment: nav icons in a 26 pt box so nav labels and playlist names share one x (P2-1).~~ Done.
- ~~Header rhythm: meta line's baseline on the art's bottom edge (P2-2).~~ Done.
- Now Playing artwork (MPMediaItemArtwork from the cover; needs objc2-app-kit's NSImage).
- Animated level bars on the playing row move only while the app re-renders; check they animate smoothly in the live app.

## From design review round 1, Gemini (Neon), still open

- ~~Row states (N-P1-3): playing, hover, keyboard cursor and multi-select never share one fill; the cursor shows only in the pane with the keyboard.~~ Already so: playing has no ground, hover is ROW, the cursor HOVER_STRONG (page cursor only when the page has the keyboard, queue selection only when the queue has it), several selected the accent tint.
- Track rows at wide windows (N-P1-4): not changed. At 1440 the content is about 1130 pt, which is the cap Neon suggests; capping wider windows would leave an empty band on the right. Owner's call (see the report).
- ~~Search field (N-P1-13): an × to clear while there's a query, in place of ⌘F.~~ Done. The caret and focus ring come from the input as before.
- Songs in your playlists in search (N-P0-5, rest): liked songs lead search now; songs that are only in playlists need the library store. The mirror is wired (aeb898e); next, search and ⌘K through `mirror.library().search()` once a real sync has run.
- ~~Bar weight (N-P2-2): volume fill quiet at rest (accent on hover), inactive shuffle and repeat a step dimmer than previous and next.~~ Done.
- ~~Queue panel (N-P2-4): keep the key footer whenever the queue has the keyboard, "⌥↑/↓ move".~~ Done: pinned under the list, the list fades above it.
- ~~Menus (N-P2-5): Flint's popover padding, one verb ("Play"), "Go to album / artist" in the queue menu.~~ Done (padding and verb already matched; the queue menu gained Go to).
- ~~Unavailable songs (N-P2-8): a touch more legible, and a tooltip saying why.~~ Done.
- ~~Card play button (N-P2-9): a soft shadow so it holds over bright covers.~~ Already had one.

## Library mirror (wired 2026-12-05, library 9bb58af)

- **Library crate: `complete` should require `items_error IS NULL`.** A playlist whose items fetch failed (404/403) is reported complete with no items. The app works around it (`MirrorSource::playlist` asks Spotify when a stored playlist has no rows but a non-zero count); the proper fix belongs in the library's playlist query. For the next library session.
- Search and ⌘K through the mirror's `search()` (typo-tolerant, every song in every playlist), not only the liked songs in memory.
- `record_play()` when a song starts, so Home's "Recently played" updates at once.
- Sync on window focus as well as every 15 min.
- Sign-out: `mirror.library().clear()`.
- Made for you: hide the section if every mix fails to open (see docs/library-integration.md, risk 2).
- First real sync: in the morning, with the owner. About 420 requests; check the log for `resuming failed` lines and that Liked Songs' count matches the official client.
