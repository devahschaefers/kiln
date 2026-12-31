// What Folio puts on a page with Markup (folio-core's markup.rs and marks.rs). A mark is never changed
// but replaced by another, so a list of marks is all that Undo has to remember. Each has an `id`, a
// `page` and a `kind`; lengths are in points of the page:
//
//   highlight, underline, strike   color, from, to: letters of the page's text (js/page-text.js)
//   pen                            color, width, strokes: [[[x, y]…]…]
//   rect, oval                     color, width, filled, x, y, w, h
//   line, arrow                    color, width, ends: [[x, y], [x, y]]
//   text                           color, size, text, x, y
//   note                           color, text, x, y
//   signature                      signature, x, y, w, h
//
// How they look: js/views/marks-on-pages.js.

import { firstMarks } from "../data/marks.js";
import { unsaved } from "./library.js";
import { rectanglesOf, textOf } from "./page-text.js";

export const MARK_COLORS = { "#ffcc00": "Yellow", "#34c759": "Green", "#3d8bf2": "Blue", "#ff5fa2": "Pink", "#e5352b": "Red" };
export const PEN_COLORS = { "#1a1a1a": "Black", "#1f4fc8": "Blue", "#c02a22": "Red", "#1f7a3a": "Green", "#6e6e6e": "Grey" };
export const WIDTHS = [1, 2, 4];
export const TEXT_SIZES = [9, 11, 14, 18, 24];
export const NOTE_SIZE = 20;

export const isOnWords = ({ kind }) => ["highlight", "underline", "strike"].includes(kind);
export const isLine = ({ kind }) => kind === "line" || kind === "arrow";

// --- the marks of a document, and undoing ----------------------------------------------------------

/** For each document { marks, before: [], after: [], saved } */
const histories = new Map();

function historyOf(document) {
  if (!histories.has(document.id)) {
    const marks = (firstMarks[document.id] ?? []).map((mark) => (mark.words ? { ...mark, ...placeOfWords(document, mark) } : mark));
    histories.set(document.id, { marks, before: [], after: [], saved: marks });
  }
  return histories.get(document.id);
}

function placeOfWords(document, { page, words }) {
  const [first, last = first] = words.split("…");
  const from = textOf(document, page).indexOf(first);
  return { from, to: textOf(document, page).indexOf(last, from) + last.length };
}

export const marksOf = (document) => historyOf(document).marks;
export const markCalled = (document, id) => marksOf(document).find((mark) => mark.id === id);

function become(document, marks) {
  const history = historyOf(document);
  history.before.push(history.marks);
  history.after = [];
  history.marks = marks;
  tellUnsaved(document);
}

let made = 0;
/** The mark as it is on the page, with an id */
export function addMark(document, mark) {
  const added = { ...mark, id: `new-${++made}` };
  become(document, [...marksOf(document), added]);
  return added;
}
export const replaceMark = (document, mark) => become(document, marksOf(document).map((other) => (other.id === mark.id ? mark : other)));
export const removeMark = (document, id) => become(document, marksOf(document).filter((mark) => mark.id !== id));

export const canUndo = (document) => historyOf(document).before.length > 0;
export const canRedo = (document) => historyOf(document).after.length > 0;

export function undo(document) { step(document, "before", "after"); }
export function redo(document) { step(document, "after", "before"); }
function step(document, from, to) {
  const history = historyOf(document);
  history[to].push(history.marks);
  history.marks = history[from].pop();
  tellUnsaved(document);
}

const tellUnsaved = (document) => { const { marks, saved } = historyOf(document); unsaved[marks === saved ? "delete" : "add"](document.id); };

export function saveMarks(document) { historyOf(document).saved = marksOf(document); unsaved.delete(document.id); }
export function dropUnsavedMarks(document) {
  const { saved } = historyOf(document);
  histories.set(document.id, { marks: saved, before: [], after: [], saved });
  unsaved.delete(document.id);
}

// --- where a mark is ------------------------------------------------------------------------------

/** { x, y, width, height } around a mark; null while its words can't be measured yet */
export function boxOf(mark) {
  if (isOnWords(mark)) return around(rectanglesOf(mark.page, mark.from, mark.to).flatMap(({ x, y, width, height }) => [[x, y], [x + width, y + height]]), 0);
  if (mark.kind === "pen") return around(mark.strokes.flat(), Math.max(1, mark.width));
  if (isLine(mark)) return around(mark.ends, mark.width + 2 + (mark.kind === "arrow" ? arrowheadLength(mark.width) : 0));
  if (mark.kind === "text") return { x: mark.x, y: mark.y, ...sizeOfText(mark) };
  if (mark.kind === "note") return { x: mark.x, y: mark.y, width: NOTE_SIZE, height: NOTE_SIZE };
  return { x: mark.x, y: mark.y, width: mark.w, height: mark.h };
}

function around(points, room) {
  if (!points.length) return null;
  const xs = points.map(([x]) => x), ys = points.map(([, y]) => y);
  const x = Math.min(...xs) - room, y = Math.min(...ys) - room;
  return { x, y, width: Math.max(...xs) + room - x, height: Math.max(...ys) + room - y };
}

export const arrowheadLength = (width) => 6 + 3 * width;

/** A text box's lines are as typed; round them is a fifth of the letters' size */
export const LINE = 1.25, ROOM = 0.2;
export function sizeOfText({ text, size }) {
  const lines = text.split("\n");
  return { width: Math.max(size * 0.6, ...lines.map((line) => widthOf(line, `${size}px Inter`))) + 2 * ROOM * size, height: lines.length * LINE * size + 2 * ROOM * size };
}

const ruler = document.createElement("canvas").getContext("2d");
function widthOf(words, font) { ruler.font = font; return ruler.measureText(words).width; }

/** The topmost mark at a point, or no further from it than `near` */
export function markAt(document, page, [x, y], near) {
  return marksOf(document).findLast((mark) => {
    if (mark.page !== page) return false;
    if (mark.kind === "pen") return mark.strokes.some((stroke) => distanceTo(stroke, [x, y]) <= near + mark.width / 2);
    if (isLine(mark)) return distanceTo(mark.ends, [x, y]) <= near + mark.width / 2;
    const boxes = isOnWords(mark) ? rectanglesOf(page, mark.from, mark.to) : [boxOf(mark)];
    const around_ = isOnWords(mark) ? 0 : near;
    return boxes.some((box) => x >= box.x - around_ && x <= box.x + box.width + around_ && y >= box.y - around_ && y <= box.y + box.height + around_);
  });
}

function distanceTo(points, [x, y]) {
  let nearest = Infinity;
  for (let i = 0; i < Math.max(1, points.length - 1); i++) {
    const [ax, ay] = points[i], [bx, by] = points[i + 1] ?? points[i];
    const dx = bx - ax, dy = by - ay;
    const part = Math.min(1, Math.max(0, ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy || 1)));
    nearest = Math.min(nearest, Math.hypot(x - ax - part * dx, y - ay - part * dy));
  }
  return nearest;
}

// --- moving and pulling ---------------------------------------------------------------------------

/** What a mark is pulled by when it is selected: its corner, its two ends, or nothing */
export const handlesOf = (mark) => (isOnWords(mark) || mark.kind === "note" ? "none" : isLine(mark) ? "ends" : "corner");

export function moved(mark, dx, dy) {
  const shift = ([x, y]) => [x + dx, y + dy];
  if (mark.kind === "pen") return { ...mark, strokes: mark.strokes.map((stroke) => stroke.map(shift)) };
  if (isLine(mark)) return { ...mark, ends: mark.ends.map(shift) };
  return { ...mark, x: mark.x + dx, y: mark.y + dy };
}

export const withEnd = (mark, which, [x, y]) => ({ ...mark, ends: mark.ends.map((end, i) => (i === which ? [x, y] : end)) });

/** Pulled by its corner. Rectangles and ovals take any form; the others keep theirs. */
export function pulled(mark, dx, dy) {
  if (mark.kind === "rect" || mark.kind === "oval") return { ...mark, w: Math.max(4, mark.w + dx), h: Math.max(4, mark.h + dy) };
  const box = boxOf(mark);
  const by = Math.max(8, box.width + dx) / box.width;
  if (mark.kind === "text") return { ...mark, size: Math.min(144, Math.max(4, mark.size * by)) };
  if (mark.kind === "signature") return { ...mark, w: mark.w * by, h: mark.h * by };
  return { ...mark, width: mark.width * by, strokes: mark.strokes.map((stroke) => stroke.map(([x, y]) => [box.x + (x - box.x) * by, box.y + (y - box.y) * by])) };
}
