// The chats and the answers that come in (ask.rs, chats.rs). A new question gets one of the answers
// written in data/chats.js, a few words at a time.

import { answers, chats, usualModel } from "../data/chats.js";
import { address, change } from "./address.js";
import { draw } from "./draw.js";
import { openDocument } from "./library.js";

export const allChats = () => chats;
export const openChat = () => chats.find((chat) => chat.id === address.options.ask);
export const isAnswering = () => Boolean(coming);

export let model = usualModel;
export function chooseModel(name) { model = name; }

/** The answer on its way: { turn, timer } */
let coming = null;

export function ask(question, passage) {
  const document_ = openDocument();
  let chat = openChat();
  if (!chat) {
    chat = { id: `chat-${Date.now().toString(36)}`, document: document_.id, turns: [] };
    chats.unshift(chat);
  }
  chat.when = "just now";
  const { answer } = answers[document_.id].find(({ to }) => to.test(question));
  const turn = { question, passage, answer, shown: 0 };
  chat.turns.push(turn);
  coming = { turn, timer: setTimeout(tellMore, 900) };
  change({ ask: chat.id, asking: null, about: null });
}

function tellMore() {
  const { turn } = coming;
  turn.shown += 14 + Math.round(Math.random() * 20);
  const over = turn.shown > lettersIn(turn.answer);
  if (over) delete turn.shown;
  coming = over ? null : { turn, timer: setTimeout(tellMore, 60) };
  draw();
}

export function stopAnswer() {
  if (!coming) return false;
  clearTimeout(coming.timer);
  coming.turn.stopped = true;
  coming = null;
  draw();
  return true;
}

const parsed = (markup) => Object.assign(document.createElement("template"), { innerHTML: markup }).content;
const lettersIn = (markup) => parsed(markup).textContent.length;

/** The first letters of an answer, as markup */
export function firstLetters(markup, count) {
  const content = parsed(markup);
  const walker = document.createTreeWalker(content, NodeFilter.SHOW_TEXT);
  let left = count, last = null;
  while (left > 0 && walker.nextNode()) { last = walker.currentNode; last.data = last.data.slice(0, left); left -= last.data.length; }
  for (let node = last; node && node !== content; node = node.parentNode) while (node.nextSibling) node.nextSibling.remove();
  const holder = document.createElement("div");
  holder.append(content);
  return holder.innerHTML;
}

/** Chats with these words, each with the line they are in */
export function chatsWith(words) {
  if (!words) return chats.map((chat) => ({ chat }));
  return chats.flatMap((chat) => {
    const texts = chat.turns.flatMap(({ question, answer = "" }) => [question, ...[...parsed(answer).children].map((part) => part.textContent.replace(/\s+/g, " "))]);
    const line = texts.find((text) => text.toLowerCase().includes(words.toLowerCase()));
    if (!line) return [];
    const at = line.toLowerCase().indexOf(words.toLowerCase());
    const from = Math.max(0, line.lastIndexOf(" ", Math.max(0, at - 30)) + 1);
    return [{ chat, snippet: { before: (from ? "…" : "") + line.slice(from, at), words: line.slice(at, at + words.length), after: line.slice(at + words.length) } }];
  });
}
