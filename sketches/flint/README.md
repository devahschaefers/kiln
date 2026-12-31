# Flint, as a sketch

A clickable copy of Flint (`apps/flint`) in plain HTML, CSS and JavaScript, with made-up mail. It is
for trying ideas: copy the folder, change a part, look at it. Nothing is built. Serve the folder with
any static server and open it:

    python3 -m http.server --directory sketches/flint

A reload brings back the mail as it was; the view stays, since it is in the address.

## Where things are

| To change | Look in |
|---|---|
| Colours, sizes, shadows, fonts | `css/tokens.css`: the names and values of Flint's `theme.rs` |
| The mail and the people | `data/mail.js` (how to write a message is explained at its top), `data/html-mail.js` |
| The inbox, bundles, folders, results | `js/views/list.js`, `css/list.css` |
| An open email or thread | `js/views/conversation.js`, `css/conversation.css`, `css/mail-html.css` |
| The reply under it | `js/views/reply.js`, `css/writing.css` |
| A new message, a forward, a draft | `js/views/compose.js`, `css/writing.css` |
| To, Cc, Bcc / the text and its toolbar | `js/views/recipients.js` / `js/views/editor.js`, `css/writing.css` |
| Search / find in an email | `js/views/search.js`, `css/search.css` / `js/views/find.js`, `css/find.css` |
| Settings | `js/views/settings.js`, `css/settings.css` |
| Menus on a right-click | `js/views/menus.js` |
| The icons at the left, the messages at the bottom | `js/views/strip.js`, `toast.js`, `notices.js`, `css/window.css` |
| Buttons, menus, pills, avatars, file boxes | `js/widgets.js`, `css/widgets.css` |
| Keyboard shortcuts | `js/keys.js` |

Each file says at its top which file of the app it copies. `js/main.js` lists the pages and layers.

## How it works

- A view is a function that returns markup: `` html`<button data-do="open 3">…</button>` ``.
  Text put into it is escaped.
- `data-do="open 3"` runs the action `open` with `"3"`. Actions are defined at the end of the view
  they belong to: `actions({ open: (id) => … })`.
- After changing anything, call `draw()` (the functions of `js/mailbox.js` and `js/address.js` do it
  themselves). Every view is asked again and only what differs is changed on the page.
- The page and what is open on it are in the hash, as in `#/email/3?reply=all`. `js/address.js` lists
  all of it. A new page is a line in `js/main.js` and a function in `js/views/`.
- `data-name="Archive button"` is what a person would call the thing. Give one to whatever you add.
- `views.json` lists the views worth looking at, for `tools/sketch`.
- Mail is changed only through `js/mailbox.js`. The clock stands still at the `now` of `data/mail.js`.

Use only invented people, and addresses at example.com, .org or .net.

## Not as in the app

- ⌘R and ⇧⌘R stay the browser's (R and A do the same while reading), and Chrome keeps ⌘N for itself.
- Nothing leaves the page: sending, syncing, opening files and adding accounts are only shown.
