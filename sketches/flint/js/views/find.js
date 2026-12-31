// Find in the open conversation (views/find.rs)

import { actions, when } from "../actions.js";
import { address, change, changeWhileTyping, isPage } from "../address.js";
import { draw, focusOn, whenDrawn } from "../draw.js";
import { html } from "../html.js";
import { cornerButton } from "../widgets.js";

/** Where the words stand on the page, and which of them is the current one */
let places = [];
let current = 0;

export function findBar() {
  const words = address.options.find;
  if (words == null || !isPage("email")) return null;
  return html`
    <div class="find-bar" data-name="Find bar">
      <input class="find-field" value="${words}" placeholder="Find in conversation" aria-label="Find in conversation" data-name="Find field" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false">
      <span class="status" data-name="Find count">${words.trim() && (places.length ? `${current + 1} of ${places.length}` : "No matches")}</span>
      ${cornerButton("Find previous", "↑", "find-previous")}
      ${cornerButton("Find next", "↓", "find-next")}
      ${cornerButton("Close find", "✕", "close-find")}
    </div>`;
}

// The words are looked for in what was drawn, so the bar is drawn once more when their number changes
let drawnFor = "";
whenDrawn(() => {
  const words = isPage("email") ? (address.options.find ?? "").trim().toLowerCase() : "";
  places = words ? placesOf(words) : [];
  if (current >= places.length) current = 0;
  mark();
  const state = `${words} ${places.length}`;
  if (state === drawnFor) return;
  drawnFor = state;
  draw();
});

function placesOf(words) {
  const found = [];
  for (const body of document.querySelectorAll("#page .plain-text, #page .mail-html")) {
    const texts = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
    while (texts.nextNode()) {
      const text = texts.currentNode.data.toLowerCase();
      for (let at = text.indexOf(words); at >= 0; at = text.indexOf(words, at + words.length)) {
        const range = document.createRange();
        range.setStart(texts.currentNode, at);
        range.setEnd(texts.currentNode, at + words.length);
        found.push(range);
      }
    }
  }
  return found;
}

function mark() {
  if (!window.Highlight) return;
  CSS.highlights.set("found", new Highlight(...places.filter((_, i) => i !== current)));
  CSS.highlights.set("found-current", new Highlight(...places.slice(current, current + 1)));
}

export const isFinding = () => address.options.find != null && isPage("email");

export function openFind() {
  if (!isPage("email")) return;
  focusOn(".find-field");
  change({ find: address.options.find ?? "" });
}

export function closeFind() {
  current = 0;
  change({ find: null });
}

export function step(by) {
  if (!places.length) return;
  current = (current + by + places.length) % places.length;
  draw();
  const page = document.getElementById("page");
  const { top, bottom } = places[current].getBoundingClientRect();
  if (top < 80 || bottom > innerHeight - 60) page.scrollTop += top - innerHeight / 3;
}

when("input", ".find-field", ({ value }) => { current = 0; changeWhileTyping({ find: value }); });
when("keydown", ".find-field", (field, event) => {
  if (event.key !== "Enter") return;
  event.preventDefault();
  step(event.shiftKey ? -1 : 1);
});

actions({ "find-next": () => step(1), "find-previous": () => step(-1), "close-find": closeFind });
