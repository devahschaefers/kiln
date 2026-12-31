// The mail, and everything that can be done to it. It lives in memory: a reload brings data/mail.js back.

import * as mail from "../data/mail.js";
import { draw } from "./draw.js";
import { isMe } from "./people.js";

export const accounts = mail.accounts;

/** What Settings changes */
export const settings = { hideDone: true, showWordCount: true, signature: mail.signature };

export const conversations = mail.conversations.map((conversation) => ({
  ...conversation,
  messages: conversation.messages.map((message) => ({ ...message, folder: message.folder ?? (isMe(message.from) ? "sent" : "inbox") })),
}));

export const FOLDERS = { pins: "Pins", drafts: "Drafts", sent: "Sent", trash: "Trash", spam: "Spam", archive: "Archive" };
export const BUNDLES = { notifications: "Notifications", people: "People", invites: "Invites" };

// ---------- asking ----------

export const conversationWith = (id) => conversations.find((conversation) => conversation.id === Number(id));
export const accountOf = ({ account }) => accounts.find(({ id }) => id === account);
export const latest = ({ messages }) => messages.at(-1);
export const isIn = ({ messages }, folder) => messages.some((message) => message.folder === folder);
export const isUnread = ({ messages }) => messages.some((message) => message.unread);
export const isDone = (conversation) => !isIn(conversation, "inbox") && isIn(conversation, "archive");
export const isThrownOut = (conversation) => isIn(conversation, "trash") || isIn(conversation, "spam");
export const filesOf = ({ messages }) => messages.flatMap((message) => message.files ?? []);

/** Without "Re:" and "Fwd:" */
export const plainSubject = (subject) => subject.replace(/^((re|fwd?):\s*)+/i, "").trim() || "(no subject)";
export const subjectOf = (conversation) => plainSubject(latest(conversation).subject ?? conversation.subject);

/** Who a row names: the last one who wrote, other than me; else nobody, and the row says "To …" */
export const counterpartOf = ({ messages }) => messages.findLast((message) => !isMe(message.from))?.from;

const byDate = (a, b) => latest(b).date.localeCompare(latest(a).date);
const shown = (account) => conversations.filter((conversation) => conversation.messages.length && (!account || conversation.account === account)).sort(byDate);

export function inInbox(account) {
  return shown(account).filter((conversation) => conversation.important && (isIn(conversation, "inbox") || (!settings.hideDone && isDone(conversation))));
}

export function inBundle(bundle, account) {
  return shown(account).filter((conversation) => !conversation.important && conversation.bundle === bundle && isIn(conversation, "inbox"));
}

export function inFolder(folder, account) {
  if (folder === "pins") return shown(account).filter((conversation) => conversation.pinned && !isThrownOut(conversation));
  return shown(account).filter((conversation) => isIn(conversation, folder));
}

export const unreadCount = (account) =>
  shown(account).flatMap(({ messages }) => messages).filter((message) => message.unread && message.folder === "inbox").length;

// ---------- changing ----------

/** To "inbox", "archive", "trash" or "spam". What I sent stays in Sent. Gives the way to undo it. */
export function move(moved, folder) {
  const before = moved.flatMap(({ messages }) => messages.map((message) => [message, message.folder]));
  for (const [message, was] of before) if (was !== "sent" && was !== "drafts") message.folder = folder;
  draw();
  return () => {
    for (const [message, was] of before) message.folder = was;
    draw();
  };
}

export function togglePin(conversation) {
  conversation.pinned = !conversation.pinned;
  draw();
}

export function markRead(conversation, read = true) {
  if (read) for (const message of conversation.messages) message.unread = false;
  else latest(conversation).unread = true;
}

/** Put `message` at the end of `conversation`, or in a new one. Gives the way to take it back. */
export function send(message, { conversation, account, subject }) {
  const target = conversation ?? newConversation(account, subject);
  const sent = { ...message, date: mail.now, folder: "sent", sending: true };
  target.messages.push(sent);
  setTimeout(() => { sent.sending = false; draw(); }, 5000);
  return () => { target.messages = target.messages.filter((other) => other !== sent); };
}

export function saveDraft(message, { account, subject, draft }) {
  const target = draft ?? newConversation(account, subject);
  Object.assign(target, { account, subject });
  target.messages = [...target.messages.filter(({ folder }) => folder !== "drafts"), { ...message, date: mail.now, folder: "drafts" }];
  return target;
}

export function deleteDraft(conversation) {
  conversation.messages = conversation.messages.filter(({ folder }) => folder !== "drafts");
}

export function retrySending(message) {
  Object.assign(message, { failed: undefined, sending: true });
  setTimeout(() => { message.sending = false; draw(); }, 5000);
  draw();
}

function newConversation(account, subject) {
  const conversation = { id: Math.max(...conversations.map(({ id }) => id)) + 1, account, subject, messages: [] };
  conversations.push(conversation);
  return conversation;
}
