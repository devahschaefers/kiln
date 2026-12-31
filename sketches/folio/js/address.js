// Where we are, kept in the address bar's hash, so a reload or a link comes back to the same view:
//
//   #/read/marsh?tabs=marsh,report&page=2&sidebar=outline
//     page ────┘ options ┘
//
// Pages    start   read/<document> (their names: data/documents.js)
// Options that stay from page to page
//   tabs        the open documents, in the order of their tabs
//   night=1     night mode           appearance   light or dark, instead of the computer's
//   system      mac or linux: whose keys and title bar to show, instead of the computer's
//   account     how Ask is paid for: plan (as if signed in; the usual), key, or none
// Options of the start screen and of a document
//   menu        an open menu: file, tabs, view, text, model, marks, draw, signatures; `at`: where a
//               right-click menu is (x,y)
//   settings=1  the settings are open; welcome=1, the card after signing in; closing=1, the question
//               about unsaved edits; signing=draw (or type, image), a new signature
//   drop=1      as if a file were held over the window
// Options of a document
//   page        where the reader is: 3 is the top of page 3, 3.4 is 40% down it
//   zoom        a percentage, or `page` to fit whole pages; without it, pages are as wide as fits
//   layout      paged: one page at a time       spread   two or cover: two pages beside each other
//   turn        1, 2 or 3 quarter turns to the right
//   sidebar     thumbnails, outline or bookmarks
//   find        the find bar is open, with these words; case=1, whole=1; match, which one is current
//   select      the selected text: 2:from…to (on page 2, from these words to those)
//   about=1     the next question is about the selection
//   ask         new, chats, or the name of a chat in data/chats.js; chats-with, words looked for;
//               asking, what is typed in the field
//   markup      the tool in hand: select, text, highlight, underline, strike, pen, rect, oval, line,
//               arrow, note or signature; mark, the selected mark (their names: data/marks.js)
//   present=1   presentation
//   password    wrong: one was tried
//
// `address` is the truth; the hash follows it.

import { draw } from "./draw.js";

export const address = { page: "start", options: {} };

const STAYING = ["tabs", "night", "appearance", "system", "account"];

/** To another page. What belongs to the window comes along, and `options`. */
export function go(page, options = {}) {
  const staying = Object.fromEntries(STAYING.map((name) => [name, address.options[name]]));
  set(page, { ...staying, ...options });
  location.hash = hash();
  knownHash = location.hash;
  arrive();
}

/** The same page with other options; null takes one away */
export function change(options) {
  set(address.page, { ...address.options, ...options });
  write();
  draw();
}

/** As `change`, for what is typed or scrolled: the hash follows when that rests (Safari allows few changes a minute) */
export function changeWhileMoving(options, { drawing = true } = {}) {
  set(address.page, { ...address.options, ...options });
  clearTimeout(resting);
  resting = setTimeout(write, 400);
  if (drawing) draw();
}

/** The options that belong to the document, to come back to it as it was */
export const ownOptions = () => Object.fromEntries(Object.entries(address.options).filter(([name]) => !STAYING.includes(name)));

/** `task` runs when a page is reached (the first one too) */
export const whenArriving = (task) => arriving.push(task);

/** Read the hash, now and whenever someone else changes it: the back button, a link, a bookmark */
export function followHash() {
  const follow = () => {
    const { page, options } = read(location.hash.replace(/^#\/?/, "") || "start");
    set(page, options);
    knownHash = location.hash;
    arrive();
  };
  follow();
  if (!location.hash) write();
  window.addEventListener("hashchange", () => { if (location.hash !== knownHash) follow(); });
}

const arriving = [];
let resting = 0;

/** The hash as we last wrote or read it. The browser tells of our own changes too, and late: by then more may be typed. */
let knownHash = "";

function arrive() {
  clearTimeout(resting);
  arriving.forEach((task) => task());
  draw();
}

function set(page, options) {
  address.page = page;
  address.options = Object.fromEntries(Object.entries(options).filter(([, value]) => value != null && value !== false).map(([name, value]) => [name, value === true ? "1" : String(value)]));
}

function write() {
  clearTimeout(resting);
  try {
    history.replaceState(null, "", hash());
    knownHash = location.hash;
  } catch {
    // Too many changes in a short while: the next one will do
  }
}

function hash() {
  const words = Object.entries(address.options).map(([name, value]) => `${name}=${encodeURIComponent(value).replaceAll("%20", "+").replaceAll("%2C", ",").replaceAll("%3A", ":").replaceAll("%E2%80%A6", "…")}`);
  return `#/${address.page}${words.length ? `?${words.join("&")}` : ""}`;
}

function read(text) {
  const [page, options = ""] = text.split(/\?(.*)/s);
  return { page, options: Object.fromEntries(new URLSearchParams(options)) };
}
