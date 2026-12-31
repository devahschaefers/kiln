// The text of a page, as find, selecting and marking need it (folio-core's text.rs and select.rs).
// A place in it is a number of letters from the page's start; rectanglesOf says where on the page a
// piece of it stands, in points, one rectangle for each line.

import { address } from "./address.js";
import { openDocument } from "./library.js";

const texts = new Map();
const LINES = "p,li,h1,h2,h3,td,th,figcaption,div,svg text,blockquote,cite";

/** The whole text of a page, a line break between paragraphs */
export function textOf(document_, page) {
  const name = `${document_.id}:${page}`;
  if (!texts.has(name)) {
    const holder = document.createElement("div");
    holder.innerHTML = document_.pages[page - 1];
    texts.set(name, piecesOf(holder).map(({ text }) => text).join(""));
  }
  return texts.get(name);
}

/** The text nodes under `root`; `text` has a break in front where a new paragraph begins */
function piecesOf(root) {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const pieces = [];
  let start = 0, line = null;
  while (walker.nextNode()) {
    const node = walker.currentNode;
    const ownLine = node.parentElement.closest(LINES);
    const before = ownLine !== line && pieces.length ? "\n" : "";
    line = ownLine;
    const text = before + node.data.replace(/\s/g, " ");
    pieces.push({ node, text, start: start + before.length });
    start += text.length;
  }
  return pieces;
}

/** A page's sheet on the screen; none while the document before is still there */
export const sheetOf = (page) => document.querySelector(`.page .sheet[data-sheet="${openDocument().id}:${page}"]`);

/** The place in the page's text of a place in the DOM */
export function offsetOf(sheet, node, offset) {
  const pieces = piecesOf(sheet);
  if (node.nodeType === Node.TEXT_NODE) return (pieces.find((piece) => piece.node === node)?.start ?? 0) + offset;
  const range = document.createRange();
  range.setStart(sheet, 0);
  range.setEnd(node, offset);
  const last = pieces.findLast((piece) => range.comparePoint(piece.node, 0) <= 0 && range.comparePoint(piece.node, piece.node.length) <= 0);
  return last ? last.start + last.node.length : 0;
}

/** Where letters `from` to `to` stand: [{ x, y, width, height }] in points of the page as printed */
export function rectanglesOf(page, from, to) {
  const sheet = sheetOf(page);
  if (!sheet?.firstChild) return [];
  const name = `${address.page}:${page}:${from}:${to}`;
  if (!measured.has(name) || document.fonts.status !== "loaded") measured.set(name, measure(sheet, from, to));
  return measured.get(name);
}

/** In points they are the same at every zoom, so once is enough */
const measured = new Map();

function measure(sheet, from, to) {
  const rectangles = [];
  for (const { node, start } of piecesOf(sheet)) {
    const a = Math.max(0, from - start), b = Math.min(node.length, to - start);
    if (a >= b || !node.data.slice(a, b).trim()) continue;
    const range = document.createRange();
    range.setStart(node, a);
    range.setEnd(node, b);
    for (const box of range.getClientRects()) if (box.width > 0.2) rectangles.push(onPage(sheet, box));
  }
  return joined(rectangles);
}

/** A rectangle of the screen in points of the page, whatever zoom and turn it is drawn in now */
export function onPage(sheet, box) {
  const element = sheet.closest(".page"), page = element.getBoundingClientRect();
  const turn = Number(element.dataset.turn);
  const zoom = page.width / (turn % 2 ? sheet.offsetHeight : sheet.offsetWidth);
  const x = (box.left - page.left) / zoom, y = (box.top - page.top) / zoom;
  const width = (box.width ?? 0) / zoom, height = (box.height ?? 0) / zoom;
  const w = page.width / zoom, h = page.height / zoom;
  if (turn === 1) return { x: y, y: w - x - width, width: height, height: width };
  if (turn === 2) return { x: w - x - width, y: h - y - height, width, height };
  if (turn === 3) return { x: h - y - height, y: x, width: height, height: width };
  return { x, y, width, height };
}

/** Neighbours on a line made one */
function joined(rectangles) {
  const lines = [];
  for (const next of rectangles) {
    const last = lines.at(-1);
    const shared = last && Math.min(last.y + last.height, next.y + next.height) - Math.max(last.y, next.y);
    if (last && shared > 0.4 * Math.min(last.height, next.height) && next.x < last.x + last.width + 14 && next.x >= last.x - 1) {
      const right = Math.max(last.x + last.width, next.x + next.width), bottom = Math.max(last.y + last.height, next.y + next.height);
      last.y = Math.min(last.y, next.y);
      last.width = right - last.x;
      last.height = bottom - last.y;
    } else lines.push({ ...next });
  }
  return lines;
}

/** Every place where `words` stand on a page: [[from, to]…] */
export function placesOf(document_, page, words, { sameCase = Boolean(address.options.case), whole = Boolean(address.options.whole) } = {}) {
  const pattern = words.trim().replace(/[.*+?^${}()|[\]\\]/g, "\\$&").replace(/\s+/g, "\\s+");
  if (!pattern) return [];
  const wanted = new RegExp(whole ? `(?<![\\p{L}\\p{N}])${pattern}(?![\\p{L}\\p{N}])` : pattern, sameCase ? "gu" : "giu");
  return [...textOf(document_, page).matchAll(wanted)].map((match) => [match.index, match.index + match[0].length]);
}
