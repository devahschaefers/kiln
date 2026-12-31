// An open email and the ones before it (views/thread.rs)

import { actions } from "../actions.js";
import { address, change, go, goBack, here, isPage, nameInPage, whenArriving } from "../address.js";
import { shortDate } from "../dates.js";
import { draw, whenDrawn } from "../draw.js";
import { fileLabel } from "../files.js";
import { html, raw } from "../html.js";
import * as mailbox from "../mailbox.js";
import { avatar, isMe, nameOf, namesOf } from "../people.js";
import { hasOthers } from "../replying.js";
import { backLink, iconAction } from "../widgets.js";
import { markDone, sendStatus } from "./list.js";
import { answeredMessage, replyPlace } from "./reply.js";
import { toast } from "./toast.js";

export const openConversation = () => (isPage("email") ? mailbox.conversationWith(nameInPage()) : undefined);

/** Older messages that were unfolded, until another conversation is opened */
let unfolded = new Set();

whenArriving(() => {
  unfolded = new Set();
  const conversation = openConversation();
  if (conversation) mailbox.markRead(conversation);
});

export function conversationPage() {
  const conversation = openConversation();
  if (!conversation?.messages.length) return html`<div class="top-row">${backLink()}</div><div class="empty-notice">This email is gone: a reload brings back the sketch's own mail.</div>`;
  const { id, messages, subject, pinned } = conversation;
  const isFolded = (i) => i < messages.length - 2 && !unfolded.has(i);
  return html`
    <article class="conversation">
      <div class="top-row">
        ${backLink()}<span class="spacer"></span>
        <div class="trailing-actions">
          ${iconAction("Reply", "reply", "reply reply", "Reply  ⌘R")}
          ${hasOthers(answeredMessage(conversation)) && iconAction("Reply all", "reply-all", "reply all", "Reply all  ⇧⌘R")}
          ${iconAction("Forward", "forward", "forward", "Forward  ⇧⌘F")}
          ${mailbox.isIn(conversation, "inbox") && iconAction("Done", "done", "done-and-back")}
          ${iconAction(pinned ? "Unpin" : "Pin", pinned ? "pin-filled" : "pin", `toggle-pin ${id}`)}
        </div>
      </div>
      <div class="page-title" data-name="Subject">${mailbox.plainSubject(subject)}</div>
      ${messages.map((message, i) => (isFolded(i) ? foldedMessage(message, i) : openMessage(conversation, message, i)))}
      ${replyPlace(conversation)}
    </article>`;
}

const senderOf = ({ from }) => (isMe(from) ? "You" : nameOf(from));
const senderAvatar = ({ from }) => avatar(from, 30, isMe(from) ? "var(--stack)" : undefined);

function foldedMessage(message, i) {
  const firstLine = message.text.split("\n\n")[0].replaceAll("\n", " ") || (message.files ?? []).map(({ name }) => name).join(", ");
  return html`
    <div class="folded-message" data-key="${i}" data-do="unfold ${i}" data-name="Folded message from ${senderOf(message)}">
      ${senderAvatar(message)}
      <span class="from">${senderOf(message)}</span>
      <span class="first-line truncated">${firstLine}</span>
      <span class="date">${shortDate(message.date)}</span>
    </div>`;
}

function openMessage(conversation, message, i) {
  const isDraft = message.folder === "drafts";
  const block = html`
    <div class="message ${i === 0 && "first"}" data-name="Message from ${senderOf(message)}">
      ${senderAvatar(message)}
      <div class="content">
        <div class="head">
          <div class="who">
            <span class="from">${senderOf(message)}</span>
            <span class="to">${toLine(message)}</span>
            ${isDraft && html`<span class="draft-mark">Draft</span>`}
            ${sendStatus(message)}
            ${message.failed && unsentActions(message, i)}
          </div>
          <span class="date">${shortDate(message.date)}</span>
        </div>
        ${body(message)}
        ${message.files?.length > 0 && html`<div class="files">${message.files.map((file, n) => fileBox(file, `${conversation.id}:${i}:${n}`))}</div>`}
      </div>
    </div>`;
  if (isDraft) return html`<div class="draft-in-conversation" data-key="${i}" data-do="open-draft ${conversation.id}" data-name="Draft, click to go on writing">${block}</div>`;
  return html`<div data-key="${i}" ${raw(message.failed ? "" : `data-menu="message:${conversation.id}:${i}"`)}>${block}</div>`;
}

/** "to you", "to you +2", "to Priya Raghavan, cc Ruth Delgado" */
function toLine({ from, to, cc = [], bcc = [] }) {
  const others = to.filter((person) => !isMe(person));
  const toYou = others.length < to.length && (others.length ? `to you +${others.length}` : "to you");
  return [
    toYou || `to ${to.length ? namesOf(to) : "(no recipient)"}`,
    cc.length && `cc ${namesOf(cc)}`,
    isMe(from) && bcc.length && `bcc ${namesOf(bcc)}`,
  ].filter(Boolean).join(", ");
}

function body({ html: markup, text, paper }) {
  if (markup) return html`<div class="mail-html ${paper && "paper"}" data-name="Message text">${raw(markup)}</div>`;
  return text && html`<div class="plain-text" data-name="Message text">${text}</div>`;
}

const fileBox = (file, place) => html`
  <button class="file" data-do="open-file ${place}" data-menu="file:${place}" data-name="File ${file.name}">${fileLabel(file, 34)}</button>`;

const unsentActions = (message, i) => html`
  <div class="unsent">
    <button class="row-action" data-do="retry ${i}" data-name="Retry button">Retry</button>
    <button class="row-action" data-do="edit-unsent ${i}" data-name="Edit button">Edit</button>
    <span class="why truncated">${message.failed}</span>
  </div>`;

export function fileAt(place) {
  const [id, message, file] = place.split(":");
  return mailbox.conversationWith(id).messages[message].files[file];
}

actions({
  unfold: (i) => { unfolded.add(Number(i)); draw(); },
  "done-and-back": () => { const conversation = openConversation(); goBack(); markDone([conversation]); },
  retry: (i) => mailbox.retrySending(openConversation().messages[i]),
  "edit-unsent": (i) => {
    const conversation = openConversation();
    Object.assign(conversation.messages[i], { folder: "drafts", failed: undefined });
    go("compose", { draft: conversation.id, from: here() });
  },
  "open-file": (place) => toast(`${fileAt(place).name} would open now`),
  "save-file": (place) => { change({ menu: null, at: null }); toast(`Saved “${fileAt(place).name}” to Downloads`); },
});

// ---------- scrolling ----------

const page = document.getElementById("page");
const scrolled = new Map();
let shown = null;

/** Lists come back to where they were left; an email begins at its top, or at the reply being written */
whenDrawn(() => {
  const arrivedAt = address.page + (address.options.query ?? "");
  if (arrivedAt === shown) return;
  shown = arrivedAt;
  page.scrollTop = isPage("email") ? (address.options.reply ? page.scrollHeight : 0) : (scrolled.get(arrivedAt) ?? 0);
});
page.addEventListener("scroll", () => scrolled.set(shown, page.scrollTop), { passive: true });
