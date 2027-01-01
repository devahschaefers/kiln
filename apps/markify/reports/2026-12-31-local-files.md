# Local Files and signing in, 2026-12-31

Branch: `markify-local-connect`, from c2a26a6 (the Settings page and what's pressed during a rename). Nothing here ran on a real account,
device or speaker; that is the owner's test.

## Done

- **Local Files** is the first of the library's playlists: sidebar, Library, Home, ⌘K, search and keys
  have it as they have any other. It reads `~/Music/Spotify Local` and its folders in the background at
  launch, and only reads. Names, albums, covers and lengths come from the files' tags.
- **Another folder**, reading it again, and showing it in Finder are in the page's "…" and in ⌘K.
  The choice is kept in `local-files-folder` in the data folder; signing out keeps it.
- **Playlists and Liked Songs with local songs** find them in that folder by artist, album, title and
  length, whether the list came from the mirror or from Spotify. Order and repeats stay as they are, and nothing is written to
  the library. A song that isn't there, or could be several files, is grey and says so.
- **Playing them**: pause, seek, next, previous, shuffle, repeat, the queue, the media keys and the
  volume work as for Spotify's songs. In a mixed playlist Markify keeps the queue and asks Spotify for
  one song at a time, so files and Spotify's songs take turns. Two are never heard at once.
- **Without Soloist** files still play; Spotify's songs ask for the setup as before.
- **While another device plays**, a file is refused ("Local files only play on this Mac") and the other
  device plays on.
- **Nothing about a file leaves the Mac**: no command or request to Spotify names one, lyrics are never
  looked up for one, and its menu has no Spotify links.
- **Sign in** opens Spotify's page in the browser, in the first window and when a sign-in has expired.
  It can be cancelled, gives up after 10 minutes, and can be tried again. What was there
  stays until the new sign-in has worked. The same account keeps its library; another one starts clean.
- **Renaming this Mac in Settings** stops no file: Soloist starts again while the file plays on, and the
  Spotify song after it waits for Soloist, as a pressed one does. "Stop the song and rename" in a mixed
  playlist keeps the list and the place in the song; play, next and pause work meanwhile. If Soloist
  doesn't come back, the files go on without Spotify's songs.
- **When the speaker goes by itself** (Soloist died, or Spotify ended the session), a mixed playlist shows
  paused where it was. It used to say it was playing.
- **Cancel, then Sign in again at once** is safe: each sign-in has a folder of its own, so one that ends
  late can't delete what the next one got, nor the sign-in already there.
- Tooltips on grey songs said "Not available in your country" for missing files. They say why now.

## Tests

- `local_files_tests.rs` and `sign_in_tests.rs` drive the whole window against a pretend Spotify,
  browser and sound: a mixed playlist from end to end, the controls, no Soloist, a phone playing, menus,
  search, a changed folder, lyrics, renaming this Mac, and each way a sign-in ends, one that ends after
  it was cancelled included. `mixed_player/tests/renaming.rs` has the rest of renaming.
- The owner's folder, read-only and silent: 75 of 75 songs found, decoded to the last frame and sought.
- Three older tests that failed on a Mac pass: the drag test has its own clock, and the two about a held ↩
  repeat it as macOS does. What they assert is unchanged.

## Screenshots

Made-up songs and accounts.

![Local Files, playing](2026-12-31-local-files/local-files.png)
![A playlist with files in it](2026-12-31-local-files/mixed-playlist.png)
![A song that isn't in the folder](2026-12-31-local-files/missing-file.png)
![A song's menu](2026-12-31-local-files/song-menu.png)
![Library search](2026-12-31-local-files/library-search.png)
![Now Playing](2026-12-31-local-files/now-playing.png)
![A narrow window](2026-12-31-local-files/narrow.png)
![The folder is gone](2026-12-31-local-files/folder-missing.png)
![Renaming this Mac while a file plays](2026-12-31-local-files/renaming-while-a-file-plays.png)
![Renaming it over a mixed playlist](2026-12-31-local-files/renaming-over-a-mixed-playlist.png)
![First window](2026-12-31-local-files/sign-in.png)
![Waiting for the browser](2026-12-31-local-files/waiting-for-browser.png)
![Spotify said no](2026-12-31-local-files/sign-in-refused.png)
![An expired sign-in](2026-12-31-local-files/sign-in-expired.png)

## Not done

- **Real speakers, a real Soloist and Spotify's real sign-in page** haven't been tried (ISSUES.md). The
  handover from a Spotify song to a file depends on when Soloist says its song has ended.
- A playlist with a file in it doesn't show in Spotify's own Recently played, and Local Files isn't in
  Markify's.
- During a rename's restart, a file queued behind a Spotify song that waits is refused, as Spotify's songs are
  (ISSUES.md).
- One folder at a time. A file changed while Markify runs shows after Rescan.
- Handing a local song to or from another device in Spotify's list is a separate experiment
  (`crates/local-files-probe`, not in the app).
