# Playlist management 2026-12-22
Branch: `t3/markify-playlist-management` (from 46e2b7f), now part of `t3/gap-markify`
(reports/2026-12-23-volume-related-sign-out.md), not merged to `main`. Everything below ran on the
fixture; nothing was sent to the owner's account.

## Done
- **Make, edit, delete.** "+" beside Playlists in the sidebar and in Library, ⌘N, ⌘K "New
  playlist", and "Add to playlist ▸ New playlist" with the picked songs. "Edit details" (name,
  description, cover) and "Delete playlist" (asks first) are in the "…" on the playlist's page, its
  sidebar and library menus and ⌘K, on the owner's own playlists only. Songs can also be added to,
  removed from and moved in collaborative playlists.
- **Reorder.** Drag a song or the selection: a line shows where it lands, and the page scrolls near
  its edges. ⌥↑ ⌥↓ move them by a row and ⌥⇧↑ ⌥⇧↓ to the ends, as in the queue; a run of presses
  is sent as one move.
- **Folders.** Sidebar and Library show them, nested ones too, shut at first; which are open is
  remembered (`open-folders.json` beside the recents). In the library they show in "Your order"
  without a filter.
- **Songs onto a sidebar playlist.** Playlists that can't take them dim, the one under the pointer
  lights up, a shut folder opens after half a second and shuts again after the drag, and the sidebar
  scrolls near its edges.
- **How edits are sent.** Each shows at once and joins one queue, sent one at a time, each against
  the revision read just before it. A refused one is put back with the reason in a toast; if later
  edits sat on top of it, the playlist is read again. The local mirror takes each edit after Spotify
  does. No schema change.
- **When Spotify doesn't answer.** A change gets 20 s. After that, or when the connection goes once it's
  sent, or on a server error (5xx), it's put back with an error and never
  sent again, as it may have landed; the playlist and the library are read again, and the next change
  goes out. Quitting sends a move still settling and gives the queue up to 5 s. A playlist that was
  made but couldn't be added to the library is added on the next try, not made twice (if it can't take the new name, it's let go).
- **Keys.** A held ↩ never answers a playlist dialog, not even one held since before it opened. Esc
  during a drag gives the drag up and does nothing else. A modifier tapped during the hold, or another window
  coming to the front, doesn't change that.

## Requests, and what is inferred
Listed with their sources in `crates/markify-core/src/api/writes.rs`. From captures of the web
player and other clients' code: create, the rootlist add and remove, `UPDATE_LIST_ATTRIBUTES`, the
cover's three steps. Inferred: `MOV` by index inside a playlist. No capture says which list
`to_index` counts in, so only upward moves are sent, which mean the same either way.

## Checked
- Tests, on the joined branch, after the second round: 614 passed, 0 failed, 3 ignored; with
  `--features markify/screenshots`, which adds the whole-app tests: 636 passed, 0 failed, 3 ignored.
- Clippy (`--workspace --all-targets`, with and without that feature): no errors, one warning, an
  unused method `route` (`app.rs`), which 46e2b7f has too.
- With a real pointer on a display of its own: one song and three moved, a drop on a playlist, on a
  followed one (refused), in a shut folder and at the end of a long sidebar, the page scrolling
  under a drag, and a refused move put back.
- With real keys and pointer, at ce5cd49's code: ↩ held 0.7 to 4 s from ⌘K and 1.5 s from the "…" menu
  deletes nothing, and a fresh press does; nor with ⇧, ⌃, ⌥ or ⌘ tapped during it, or the focus lost
  and back (the build before deleted in each case); closing the window right after ⌥↓ sends the move, with three
  changes queued all three land, and with one that hangs the app is gone after 5 s; a change without an
  answer is put back after about 20 s with an error that stays up while the next one lands; esc during a
  drag, tapped or held, adds nothing and stays on the page. (X11 only: macOS repeats keys its own way,
  covered by tests.)
- Found that way and fixed: the drag's label hid the playlist it was over, a song dropped at the very
  bottom could land out of sight, a playlist looked as if it were in a nested folder (library grid),
  a noisy picture could come out over Spotify's cover size limit, and a tooltip over the "…" menu.
- Not checked on screen: the system's file dialog for covers (the picture was handed in by a dev
  step), ⌘-click selections (the bare X server passes no ⌘; ⇧-click was used), and macOS.

## Screenshots
![Dropping a song on a sidebar playlist](2026-12-22-playlist-management/drop-on-playlist.png)
![Moving three songs](2026-12-22-playlist-management/reorder.png)
![A shut folder opened under the drag](2026-12-22-playlist-management/drop-in-folder.png)
![New playlist](2026-12-22-playlist-management/new-playlist.png)
![Add to playlist, New playlist](2026-12-22-playlist-management/add-to-new-playlist.png)
![Edit details, a new cover picked](2026-12-22-playlist-management/edit-details.png)
![The page's menu](2026-12-22-playlist-management/more-menu.png)
![Delete](2026-12-22-playlist-management/delete.png)
![Library grid, a folder open](2026-12-22-playlist-management/library-folder-open.png)
![Library grid, nested folders](2026-12-22-playlist-management/library-nested-folders.png)
![Library list](2026-12-22-playlist-management/library-list.png)
![A refused move](2026-12-22-playlist-management/move-refused.png)

## Not done
- Making, renaming and moving folders; dragging playlists to reorder them; undo (TODO.md).
- Empty folders don't show, and two folders of one name side by side show as one (ISSUES.md).

## Questions for the owner
Once, on a throwaway playlist: make it (is it first in Spotify's own list too?), rename and describe
it, then clear the description, give it a cover, add songs by dragging, drag one up and one down,
move three together, and compare the order with Spotify's app. Then delete it, and check that only it
went.

## Next run should start with
The answers above; a failed write logs its path and HTTP status.
