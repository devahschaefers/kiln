# Markify, as a sketch

A clickable copy of Markify (`apps/markify`) in plain HTML, CSS and JavaScript, with made-up music. It
is for trying ideas: copy the folder, change a part, look at it. Nothing is built. Serve the folder
with any static server and open it:

    python3 -m http.server --directory sketches/markify

There is no sound. Time stands still until something is played, so pictures of a view stay the same.
A reload brings back the library as it was; the view, what plays and the queue stay, since they are in
the address. (The page of a playlist made since then has nothing on it.)

## Where things are

| To change | Look in |
|---|---|
| Colours, sizes, shadows, fonts | `css/tokens.css`: the names and values of `hearth/src/theme.rs` |
| Artists, albums, songs, covers | `data/music.js` (what a cover's fields mean: `js/covers.js`) |
| Playlists, folders, Liked Songs, played last | `data/playlists.js` |
| The words of the songs, the devices, past searches | `data/lyrics.js`, `data/devices.js`, `data/recent-searches.js` |
| The sidebar | `js/views/sidebar.js`, `css/sidebar.css`; which folders are open: `js/folders.js` |
| Home | `js/views/home.js`, `css/songs.css` |
| An album, a playlist, Liked Songs | `js/views/collection.js`, `css/pages.css` |
| An artist | `js/views/artist.js`, `css/pages.css` |
| A list of songs: its rows, selecting, playing from it | `js/rows.js`, `css/songs.css` |
| Cards with covers / walking them with the keys | `js/cards.js`, `css/songs.css` / `js/card-cursor.js` |
| Search / the library | `js/views/search.js` / `js/views/library-pages.js`, `css/pages.css` |
| The bar at the bottom | `js/views/bar.js`, `css/bar.css` |
| The queue | `js/views/queue.js`, `css/queue.css` |
| Lyrics: how they look / how they move | `js/views/lyrics.js`, `css/lyrics.css` / `js/lyrics.js` |
| Now Playing | `js/views/now-playing.js`, `css/now-playing.css` |
| Menus on a right-click, devices, sorting: what is in them, where they are | `js/views/menus.js` |
| ⌘K / how it finds things by a few letters | `js/views/palette.js`, `css/overlays.css` / `js/fuzzy.js` |
| Dialogs | `js/views/dialogs.js`, `css/overlays.css` |
| The message over the bar, with Undo | `js/views/toast.js`, `css/overlays.css` |
| The colour behind a page, the arrows, the bar of a selection | `js/views/page.js`, `css/window.css` |
| Signing in, setting up, an empty library | `js/views/states.js`, `css/pages.css`; whose library it is: `js/account.js` |
| Buttons, menu items, covers, headings | `js/widgets.js`, `css/widgets.css` |
| What playing does: next, shuffle, repeat, the queue | `js/player.js` |
| What is done to songs: queue, like, add to a playlist | `js/song-actions.js`; by dragging: `js/song-drag.js` |
| Keyboard shortcuts | `js/keys.js` |

Each file says at its top which file of the app it copies. `js/main.js` lists the pages and layers.

## How it works

- A view is a function that returns markup: `` html`<button data-do="go liked">…</button>` ``.
  Text put into it is escaped.
- `data-do="go liked"` runs the action `go` with `"liked"`, `data-twice` does on a double click, and
  `data-menu` names the menu of a right-click. Actions are defined at the end of the view they belong
  to: `actions({ go: (page) => … })`.
- A class is a word written out in the view. What comes from data or from a kind (`${kind}`) goes in a data
  attribute, as in `data-lead="number"`: as a class it would get the looks of any class of that name.
- After changing anything, call `draw()` (the functions of `js/address.js` do it themselves). Every
  view is asked again and only what differs is changed on the page. Only the lyrics, the clock and the
  progress move by themselves.
- The page, what is open on it and what plays are in the hash, as in
  `#/album/fever?song=fever/2&t=61&queue=open`: the second song of Fever, at 1:01. `js/address.js`
  lists all of it; `js/player.js` and `js/account.js` say what theirs mean. A new page is a
  line in `js/main.js` and a function in `js/views/`.
- A song is `<album>/<number>`, a place music comes from `album/<id>`, `playlist/<id>`, `liked`…
- `data-name="Queue button"` is what a person would call the thing. Give one to whatever you add.
- `views.json` lists the views worth looking at, for `tools/sketch`.
- Covers are drawn from their descriptions by `js/covers.js`; there are no picture files.

The music is that of the app's own fixture (`MARKIFY_FIXTURE=1`), so the sketch can be compared with
the app picture by picture. All of it is invented. Add only invented artists, titles and words, and
nothing from anybody's own library.

## Not as in the app

- Left out: the offline and out-of-date lines, what shows while something loads or fails, the update
  pill (but for `?update=ready`), choosing a new cover, reordering a playlist, zoom (⌘ + and −).
- Nothing leaves the page: links aren't copied, and signing in and setting up are only shown.
- The devices button is always there; the app shows it once Spotify knows of a device.
- In the queue one song is picked at a time; the app takes several. The songs picked from search
  aren't added to its Recent.
- Chrome keeps ⌘N for itself, and ⌘L and ⌘1 to ⌘3 in a tab may stay the browser's.
- The colours behind lyrics and Now Playing are blurred covers, drawn differently from the app's.
