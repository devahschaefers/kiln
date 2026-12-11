# Library writes (branch `markify-library-writes`)

Markify can now save songs to Liked Songs, remove them, add songs to the owner's playlists and remove songs from a playlist. These are Markify's first writes to the owner's library.

**No write has ever been sent to a real Spotify account.** Everything below was tested on the fixture library (`MARKIFY_FIXTURE=1`) and against byte-level expectations of the requests. The owner's first real use is the check: see [First real use](#first-real-use).

## What changed for the owner

- **A heart in the bar**, beside the playing song's name: outline when the song isn't in Liked Songs, filled and in the accent colour when it is. Clicking it, or **⌘S**, saves or removes the song. ⌘K has the same command ("Save playing song to Liked Songs" / "Remove playing song from Liked Songs"). Only songs show the heart; episodes and nothing-loaded don't.
- **Row menus** (any track list: albums, playlists, Liked Songs, search, artist pages) get a new group under the queue entries:
  - "Save to Liked Songs" or "Remove from Liked Songs". With several songs selected it reads "Remove from Liked Songs" only when every one of them is liked; otherwise it saves the ones that aren't.
  - "Add to playlist ›" opens the list of playlists the owner can edit (their own, plus collaborative ones) in place of the menu, with a "‹ Add to playlist" row at the top to go back. Esc goes back too; ↩ opens it from the keyboard.
  - "Remove from this playlist", on a playlist the owner can edit.
- **The queue panel's menu and the bar's menu** get the same Liked Songs and Add to playlist entries (the bar's shows ⌘S).
- **Changes show at once.** The heart, the Liked Songs page and its count, the playlist page and its count change before Spotify answers. When Spotify answers, a toast says what happened ("Added to Liked Songs", "Added 3 songs to Morning Coffee", "Removed from Morning Coffee"). If it refuses, the change is undone and the toast says so ("Couldn't save "Rain in the Light" to Liked Songs: you're offline").

## Screenshots

All on the fixture at 1440x900 (`RENDER_DISPLAY=:99`).

- ![row menu](2026-12-10-library-writes/row-menu.png) A playlist row's menu: Save to Liked Songs, Add to playlist ›, Remove from this playlist.
- ![add to playlist](2026-12-10-library-writes/add-to-playlist.png) "Add to playlist" opened: the back row, then the owner's editable playlists.
- ![bar liked](2026-12-10-library-writes/bar-liked.png) After ⌘S: the filled heart and the toast.
- ![liked page](2026-12-10-library-writes/liked-page.png) Liked Songs right after: the song on top, the count one higher (121).
- ![added](2026-12-10-library-writes/added.png) Three selected songs added to Morning Coffee (42 songs).
- ![removed](2026-12-10-library-writes/removed.png) One removed from Morning Coffee (38 songs).
- ![like failed](2026-12-10-library-writes/like-failed.png) A refused write (`fail-writes`): the heart goes back and the toast says why.
- ![multi](2026-12-10-library-writes/liked-multi-menu.png) Three liked songs selected: "Remove from Liked Songs".
- ![bar menu](2026-12-10-library-writes/bar-menu.png) The bar's menu with ⌘S.

## How it works

### Core: writes on `Source`

`markify_core::source::Source` gained four writes and one read:

| Method | What |
|---|---|
| `liked_uris()` | Every liked song's URI, for the hearts and the menus |
| `save_tracks(&[Track])` | Save to Liked Songs |
| `remove_saved_tracks(&[uri])` | Remove from Liked Songs |
| `add_to_playlist(playlist, &[Track])` | Append to a playlist |
| `remove_from_playlist(playlist, &[PlaylistRow])` | Remove rows from a playlist |

The writes default to a `ReadOnly` error, so a source that can't write says so instead of pretending. `PlaylistRow { uri, nth }` names a row as "the nth time this song appears in the playlist", which survives the list moving under it (episodes, filters, someone else's edit) better than an index would; `PlaylistRow::locate` turns rows back into indices against the playlist as it is now and fails if a row is gone.

`Playlist` gained `editable` (the owner's own playlists, and collaborative ones). Only editable playlists are offered in "Add to playlist" and get "Remove from this playlist".

Implementations:

- **Live** (`api/mod.rs`, `api/writes.rs`) sends the requests below. The Liked Songs paging is cached for 60 s so a library load's preview and URI list share one paging; a write clears it.
- **Fixture** keeps the changes in memory for the run (`fixture.rs`); `FAIL_WRITES` (dev step `fail-writes`) makes every write fail, to show the failure path.
- **Mirror** (`mirror/app_side.rs`) sends the write to Spotify first, then applies it to the local SQLite copy (`markify-library/src/local.rs`) so the change shows without waiting for a sync. If Spotify refuses, the local copy isn't touched. If Spotify took a playlist change but the local copy can't follow it (a row it doesn't have), the playlist's items are marked stale so the next sync refetches them.
- **Staged** and **LiveSource** (`session.rs`) forward.

### Endpoints chosen

The public Web API answers 429 around the clock for this client (ISSUES.md), so like the reads, the writes go where Spotify's own clients send them, through spclient (`Spclient::library_write`, which only accepts these two paths):

- **Liked Songs: `POST /collection/v2/write`**, body a `WriteRequest` protobuf (`collection2v2.proto`: username, set `"collection"`, items `{uri, added_at, is_removed}`, a client update id), content type `application/vnd.collection-v2.spotify.proto`. The same request saves or removes (`is_removed`), so sending it twice does no harm, and it goes through spclient's usual retries. Several songs saved together get `added_at` one second apart so they keep their order in Liked Songs.
- **Playlists: `POST /playlist/v2/playlist/{id}/changes`**, body a `ListChanges` protobuf (librespot's `playlist4_external`), content type `application/x-protobuf`. One delta against the playlist's current revision, read fresh just before: an `ADD` at the end for adds, or one `REM` per row for removals, highest index first so earlier removals don't shift later ones. Sent once, no retries: a resent add would add the songs twice.

Considered and not used: pathfinder's GraphQL mutations (`addToPlaylist`, `removeFromPlaylist`, `addToLibrary`). Their persisted-query hashes change with web-player releases, and removal needs the row's uid, which the reads don't keep.

### App

- `crates/markify/src/edits.rs`: the optimistic change, the background write, the toast, and undo on failure; the menu entries (`save_entries`).
- `interact.rs`: `MenuEntry::Submenu` and `MenuEntry::Back`; the context menu swaps in the submenu's entries and remembers where it was.
- `views/root.rs` (bar heart), `views/overlays.rs` (submenu rows), `views/palette.rs` (⌘K), `keys.rs` (⌘S; Esc and ↩ in submenus).
- Dev steps for renders: `like`, `likerow:<n>`, `addto:<i>`, `removerow:<n>`, `submenu`, `fail-writes`.

## Tests

New tests: `api::writes` (4, the request bytes for save, remove, playlist add and remove), `source` (3: rows count repeats, a missing row is an error, a read-only source refuses every write), `fixture::writes_change_this_runs_library_only`, `markify-library` local edits (2), the mirror (2: a write goes to Spotify and shows in the mirror at once; a refused write leaves the mirror alone), the submenu, and the toast wording.

Results on the final commit:

- `cargo test --workspace`: 527 passed, 0 failed, 3 ignored (the same 3 as on main).
- `cargo clippy --workspace --all-targets`: no warnings.
- Disk: the NVMe had 38-40 GB free during the work (other agents' targets); builds were incremental in the shared markify target, `~/Dev/.kiln-target` at 24 GB at the end.
- `cargo build -p markify --features screenshots`: builds (one warning that was there before: `route` unused in app.rs).
- Render baseline (`baseline.sh --app markify`): 20 of 26 identical. The 6 that differ are the intended ones: `menu` and `menu-900x600-300` (the two new menu entries; at 900x600 zoomed 3x the taller menu now opens to the right of the pointer), and `queue`, `queue-portrait`, `remote-offline-queue`, `remote-offline-900x600` (the heart in the bar; at 900 pt wide the song name truncates one word earlier to make room). The baseline should be re-recorded when this lands.

## First real use

Things only a real account can show. Each write logs `[write] POST <path>: …` with Spotify's answer.

1. Like a song with ⌘S, then check it is in Liked Songs in Spotify's own app, at the top. Unlike it and check it's gone. A 400 or 415 in the log means the collection content type or the `"collection"` set name is wrong.
2. Add two songs to one of your own playlists; check they're at the end, in order, in Spotify's app. A 409 means the revision moved between the read and the write; trying again should work.
3. Remove one of them (especially in a playlist that has the same song twice): check the right row went.
4. If you have a collaborative playlist someone else owns, add to it once.
5. Check the source shown in Spotify for the change is fine (`ChangeInfo` says client `CLIENT`).

## Not done

- Follow / Following and Save / Saved on headers (albums, artists, playlists): other endpoints; TODO.md.
- Adding a song a playlist already has adds a second copy; Spotify asks first. TODO.md.
- "Add to playlist" replaces the menu rather than opening beside it (ISSUES.md).
- A sync running while a write is in flight can undo the mirror's local change until the next sync; Spotify keeps the write (ISSUES.md).
- A relinked song (played under a different URI than the one saved) shows an empty heart (ISSUES.md).
- Creating a playlist from the menu ("New playlist…").

## Questions for the owner

- OK to try the checks above on your account, or would you rather make a scratch playlist first?
- Spotify asks before adding a duplicate. Ask the same way, or skip duplicates silently?
