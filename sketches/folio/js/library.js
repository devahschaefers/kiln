// The documents, which of them are open, and what Folio remembers about them (app.rs, tabs.rs and
// folio-core's store.rs). A reload forgets what was changed; the open tabs are in the address.

import { documents } from "../data/documents.js";
import { recents as savedRecents } from "../data/recents.js";
import { address, go, ownOptions } from "./address.js";

export const recents = savedRecents.map((recent) => ({ ...documents.find(({ id }) => id === recent.id), ...recent }));

export const documentCalled = (id) => documents.find((document) => document.id === id);

/** The open document, or undefined on the start screen and when it can't be opened */
export const openDocument = () => (address.page.startsWith("read/") ? documentCalled(idInAddress()) : undefined);
export const idInAddress = () => address.page.split("/")[1];

/** "Slow Water" of "Slow Water.pdf" */
export const nameWithoutEnding = (document) => document.file.replace(/\.pdf$/, "");

/** The open documents in the order of their tabs */
export function openTabs() {
  if (!address.page.startsWith("read/")) return [];
  const ids = (address.options.tabs ?? "").split(",").filter(documentCalled);
  const here = idInAddress();
  return (ids.includes(here) || !documentCalled(here) ? ids : [...ids, here]).map(documentCalled);
}

/** How each document was left: its page, zoom, panels… */
const lastOptions = new Map();

/** To a document: its tab if it has one, else a new one after the others */
export function show(id, options) {
  leave();
  const tabs = [...new Set([...openTabs().map((tab) => tab.id), id])].filter(documentCalled);
  go(`read/${id}`, { tabs: tabs.length > 1 ? tabs.join(",") : null, ...lastOptions.get(id), ...options });
}

export function closeTab(id) {
  leave();
  const tabs = openTabs().map((tab) => tab.id);
  const left = tabs.filter((tab) => tab !== id);
  lastOptions.delete(id);
  unsaved.delete(id);
  unlocked.delete(id);
  if (!left.length) return go("start", { tabs: null });
  const next = id === idInAddress() ? left[Math.min(tabs.indexOf(id), left.length - 1)] : idInAddress();
  go(`read/${next}`, { tabs: left.length > 1 ? left.join(",") : null, ...lastOptions.get(next) });
}

function leave() {
  const here = openDocument();
  if (here) lastOptions.set(here.id, { ...ownOptions(), menu: null, at: null, settings: null, present: null, closing: null });
}

/** Documents with edits that aren't saved: their tab and title say so */
export const unsaved = new Set();

/** Documents whose password was given */
export const unlocked = new Set();
export const isLocked = (document) => Boolean(document?.password && !unlocked.has(document.id));

const bookmarks = new Map([["report", [{ page: 4, title: "1.1 Passengers" }, { page: 8, title: "2.2 The storm of 14 November" }]]]);
export const bookmarksOf = (document) => bookmarks.get(document.id) ?? [];
export function setBookmarks(document, list) { bookmarks.set(document.id, list.sort((a, b) => a.page - b.page)); }

/** Every entry of an outline in order, each with its page and how deep it is */
export function outlineOf(document) {
  const entries = [];
  const add = (list, level) => list.forEach((entry) => {
    entries.push({ ...entry, level, page: placeOf(document, entry.to).page });
    add(entry.under ?? [], level + 1);
  });
  add(document.outline, 0);
  return entries;
}

/** Where data-anchor="…" is: its page, counted from 1 */
export function placeOf(document, anchor) {
  const index = document.pages.findIndex((page) => page.includes(`data-anchor="${anchor}"`));
  return { page: index + 1 };
}
