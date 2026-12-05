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
- Library: a sort (Recently added, Recently played, A–Z, Artist), a list/grid toggle, and a local filter on `/` (P1-11).
- Dragging a multi-selection: a stacked ghost of up to three covers with a count badge (P0-5); it drags the right songs already, with a text label.
- ⌘K with nothing typed: open on context ("Play next: <selected thing>"), then recent destinations, then commands (P2-6).
- Crossfade the wash (about 400 ms) when the page or song changes (review "wow" list).
- The idle bar resumes the last played *song*; resume its *context* once the source says where a recent song was played from.
- Sidebar alignment: nav icons in a 26 pt box so nav labels and playlist names share one x (P2-1).
- Header rhythm: meta line's baseline on the art's bottom edge (P2-2).
- Now Playing artwork (MPMediaItemArtwork from the cover; needs objc2-app-kit's NSImage).
- Animated level bars on the playing row move only while the app re-renders; check they animate smoothly in the live app.
