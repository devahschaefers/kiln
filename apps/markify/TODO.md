# Todo

Features and ideas. Milestones live in PLAN.md.

- ~~Playback while Spotify refuses audio keys~~: decided, playback goes through Spotify Soloist (`crates/markify-core/src/soloist`).
- ~~Soloist as a Spotify Connect controller: transfer, `set_queue`, insert next and `skip_to` through connect-state (librespot-core has `put_connect_state_request` and `transfer`; player commands go to `/connect-state/v1/player/command/from/{from}/to/{to}`). Spotify would then see the real queue and context. Needs the owner's OK, because Markify registers as a Connect device on their account. Trade-offs are in reports/2026-12-05-core.md.~~ Done on branch `connect` (reports/2026-12-06-connect.md). Left: the one supervised live check listed there.
- ~~Playing elsewhere: control the other device (pause, next, previous, seek, "play here"). The bar shows it read-only today (`crates/markify/src/elsewhere.rs`). It needs either Web API writes (`PUT /me/player/pause` …, which breaks the GET-only transport and meets the 429s) or the Connect-controller route above. The owner decides; reports/2026-12-05-remote-playback.md has the details.~~ Done through the Connect controller: the transport, the queue and a device picker act on whichever device plays.
- ~~Playing elsewhere: check live that `GET /me/player` answers (the public Web API has said 429 to this client id before). If it never does, read the cluster through connect-state instead (same OK as above).~~ Moot: the cluster comes from connect-state, pushed; the `/me/player` poller is gone.
- Playing elsewhere: podcast episodes in the bar and queue (the other device's queue shows now, from the cluster). The bar shows an episode's title and show since `connect-fixes`; its art, chapters and the queue's episode rows are still to do. ~~Its volume from the bar.~~ Done 2026-12-22; the request is unverified (ISSUES.md).
- Soloist: once it's run live, check the real event shapes against `soloist/protocol.rs` (`MARKIFY_SOLOIST_TRACE=1`) and turn the mock into a replay of a recorded session.
- Soloist: offer `playback update` in the app when fewer than 14 days are left (the CLI already warns).
- Playlist covers: prefetch covers for the next screen of playlists while scrolling (`Live::playlist_cover` is cached for a day).
- Live player: retry the key check on a timer and tell the UI when keys come back (today it asks again on the next load after 5 minutes).
- Pathfinder: ship the scraped query hashes in a small file the app can update, and show "search is updating" while it refreshes them.
- Queue: undo for play now and new contexts (needs the previous track and position), and editing of tracks that are only upcoming because repeat wraps around.
- Artwork: let the UI pass its scale factor and prefetch the next screen of covers while scrolling.
- Recently played: per-track history (spclient gives 50 contexts with their last track; the Recents shelf may give more).
- Later (owner, 2026-12-06): features Spotify's public API retired for new apps, all available the way Spotify's own clients get them (pathfinder / spclient, no developer app): ~~"Fans also like" on artist pages~~ (done 2026-12-22 from `queryArtistOverview`: 20 of ~40; `queryArtistRelated` from the artist route's chunk would have them all), song and artist radio, Browse genres & moods on the empty Search page, and per-song details (tempo, key, energy; least certain). Autoplay should come with the Connect controller work.

## From design review round 1 (still open)

- ~~Like / unlike the playing song from the bar (⌘S), "Save to Liked Songs", "Add to playlist ▸" and "Remove from this playlist" in row menus.~~ Done on branch `markify-library-writes` (621784e core, 4e470d4 UI; reports/2026-12-10-library-writes.md): the bar's heart, ⌘S, ⌘K, and the row, queue and bar menus, for one song or a selection. Tested on the fixture only; the first real use is a check (ISSUES.md).
- Follow / Following and Save / Saved on headers (playlists, albums, artists). The write path is there now (`Source` in core); these need their own endpoints (collection sets `artist`, `album`, and the rootlist for playlists).
- ~~Playlists: create, rename, describe, change the cover, delete; reorder songs by drag and ⌥↑/⌥↓; folders in the sidebar and library; drop songs on a sidebar playlist.~~ Done on branch `t3/markify-playlist-management` (reports/2026-12-22-playlist-management.md). Tested on the fixture only; the first real use is a check (ISSUES.md).
- Playlists, next: make, rename and move folders; drag playlists to reorder them; drop an album or playlist on a playlist (adds its songs); drop songs on "+" for a new playlist; drop songs from elsewhere at a place in the open playlist; take a followed playlist out of the library; undo for playlist edits; folder rows for the keyboard on the library page.
- Adding a song a playlist already has: ask, as Spotify does ("Already added. Add anyway?"). Today it adds a second copy.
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

## Lyrics

- Replace `serde_yaml` (deprecated, unmaintained, no advisory) in `markify-lyrics`. It reads LRCLIB's word-timed lyricsfile. Options: a maintained fork (`serde_norway`, `serde_yaml_ng`), `yaml-rust2`, or a small reader for just the shape LRCLIB serves. Until then `lyricsfile::parse` refuses large or deeply nested documents before the YAML reader sees them.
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
- ~~Search: ↩ / ⌥↩ / ⇧↩ act on the first song straight from the field (Neon P2-10).~~ Done (they did once Spotify answered; now also for liked matches, 9adc686). The row ↩ will hit wears the cursor while the field has the keyboard (292e23e).
- ~~Search icon in the accent while the field has focus (Neon P2-10).~~ Done.
- Setup page controls ("Add key", "Pair") once Soloist's real steps are known (Opus P1-10, the owner's question 3).
- Queue rows: Neon's note that a mouse-played row keeps its cursor slab. Music.app does the same (the clicked row stays selected), so left as is.
- ~~Seek preview on hover (Neon delight 1).~~ Done: a ghost bar to the pointer, and the left clock reads the pointer's time. A floating time chip ran into the transport, so there isn't one.
- ~~Toasts slide in (Neon delight 2).~~ Done (881ea2a).
- ~~Mini header once the page header scrolls away (Neon delight 3).~~ Done (1cdfac7): play disc, cover and title beside the chevrons.
- ~~Click the bar's title to find the song in its album or playlist (Neon delight 5, Opus "reveal").~~ Done (f4878c7), and ⌘J (30df498).
- `/` filter inside a long album or playlist (Neon delight 4). Not done: play, select, queue and j/k all work on row indices into the full list, so a filtered view needs an index map through every one of them. Worth its own session.
- Offline and rate limited with a synced mirror (Opus P1-9): the library stays, Home says "You're offline · your library, last synced 2 hr ago", the sidebar foot says it on other pages (355955a). Still open: artist pages and catalog search show the full-page message offline. They could show the mirror's own songs by that artist and a library-only search, with a "Needs a connection" line for the rest.
- "Resume shows where you stopped" (Opus delight 5): not done. Resume starts the song at 0:00 and recently played has no position, so a bookmark on the line would be wrong. Needs Spotify Connect's last position (a read-only `/me/player` call) first.
- A queued song flying to the queue button (Opus delight 1). The "+N" bubble covers the feedback; the flight is left.

## Library mirror (wired 2026-12-05, library 9bb58af)

- **Library crate: `complete` should require `items_error IS NULL`.** A playlist whose items fetch failed (404/403) is reported complete with no items. The app works around it (`MirrorSource::playlist` asks Spotify when a stored playlist has no rows but a non-zero count); the proper fix belongs in the library's playlist query. For the next library session.
- Search and ⌘K through the mirror's `search()` (typo-tolerant, every song in every playlist), not only the liked songs in memory.
- `record_play()` when a song starts, so Home's "Recently played" updates at once.
- Sync on window focus as well as every 15 min.
- ~~Sign-out: `mirror.library().clear()`.~~ Done 2026-12-22 (`crates/markify/src/account.rs`): Sign Out… in the app menu and ⌘K.
- ~~Signing in from the app itself, in the browser, in place of the Terminal command.~~ Done 2026-12-31 (`crates/markify/src/sign_in.rs`). The signed-out window still picks up a sign-in made elsewhere.
- Local Files: more than one folder; noticing a changed file without Rescan or a restart; lyrics inside the files.
- Local Files handed to and from other devices in Spotify's device list: waits for the owner's test on a real account (`crates/local-files-probe`).
- Songs of Local Files in Recently played: the library's mirror only keeps what Spotify can name.
- Made for you: hide the section if every mix fails to open (see docs/library-integration.md, risk 2).
- First real sync: in the morning, with the owner. About 420 requests; check the log for `resuming failed` lines and that Liked Songs' count matches the official client.
