// The keyboard (keys.rs, and the actions in app.rs). ⌘ on a Mac, Ctrl elsewhere.

import { run } from "./actions.js";
import { address, change } from "./address.js";
import { stopAnswer } from "./chats.js";
import { isLocked, openDocument } from "./library.js";
import { goBack, goForward, goToPageRemembering, scrollBy, stepPage, viewSize, zoomStep, zoomTo } from "./pages.js";
import { isMac } from "./system.js";
import { askAboutSelection, closeAsk, closeChats } from "./views/ask.js";
import { closeFind, openFind, stepMatch } from "./views/find.js";
import { deleteMark, leaveMark, toolKey, undoMark } from "./views/markup.js";
import { copy, readAs, rotate } from "./views/menus.js";
import { notice } from "./views/notice.js";
import { hidePresentation, startPresentation } from "./views/presentation.js";
import { clearSelection, selectAll, selection } from "./views/selecting.js";
import { closeSheet, save } from "./views/sheets.js";
import { toggleBookmark } from "./views/sidebar.js";
import { closeOrAsk, stepTab } from "./views/tabs.js";
import { startTypingPage, stopTypingPage } from "./views/toolbar.js";

const lastPage = () => openDocument().pages.length;
const paged = () => address.options.layout === "paged";

/** With ⌘ or Ctrl, on any screen */
const everywhere = { o: () => run("open-file"), ",": () => change({ settings: 1 }) };

/** With ⌘ or Ctrl, in a document */
const withCommand = {
  s: save, "shift+a": () => run("toggle-markup"), z: () => undoMark(false), "shift+z": () => undoMark(true),
  w: () => closeOrAsk(openDocument().id),
  "=": () => zoomStep(true), "+": () => zoomStep(true), "shift++": () => zoomStep(true), "-": () => zoomStep(false),
  0: () => zoomTo(100), 8: () => zoomTo(null), 9: () => zoomTo("page"),
  g: () => stepMatch(1), "shift+g": () => stepMatch(-1), "alt+g": startTypingPage, f: openFind,
  c: copy, a: selectAll,
  "[": goBack, "]": goForward,
  "alt+s": () => run("toggle-sidebar"), "alt+1": () => run("show-panel thumbnails"), "alt+2": () => run("show-panel outline"), "alt+3": () => run("show-panel bookmarks"),
  d: () => toggleBookmark(), "shift+n": () => { run("toggle-night"); notice(address.options.night ? "Night mode" : "Night mode off"); },
  Enter: askAboutSelection,
  1: () => readAs("continuous"), 2: () => readAs("paged"), 3: () => readAs("two"), 4: () => readAs("cover"), 5: () => readAs("one"),
  l: () => rotate(-1), r: () => rotate(1), "shift+f": startPresentation,
  ArrowUp: () => goToPageRemembering(1), ArrowDown: () => goToPageRemembering(lastPage()),
};

/** Without any other key, while nothing is being typed */
const alone = {
  " ": () => scrollBy(viewSize().height - 48), "shift+ ": () => scrollBy(48 - viewSize().height),
  PageDown: () => scrollBy(viewSize().height - 48), PageUp: () => scrollBy(48 - viewSize().height),
  ArrowDown: () => scrollBy(64), ArrowUp: () => scrollBy(-64),
  ArrowRight: () => (paged() || address.options.present ? stepPage(1) : scrollBy(0, 64)), ArrowLeft: () => (paged() || address.options.present ? stepPage(-1) : scrollBy(0, -64)),
  "alt+ArrowDown": () => stepPage(1), "alt+ArrowUp": () => stepPage(-1), "alt+ArrowRight": () => stepPage(1), "alt+ArrowLeft": () => stepPage(-1),
  Home: () => goToPageRemembering(1), End: () => goToPageRemembering(lastPage()),
  Backspace: deleteMark, Delete: deleteMark,
};

export function followKeys() {
  document.addEventListener("keydown", (event) => {
    if (event.isComposing) return;
    if (event.key === "Escape") return escape();
    const typing = event.target.closest?.("input, textarea");
    const command = isMac() ? event.metaKey : event.ctrlKey;
    // With ⌥ a Mac types other letters: there the key itself counts
    const key = event.altKey && /^(Key|Digit)/.test(event.code) ? event.code.at(-1).toLowerCase() : event.key.length === 1 ? event.key.toLowerCase() : event.key;
    const name = `${event.altKey ? "alt+" : ""}${event.shiftKey ? "shift+" : ""}${key}`;
    if (event.ctrlKey && key === "Tab") { event.preventDefault(); return stepTab(event.shiftKey ? -1 : 1); }
    if (typing && command && ["a", "c", "v", "x", "z", "shift+z"].includes(name)) return;
    const readable = openDocument() && !isLocked(openDocument()) && !address.options.settings;
    const task = command
      ? everywhere[name] ?? (readable && withCommand[name])
      : readable && !typing && !event.metaKey && !event.ctrlKey && (alone[name] ?? toolKey(name));
    if (!task) return;
    event.preventDefault();
    task();
  });
}

/** The innermost open thing closes */
function escape() {
  const { menu, present, settings, welcome, closing, signing, find, ask, markup } = address.options;
  if (menu) return change({ menu: null, at: null });
  if (settings || welcome || closing || signing) return closeSheet();
  if (present) return hidePresentation();
  if (openDocument() && isLocked(openDocument())) return run("cancel-password");
  if (stopTypingPage()) return;
  if (find != null) return closeFind();
  if (ask === "chats") return closeChats();
  if (stopAnswer()) return;
  if (markup && leaveMark()) return;
  if (ask) return closeAsk();
  if (selection()) return clearSelection();
  document.activeElement?.blur();
}

