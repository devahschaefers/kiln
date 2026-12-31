// Signatures: the menu of saved ones, and the sheet where a new one is drawn, typed or brought in
// (sign.rs). A signature is { id, color } and either `name`, written in a script, or `strokes`.
// Its looks: css/markup.css.

import { actions, when } from "../actions.js";
import { address, change } from "../address.js";
import { savedSignatures } from "../../data/marks.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { isMac } from "../system.js";
import { button, icon } from "../widgets.js";
import { smooth } from "./marks-on-pages.js";
import { swatch, takeSignature } from "./markup.js";

const INKS = { "#1a1a1a": "Black", "#1f3fa8": "Blue" };
const PEN = 2.4;

let signatures = [...savedSignatures];
export const hasSignatures = () => signatures.length > 0;

// --- how one looks --------------------------------------------------------------------------------

const ruler = document.createElement("canvas").getContext("2d");
const SCRIPT = 48, ROOM = SCRIPT * 0.08;

/** The size it was made in, and where its drawing begins */
export function sizeOfSignature({ name, strokes }) {
  if (name) {
    ruler.font = `${SCRIPT}px "Signature Script"`;
    const { actualBoundingBoxLeft: left, actualBoundingBoxRight: right, actualBoundingBoxAscent: above, actualBoundingBoxDescent: below } = ruler.measureText(name);
    return { x: -left - ROOM, y: -above - ROOM, width: left + right + 2 * ROOM, height: above + below + 2 * ROOM };
  }
  const xs = strokes.flat().map(([x]) => x), ys = strokes.flat().map(([, y]) => y);
  const x = Math.min(...xs) - PEN, y = Math.min(...ys) - PEN;
  return { x, y, width: Math.max(...xs) + PEN - x, height: Math.max(...ys) + PEN - y };
}

/** As a drawing that fills `box` */
export function signatureArt(signature, box) {
  const { x, y, width, height } = sizeOfSignature(signature);
  const place = box ? html`x="${box.x}" y="${box.y}" width="${box.width}" height="${box.height}"` : html`width="100%" height="100%"`;
  return html`<svg ${place} viewBox="${x} ${y} ${width} ${height}" overflow="visible">${signature.name
    ? html`<text font-family="Signature Script" font-size="${SCRIPT}" fill="${signature.color}">${signature.name}</text>`
    : signature.strokes.map((stroke) => strokeOf(stroke, signature.color))}</svg>`;
}

const strokeOf = (stroke, color) => html`<path d="${smooth(stroke)}" fill="none" stroke="${color}" stroke-width="${PEN}" stroke-linecap="round" stroke-linejoin="round"/>`;

// (The first signature drawn makes the browser fetch its letters; then it can be measured)
document.fonts.addEventListener("loadingdone", () => draw());

// --- the menu of saved ones -----------------------------------------------------------------------

export const signatureMenu = () => html`<div class="signature-menu" data-name="Signature menu">
  ${signatures.map((signature) => html`
    <div class="saved-signature" data-key="${signature.id}" data-do="take-signature ${signature.id}" data-name="Saved signature">
      <div class="signature-paper">${signatureArt(signature)}</div>
      <button data-do="forget-signature ${signature.id}" data-tip="Remove Signature" aria-label="Remove Signature" data-name="Remove signature button">${icon("x")}</button>
    </div>`)}
  <hr class="menu-divider">
  <button class="menu-item" data-do="new-signature" data-name="New Signature menu item">${icon("plus")}<span class="menu-words">New Signature…</span></button>
</div>`;

// --- the sheet for a new one ----------------------------------------------------------------------

/** What is made in the sheet so far */
let fresh = { strokes: [], name: "", color: "#1a1a1a", picture: null };
let penDown = false;

const TABS = { draw: ["Draw", "pen-line", drawTab], type: ["Type", "type", typeTab], image: ["Image", "image-up", imageTab] };

export function signatureSheet(tab) {
  const [, , body] = TABS[tab] ?? TABS.draw;
  return html`<div class="sheet-panel new-signature" data-name="New Signature">
    <div class="signature-head"><b>New Signature</b><div class="signature-tabs">${Object.entries(TABS).map(([name, [words, shape]]) => html`
      <button class="${name === tab && "on"}" data-do="signature-tab ${name}" data-name="${words} tab">${icon(shape)}${words}</button>`)}</div></div>
    ${body()}
    <div class="signature-foot">${tab !== "image" && html`<span>Ink</span>${Object.entries(INKS).map(([color, name]) => swatch(color, name, color === fresh.color, `signature-ink ${color}`))}`}
      <span class="spacer"></span>${button("Cancel", "close-sheet")}${button("Add Signature", "add-signature", "primary", { disabled: !finished(tab) })}</div>
  </div>`;
}

function drawTab() {
  return html`<div class="signature-paper pad" data-name="Signature pad">
    <i class="signature-line"></i>
    <svg width="440" height="150">${fresh.strokes.map((stroke) => strokeOf(stroke, fresh.color))}</svg>
    ${fresh.strokes.length ? html`<button data-do="clear-signature" data-name="Clear button">Clear</button>`
    : html`<span class="pad-hint">${isMac() ? "Sign here with the trackpad or mouse" : "Sign here with the mouse"}</span>`}
  </div>`;
}

function typeTab() {
  return html`<div class="typed-signature"><input class="text-field signature-name" placeholder="Your name" value="" spellcheck="false" data-name="Your name field">
    <div class="signature-paper pad typed">${finished("type") && signatureArt(fromSheet("type"))}</div></div>`;
}

function imageTab() {
  return html`<div class="typed-signature"><div class="signature-paper pad picture">${fresh.picture ? signatureArt(fromSheet("image"))
    : html`<span class="pad-hint">A photo or scan of your signature on white paper (PNG or JPEG)</span>`}</div>
    <div>${button("Choose Picture…", "choose-signature-picture")}</div></div>`;
}

const finished = (tab) => (tab === "type" ? fresh.name.trim() !== "" : tab === "image" ? Boolean(fresh.picture) : fresh.strokes.length > 0);

const fromSheet = (tab) => (tab === "type" ? { name: fresh.name.trim(), color: fresh.color }
  : { strokes: tab === "image" ? fresh.picture : fresh.strokes, color: tab === "image" ? "#1a1a1a" : fresh.color });

export function startSignature() {
  fresh = { strokes: [], name: "", color: "#1a1a1a", picture: null };
  change({ menu: null, signing: "draw" });
}

when("input", ".signature-name", (field) => { fresh.name = field.value; draw(); });

when("mousedown", ".new-signature .pad", (pad, event) => {
  if (address.options.signing !== "draw" || event.target.closest("button")) return;
  event.preventDefault();
  const box = pad.getBoundingClientRect();
  const at = ({ clientX, clientY }) => [clientX - box.left, clientY - box.top];
  const inside = ([x, y]) => x >= 0 && y >= 0 && x <= box.width && y <= box.height;
  fresh.strokes.push([at(event)]);
  penDown = true;
  const move = (next) => {
    const point = at(next);
    if (!inside(point)) penDown = false;                       // the line ends at the pad's edge…
    else if (penDown) fresh.strokes.at(-1).push(point);
    else { fresh.strokes.push([point]); penDown = true; }      // …and another begins where it comes back
    draw();
  };
  addEventListener("mousemove", move);
  addEventListener("mouseup", () => { removeEventListener("mousemove", move); penDown = false; }, { once: true });
  draw();
});

/** What "Choose Picture…" finds here: a scan of a signature */
const scanned = [
  Array.from({ length: 41 }, (_, i) => [30 + i * 5.5, 85 - Math.sin(i * 0.225) * 28 * (1 - i / 80) - i / 2]),
  Array.from({ length: 31 }, (_, i) => [240 + i * 4.6, 70 + Math.cos(i * 0.2) * 18]),
  [[60, 112], [200, 108], [360, 104]],
];

actions({
  "take-signature": (id) => takeSignature(signatures.find((signature) => signature.id === id)),
  "forget-signature": (id) => {
    signatures = signatures.filter((signature) => signature.id !== id);
    if (signatures.length) draw(); else change({ menu: null });
  },
  "new-signature": startSignature,
  "signature-tab": (tab) => {
    change({ signing: tab });
    if (tab === "type") document.querySelector(".signature-name").focus();
  },
  "signature-ink": (color) => { fresh.color = color; draw(); },
  "clear-signature": () => { fresh.strokes = []; draw(); },
  "choose-signature-picture": () => { fresh.picture = scanned; draw(); },
  "add-signature": () => {
    const signature = { id: `signature-${Date.now()}`, ...fromSheet(address.options.signing) };
    signatures = [signature, ...signatures];
    change({ signing: null });
    takeSignature(signature);
  },
});
