// The keyboard shortcuts (keys.rs). Ctrl does what ⌘ does. The browser keeps ⌘N, ⌘1 to ⌘3 and a few
// more for itself in a tab: there the same is a click away, or in ⌘K.

import { run } from "./actions.js";
import { address, change, cover, go, goBack, goForward, isPage, uncover } from "./address.js";
import { draw } from "./draw.js";
import { play, player, playOrPause, seek } from "./player.js";
import { clearSelection, cursor, isAnySelected, moveCursor, playRow, selectAll, songsOnPage, targetOfRow } from "./rows.js";
import { addToQueue, playNext, removeFromPlaylist, reveal, toggleLike, undo } from "./song-actions.js";
import { playlistWith } from "./library.js";
import { setVolume } from "./views/bar.js";
import { confirmDialog } from "./views/dialogs.js";
import { focusFilter } from "./views/library-pages.js";
import { closeMenu } from "./views/menus.js";
import { isPaletteOpen, openPalette, paletteKey } from "./views/palette.js";
import { forgetPicked, moveQueued, pickedInQueue, playQueued } from "./views/queue.js";
import { pageBeside } from "./views/sidebar.js";

const search = (page) => () => { go(page); document.querySelector(".search-field")?.select(); };

const withCommand = {
  k: () => (isPaletteOpen() ? change({ palette: null }) : openPalette()),
  f: search("search"),
  "shift f": search("library-search"),
  n: () => run("new-playlist"),
  a: selectAll,
  z: undo,
  s: () => player.song && toggleLike(`song:${player.song.id}`),
  j: () => player.song && reveal(player.song),
  l: () => go("liked"),
  1: () => go("home"), 2: search("search"), 3: () => go("library/playlists"),
  "[": goBack, "]": goForward,
  ArrowRight: () => run("next"), ArrowLeft: () => run("previous"),
  ArrowUp: () => setVolume(player.volume + 0.1), ArrowDown: () => setVolume(player.volume - 0.1),
  "alt ArrowUp": () => go(pageBeside(-1)), "alt ArrowDown": () => go(pageBeside(1)),
};

const target = () => (cursor() ? targetOfRow(cursor()) : /^(album|playlist|liked|artist)/.test(address.page) && !songsOnPage().length ? address.page : null);
const onQueue = (task) => () => { const at = pickedInQueue(); if (at) task(at); else return false; };

/** Only while nothing is being written */
const bare = {
  " ": playOrPause,
  Enter: () => (pickedInQueue() ? playQueued(pickedInQueue()) : cursor() ? playRow(cursor()) : isPage("search") && songsOnPage().length && playRow(1)),
  "alt Enter": () => (onQueue((at) => moveQueued(at, "top"))() === false && target() && playNext(target())),
  "shift Enter": () => (onQueue((at) => moveQueued(at, "bottom"))() === false && target() && addToQueue(target())),
  ArrowDown: () => moveCursor(1), ArrowUp: () => moveCursor(-1), j: () => moveCursor(1), k: () => moveCursor(-1),
  "shift ArrowDown": () => moveCursor(1, true), "shift ArrowUp": () => moveCursor(-1, true), "shift j": () => moveCursor(1, true), "shift k": () => moveCursor(-1, true),
  "shift ArrowRight": () => seek(player.at + 10000), "shift ArrowLeft": () => seek(player.at - 10000),
  Backspace() {
    if (pickedInQueue()) return moveQueued(pickedInQueue());
    const [kind, id] = address.page.split("/");
    if (kind === "playlist" && playlistWith(id)?.editable && target()) removeFromPlaylist(id, target());
  },
  q: () => run("toggle-queue"),
  l: () => run("toggle-lyrics"),
  f: () => (address.page === "now-playing" ? uncover() : cover("now-playing")),
  "/": () => (isPage("library") ? focusFilter() : search("search")()),
};
bare.Delete = bare.Backspace;

/** One step out of whatever is on top */
function escape(field) {
  const { menu, palette, dialog, filter, q } = address.options;
  if (menu) return closeMenu();
  if (palette != null || dialog) return change({ palette: null, dialog: null });
  if (field?.matches(".filter-field") && filter) { field.value = ""; return change({ filter: null }); }
  if (field?.matches(".search-field") && q) { field.value = ""; return change({ q: null, rows: null }); }
  if (field) return field.blur();
  if (address.page === "lyrics" || address.page === "now-playing") return uncover();
  if (pickedInQueue()) { forgetPicked(); return draw(); }
  if (isPage("library") && filter) return change({ filter: null });
  if (isAnySelected()) return clearSelection();
  if (player.isQueueOpen) return run("toggle-queue");
  goBack();
}

export function followKeys() {
  document.addEventListener("keydown", (event) => {
    if (event.defaultPrevented || event.isComposing) return;
    const field = event.target.closest?.("input");
    if (event.key === "Escape") { event.preventDefault(); return escape(field); }
    if (isPaletteOpen() && paletteKey(event)) return event.preventDefault();
    if (address.options.dialog) { if (event.key === "Enter" && !event.target.closest("button")) { event.preventDefault(); confirmDialog(); } return; }
    const command = event.metaKey || event.ctrlKey;
    if (field && !command && !(field.matches(".search-field") && ["Enter", "ArrowDown", "ArrowUp"].includes(event.key))) return;
    if (field && command && ["a", "z"].includes(event.key)) return;
    if (isPaletteOpen() && !(command && event.key === "k")) return;
    const key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
    const task = (command ? withCommand : bare)[`${event.altKey ? "alt " : ""}${event.shiftKey ? "shift " : ""}${key}`];
    if (!task) return;
    event.preventDefault();
    if (field) field.blur();
    task();
  });
}
