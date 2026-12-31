// The search sheet over any page (views/search.rs)

import { actions, when } from "../actions.js";
import { address, change, changeWhileTyping, go, here } from "../address.js";
import { shortDate } from "../dates.js";
import { draw, focusOn, whenDrawn } from "../draw.js";
import { html } from "../html.js";
import * as mailbox from "../mailbox.js";
import { avatar, nameOf } from "../people.js";
import { search } from "../search.js";
import { icon, keyHint } from "../widgets.js";

const NARROWING = ["from:", "to:", "subject:", "is:unread", "has:attachment", "in:sent", "newer_than:7d", "-word"];

/** The chosen row: 0 is "See all results", then the conversations */
let chosen = 0;

const query = () => (address.options.search ?? "").trim();
const found = () => (query().length >= 2 ? search(query(), address.options.account).slice(0, 8) : []);

export function searchSheet() {
  if (address.options.search == null) return null;
  const conversations = found();
  const isSearching = query().length >= 2;
  return html`
    <div class="search-place" data-do="close-search">
      <div class="search-sheet" data-do="nothing" data-name="Search sheet">
        <div class="search-box">
          ${icon("search")}
          <input class="search-field" value="${address.options.search}" placeholder="Search mail…" aria-label="Search mail" data-name="Search field" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" enterkeyhint="search">
          ${keyHint("esc")}
        </div>
        <div class="search-found">
          ${isSearching && html`<div class="search-rows see-all">${seeAllRow(conversations.length > 0)}</div>`}
          ${conversations.length > 0 && html`
            <div class="search-label conversations">Conversations</div>
            <div class="search-rows">${conversations.map((conversation, i) => conversationRow(conversation, i + 1))}</div>`}
          ${isSearching && !conversations.length && html`<div class="search-nothing">No matches on this computer</div>`}
          ${!query() && html`<div class="search-words" data-name="Words that narrow a search">${NARROWING.map((word) => html`<span>${word}</span>`)}</div>`}
          ${conversations.length > 0 && composeRow(conversations)}
        </div>
        <div class="search-foot">${keyHint("↑↓ navigate")}${keyHint("⏎ open")}</div>
      </div>
    </div>`;
}

const seeAllRow = (some) => html`
  <button class="search-row ${chosen === 0 && "chosen"}" data-do="see-all-results" data-row="0" tabindex="-1" data-name="See all results row">
    <span class="action">${some ? "See all results for" : "Search the server for"}</span>
    <span class="subject truncated">“${query()}”</span>
    <span class="spacer"></span>${keyHint("⏎")}
  </button>`;

function conversationRow(conversation, row) {
  const last = mailbox.latest(conversation);
  const sender = mailbox.counterpartOf(conversation);
  const who = sender ? nameOf(sender) : last.to[0] ? `To ${nameOf(last.to[0])}` : "To (no recipient)";
  return html`
    <button class="search-row ${chosen === row && "chosen"} ${mailbox.isUnread(conversation) && "unread"}" data-do="open ${conversation.id}" data-row="${row}" tabindex="-1" data-name="Found email from ${who}">
      ${avatar(sender ?? last.to[0], 24)}
      <span class="words"><span class="sender">${who}</span><span class="subject truncated">${mailbox.subjectOf(conversation)}</span></span>
      <span class="date">${shortDate(last.date)}</span>
    </button>`;
}

/** Offers to write to whoever the first conversation is with */
export function personToWriteTo(conversations = found()) {
  const person = conversations.map(mailbox.counterpartOf).find(Boolean);
  return address.options.search != null ? person : undefined;
}

function composeRow(conversations) {
  const person = personToWriteTo(conversations);
  return person && html`
    <div class="search-label actions">Actions</div>
    <div class="search-rows">
      <button class="search-row compose" data-do="compose-to ${person.address}" tabindex="-1" data-name="Compose to ${nameOf(person)} row">Compose to ${nameOf(person)}<span class="spacer"></span>${keyHint("⌘N")}</button>
    </div>`;
}

export function openSearch(words = "") {
  chosen = 0;
  focusOn(".search-field");
  change({ search: words, menu: null, at: null });
}

export const closeSearch = () => change({ search: null });

// Opened by the address: the keys go to its field
whenDrawn(() => {
  if (address.options.search != null && !document.activeElement?.closest(".search-sheet")) document.querySelector(".search-field").focus();
});

when("input", ".search-field", ({ value }) => { chosen = 0; changeWhileTyping({ search: value }); });

when("keydown", ".search-field", (field, event) => {
  if (event.isComposing) return;
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    chosen = Math.min(Math.max(chosen + (event.key === "ArrowDown" ? 1 : -1), 0), found().length);
    event.preventDefault();
    draw();
    document.querySelector(".search-row.chosen")?.scrollIntoView({ block: "nearest" });
  } else if (event.key === "Enter" && query().length >= 2) {
    event.preventDefault();
    document.querySelector(".search-row.chosen").click();
  }
});

when("mousemove", ".search-row[data-row]", ({ dataset: { row } }) => {
  if (chosen === Number(row)) return;
  chosen = Number(row);
  draw();
});

actions({
  "open-search": (words) => openSearch(words),
  "close-search": closeSearch,
  "see-all-results": () => go("results", { query: query(), from: address.page === "results" ? address.options.from : here() }),
  "compose-to": (to) => go("compose", { to, from: here() }),
});
