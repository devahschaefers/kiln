# Folio, as a sketch

A clickable copy of Folio (`apps/folio`) in plain HTML, CSS and JavaScript, with made-up documents.
It is for trying ideas: copy the folder, change a part, look at it. Nothing is built. Serve the folder
with any static server and open it:

    python3 -m http.server --directory sketches/folio

A reload brings back the documents as they were; the view stays, since it is in the address. Chats
and signatures made while trying are forgotten too. The password of Boathouse Lease.pdf is `heron`.

## Where things are

| To change | Look in |
|---|---|
| Colours, sizes, shadows, fonts | `css/tokens.css`: the names and values of Folio's `theme.rs` |
| The documents | `data/documents.js` (how one is written is explained at its top) and the files it lists; their looks: `css/documents.css` |
| Recent documents, chats and answers, marks and signatures there from the start | `data/recents.js`, `data/chats.js`, `data/marks.js` |
| The toolbar / tabs | `js/views/toolbar.js` / `js/views/tabs.js`, `css/window.css` |
| The start screen | `js/views/start.js`, `css/start.css` |
| The pages, the scrollbar, links | `js/views/reader.js`, `css/reading.css` |
| Where pages lie, zoom, scrolling, back and forward | `js/pages.js` |
| Night mode's paper | the filter in `index.html` |
| Thumbnails, outline, bookmarks | `js/views/sidebar.js`, `css/sidebar.css` |
| Find | `js/views/find.js`, `css/reading.css` |
| Selecting text / the Ask pill beside it | `js/views/selecting.js` / `js/views/ask-pill.js`, `css/reading.css` |
| Ask: questions, answers, chats | `js/views/ask.js`, `js/chats.js`, `css/ask.css` |
| Markup: the tools and the cards beside a mark | `js/views/markup.js`, `css/markup.css` |
| How a highlight, shape or note looks / what it is, undo | `js/views/marks-on-pages.js` / `js/marks.js` |
| Signatures | `js/views/signature.js`, `css/markup.css` |
| Menus | `js/views/menus.js`, `css/widgets.css` |
| Settings, the question about unsaved edits | `js/views/sheets.js`, `css/sheets.css` |
| Password, a file that can't be opened / presentation | `js/views/unlock.js` / `js/views/presentation.js`, `css/sheets.css` |
| Buttons, menu rows, switches, tooltips | `js/widgets.js`, `js/tooltip.js`, `css/widgets.css` |
| Keyboard shortcuts | `js/keys.js` |

Each file says at its top which file of the app it copies. `js/main.js` lists the layers of the window.

## How it works

- A view is a function that returns markup: `` html`<button data-do="show-tab marsh">…</button>` ``.
  Text put into it is escaped.
- `data-do="show-tab marsh"` runs the action `show-tab` with `"marsh"`. Actions are defined at the
  end of the view they belong to: `actions({ "show-tab": (id) => … })`.
- `change({ sidebar: "outline" })` changes the address and draws. After changing anything that isn't
  in the address, call `draw()`. Every view is asked again and only what differs is changed.
- The document and what is open are in the hash, as in `#/read/marsh?page=2&ask=new`.
  `js/address.js` lists all of it.
- Pages are HTML, one pixel to a point, and are made larger as a whole. So everything that lies on a
  page (marks, matches, the selection) is placed in points. The selection is drawn by us, not by
  the browser: it stays while the keys are in another field.
- `data-name="Find bar"` is what a person would call the thing. Give one to whatever you add.
- `views.json` lists the views worth looking at, for `tools/sketch`. Pages are as wide as the window, so
  what lies further down one is in sight in every window only with a place on it: `page=2.4` is 40% down.
- The icons are the app's. Many are Lucide's (`icons/LICENSE-LUCIDE`), `chatgpt.svg` is OpenAI's mark, and
  the rest are drawn for Folio.
- The window is a Mac's on a Mac and a Linux one elsewhere; `system=mac` or `system=linux` in the
  address decides otherwise.

Use only invented people and documents, and addresses at example.com, .org or .net.

## Not as in the app

- Open… opens the next document that has no tab yet, since a web page can't show the computer's files.
  Choose Picture… for a signature takes a made-up one.
- The browser keeps some keys for itself (⌘W, ⌘T, ⌘1 to ⌘9 in some). The buttons and menus work.
- Answers are written in `data/chats.js`; nothing is sent anywhere. Links out of a document do nothing.
- Missing: the Mac's menu bar, printing, the update pill, marks made by other apps, dropping a file.
