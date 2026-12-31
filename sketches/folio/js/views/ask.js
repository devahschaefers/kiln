// The Ask panel: a chat about the document, or the list of chats (ask.rs, chats.rs). Its look:
// css/ask.css. The chats themselves: js/chats.js and data/chats.js.

import { actions, when } from "../actions.js";
import { address, change, changeWhileMoving } from "../address.js";
import { ask, allChats, chatsWith, chooseModel, firstLetters, isAnswering, model, openChat, stopAnswer } from "../chats.js";
import { columns } from "../columns.js";
import { focusOn, whenDrawn } from "../draw.js";
import { html, raw } from "../html.js";
import { documentCalled, isLocked, openDocument, show } from "../library.js";
import { keys } from "../system.js";
import { button, icon, iconButton, menuItem } from "../widgets.js";
import { flashPassage } from "./ask-pill.js";
import { notice } from "./notice.js";
import { selectedPieces, selectedText } from "./selecting.js";
import { models } from "../../data/chats.js";

export function askPanel() {
  const width = columns().ask;
  if (!width || !openDocument() || isLocked(openDocument())) return null;
  const listing = address.options.ask === "chats";
  return html`<div class="ask-panel" style="width:${width}px" data-name="Ask panel">
    <i class="panel-edge" data-panel="ask"></i>
    ${listing ? chatList() : address.options.account === "none" && !openChat() ? connecting() : chat()}
  </div>`;
}

const head = (inside) => html`<div class="ask-head">${inside}${iconButton("Close", "x", "toggle-ask", { look: "in-ask" })}</div>`;

const chatHead = () => head(html`<span class="sparkle">${icon("sparkles")}</span><b>Ask</b><span class="spacer"></span>
  ${iconButton("Chats", "history", "list-chats", { look: "in-ask" })}
  ${openChat() && iconButton("New Chat", "square-pen", "new-chat", { look: "in-ask" })}`);

function chat() {
  const turns = openChat()?.turns ?? [];
  return html`${chatHead()}
    <div class="ask-thread" data-key="${address.options.ask}" data-name="Chat">${turns.length ? turns.map(turn) : passageAsked() && quote(passageAsked(), true)}</div>
    ${address.options.account === "none" ? connectCard() : composer()}`;
}

function turn({ passage, question, answer, shown, stopped, failed }, index) {
  return html`<div class="turn" data-key="${index}">
    <div class="question" data-name="Question">${passage && quote(passage)}<span>${question}</span></div>
    ${failed ? errorCard(failed) : shown === 0 ? html`<i class="waiting-dot"></i>` : html`
      <div class="answer" data-name="Answer">${raw(shown ? firstLetters(answer, shown) : answer)}</div>
      ${stopped && html`<div class="stopped">Stopped.</div>`}
      ${(!shown || stopped) && html`<button class="copy-answer" data-do="copy-answer ${index}" data-name="Copy answer button">${icon("copy")}Copy</button>`}`}
  </div>`;
}

const quote = ({ page, text }, canLeave) => html`<div class="quote" data-name="Passage">
  <div class="quote-page">p. ${page}${canLeave && html`<button data-do="leave-passage" data-tip="Ask Without This Passage" aria-label="Ask Without This Passage">${icon("x")}</button>`}</div>
  <div class="quote-text">${text}</div></div>`;

const errorCard = ({ title, detail, usage }) => html`<div class="error-card" data-name="Error card"><b>${icon("circle-alert")}${title}</b><p>${detail}</p>
  <div>${usage ? html`${button("Manage Usage", "nothing", "primary")}${button("Use an API Key…", "open-settings")}` : button("Try Again", "nothing")}</div></div>`;

/** The passage the next question is about: the selection, once ⌘↩ or the pill was pressed */
function passageAsked() {
  const text = address.options.about && selectedText().replace(/\s+/g, " ");
  return text ? { page: selectedPieces()[0].page, text } : null;
}

function composer() {
  const { asking = "", menu } = address.options;
  const turns = openChat()?.turns ?? [];
  const passage = turns.length ? passageAsked() : null;
  const hint = passageAsked() ? "Ask about the selection…" : turns.length ? "Ask a follow-up…" : "Ask…";
  return html`<div class="composer">
    ${passage && html`<div class="passage-chip" data-name="Passage"><b>p. ${passage.page}</b><span class="truncated">“${passage.text}”</span><button data-do="leave-passage" data-tip="Ask Without This Passage" aria-label="Ask Without This Passage">${icon("x")}</button></div>`}
    <div class="ask-field">
      <textarea rows="1" placeholder="${hint}" data-name="Question field">${asking}</textarea>
      <div class="ask-field-foot">
        <button class="model ${menu === "model" && "on"}" data-do="toggle-menu model" data-opens-menu data-name="Model">${model}${icon("chevron-down")}</button><span class="spacer"></span>
        ${isAnswering()
          ? html`<button class="send stop" data-do="stop-answer" data-tip="Stop  Esc" aria-label="Stop" data-name="Stop button">${icon("stop")}</button>`
          : html`<button class="send ${asking.trim() && "ready"}" data-do="send-question" data-tip="Ask  ${keys("↩") === "Enter" ? "Enter" : "↩"}" aria-label="Ask" data-name="Send button">${icon("send")}</button>`}
      </div>
    </div>
    ${menu === "model" && html`<div class="menu model-menu" data-name="Model menu">${models.map((name) => menuItem(name, `choose-model ${name}`, { checked: name === model }))}</div>`}
  </div>`;
}

// --- without an account ----------------------------------------------------------------------------

const connecting = () => html`${chatHead()}${passageAsked() && html`<div class="ask-thread short">${quote(passageAsked(), true)}</div>`}<div class="connect-middle">${connectCard()}</div>`;

export const chatgptButton = (does = "connect") => html`<button class="chatgpt-button" data-do="${does}" data-name="Continue with ChatGPT button">${icon("chatgpt")}Continue with ChatGPT</button>`;

const connectCard = () => html`<div class="connect-card">${chatgptButton()}<button class="use-key" data-do="open-settings" data-name="Use an API Key link">Use an API Key…</button></div>`;

// --- the list of chats -----------------------------------------------------------------------------

function chatList() {
  const words = address.options["chats-with"] ?? "";
  const hits = chatsWith(words);
  return html`
    <div class="ask-head">${iconButton("Back to the Chat", "chevron-left", "back-to-chat", { look: "in-ask back", tip: "Back to the Chat  Esc" })}<b>Chats</b><span class="spacer"></span>${iconButton("Close", "x", "toggle-ask", { look: "in-ask" })}</div>
    <label class="chats-field">${icon("search")}<input value="${words}" placeholder="Search chats" spellcheck="false" data-name="Search chats field"></label>
    ${hits.length ? html`<div class="chats" data-name="Chats">${hits.map(chatRow)}</div>` : html`<p class="no-chats">${words ? `No chats with “${words}”.` : "No chats yet. What you ask here is kept, to find again."}</p>`}`;
}

function chatRow({ chat, snippet }, index) {
  const lit = snippet ? index === 0 : chat.id === lastChat;
  const count = chat.turns.length;
  return html`<button class="chat-row ${lit && "lit"}" data-key="${chat.id}" data-do="open-chat ${chat.id}" data-name="${chat.turns[0].question} chat">
    <span class="chat-question">${chat.turns[0].question}</span>
    ${snippet && html`<span class="chat-snippet">${snippet.before}<b>${snippet.words}</b>${snippet.after}</span>`}
    <span class="chat-about truncated">${documentCalled(chat.document).file} · ${chat.when}${count > 1 && ` · ${count} questions`}</span>
  </button>`;
}

/** The chat to come back to from the list, or when the panel opens again */
let lastChat = null;

export function askAboutSelection() {
  const about = selectedPieces().length ? 1 : null;
  focusOn(".ask-field textarea");
  change({ ask: openChat() && about ? address.options.ask : address.options.ask && address.options.ask !== "chats" ? address.options.ask : lastChatHere(), about, menu: null });
}

const lastChatHere = () => (allChats().find((chat) => chat.id === lastChat)?.document === openDocument().id ? lastChat : "new");

export function closeAsk() {
  lastChat = openChat()?.id ?? lastChat;
  document.activeElement?.blur();
  change({ ask: null, about: null, menu: null, "chats-with": null });
}

export function closeChats() { change({ ask: lastChatHere(), "chats-with": null }); }

// A field as tall as what is typed in it, and the newest answer in sight
let lastLength = 0;
whenDrawn(() => {
  const field = document.querySelector(".ask-field textarea");
  if (field) {
    if (!address.options.asking && field.value && document.activeElement !== field) field.value = "";
    field.style.height = "0";
    field.style.height = `${Math.min(140, Math.max(20, field.scrollHeight))}px`;
  }
  const thread = document.querySelector(".ask-thread");
  const length = thread?.textContent.length ?? 0;
  if (thread && isAnswering() && length !== lastLength) thread.scrollTop = thread.scrollHeight;
  lastLength = length;
});

function send() {
  const field = document.querySelector(".ask-field textarea");
  const question = field.value.trim();
  if (!question || isAnswering()) return;
  field.value = "";
  ask(question, passageAsked());
}

when("input", ".ask-field textarea", (field) => changeWhileMoving({ asking: field.value || null }));
when("keydown", ".ask-field textarea", (field, event) => {
  if (event.key !== "Enter" || event.shiftKey || event.metaKey || event.ctrlKey) return;
  event.preventDefault();
  send();
});
when("input", ".chats-field input", (field) => changeWhileMoving({ "chats-with": field.value || null }));
when("click", ".answer a[data-cite]", (link) => {
  const [, page, words] = link.dataset.cite.match(/^(\d+):(.*)$/s);
  const chat = openChat();
  if (chat.document !== openDocument().id) show(chat.document, { ask: chat.id, page });
  flashPassage(Number(page), words);
});

actions({
  "toggle-ask": () => (address.options.ask ? closeAsk() : askAboutSelection()),
  "ask-selection": askAboutSelection,
  "leave-passage": () => change({ about: null }),
  "send-question": send,
  "stop-answer": stopAnswer,
  "new-chat": () => { lastChat = null; focusOn(".ask-field textarea"); change({ ask: "new", about: null }); },
  "list-chats": () => { lastChat = openChat()?.id ?? lastChat; focusOn(".chats-field input"); change({ ask: "chats", about: null }); },
  "back-to-chat": closeChats,
  "open-chat": (id) => { lastChat = id; change({ ask: id, "chats-with": null }); },
  "choose-model": (name) => { chooseModel(name); focusOn(".ask-field textarea"); change({ menu: null }); },
  "copy-answer": (index) => {
    navigator.clipboard?.writeText(document.querySelectorAll(".turn")[index].querySelector(".answer").innerText).catch(() => {});
    notice("Copied");
  },
  connect: () => change({ account: null, welcome: 1 }),
  nothing: () => {},
});
