// The menus a right-click opens (context_menu in views/root.rs), and what closes any open menu

import { actions, run } from "../actions.js";
import { address, change } from "../address.js";
import { draw, whenDrawn } from "../draw.js";
import { html } from "../html.js";
import * as mailbox from "../mailbox.js";
import { conversationWith } from "../mailbox.js";
import { hasOthers, messageToAnswer } from "../replying.js";
import { popoverItem } from "../widgets.js";

export function menus() {
  const { menu } = address.options;
  if (!menu) return null;
  const [kind, ...place] = menu.split(":");
  const items = rightClickMenus[kind]?.(...place);
  return html`
    <div class="menu-backdrop" data-do="close-menu"></div>
    ${items && html`
      <div class="popover context-menu" data-name="Right-click menu">
        ${items.map((item) => (item === "divider" ? html`<div class="popover-divider"></div>` : item && popoverItem(...item)))}
      </div>`}`;
}

const rightClickMenus = {
  conversation(id) {
    const conversation = conversationWith(id);
    const { messages, pinned } = conversation;
    const pin = [pinned ? "Unpin" : "Pin", `in-menu toggle-pin ${id}`];
    const mark = mailbox.isUnread(conversation) ? ["Mark as read", `mark-read ${id}`] : ["Mark as unread", `mark-unread ${id}`];
    if (mailbox.isThrownOut(conversation)) return [pin, mark, "divider", ["Move to Inbox", `in-menu put-back ${id}`]];
    const canMove = mailbox.isIn(conversation, "inbox") || mailbox.isIn(conversation, "archive");
    return [
      ["Reply", `reply-from-list reply ${id}`],
      hasOthers(messages[messageToAnswer(conversation)]) && ["Reply all", `reply-from-list all ${id}`],
      ["Forward", `forward-message ${id}`],
      "divider",
      mailbox.isIn(conversation, "inbox") && ["Done", `in-menu done ${id}`],
      mailbox.isDone(conversation) && ["Move to Inbox", `in-menu put-back ${id}`],
      pin,
      mark,
      canMove && "divider",
      canMove && ["Move to Trash", `throw-out trash ${id}`],
      canMove && ["Move to Spam", `throw-out spam ${id}`],
    ];
  },
  draft: (id) => [["Edit draft", `open-draft ${id}`], ["Delete draft", `delete-draft ${id}`]],
  message(id, i) {
    const message = conversationWith(id).messages[i];
    return [["Reply", `reply-to-message reply ${i}`], hasOthers(message) && ["Reply all", `reply-to-message all ${i}`], ["Forward", `forward-message ${id}:${i}`]];
  },
  file(...at) {
    const place = at.join(":");
    return [["Open", `in-menu open-file ${place}`], ["Save to Downloads", `save-file ${place}`], "divider", ["Show in Finder", "close-menu"]];
  },
};

/** Where the pointer was, but whole and 8 px inside the window */
whenDrawn(() => {
  const menu = document.querySelector(".context-menu");
  if (!menu) return;
  const [x, y] = (address.options.at ?? "300,200").split(",").map(Number);
  menu.style.left = `${Math.max(8, Math.min(x, innerWidth - menu.offsetWidth - 8))}px`;
  menu.style.top = `${Math.max(8, Math.min(y, innerHeight - menu.offsetHeight - 8))}px`;
});

const closeThen = (task) => { change({ menu: null, at: null }); task(); };

actions({
  "in-menu": (action, event, element) => closeThen(() => run(action, event, element)),
  "mark-read": (id) => closeThen(() => { mailbox.markRead(conversationWith(id)); draw(); }),
  "mark-unread": (id) => closeThen(() => { mailbox.markRead(conversationWith(id), false); draw(); }),
  "throw-out": (place) => closeThen(() => { const [folder, id] = place.split(" "); mailbox.move([conversationWith(id)], folder); }),
});
