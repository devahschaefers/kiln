# Todo

Features and ideas. Milestones live in PLAN.md.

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
- Playback while Spotify refuses audio keys: decide between waiting for librespot#1649 and an official-client route (Markify as a Spotify Connect remote for the Spotify desktop app on this Mac). Needs the owner's call, see reports/2026-12-05-core.md.
- Live player: retry the key check on a timer and tell the UI when keys come back (today it asks again on the next load after 5 minutes).
- Pathfinder: ship the scraped query hashes in a small file the app can update, and show "search is updating" while it refreshes them.
- Queue: undo for play now and new contexts (needs the previous track and position), and editing of tracks that are only upcoming because repeat wraps around.
- Artwork: let the UI pass its scale factor and prefetch the next screen of covers while scrolling.
- Recently played: per-track history (spclient gives 50 contexts with their last track; the Recents shelf may give more).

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

## Lyrics

- Watch the lyrics follow a real song in a live run. Real lyrics, LRCLIB's word times included, have been seen in the view (`MARKIFY_LYRICS_TRACK`), but over the fixture player's clock, not in time with their own song.
- Give the core a typed "not found" for spclient reads, so lyrics needn't match librespot's error text (`views/lyrics.rs`, `NOT_FOUND`).
- Look at the view on an awake display: the line handoff, the drift, the bar's fade. All of it was judged from stills.
- Measure CPU on an awake display at 60 and 120 Hz. If 120 Hz is too dear, hold the view to 60 frames a second while a synced song plays.
- A visible mark for the keyboard in the lyrics view. ↓ and ↑ step through lines now, but nothing tells the owner so.
- The bar repeats the cover and title while it shows over a wide lyrics page. Dropping them from the bar is the lead's file and the owner's call.
- A close button that appears with the bar. Today it is the mic button, `l` or Esc.
- A quiet "back to the song" pill while the wheel has moved the page away, and a thin scroll thumb for unsynced text.
- The seek time on a hovered line.
- Ease the fill and glow to rest on pause instead of freezing them.
- Translations and romanization. Spotify's reply carries `transliteratedWords` and `translationLanguages`.
- Duet sides for real songs. LRCLIB's lyricsfile has no voice field today.
- Check LRCLIB word times by ear on a few songs and tune `assemble::plausible`.
- Word-by-word fill for right-to-left lines (Arabic, Hebrew). Today the whole line lights.
- Letter spacing for the large type, once GPUI can do it.
- Screenshots of the lyrics ground are 2 MB each because of the grain. Trade them for JPEG if the repo weight matters more than the gradients.

## From design review round 2 (Opus and Neon)

Done tonight: search match marks (f6a6dd4), search ghost rows (fd7842d), sort-menu check column (712f1d5), header action row (d319589), Liked Songs as a context (63d9412), artist "Show all N" (98f9921), countdown figures and detail contrast (1900fef), veil grounds over the wash (6d7a6e2), setup page layout and bar padding (d424e48), toggle dots (a9b8f40), sidebar foot fade (0143fa6), "+N" on the queue button (b2dac2c).

Still open:
- ~~Search: ↩ / ⌥↩ / ⇧↩ act on the first song straight from the field (Neon P2-10).~~ Done (they did once Spotify answered; now also for liked matches, 9adc686). Still open: a visible cue on the row ↩ will hit.
- Search icon in the accent while the field has focus (Neon P2-10). `render_search` gets no `Window`, so the focus check needs plumbing.
- Setup page controls ("Add key", "Pair") once Soloist's real steps are known (Opus P1-10, the owner's question 3).
- Queue rows: Neon's note that a mouse-played row keeps its cursor slab. Music.app does the same (the clicked row stays selected), so left as is.
- Seek preview on hover (Neon delight 1): a ghost bar to the pointer and a time chip.

## Library mirror (wired 2026-12-05, library 9bb58af)

- **Library crate: `complete` should require `items_error IS NULL`.** A playlist whose items fetch failed (404/403) is reported complete with no items. The app works around it (`MirrorSource::playlist` asks Spotify when a stored playlist has no rows but a non-zero count); the proper fix belongs in the library's playlist query. For the next library session.
- Search and ⌘K through the mirror's `search()` (typo-tolerant, every song in every playlist), not only the liked songs in memory.
- `record_play()` when a song starts, so Home's "Recently played" updates at once.
- Sync on window focus as well as every 15 min.
- Sign-out: `mirror.library().clear()`.
- Made for you: hide the section if every mix fails to open (see docs/library-integration.md, risk 2).
- First real sync: in the morning, with the owner. About 420 requests; check the log for `resuming failed` lines and that Liked Songs' count matches the official client.
