# Todo

Features and ideas. Milestones live in PLAN.md.

## From design review round 1 (still open)

- Like / unlike the playing song from the bar (⌘S), "Save to Liked Songs", "Add to playlist ▸" and "Remove from this playlist" in row menus, Follow / Following and Save / Saved on headers. These change the owner's library, so they need a write API in `Source` (core) and can't be exercised in tests (AGENTS.md). Read-only for now.
- ~~Library: a sort (Recently added, Recently played, A–Z, Artist), a list/grid toggle, and a local filter on `/` (P1-11).~~ Done (sort per tab, grid/list, `/` filter).
- Dragging a multi-selection: a stacked ghost of up to three covers with a count badge (P0-5); it drags the right songs already, with a text label.
- ~~⌘K with nothing typed: open on context ("Play next: <selected thing>"), then recent destinations, then commands (P2-6).~~ Done (selection or page, then Recent, then commands).
- Crossfade the wash (about 400 ms) when the page or song changes (review "wow" list).
- The idle bar resumes the last played *song*; resume its *context* once the source says where a recent song was played from.
- ~~Sidebar alignment: nav icons in a 26 pt box so nav labels and playlist names share one x (P2-1).~~ Done.
- ~~Header rhythm: meta line's baseline on the art's bottom edge (P2-2).~~ Done.
- Now Playing artwork (MPMediaItemArtwork from the cover; needs objc2-app-kit's NSImage).
- Animated level bars on the playing row move only while the app re-renders; check they animate smoothly in the live app.
- Playback while Spotify refuses audio keys: decide between waiting for librespot#1649 and an official-client route (Markify as a Spotify Connect remote for the Spotify desktop app on this Mac). Needs the owner's call, see reports/2026-12-05-core.md.
- Live player: retry the key check on a timer and tell the UI when keys come back (today it asks again on the next load after 5 minutes).
- Pathfinder: ship the scraped query hashes in a small file the app can update, and show "search is updating" while it refreshes them.
- Queue: undo for play now and new contexts (needs the previous track and position), and editing of tracks that are only upcoming because repeat wraps around.
- Artwork: let the UI pass its scale factor and prefetch the next screen of covers while scrolling.
- Recently played: per-track history (spclient gives 50 contexts with their last track; the Recents shelf may give more).

## Lyrics

- Wire the live source when the app has a session: `views::lyrics::set_source(cx, live_source(api))`. See `reports/2026-12-05-lyrics.md`.
- Keyboard inside the lyrics view: up and down to move between lines, Return to seek.
- An immersive mode that hides the now-playing bar and shows the cover and title in the view.
- Translations and romanization. Spotify's reply carries `transliteratedWords` and `translationLanguages`.
- Glide to the new line after a seek instead of snapping.
- Duet sides for real songs. LRCLIB's lyricsfile has no voice field today.
- Check LRCLIB word times by ear on a few songs and tune `assemble::plausible`.
