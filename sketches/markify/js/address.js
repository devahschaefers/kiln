// Where we are, kept in the address bar's hash, so a reload or a link comes back to the same view:
//
//   #/album/fever?rows=2-3&song=fever/2&t=61&queue=open
//     page ─────┘ options of the page ┘└ what plays (js/player.js)
//
// Pages    home   search   library/playlists   library/albums   library/artists   library-search
//          album/<id>   playlist/<id>   liked   artist/<id>   liked-by/<artist id>
//          now-playing   lyrics   set-up
// Options of a page
//   rows      the rows selected in its list: 3 or 2-5,8
//   q         the words searched for          filter, sort, as (grid or list): the library's
//   scroll    how far down it is (only to begin with: to link to a place on a page)
//   menu      an open menu, and after a right-click `at` where it is: x,y (views/menus.js)
//   palette   ⌘K is open, with these words
//   dialog    new-playlist, edit:<playlist>, delete:<playlist>, sign-out
//   update    ready: the pill of an update
//   from      of now-playing and lyrics: the page beneath, with its options
// What plays: song, t (seconds), context, queued, played, upcoming, shuffle, repeat, volume, device, queue (the panel)
// Everywhere: folders, the playlist folders that are open (js/folders.js); account (js/account.js)
//
// `address` is the truth; the hash follows it.

import { draw } from "./draw.js";

export const address = { page: "home", options: {} };

/** To another page. What plays comes along by itself. To the page we are on, without `options`: only what is over it goes. */
export function go(page, options) {
  const from = pageBeneath();
  options ??= page === from.page ? from.options : {};
  if (pageWith(page, options) !== pageWith(from.page, from.options)) {
    trail.back.push(from);
    trail.forward = [];
  }
  arriveAt(page, options);
}

/** The pages been to, for the arrows at the top. Pages over the whole window aren't in it. */
export const trail = { back: [], forward: [] };

/** Home, with no way back to the pages been to, not even by the browser's Back */
export function startAfresh() {
  era += 1;
  trail.back = [];
  trail.forward = [];
  arriveAt("home", {});
}

/** Counts the fresh starts. Each entry of the browser's history says which era it is from. */
let era = history.state?.era ?? 0;
const isFromEarlierEra = () => history.state?.era < era;   // (one that a link just made says nothing yet)

/** The entry we are at is from now, and its hash is known */
function stamp() {
  try { history.replaceState({ era }, ""); } catch { /* as in `write` */ }
  knownHash = location.hash;
}

/** A page that is no more: off it, and out of the ways back to it */
export function leaveForGood(page) {
  const others = (pages) => pages.filter((been) => been.page !== page);
  trail.back = others(trail.back);
  trail.forward = others(trail.forward);
  if (address.page !== page) return;
  goBackOr("library/playlists");
  trail.forward = [];
}

/** Back, or to `page` if there is nothing to go back to */
export function goBackOr(page) {
  if (trail.back.length) return goBack();
  arriveAt(page, {});
}

export function goBack() { walk(trail.back, trail.forward); }
export function goForward() { walk(trail.forward, trail.back); }

function walk(from, to) {
  const next = from.pop();
  if (!next) return;
  to.push(pageBeneath());
  arriveAt(next.page, next.options);
}

/** To a page over the whole window (lyrics, now-playing) and back, which leaves no trail */
export function cover(page) {
  const { page: from, options } = pageBeneath();
  arriveAt(page, { from: pageWith(from, options) });
}
export function uncover() {
  const { page, options } = pageBeneath();
  arriveAt(page, options);
}
export const isCovered = () => address.page === "lyrics" || address.page === "now-playing";
const pageBeneath = () => (isCovered() ? read(address.options.from ?? "home") : { page: address.page, options: whereabouts() });

/** The page's options without what is open over it, and with how far it is scrolled */
function whereabouts() {
  const { menu, at, palette, dialog, scroll, ...rest } = address.options;
  const top = document.getElementById("page").scrollTop;
  return top > 0 ? { ...rest, scroll: Math.round(top) } : rest;
}

/** The same page with other options; null takes one away. Without any, what else is in the hash has changed. */
export function change(options = {}) {
  set(address.page, { ...address.options, ...options });
  write();
  draw();
}

/** As `change`, for what is typed: the hash follows when the typing rests (Safari allows few changes a minute) */
export function changeWhileTyping(options) {
  set(address.page, { ...address.options, ...options });
  writeSoon();
  draw();
}

/** The part after the first slash: "fever" in album/fever */
export const nameInPage = () => address.page.split(/\/(.*)/s)[1] ?? "";
export const isPage = (kind) => address.page.split("/")[0] === kind;

/** `task` runs when a page is reached (the first one too) */
export const whenArriving = (task) => arriving.push(task);

/** Options that belong to no page: `save` gives them, `load` takes them from a hash someone else wrote */
export const alsoInHash = ({ names, save, load }) => others.push({ names, save, load });
const others = [];

/** Read the hash, now and whenever someone else changes it: the back button, a link, a bookmark */
export function followHash() {
  const follow = () => {
    if (isFromEarlierEra()) {
      set("home", {});
      write();
      return arrive();
    }
    const { page, options } = read(location.hash.replace(/^#\/?/, "") || "home");
    for (const { names, load } of others) {
      load(Object.fromEntries(names.map((name) => [name, options[name]])));
      for (const name of names) delete options[name];
    }
    set(page, options);
    stamp();
    arrive();
  };
  follow();
  if (!location.hash) write();
  window.addEventListener("hashchange", () => { if (location.hash !== knownHash) follow(); });
}

const arriving = [];
let resting = 0;

/** The hash as we last wrote or read it. The browser tells of our own changes too, and late. */
let knownHash = "";

function arriveAt(page, options) {
  set(page, options);
  location.hash = hash();
  stamp();
  arrive();
}

function arrive() {
  clearTimeout(resting);
  resting = 0;
  arriving.forEach((task) => task());
  draw();
}

function set(page, options) {
  address.page = page;
  address.options = Object.fromEntries(Object.entries(options).filter(([, value]) => value != null));
}

export function writeSoon() {
  clearTimeout(resting);
  resting = setTimeout(write, 400);
}

export function write() {
  clearTimeout(resting);
  try {
    history.replaceState({ era }, "", hash());
    knownHash = location.hash;
  } catch {
    // Too many changes in a short while: the next one will do
  }
}

const hash = () => "#/" + pageWith(address.page, { ...address.options, ...Object.assign({}, ...others.map(({ save }) => save())) });

function pageWith(page, options) {
  const given = Object.entries(options).filter(([, value]) => value != null);
  const words = given.map(([name, value]) => `${name}=${encodeURIComponent(value).replaceAll("%2F", "/").replaceAll("%20", "+").replaceAll("%2C", ",").replaceAll("%3A", ":")}`);
  return words.length ? `${page}?${words.join("&")}` : page;
}

function read(text) {
  const [page, options = ""] = text.split(/\?(.*)/s);
  return { page, options: Object.fromEntries(new URLSearchParams(options)) };
}
