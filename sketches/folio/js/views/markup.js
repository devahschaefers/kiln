// Markup: the strip of tools under the toolbar, what the pointer does on a page with each of them, and
// the cards beside a selected mark (markup.rs, marking.rs). The marks themselves: js/marks.js; how they
// look on the page: views/marks-on-pages.js; signatures: views/signature.js. Its looks: css/markup.css.
//
// The tool in hand is `markup` in the address, the selected mark `mark`.

import { actions, when } from "../actions.js";
import { address, change, whenArriving } from "../address.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { openDocument } from "../library.js";
import {
  addMark, boxOf, canRedo, canUndo, handlesOf, isLine, isOnWords, markAt, markCalled, MARK_COLORS, marksOf, moved, NOTE_SIZE,
  PEN_COLORS, pulled, redo, removeMark, replaceMark, ROOM, LINE, TEXT_SIZES, undo, WIDTHS, withEnd,
} from "../marks.js";
import { onPage, rectanglesOf } from "../page-text.js";
import { layout } from "../pages.js";
import { isMac, keys } from "../system.js";
import { icon } from "../widgets.js";
import { drawingOf } from "./marks-on-pages.js";
import { notice } from "./notice.js";
import { clearSelection, selectedPieces, selection, whenSelected } from "./selecting.js";
import { hasSignatures, signatureMenu, sizeOfSignature, startSignature } from "./signature.js";

/** name: [its words, its icon, its key] */
const WORD_TOOLS = { highlight: ["Highlight", "highlighter", "H"], underline: ["Underline", "underline", "U"], strike: ["Strike Through", "strikethrough", "S"] };
const DRAWING_TOOLS = { pen: ["Pen", "pencil", "P"], rect: ["Rectangle", "square", "R"], oval: ["Oval", "circle", "O"], line: ["Line", "line", "L"], arrow: ["Arrow", "arrow-up-right", "A"] };

/** What the reader last chose for each tool */
const chosen = {
  words: "highlight", colors: { highlight: "#ffcc00", underline: "#e5352b", strike: "#e5352b" },
  drawing: "pen", penColor: "#c02a22", width: 2, filled: false,
  textSize: 11, textColor: "#1a1a1a", noteColor: "#ffcc00",
};

/** The text box or note whose words are being typed: { mark, isNew } */
let typed = null;
/** The mark under the pressed pointer: { mark, grab, was, from, moved, wasSelected } */
let held = null;
/** What is being drawn with the pointer down, not a mark yet */
let drawing = null;
/** The last pen drawing and when it ended: strokes that follow quickly belong to it */
let lastPen = null;
/** The signature that goes where the next click is */
let signature = null;
let hovered = null;

const tool = () => address.options.markup;
const selected = () => typed?.mark ?? markCalled(openDocument(), address.options.mark);
const isWordTool = (name) => name in WORD_TOOLS;
const isDrawingTool = (name) => name in DRAWING_TOOLS;

/** To another tool. What was being typed is kept first. */
function take(name, options = {}) {
  finishTyping();
  if (isWordTool(name)) chosen.words = name;
  if (isDrawingTool(name)) chosen.drawing = name;
  if (name !== "signature") signature = null;
  change({ markup: name, menu: null, ...options });
}

export function takeSignature(which) { signature = which; take("signature", { mark: null }); }

function toggleMarkup() {
  if (tool()) return take(null, { mark: null });
  if (address.options.turn) return notice("Turn the pages upright to mark them up.");
  clearSelection();
  take("select", { mark: null });
}

// --- on the pages ---------------------------------------------------------------------------------

/** The marks printed on a page, as they are while one is moved, typed or drawn */
export function marksOn(page) {
  const document_ = openDocument();
  const marks = marksOf(document_).filter((mark) => mark.id !== typed?.mark.id || mark.kind === "note").map((mark) => (held?.moved && mark.id === held.mark.id ? held.mark : mark));
  if (typed?.isNew && typed.mark.kind === "note") marks.push(typed.mark);
  if (drawing) marks.push(drawing);
  return drawingOf(marks.filter((mark) => mark.page === page), document_.size);
}

/** What is round the marks and beside them. It lies on the canvas in pixels, so its lines and words
    are as large at every zoom. */
export function besideMarks() {
  if (!tool()) return null;
  const mark = held?.moved ? held.mark : selected();
  const over = hovered && hovered !== mark?.id && markCalled(openDocument(), hovered);
  return html`${over && outline(over, "hovered")}${mark && !typed && outline(mark, "selected-mark")}${typed && typing()}
    ${mark && !held?.moved && styleCard(mark)}${markBar()}`;
}

/** A box of a page, in pixels of the canvas */
function onCanvas(page, { x, y, width, height }) {
  const { boxes, zoom } = layout();
  const box = boxes.find((b) => b.page === page);
  return box && { left: box.x + x * zoom, top: box.y + y * zoom, width: width * zoom, height: height * zoom, zoom };
}

const placed = ({ left, top, width, height }, grown = 0) => `left:${left - grown}px;top:${top - grown}px;width:${width + 2 * grown}px;height:${height + 2 * grown}px`;

function outline(mark, look) {
  const box = boxOf(mark) && onCanvas(mark.page, boxOf(mark));
  if (!box) return null;
  if (look === "selected-mark" && isLine(mark)) return mark.ends.map(([x, y]) => html`<i class="mark-handle end" style="${placed({ ...onCanvas(mark.page, { x, y, width: 0, height: 0 }) }, 5)}" data-name="End of the line"></i>`);
  return html`<i class="${look}" style="${placed(box, 2)}">${look === "selected-mark" && handlesOf(mark) === "corner" && html`<i class="mark-handle" data-name="Resize handle"></i>`}</i>`;
}

function typing() {
  const { mark } = typed;
  const box = onCanvas(mark.page, boxOf(mark));
  if (!box) return null;
  const size = mark.size * box.zoom;
  if (mark.kind === "text") return html`<textarea class="text-editor floating" data-key="${mark.id}" wrap="off" spellcheck="false" data-name="Text box"
    style="left:${box.left}px;top:${box.top}px;width:${box.width + size * 0.6}px;height:${box.height}px;padding:${ROOM * size}px;font-size:${size}px;line-height:${LINE};color:${mark.color}">${mark.text}</textarea>`;
  return html`<div class="note-popup floating" style="left:${box.left}px;top:${box.top + box.height + 6}px" data-name="Note"><textarea data-key="${mark.id}" rows="${Math.max(3, mark.text.split("\n").length)}" placeholder="Note" data-name="Note text">${mark.text}</textarea></div>`;
}

/** The selected mark's colours, sizes and Delete, above it or, near the top, below */
function styleCard(mark) {
  const box = boxOf(mark) && onCanvas(mark.page, boxOf(mark));
  if (!box) return null;
  const scrolled = document.getElementById("pages")?.scrollTop ?? 0;
  const above = box.top - 34 - 10;
  const colors = isOnWords(mark) || mark.kind === "note" ? MARK_COLORS : PEN_COLORS;
  const swatches = Object.entries(colors).map(([color, name]) => swatch(color, name, color === mark.color, `restyle color ${color}`));
  const widths = WIDTHS.map((width) => widthChoice(width, Math.abs(width - mark.width) < 0.3, `restyle width ${width}`));
  const own = {
    text: () => html`${TEXT_SIZES.map((size) => html`<button class="size-choice ${size === mark.size && "on"}" data-do="restyle size ${size}" data-tip="${size} pt" data-name="Size ${size}">${size}</button>`)}${line}${swatches}${line}`,
    signature: () => null,
    note: () => html`${swatches}${line}`,
    pen: () => html`${swatches}${line}${widths}${line}`,
    line: () => html`${swatches}${line}${widths}${line}`,
    rect: () => html`${swatches}${line}${widths}${choice("paint-bucket", "Fill", mark.filled, "restyle filled")}${line}`,
    words: () => html`${Object.entries(WORD_TOOLS).map(([kind, [words, shape]]) => choice(shape, words, kind === mark.kind, `restyle kind ${kind}`))}${line}${swatches}${line}`,
  };
  own.arrow = own.line;
  own.oval = own.rect;
  return html`<div class="markup-card style-card floating" style="left:${box.left}px;top:${above - scrolled > 8 ? above : box.top + box.height + 10}px" data-name="Mark style">
    ${(own[mark.kind] ?? own.words)()}<button class="choice trash" data-do="delete-mark" data-tip="Delete  ${isMac() ? "⌫" : "Delete"}" aria-label="Delete" data-name="Delete button">${icon("trash")}</button></div>`;
}

/** Highlight, Underline and Strike Through, under words selected while no tool is in hand */
function markBar() {
  if (tool() !== "select" || pressed || !selection()) return null;
  const { page, from, to } = selectedPieces().at(-1);
  const last = rectanglesOf(page, from, to).at(-1);
  const box = last && onCanvas(page, last);
  return box && html`<div class="markup-card floating" style="left:${box.left}px;top:${box.top + box.height + 8}px" data-name="Mark the selected words">
    ${Object.entries(WORD_TOOLS).map(([kind, [words, shape, key]]) => choice(shape, `${words}  ${key}`, false, `mark-words ${kind}`, { color: chosen.colors[kind] }))}</div>`;
}

// --- the strip ------------------------------------------------------------------------------------

export function markupStrip() {
  const now = tool();
  if (!now) return null;
  const { menu } = address.options;
  const document_ = openDocument();
  const stripButton = (name, shape, does, { on, tip = name, more, disabled } = {}) => html`
    <button class="icon-button strip-button ${more && "with-more"} ${on && "on"}" data-do="${does}" data-tip="${tip}" aria-label="${name}" ${disabled && "disabled"} ${more && "data-opens-menu"} data-name="${name} tool">${icon(shape)}${more && icon("chevron-down")}</button>`;
  const words = WORD_TOOLS[chosen.words], shape = DRAWING_TOOLS[chosen.drawing];
  return html`<div class="markup-over" data-key="markup">
    <div class="markup-strip" data-name="Markup tools">
      ${stripButton("Select", "mouse-pointer-2", "take-tool select", { on: now === "select", tip: "Select  V" })}
      ${stripButton("Text", "type", "toggle-tool text", { on: now === "text", tip: "Text  T" })}
      ${stripButton("Signature", "signature", "toggle-signatures", { on: now === "signature" || menu === "signatures", more: true })}
      ${stripButton(words[0], words[1], "word-tools", { on: isWordTool(now) || menu === "marks", tip: `${words[0]}  ${words[2]}`, more: true })}
      ${stripButton(shape[0], shape[1], "drawing-tools", { on: isDrawingTool(now) || menu === "draw", tip: `${shape[0]}  ${shape[2]}`, more: true })}
      ${stripButton("Note", "sticky-note", "toggle-tool note", { on: now === "note", tip: "Note  N" })}
      ${line}
      ${stripButton("Undo", "undo-2", "undo-mark", { tip: `Undo  ${keys("cmd Z")}`, disabled: !canUndo(document_) && typed?.mark.kind !== "text" })}
      ${stripButton("Redo", "redo-2", "redo-mark", { tip: `Redo  ${keys("shift cmd Z")}`, disabled: !canRedo(document_) })}
    </div>
    ${hint() && html`<div class="pill markup-hint" data-name="Markup hint">${hint()}</div>`}
    ${menu === "signatures" && signatureMenu()}${menu === "marks" && wordMenu()}${menu === "draw" && drawingMenu()}
  </div>`;
}

function hint() {
  const now = tool(), { menu } = address.options;
  if (menu === "signatures") return null;
  if (now === "note") return "Click where the note goes";
  if (now === "signature" && signature) return "Click where the signature goes";
  if (menu) return null;
  if (isWordTool(now)) return "Drag across the words to mark";
  if (isDrawingTool(now)) return now === "pen" ? "Draw on the page" : "Drag on the page";
  return null;
}

const wordMenu = () => html`<div class="markup-card" data-name="Highlight menu">
  ${Object.entries(WORD_TOOLS).map(([kind, [words, shape, key]]) => choice(shape, `${words}  ${key}`, kind === chosen.words, `take-from-menu ${kind}`))}${line}
  ${Object.entries(MARK_COLORS).map(([color, name]) => swatch(color, name, color === chosen.colors[chosen.words], `word-color ${color}`))}</div>`;

function drawingMenu() {
  const hasInside = chosen.drawing === "rect" || chosen.drawing === "oval";
  return html`<div class="markup-card" data-name="Draw menu">
    ${Object.entries(DRAWING_TOOLS).map(([kind, [words, shape, key]]) => choice(shape, `${words}  ${key}`, kind === chosen.drawing, `take-from-menu ${kind}`))}${line}
    ${Object.entries(PEN_COLORS).map(([color, name]) => swatch(color, name, color === chosen.penColor, `pen-color ${color}`))}${line}
    ${WIDTHS.map((width) => widthChoice(width, width === chosen.width, `pen-width ${width}`))}
    ${choice("paint-bucket", "Fill Rectangles and Ovals", chosen.filled && hasInside, "pen-fill", { disabled: !hasInside })}</div>`;
}

// The parts of the cards
const line = html`<i class="card-line"></i>`;

const choice = (shape, tip, on, does, { color, disabled } = {}) => html`
  <button class="choice ${on && "on"}" data-do="${does}" data-tip="${tip}" aria-label="${tip.split("  ")[0]}" ${disabled && "disabled"} ${color && html`style="color:${color}"`} data-name="${tip.split("  ")[0]} choice">${icon(shape)}</button>`;

export const swatch = (color, name, on, does) => html`
  <button class="swatch ${on && "on"}" data-do="${does}" data-tip="${name}" aria-label="${name}" data-name="${name} colour"><i style="background:${color}"></i></button>`;

const widthChoice = (width, on, does) => html`
  <button class="width-choice ${on && "on"}" data-do="${does}" data-tip="${width} pt" aria-label="${width} pt" data-name="Width ${width}"><i style="height:${width * 1.2}px"></i></button>`;

// --- typing ---------------------------------------------------------------------------------------

function startTyping(mark, isNew = false) {
  typed = { document: openDocument(), mark, isNew };
  change({ markup: "select", mark: isNew ? null : mark.id });
  const field = document.querySelector(".text-editor, .note-popup textarea");
  field?.focus({ preventScroll: true });
  if (mark.kind === "text") field?.select();
}

/** The words typed become the mark's; a box or note left empty goes away. True if there was one. */
function finishTyping() {
  if (!typed) return false;
  const { document: document_, isNew } = typed;
  const mark = { ...typed.mark, text: typed.mark.text.trimEnd() };
  const before = markCalled(document_, mark.id);
  typed = null;
  if (!mark.text) { if (!isNew) removeMark(document_, mark.id); change({ mark: null }); return true; }
  if (isNew) change({ mark: addMark(document_, mark).id });
  else if (JSON.stringify(before) !== JSON.stringify(mark)) replaceMark(document_, mark);
  document.activeElement?.blur();
  draw();
  return true;
}

when("input", ".text-editor, .note-popup textarea", (field) => { typed.mark = { ...typed.mark, text: field.value }; draw(); });

// A note opens as it comes into the address
whenArriving(() => {
  held = drawing = signature = hovered = null;
  if (typed && typed.document !== openDocument()) typed = null;
  if (!openDocument() || !tool() || typed) return;
  const mark = markCalled(openDocument(), address.options.mark);
  if (mark?.kind === "note") typed = { document: openDocument(), mark, isNew: false };
});

// --- the pointer on the pages ---------------------------------------------------------------------

let pressed = false;

/** Where the pointer is: the page and the point on it. `on`: a page it stays on though it leaves it */
function placeOf(event, on) {
  const page = on ? document.querySelector(`.page[data-page="${on}"]`) : event.target.closest?.("#pages .page");
  if (!page) return null;
  const { x, y } = onPage(page.querySelector(".sheet"), { left: event.clientX, top: event.clientY });
  const [width, height] = openDocument().size;
  return { page: Number(page.dataset.page), point: on ? [Math.min(width, Math.max(0, x)), Math.min(height, Math.max(0, y))] : [x, y] };
}

/** True if the press is Markup's; the others select text, as they do without it */
function press(event) {
  const document_ = openDocument();
  if (address.options.menu) change({ menu: null });
  if (finishTyping()) return true;
  const now = tool(), place = placeOf(event);
  if (!place) { change({ mark: null }); return now !== "select" && !isWordTool(now); }
  const { page, point: [x, y] } = place;
  if (now === "signature" && signature) {
    const { width, height } = sizeOfSignature(signature);
    const w = (40 * width) / height;
    const mark = addMark(document_, { kind: "signature", page, signature, x: x - w / 2, y: y - 20, w, h: 40 });
    take("select", { mark: mark.id });
    return true;
  }
  if (isDrawingTool(now)) { startDrawing(now, page, [x, y]); return true; }
  if (now === "note") {
    startTyping({ id: "typed", page, kind: "note", color: chosen.noteColor, text: "", x: x - NOTE_SIZE / 2, y: y - NOTE_SIZE / 2 }, true);
    return true;
  }
  if (isWordTool(now)) { change({ mark: null }); return false; }
  const near = 6 / layout().zoom;
  const grabbed = handleAt(selected(), page, [x, y], near * 1.5);
  const mark = grabbed ? selected() : markAt(document_, page, [x, y], near);
  if (mark && isOnWords(mark)) { change({ mark: mark.id }); return false; }
  if (mark) {
    const wasSelected = address.options.mark === mark.id;
    hold(mark, grabbed ?? "whole", [x, y], wasSelected);
    change({ mark: mark.id, select: null });
    return true;
  }
  if (now === "text") {
    const size = chosen.textSize;
    startTyping({ id: "typed", page, kind: "text", size, color: chosen.textColor, text: "", x: x - ROOM * size, y: y - (LINE / 2 + ROOM) * size }, true);
    return true;
  }
  if (address.options.mark) change({ mark: null });
  return false;
}

/** "corner", 0 or 1 (an end of a line) if the selected mark has a handle there */
function handleAt(mark, page, [x, y], near) {
  if (!mark || mark.page !== page || typed) return null;
  const isNear = ([hx, hy]) => Math.abs(hx - x) <= near && Math.abs(hy - y) <= near;
  if (handlesOf(mark) === "ends") return [0, 1].find((which) => isNear(mark.ends[which])) ?? null;
  const box = boxOf(mark);
  return handlesOf(mark) === "corner" && isNear([box.x + box.width, box.y + box.height]) ? "corner" : null;
}

function hold(mark, grab, from, wasSelected) {
  held = { mark, moved: false };
  follow((event) => {
    const { point: [x, y] } = placeOf(event, mark.page);
    const dx = x - from[0], dy = y - from[1];
    if (!held.moved && Math.hypot(dx, dy) * layout().zoom < 3) return;
    held = { moved: true, grab, mark: grab === "whole" ? moved(mark, dx, dy) : grab === "corner" ? pulled(mark, dx, dy) : withEnd(mark, grab, [mark.ends[grab][0] + dx, mark.ends[grab][1] + dy]) };
    draw();
  }, () => {
    const now = held;
    held = null;
    if (now.moved) replaceMark(openDocument(), now.mark);
    else if (mark.kind === "note" || (mark.kind === "text" && wasSelected)) return startTyping(mark);
    draw();
  });
}

function startDrawing(kind, page, from) {
  const { penColor: color, width, filled } = chosen;
  const at = (to) => {
    if (kind === "line" || kind === "arrow") return { ends: [from, to] };
    return { filled, x: Math.min(from[0], to[0]), y: Math.min(from[1], to[1]), w: Math.abs(to[0] - from[0]), h: Math.abs(to[1] - from[1]) };
  };
  const strokes = [[from]];
  let to = from;
  change({ mark: null });
  drawing = { id: "drawing", kind, page, color, width, ...(kind === "pen" ? { strokes } : at(to)) };
  follow((event) => {
    to = placeOf(event, page).point;
    const last = strokes[0].at(-1);
    if (kind === "pen" && Math.hypot(to[0] - last[0], to[1] - last[1]) > 0.6) strokes[0].push(to);
    drawing = { ...drawing, ...(kind === "pen" ? { strokes } : at(to)) };
    draw();
  }, () => {
    const { id, ...mark } = drawing;
    drawing = null;
    if (kind === "pen") return keepPenDrawing(mark);
    // A click without a drag: a shape of a usual size there
    const small = Math.abs(to[0] - from[0]) < 4 && Math.abs(to[1] - from[1]) < 4;
    const shape = small ? { ...mark, ...at([from[0] + 96, from[1] + (isLine(mark) ? 0 : 64)]) } : mark;
    take("select", { mark: addMark(openDocument(), shape).id });
  });
  draw();
}

/** Strokes in quick succession are one drawing: a word written, a letter and its dot */
function keepPenDrawing(mark) {
  const document_ = openDocument();
  const last = lastPen && performance.now() - lastPen.at < 1500 && markCalled(document_, lastPen.id);
  if (last && last.page === mark.page) replaceMark(document_, { ...last, strokes: [...last.strokes, ...mark.strokes] });
  lastPen = { id: last && last.page === mark.page ? last.id : addMark(document_, mark).id, at: performance.now() };
  draw();
}

/** `move` for every movement until the button comes up, then `end` */
function follow(move, end) {
  addEventListener("mousemove", move);
  addEventListener("mouseup", () => { removeEventListener("mousemove", move); end(); }, { once: true });
}

// (Before the others, which select text: what Markup takes, they don't get)
document.addEventListener("mousedown", (event) => {
  if (!tool() || event.button || !event.target.closest?.("#pages") || event.target.closest(".floating, .scrollbar")) return;
  pressed = true;
  if (!press(event)) return;
  event.preventDefault();
  event.stopPropagation();
}, true);
addEventListener("mouseup", () => { if (pressed) { pressed = false; draw(); } });

document.addEventListener("mousemove", (event) => {
  if (!openDocument() || !tool() || pressed) return;
  const place = (tool() === "select" || tool() === "text") && !event.target.closest?.(".floating") && placeOf(event);
  const next = (place && markAt(openDocument(), place.page, place.point, 6 / layout().zoom)?.id) || null;
  if (next === hovered) return;
  hovered = next;
  draw();
});

/** For css/markup.css: what the pointer looks like over the pages */
export const pointerLook = () => tool() && `tool-${tool()} ${held?.moved ? `holding-${held.grab === "whole" ? "whole" : "handle"}` : hovered ? "over-mark" : ""}`;

// Words dragged across with a mark's tool are marked
whenSelected(() => {
  if (!tool() || !selection()) return;
  if (isWordTool(tool())) markWords(tool());
  else if (address.options.mark) change({ mark: null });
});

function markWords(kind) {
  chosen.words = kind;
  const marks = selectedPieces().filter(({ page, from, to }) => rectanglesOf(page, from, to).length).map(({ page, from, to }) => addMark(openDocument(), { kind, page, from, to, color: chosen.colors[kind] }));
  clearSelection();
  change({ mark: marks.at(-1)?.id });
}

// --- changing marks -------------------------------------------------------------------------------

/** The selected mark in another colour, size, width… which the next ones of its kind get too */
function restyle(what, value) {
  const mark = selected();
  const number = Number(value);
  const now = what === "filled" ? { filled: !mark.filled } : what === "kind" ? { kind: value, color: chosen.colors[value] } : { [what]: what === "color" ? value : number };
  if (what === "kind") chosen.words = value;
  else if (isOnWords(mark)) chosen.colors[mark.kind] = value;
  else if (mark.kind === "note") chosen.noteColor = value;
  else if (mark.kind === "text") chosen[what === "size" ? "textSize" : "textColor"] = now[what];
  else chosen[what === "color" ? "penColor" : what] = now[what];
  if (typed) { typed.mark = { ...mark, ...now }; if (typed.isNew || mark.kind === "text") return draw(); }
  replaceMark(openDocument(), { ...markCalled(openDocument(), mark.id), ...now });
  draw();
}

export function deleteMark() {
  const mark = selected();
  if (!tool() || !mark) return;
  if (!typed?.isNew) removeMark(openDocument(), mark.id);
  typed = null;
  change({ mark: null });
}

export function undoMark(again) {
  finishTyping();
  const document_ = openDocument();
  if (!(again ? canRedo : canUndo)(document_)) return notice(again ? "Nothing to redo" : "Nothing to undo");
  (again ? redo : undo)(document_);
  change({ mark: markCalled(document_, address.options.mark) ? address.options.mark : null });
}

/** Esc: the nearest thing of Markup goes. True if there was one. */
export function leaveMark() {
  if (finishTyping()) return true;
  if (address.options.mark) change({ mark: null });
  else if (tool() !== "select") take("select");
  else return false;
  return true;
}

const TOOL_KEYS = { v: "select", t: "text", n: "note", ...Object.fromEntries(Object.entries({ ...WORD_TOOLS, ...DRAWING_TOOLS }).map(([name, [, , key]]) => [key.toLowerCase(), name])) };

/** What a letter does while Markup is on, or nothing */
export function toolKey(key) {
  const name = TOOL_KEYS[key];
  if (!name || !tool()) return null;
  return () => (isWordTool(name) && selection() ? markWords(name) : take(tool() === name ? "select" : name));
}

actions({
  "toggle-markup": toggleMarkup,
  "take-tool": (name) => take(name),
  "toggle-tool": (name) => take(tool() === name ? "select" : name),
  "take-from-menu": (name) => take(name, { menu: address.options.menu }),
  "toggle-signatures": () => {
    finishTyping();
    if (address.options.menu === "signatures") change({ menu: null });
    else if (hasSignatures()) change({ menu: "signatures" });
    else startSignature();
  },
  "word-tools": () => {
    if (selection() && !isWordTool(tool())) return markWords(chosen.words);
    take(isWordTool(tool()) ? tool() : chosen.words, { menu: address.options.menu === "marks" ? null : "marks" });
  },
  "drawing-tools": () => take(isDrawingTool(tool()) ? tool() : chosen.drawing, { menu: address.options.menu === "draw" ? null : "draw" }),
  "word-color": (color) => { chosen.colors[chosen.words] = color; draw(); },
  "pen-color": (color) => { chosen.penColor = color; draw(); },
  "pen-width": (width) => { chosen.width = Number(width); draw(); },
  "pen-fill": () => { chosen.filled = !chosen.filled; draw(); },
  "mark-words": markWords,
  restyle: (words) => restyle(...words.split(" ")),
  "delete-mark": deleteMark,
  "undo-mark": () => undoMark(false),
  "redo-mark": () => undoMark(true),
});
