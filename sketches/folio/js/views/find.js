// The find bar and what it found (find.rs). Its look is in css/reading.css.

import { actions, when } from "../actions.js";
import { address, change, changeWhileMoving, whenArriving } from "../address.js";
import { focusOn } from "../draw.js";
import { html } from "../html.js";
import { openDocument } from "../library.js";
import { placesOf, rectanglesOf } from "../page-text.js";
import { currentPage, reveal } from "../pages.js";
import { icon, iconButton } from "../widgets.js";

export function findBar() {
  const { find, case: sameCase, whole } = address.options;
  if (find == null) return null;
  return html`<div class="find-bar" data-key="find-bar" data-name="Find bar">
    ${icon("search")}
    <input class="find-field" value="${find}" placeholder="Find in document" spellcheck="false" data-name="Find field">
    <span class="find-status" data-name="Number of matches">${status()}</span>
    <i class="find-line"></i>
    ${iconButton("Match Case", "case-sensitive", "find-option case", { on: sameCase, look: "small" })}
    ${iconButton("Whole Words", "whole-word", "find-option whole", { on: whole, look: "small" })}
    ${iconButton("Previous", "chevron-up", "find-step -1", { look: "small" })}
    ${iconButton("Next", "chevron-down", "find-step 1", { look: "small" })}
    ${iconButton("Close", "x", "close-find", { look: "small" })}
  </div>`;
}

function status() {
  if (!address.options.find) return "";
  const count = matches().length;
  return count ? `${currentMatch() + 1} of ${count}` : "No matches";
}

let found = { name: "", list: [] };

/** Every match in the document: [{ page, from, to }…] */
function matches() {
  const { find, case: sameCase, whole } = address.options;
  const name = [address.page, find, sameCase, whole].join("\n");
  if (found.name !== name) found = { name, list: find ? openDocument().pages.flatMap((_, i) => placesOf(openDocument(), i + 1, find).map(([from, to]) => ({ page: i + 1, from, to }))) : [] };
  return found.list;
}

/** Counted from 0; the address counts from 1 */
const currentMatch = () => Math.min(matches().length, Math.max(1, Number(address.options.match ?? 1))) - 1;

export function matchesOn(page) {
  if (!address.options.find) return null;
  const current = matches()[currentMatch()];
  return matches().filter((match) => match.page === page).flatMap((match) => rectanglesOf(page, match.from, match.to).map(({ x, y, width, height }) =>
    html`<i class="match ${match === current && "current"}" style="left:${x}px;top:${y}px;width:${width}px;height:${height}px"></i>`));
}

function showCurrent(options) {
  const match = matches()[currentMatch()];
  if (match && address.options.find) reveal(match.page, rectanglesOf(match.page, match.from, match.to)[0]?.y ?? 0, options);
}

// (Coming by a link, to the match it names, once the pages are there to be measured)
whenArriving(() => { if (address.options.find && !address.options.page) document.fonts.ready.then(() => requestAnimationFrame(() => openDocument() && showCurrent({ gently: false }))); });

export function openFind() {
  focusOn(".find-field");
  change({ find: address.options.find ?? lastWords });
}

let lastWords = "";

export function closeFind() {
  lastWords = address.options.find ?? lastWords;
  document.activeElement?.blur();
  change({ find: null, match: null });
}

export function stepMatch(by) {
  const count = matches().length;
  if (!count) return;
  change({ match: ((currentMatch() + by + count) % count) + 1 });
  showCurrent();
}

/** From the page being read onwards */
function look(options) {
  const page = currentPage();
  changeWhileMoving({ ...options, match: null });
  const first = matches().findIndex((match) => match.page >= page);
  changeWhileMoving({ match: first > 0 ? first + 1 : null });
  showCurrent();
}

when("input", ".find-field", (field) => look({ find: field.value }));
when("keydown", ".find-field", (field, event) => {
  if (event.key === "Enter") stepMatch(event.shiftKey ? -1 : 1);
});

actions({
  "find-step": (by) => stepMatch(Number(by)),
  "find-option": (name) => look({ [name]: address.options[name] ? null : 1 }),
  "close-find": closeFind,
});
