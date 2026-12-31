// Selecting text on the pages (text.rs). The browser follows the pointer; what is selected is then
// painted by us, as Folio does, so it stays when the keys are in another field.

import { address, change, changeWhileMoving, whenArriving } from "../address.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { openDocument } from "../library.js";
import { offsetOf, rectanglesOf, sheetOf, textOf } from "../page-text.js";

/** { from: { page, at }, to: { page, at } }: from this letter of a page's text to that one */
let selected = null;
/** What `select` in the address said when `selected` was made of it */
let written = "";
let dragging = false;

export function selection() {
  const { select = "" } = address.options;
  if (select !== written && !dragging) { selected = fromWords(select); written = select; }
  return selected;
}

/** 2:Between the…constant rate. */
function fromWords(select) {
  const [, page, words] = select.match(/^(\d+):(.*)$/s) ?? [];
  const document_ = openDocument();
  if (!page || !document_ || page > document_.pages.length) return null;
  const [first, last] = words.split("…");
  const at = textOf(document_, page).indexOf(first);
  if (at < 0) return null;
  const end = last ? textOf(document_, page).indexOf(last, at) + last.length : at + first.length;
  return { from: { page: Number(page), at }, to: { page: Number(page), at: Math.max(end, at + first.length) } };
}

function inWords({ from, to }) {
  const text = selectedText().replace(/\n/g, " ");
  if (from.page !== to.page || text.length < 40) return `${from.page}:${text.slice(0, 60)}`;
  return `${from.page}:${text.slice(0, 24)}…${text.slice(-24)}`;
}

/** [{ page, from, to }…]: the selection page by page */
export function selectedPieces() {
  const now = selection();
  if (!now) return [];
  const pieces = [];
  for (let { page } = now.from; page <= now.to.page; page++) {
    pieces.push({ page, from: page === now.from.page ? now.from.at : 0, to: page === now.to.page ? now.to.at : textOf(openDocument(), page).length });
  }
  return pieces;
}

export const selectedText = () => selectedPieces().map(({ page, from, to }) => textOf(openDocument(), page).slice(from, to)).join("\n").trim();

export function selectionOn(page) {
  return selectedPieces().filter((piece) => piece.page === page).flatMap(({ from, to }) => rectanglesOf(page, from, to)).map(({ x, y, width, height }) =>
    html`<i class="selected" style="left:${x}px;top:${y}px;width:${width}px;height:${height}px"></i>`);
}

export function clearSelection() {
  getSelection().removeAllRanges();
  selected = null;
  written = "";
  if (address.options.select) change({ select: null });
}

export function selectAll() {
  const document_ = openDocument();
  const last = document_.pages.length;
  settle({ from: { page: 1, at: 0 }, to: { page: last, at: textOf(document_, last).length } });
}

export function settle(next) {
  selected = next;
  written = next ? inWords(next) : "";
  change({ select: written || null });
  settled.forEach((task) => task());
}

const settled = [];
/** `task` runs once a selection has been made with the pointer */
export const whenSelected = (task) => settled.push(task);

function fromBrowser() {
  const now = getSelection();
  if (!now.rangeCount || now.isCollapsed) return null;
  const range = now.getRangeAt(0);
  const from = placeOf(range.startContainer, range.startOffset, true), to = placeOf(range.endContainer, range.endOffset, false);
  return from && to ? { from, to } : null;
}

function placeOf(node, offset, isStart) {
  const element = node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement;
  const sheet = element.closest("#pages .sheet");
  if (sheet) return { page: Number(sheet.closest(".page").dataset.page), at: offsetOf(sheet, node, offset) };
  // Beside the text: the page the browser means is the nearest one inside its range
  const pages = [...document.querySelectorAll("#pages .page")].filter((page) => getSelection().getRangeAt(0).intersectsNode(page));
  const page = Number((isStart ? pages[0] : pages.at(-1))?.dataset.page);
  return page && sheetOf(page) ? { page, at: isStart ? 0 : textOf(openDocument(), page).length } : null;
}

document.addEventListener("mousedown", (event) => {
  if (event.button || !event.target.closest?.("#pages") || event.target.closest("button, .floating, .scrollbar")) return;
  dragging = true;
  if (!event.shiftKey && selected) { selected = null; written = ""; changeWhileMoving({ select: null }); }
});
document.addEventListener("selectionchange", () => {
  if (!dragging) return;
  selected = fromBrowser();
  draw();
});
document.addEventListener("mouseup", () => {
  if (!dragging) return;
  dragging = false;
  if (selected) settle(selected);
});
whenArriving(() => { dragging = false; });
