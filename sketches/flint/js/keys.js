// The keyboard shortcuts (bound in app.rs). Ctrl does what ⌘ does.
// ⌘R and ⇧⌘R are left to the browser: R and A do the same while reading.

import { run } from "./actions.js";
import { address, change, go, goBack, here, isPage } from "./address.js";
import { letterOnScreen } from "./letter.js";
import { hasOthers } from "./replying.js";
import { putAway, send } from "./views/compose.js";
import { openConversation } from "./views/conversation.js";
import { closeInsertMenu, isInsertMenuOpen } from "./views/editor.js";
import { closeFind, isFinding, openFind, step } from "./views/find.js";
import { answeredMessage } from "./views/reply.js";
import { closeSearch, openSearch, personToWriteTo } from "./views/search.js";

const reading = () => isPage("email") && openConversation();
const newMessage = () => { const person = personToWriteTo(); go("compose", { to: person?.address, from: here() }); };
const forward = () => reading() && run("forward");

const withCommand = {
  k: () => openSearch(),
  n: newMessage,
  ",": () => go("settings", { from: here() }),
  Enter: send,
  f: openFind,
  g: () => step(1),
  "shift g": () => step(-1),
  "shift f": forward,
  "shift a": () => isPage("compose") && run("attach"),
};

/** Only while nothing is being written */
const bare = {
  "/": () => openSearch(),
  "shift p": () => go("folder/pins"),
  "shift d": () => go("folder/drafts"),
  "shift s": () => go("folder/sent"),
  r: () => reading() && run("reply reply"),
  a: () => reading() && run(`reply ${hasOthers(answeredMessage(openConversation())) ? "all" : "reply"}`),
  f: forward,
};

/** One step out of whatever is on top */
function escape() {
  if (address.options.menu) change({ menu: null, at: null });
  else if (address.options.search != null) closeSearch();
  else if (letterOnScreen() && isInsertMenuOpen()) closeInsertMenu();
  else if (isPage("compose")) putAway();
  else if (address.options.size === "full") run("toggle-full-reply");
  else if (isFinding()) closeFind();
  else if (letterOnScreen()) putAway();
  else if (address.page !== "inbox") goBack();
}

export function followKeys() {
  document.addEventListener("keydown", (event) => {
    if (event.defaultPrevented || event.isComposing || event.altKey) return;
    if (event.key === "Escape") {
      event.preventDefault();
      return escape();
    }
    const command = event.metaKey || event.ctrlKey;
    const isInField = event.target.closest?.("input, textarea, [contenteditable]");
    if (!command && (isInField || letterOnScreen() || address.options.search != null)) return;
    const key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
    const task = (command ? withCommand : bare)[event.shiftKey ? `shift ${key}` : key];
    if (!task || (command && key === "f" && !reading())) return;
    event.preventDefault();
    task();
  });
}
