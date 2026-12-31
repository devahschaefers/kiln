// The keyboard shortcuts (keys.rs). Ctrl does what ⌘ does. The browser keeps ⌘N, ⌘1 to ⌘3 and a few
// more for itself in a tab: there the same is a click away, or in ⌘K.

import { isSignedIn } from "./account.js";
import { run } from "./actions.js";
import { address, change, go, goBack, goForward, isCovered, isPage, uncover } from "./address.js";
import { forgetCard, keyedCard, pickCard, step as stepInPage, targetOf } from "./card-cursor.js";
import { player, playOrPause, seek } from "./player.js";
import { clearSelection, cursor, isManySelected, moveCursor, playRow, selectAll, selectRow, songsOnPage, targetOfRow } from "./rows.js";
import { addToQueue, playNext, reveal, toggleLike, undo } from "./song-actions.js";
import { confirmDialog } from "./views/dialogs.js";
import { focusFilter, libraryTab } from "./views/library-pages.js";
import { stepLine } from "./views/lyrics.js";
import { closeMenu, openMenuOf, stepInMenu, takeInMenu } from "./views/menus.js";
import { isPaletteOpen, openPalette, paletteKey } from "./views/palette.js";
import { enterQueue, isInQueue, leaveQueue, moveQueued, pickedInQueue, pickInQueue, playQueued, removeQueued } from "./views/queue.js";
import { openSearch } from "./views/search.js";
import { playlistBeside } from "./views/sidebar.js";

/** These work while something is written too, and close ⌘K */
const anywhere = {
  "⌘ f": () => openSearch("search"), "⌘ 2": () => openSearch("search"),
  "⌘ shift f": () => openSearch("library-search"),
  "⌘ n": () => isSignedIn() && run("new-playlist"),
  "⌘ l": () => go(`library/${libraryTab()}`), "⌘ 3": () => go(`library/${libraryTab()}`),
  "⌘ 1": () => go("home"),
  "⌘ j": () => player.song && reveal(player.song),
  "⌘ s": () => player.song && toggleLike(`song:${player.song.id}`),
  "⌘ [": goBack, "⌘ ]": goForward,
};

const always = {
  " ": playOrPause,
  "⌘ ArrowRight": () => run("next"), "⌘ ArrowLeft": () => run("previous"),
  "shift ArrowRight": () => seek(player.at + 10000), "shift ArrowLeft": () => seek(player.at - 10000),
  "⌘ ArrowUp": () => run("nudge-volume 1"), "⌘ ArrowDown": () => run("nudge-volume -1"),
  "⌘ alt ArrowUp": () => toPlaylist(-1), "⌘ alt ArrowDown": () => toPlaylist(1),
  "⌘ z": undo,
  l: () => run("toggle-lyrics"),
  f: () => run("toggle-now-playing"),
  "/": focusFilter,
};

/** Over the lyrics only these are left of what walks a list */
const overLyrics = { ArrowDown: () => stepLine(1), j: () => stepLine(1), ArrowUp: () => stepLine(-1), k: () => stepLine(-1) };

const inLists = {
  "⌘ a": () => !isInQueue() && selectAll(),
  ArrowDown: () => step(1), j: () => step(1), ArrowUp: () => step(-1), k: () => step(-1),
  "shift ArrowDown": () => extend(1), "shift j": () => extend(1), "shift ArrowUp": () => extend(-1), "shift k": () => extend(-1),
  Enter: open, "alt Enter": () => putInQueue(playNext, "top"), "shift Enter": () => putInQueue(addToQueue, "end"),
  "ctrl Enter": openMenu, "shift F10": openMenu,
  Backspace: takeOut, Delete: takeOut,
  "alt ArrowUp": () => moveBy(-1), "alt ArrowDown": () => moveBy(1), "alt shift ArrowUp": () => moveBy(-Infinity), "alt shift ArrowDown": () => moveBy(Infinity),
  q: toggleQueue, "⌘ alt q": toggleQueue, Tab: switchList,
};

function toPlaylist(delta) {
  const page = playlistBeside(delta);
  if (page) go(page);
}

function step(delta) {
  if (!isInQueue()) return stepInPage(delta);
  pickInQueue(pickedInQueue() == null ? 0 : pickedInQueue() + delta);
}
const extend = (delta) => (isInQueue() ? step(delta) : keyedCard() || moveCursor(delta, true));

function open() {
  if (isInQueue()) return pickedInQueue() != null && playQueued(pickedInQueue());
  if (keyedCard()) return run(keyedCard().dataset.do);
  if (cursor()) playRow(cursor());
}

/** ⌥↩ and ⇧↩: the row the keys are on, or the whole page */
function putInQueue(put, where) {
  if (isInQueue()) return pickedInQueue() != null && moveQueued(pickedInQueue(), where);
  if (keyedCard()) return put(targetOf(keyedCard()));
  if (cursor()) return put(targetOfRow(cursor()));
  if (["album", "playlist", "liked", "liked-by"].some(isPage)) put(address.page);
}

function openMenu() {
  if (isInQueue()) return openMenuOf(document.querySelector(".queue-row.at"));
  openMenuOf(keyedCard() ?? (cursor() && document.querySelector(`.song-row[data-menu="row:${cursor()}"]`)));
}

function takeOut() {
  if (isInQueue()) return pickedInQueue() != null && removeQueued(pickedInQueue());
  const card = keyedCard();
  if (!card?.matches(".recent-row")) return;
  const at = [...document.querySelectorAll(".recent-row")].indexOf(card);
  run(`forget-recent ${targetOf(card)}`);
  const left = document.querySelectorAll(".recent-row").length;
  if (left) pickCard(Math.min(at, left - 1));
}

const moveBy = (delta) => isInQueue() && pickedInQueue() != null && moveQueued(pickedInQueue(), pickedInQueue() + delta);

/** Open and go into it; from inside, close it */
function toggleQueue() {
  if (isInQueue()) return run("toggle-queue");
  enterQueue();
  change();
}

function switchList() {
  if (isInQueue() && isQueueOverPage()) return run("toggle-queue");
  if (isInQueue()) leaveQueue(); else enterQueue();
  change();
}

/** In a narrow window (css/window.css) */
const isQueueOverPage = () => player.isQueueOpen && matchMedia("(max-width: 811px)").matches;

/** One step out of whatever is on top */
function escape(field) {
  const { menu, palette, dialog, filter } = address.options;
  if (menu) return closeMenu();
  if (palette != null || dialog) return change({ palette: null, dialog: null });
  if (field) return field.blur();
  if (isCovered()) return uncover();
  if (isPage("library") && filter && !isQueueOverPage()) return change({ filter: null });
  if (isInQueue() || isQueueOverPage()) return run("toggle-queue");
  if (isManySelected()) return clearSelection();
  goBack();
}

/** In a field of the page: ↩ and its like take the first song found, ↓ goes to what is below. Gives whether the key was one of these. */
function keyInField(field, keys) {
  if (!field.matches(".search-field")) return false;
  const put = { Enter: () => playRow(1), "alt Enter": () => playNext(targetOfRow(1)), "shift Enter": () => addToQueue(targetOfRow(1)) }[keys];
  if (put && songsOnPage().length) { selectRow(1); put(); return true; }
  if (keys !== "ArrowDown") return false;
  if (songsOnPage().length) { field.blur(); selectRow(1); return true; }
  if (document.querySelector(".recent-row")) { field.blur(); pickCard(0); return true; }
  return false;
}

/** What is open over the page has all keys but ⌘K */
function keyInMenu(keys) {
  const task = { ArrowDown: () => stepInMenu(1), j: () => stepInMenu(1), ArrowUp: () => stepInMenu(-1), k: () => stepInMenu(-1), Enter: takeInMenu }[keys];
  task?.();
}

function keyInDialog(event, keys) {
  if (keys === "Enter" && !event.target.closest("button")) confirmDialog();
  else if (keys === "Tab" || keys === "shift Tab") [...document.querySelectorAll(".dialog input")].find((input) => input !== document.activeElement)?.focus();
  else return false;
  return true;
}

/** The key as the lists above write it: "⌘ shift f". Ctrl is ⌘, but for the menu's ⌃↩. */
function written({ key, code, metaKey, ctrlKey, altKey, shiftKey }) {
  const letter = altKey && /^Key/.test(code) ? code.slice(3) : key;   // ⌥ makes other letters: œ for q
  const isMenu = ctrlKey && !metaKey && key === "Enter";
  return [isMenu && "ctrl", (metaKey || (ctrlKey && !isMenu)) && "⌘", altKey && "alt", shiftKey && "shift", letter.length === 1 ? letter.toLowerCase() : letter].filter(Boolean).join(" ");
}

export function followKeys() {
  document.addEventListener("keydown", (event) => {
    if (event.defaultPrevented || event.isComposing) return;
    const field = event.target.closest?.("input");
    const keys = written(event);
    const { menu, dialog } = address.options;
    const does = () => {
      if (keys === "Escape") return escape(field);
      if (keys === "⌘ k") return !dialog && (isPaletteOpen() ? change({ palette: null }) : openPalette());
      if (dialog) return keyInDialog(event, keys);
      if (menu) return keyInMenu(keys);
      if (isPaletteOpen() && paletteKey(event)) return;
      if (anywhere[keys]) { if (isPaletteOpen()) change({ palette: null }); return void anywhere[keys](); }
      if (field) return keyInField(field, keys);
      const task = always[keys] ?? (isCovered() ? address.page === "lyrics" && player.song && overLyrics[keys] : inLists[keys]);
      return task ? void task() : false;
    };
    if (does() !== false) event.preventDefault();
  });
  // Whichever of the page and the queue is clicked in has the keys from then on
  document.addEventListener("pointerdown", (event) => { if (event.target.closest("#page")) { leaveQueue(); forgetCard(); } });
}
