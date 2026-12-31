// Where we are, kept in the address bar's hash, so a reload or a link comes back to the same view:
//
//   #/email/3?reply=all&from=folder/pins
//     page ───┘ options ┘
//
// Pages    inbox   group/<bundle>   folder/<name>   results   email/<id>   compose   settings   no-account
// Options, on any page
//   from      the page "back" goes to
//   account   show only this account's mail (kept from page to page)
//   menu      an open menu: go-to, filter, from, conversation:<id>, message:<id>:<n>, file:<id>:<n>:<m>
//   at        where a right-click menu is: x,y
//   search    the search sheet is open, with these words
//   notice    a banner that comes by itself in Flint: sync-failed, update-ready
// Options of one page
//   results   query
//   email     reply (reply or all), size=full, answers (which message), find, and what is written:
//             to, cc, bcc, body
//   compose   draft (id), forward (id), answers, and what is written: to, cc, bcc, subject, body
//
// `address` is the truth; the hash follows it.

import { draw } from "./draw.js";

export const address = { page: "inbox", options: {} };

/** To another page. Only the account filter comes along, and `options`. */
export function go(page, options = {}) {
  leaving.forEach((task) => task());
  set(page, { account: address.options.account, ...options });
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

/** As `change`, for what is typed: the hash follows when the typing rests (Safari allows few changes a minute) */
export function changeWhileTyping(options) {
  set(address.page, { ...address.options, ...options });
  clearTimeout(resting);
  resting = setTimeout(write, 400);
  draw();
}

/** This page, as the `from` of the next one */
export function here() {
  const { query, from } = address.options;
  return pageWith(address.page, address.page.startsWith("email/") || address.page === "results" ? { query, from } : {});
}

export function goBack() {
  const { page, options } = read(address.options.from ?? "inbox");
  go(page, options);
}

/** The page "back" goes to: { page, options } */
export const pageBefore = () => read(address.options.from ?? "inbox");

/** The part after the slash: "3" in email/3 */
export const nameInPage = () => address.page.split("/")[1] ?? "";
export const isPage = (kind) => address.page.split("/")[0] === kind;

/** `task` runs before a page is left, and when one is reached (the first one too) */
export const whenLeaving = (task) => leaving.push(task);
export const whenArriving = (task) => arriving.push(task);

/** Read the hash, now and whenever someone else changes it: the back button, a link, a bookmark */
export function followHash() {
  const follow = () => {
    const { page, options } = read(location.hash.replace(/^#\/?/, "") || "inbox");
    set(page, options);
    knownHash = location.hash;
    arrive();
  };
  follow();
  if (!location.hash) write();
  window.addEventListener("hashchange", () => {
    if (location.hash === knownHash) return;
    leaving.forEach((task) => task());
    follow();
  });
}

const leaving = [];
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
  address.options = Object.fromEntries(Object.entries(options).filter(([, value]) => value != null));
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

const hash = () => "#/" + pageWith(address.page, address.options);

function pageWith(page, options) {
  const given = Object.entries(options).filter(([, value]) => value != null);
  const words = given.map(([name, value]) => `${name}=${encodeURIComponent(value).replaceAll("%2F", "/").replaceAll("%20", "+").replaceAll("%40", "@").replaceAll("%2C", ",").replaceAll("%3A", ":")}`);
  return words.length ? `${page}?${words.join("&")}` : page;
}

function read(text) {
  const [page, options = ""] = text.split(/\?(.*)/s);
  return { page, options: Object.fromEntries(new URLSearchParams(options)) };
}
