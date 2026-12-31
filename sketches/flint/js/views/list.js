// Lists of mail: the inbox and its bundles, the folders, and what a search found
// (views/list.rs, views/results.rs)

import { actions } from "../actions.js";
import { address, change, go, here, isPage, nameInPage } from "../address.js";
import { sectionOf, shortDate } from "../dates.js";
import { html } from "../html.js";
import * as mailbox from "../mailbox.js";
import { BUNDLES, FOLDERS, accounts, conversationWith, latest } from "../mailbox.js";
import { avatar, disc, nameOf, namesOf } from "../people.js";
import { search } from "../search.js";
import { backLink, icon, isMenuOpen, keyHint, popoverItem } from "../widgets.js";
import { accountItems } from "./strip.js";
import { toast } from "./toast.js";

// ---------- pages ----------

export function inboxPage() {
  const { account } = address.options;
  const unread = mailbox.unreadCount(account);
  const conversations = mailbox.inInbox(account);
  const bundles = Object.keys(BUNDLES).map(bundleRow).filter(Boolean);
  return html`
    ${listHead("Inbox", unread > 0 && `${unread} unread`)}
    ${bundles.length > 0 && html`<div class="bundles" data-name="Bundles">${bundles}</div>`}
    ${sections(conversations, { canMarkAllDone: true })}
    ${!conversations.length && !bundles.length && empty("Inbox zero — nothing left")}`;
}

export function bundlePage() {
  const title = BUNDLES[nameInPage()];
  const conversations = mailbox.inBundle(nameInPage(), address.options.account);
  return html`
    <div class="top-row">
      ${backLink()}<span class="spacer"></span>
      ${conversations.length > 0 && html`<div class="trailing-actions"><button class="text-action" data-do="bundle-done ${nameInPage()}" data-name="Mark all done button">Mark all done</button></div>`}
    </div>
    <div class="page-title" data-name="Page title">${title}</div>
    ${sections(conversations, { canMarkAllDone: true })}
    ${!conversations.length && empty(`Nothing in ${title}`)}`;
}

export function folderPage() {
  const folder = nameInPage();
  const conversations = mailbox.inFolder(folder, address.options.account);
  const drafts = folder === "drafts" && conversations.length;
  return html`
    ${listHead(FOLDERS[folder], drafts > 0 && `${drafts} ${drafts === 1 ? "draft" : "drafts"}`)}
    ${sections(conversations, { row: folder === "drafts" ? draftRow : emailRow })}
    ${!conversations.length && empty(`Nothing in ${FOLDERS[folder]}`)}`;
}

export function resultsPage() {
  const { query = "", account } = address.options;
  const found = search(query, account);
  return html`
    <div class="top-row">${backLink()}</div>
    <button class="results-title" data-do="open-search ${query}" data-name="Search words, click to change"><div class="page-title truncated">${query}</div></button>
    ${sections(found)}
    ${!found.length && empty(`No mail matches “${query}”`)}`;
}

export const noAccountPage = () => html`
  <div class="no-account" data-name="No account message">
    <h2>No account connected</h2>
    <p>Connect Gmail or iCloud to start syncing mail into Flint.</p>
    <button class="primary-button" data-do="go settings" data-name="Add account button">Add account</button>
  </div>`;

const empty = (words) => html`<div class="empty-notice" data-name="Empty list message">${words}</div>`;

// ---------- the title, which is the menu ----------

function listHead(title, note) {
  const account = accounts.find(({ id }) => id === address.options.account);
  const open = isMenuOpen("go-to");
  return html`
    <div class="top-row of-a-list">
      <div class="list-title">
        <button class="${open && "on"}" data-do="toggle-menu go-to" data-name="${title} title, opens the menu">
          <span class="page-title">${title}</span><span class="arrow">${open ? "▴" : "▾"}</span>
        </button>
        ${open && goToMenu(title)}
      </div>
      ${account && html`<button class="account-chip" data-do="show-account" data-name="Account filter, click to clear">${account.address} ✕</button>`}
      <span class="spacer"></span>
      ${note && html`<span class="top-note" data-name="Count">${note}</span>`}
    </div>`;
}

function goToMenu(title) {
  const keys = { Pins: "⇧P", Drafts: "⇧D", Sent: "⇧S", Settings: "⌘," };
  const item = (name, page) => popoverItem(name, `go ${page}`, { on: name === title, after: keys[name] && keyHint(keys[name]) });
  return html`
    <div class="popover" data-name="Go to menu">
      <div class="popover-label">Go to</div>
      ${item("Inbox", "inbox")}
      ${Object.entries(FOLDERS).map(([folder, name]) => item(name, `folder/${folder}`))}
      ${item("Settings", "settings")}
      <div class="popover-divider"></div>
      <div class="popover-label">Accounts</div>
      ${accountItems([...accounts, null])}
      <div class="popover-divider"></div>
      ${popoverItem("Refresh", "close-menu")}
    </div>`;
}

// ---------- bundles ----------

function bundleRow(bundle) {
  const conversations = mailbox.inBundle(bundle, address.options.account);
  if (!conversations.length) return null;
  const title = BUNDLES[bundle];
  const unread = conversations.filter(mailbox.isUnread).length;
  const senders = [...new Map(conversations.map((conversation) => [mailbox.counterpartOf(conversation)?.address, mailbox.counterpartOf(conversation)])).values()];
  return html`
    <div class="bundle" data-key="${bundle}" data-do="go group/${bundle}" data-name="${title} bundle">
      <span>${title}</span>
      <span class="count ${unread && "new"}">${unread ? `${unread} new` : conversations.length}</span>
      <span class="spacer"></span>
      <button class="row-action" data-do="bundle-done ${bundle}" data-name="Mark all done button of ${title}">Mark all done</button>
      <span class="senders">
        ${senders.length > 3 && disc(`+${senders.length - 3}`, 20, "var(--stack)")}
        ${senders.slice(0, 3).reverse().map((person) => avatar(person, 20))}
      </span>
      <span class="arrow">→</span>
    </div>`;
}

// ---------- date sections ----------

function sections(conversations, { row = emailRow, canMarkAllDone = false } = {}) {
  const byName = Map.groupBy(conversations, (conversation) => sectionOf(latest(conversation).date));
  return [...byName].map(([name, inSection]) => html`
    <section class="section" data-key="${name}" data-name="${name} section">
      ${sectionHead(name, inSection, canMarkAllDone)}
      ${inSection.map(row)}
    </section>`);
}

function sectionHead(name, conversations, canMarkAllDone) {
  const taken = conversations.filter((conversation) => mailbox.isIn(conversation, "inbox"));
  if (!canMarkAllDone || !taken.length) return html`<div class="section-head"><span class="gutter"></span><span class="label">${name}</span></div>`;
  return html`
    <div class="section-head">
      <span class="section-string" style="--last-row:${conversations.indexOf(taken.at(-1))}"></span>
      <span class="gutter">${doneCheck(`done ${taken.map(({ id }) => id).join(" ")}`, `Mark all done check of ${name}`)}</span>
      <span class="label">${name}</span>
      <span class="label all-done">Mark all done (${taken.length})</span>
    </div>`;
}

const doneCheck = (does, name) => html`<button class="done-check" data-do="${does}" aria-label="${name}" data-name="${name}"><span>${icon("check")}</span></button>`;

// ---------- rows ----------

function emailRow(conversation) {
  const { id, messages, pinned } = conversation;
  const last = latest(conversation);
  const sender = mailbox.counterpartOf(conversation);
  const who = sender ? nameOf(sender) : toWhom(last);
  const inInbox = mailbox.isIn(conversation, "inbox");
  const putBack = mailbox.isThrownOut(conversation) ? "Restore to Inbox" : mailbox.isDone(conversation) && "Move to Inbox";
  const unread = mailbox.isUnread(conversation);
  return html`
    <div class="email-row ${unread && "unread"} ${isPage("inbox") && mailbox.isDone(conversation) && "done"}" data-key="${id}"
         data-do="open ${id}" data-menu="conversation:${id}" data-name="Email from ${who}: ${mailbox.subjectOf(conversation)}">
      <span class="gutter">
        ${inInbox && doneCheck(`done ${id}`, `Done check of ${who}`)}
        ${unread && html`<span class="unread-dot" data-name="Unread dot of ${who}"></span>`}
      </span>
      <div class="card">
        ${avatar(sender ?? last.to[0], 28)}
        <div class="words">
          <span class="sender">${who}${messages.length > 1 && html`<span class="messages">${messages.length}</span>`}</span>
          <span class="subject truncated">${mailbox.subjectOf(conversation)}</span>
          ${last.folder === "drafts" && html`<span class="draft-mark">Draft</span>`}
          ${sendStatus(last)}
        </div>
        <div class="marks">
          ${mailbox.filesOf(conversation).length > 0 && icon("paperclip")}
          ${pinned && html`<span class="pinned">◆</span>`}
          <span class="date">${shortDate(last.date)}</span>
        </div>
        <div class="verbs">
          ${putBack && glyphVerb(putBack, "move-to-inbox", `put-back ${id}`)}
          ${glyphVerb(pinned ? "Unpin" : "Pin", pinned ? "pin-filled" : "pin", `toggle-pin ${id}`)}
          <button class="row-action lit" data-do="open ${id}" data-name="Open button">Open</button>
        </div>
      </div>
    </div>`;
}

function draftRow(conversation) {
  const { id } = conversation;
  const draft = latest(conversation);
  const who = draft.to.length ? namesOf(draft.to) : "(no recipient)";
  const subject = conversation.subject || "Untitled";
  return html`
    <div class="email-row" data-key="${id}" data-do="open-draft ${id}" data-menu="draft:${id}" data-name="Draft to ${who}: ${subject}">
      <span class="gutter"></span>
      <div class="card">
        ${avatar(draft.to[0], 28)}
        <div class="words"><span class="sender">${who}</span><span class="subject truncated">${subject}</span></div>
        <div class="marks">${draft.files?.length > 0 && icon("paperclip")}<span class="date">${shortDate(draft.date)}</span></div>
        <div class="verbs">
          ${glyphVerb("Delete draft", "trash", `delete-draft ${id}`)}
          <button class="row-action lit" data-do="open-draft ${id}" data-name="Open button">Open</button>
        </div>
      </div>
    </div>`;
}

const toWhom = ({ to }) => `To ${to.length ? namesOf(to) : "(no recipient)"}`;

const glyphVerb = (name, shape, does) => html`
  <button class="row-action glyph" data-do="${does}" data-tip="${name}" aria-label="${name}" data-name="${name} button">${icon(shape)}</button>`;

/** "Sending…" and "Failed to send", in a row and on a message */
export function sendStatus({ sending, failed }) {
  if (sending) return html`<span class="send-status"><span class="spinner"></span>Sending…</span>`;
  return failed && html`<span class="send-status failed">Failed to send</span>`;
}

// ---------- what the clicks do ----------

const conversationsWith = (ids) => ids.split(" ").map(conversationWith);

export function markDone(conversations, words = "Marked done") {
  toast(words, { undo: mailbox.move(conversations, "archive") });
}

actions({
  go: (page) => go(page, page === "settings" || page.startsWith("group/") ? { from: here() } : {}),
  open: (id) => go(`email/${id}`, { from: here() }),
  "open-draft": (id) => go("compose", { draft: id, from: here() }),
  "delete-draft": (id) => { mailbox.deleteDraft(conversationWith(id)); change({ menu: null, at: null }); },
  done: (ids) => markDone(conversationsWith(ids), ids.includes(" ") ? "All done" : undefined),
  "bundle-done": (bundle) => {
    markDone(mailbox.inBundle(bundle, address.options.account), "All done");
    if (isPage("group")) go("inbox");
  },
  "put-back": (ids) => mailbox.move(conversationsWith(ids), "inbox"),
  "toggle-pin": (id) => mailbox.togglePin(conversationWith(id)),
});
