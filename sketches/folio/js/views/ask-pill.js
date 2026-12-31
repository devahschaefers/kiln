// The small "Ask" that comes beside a selection, where it covers no words, and the light on a passage
// an answer refers to (ask.rs, pill_place and flash_on). Their looks are in css/reading.css.

import { address } from "../address.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { openDocument } from "../library.js";
import { rectanglesOf, textOf } from "../page-text.js";
import { layout, reveal } from "../pages.js";
import { keys } from "../system.js";
import { icon } from "../widgets.js";
import { selectedPieces, whenSelected } from "./selecting.js";

let ready = true;
whenSelected(() => { ready = false; draw(); setTimeout(() => { ready = true; draw(); }, 320); });

const WIDE = [64, 26], SHORT = [50, 22], ROUND = [26, 26];

export function askPill() {
  const { ask, about, account, markup, menu } = address.options;
  const piece = selectedPieces().at(-1);
  if (!piece || !ready || account === "none" || markup || menu === "text" || (ask && about)) return null;
  const place = placeBeside(piece);
  if (!place) return null;
  const { left, top, form } = place;
  return html`<button class="ask-pill ${form}" style="left:${left}px;top:${top}px" data-do="ask-selection" data-tip="Ask  ${keys("cmd ↩")}" data-name="Ask pill">${icon("sparkles")}${form !== "round" && "Ask"}</button>`;
}

function placeBeside({ page, from, to }) {
  const { boxes, zoom, turn } = layout();
  const box = boxes.find((b) => b.page === page);
  if (!box) return null;
  const w = box.width / zoom, h = box.height / zoom;
  const turned = [([l, t, r, b]) => [l, t, r, b], ([l, t, r, b]) => [w - b, l, w - t, r], ([l, t, r, b]) => [w - r, h - b, w - l, h - t], ([l, t, r, b]) => [t, h - r, b, h - l]][turn];
  const onCanvas = ({ x, y, width, height }) => turned([x, y, x + width, y + height]).map((side, i) => (i % 2 ? box.y : box.x) + side * zoom);
  const selected = rectanglesOf(page, from, to).map(onCanvas);
  if (!selected.length) return null;
  const lines = rectanglesOf(page, 0, textOf(openDocument(), page).length).map(onCanvas);
  const first = selected[0], last = selected.at(-1);
  const line = lines.find((l) => l[0] <= last[0] + 1 && l[2] >= last[2] - 1 && l[1] <= last[1] + 1 && l[3] >= last[3] - 1) ?? last;
  const isFree = (left, top, [w, h], slack) => left >= 4 && left + w <= layout().width - 18 && top >= 4 && !lines.some((l) => {
    const inset = (l[3] - l[1]) * slack;
    return l[0] < left + w + 3 && l[2] > left - 3 && l[1] + inset < top + h + 1 && l[3] - inset > top - 1;
  });
  const middle = ([, h]) => (line[1] + line[3]) / 2 - h / 2;
  const under = Math.min(...lines.filter((l) => l[1] >= line[3] - 1 && l[0] < line[2] && l[2] > line[0]).map((l) => l[1]));
  const gap = under < Infinity ? (line[3] + under) / 2 - 11 : line[3] + 3;
  const pageRight = box.x + box.width;
  const places = [
    [line[2] + 8, middle(WIDE), WIDE],
    [last[2] - WIDE[0], last[3] + 4, WIDE],
    [first[0], first[1] - WIDE[1] - 4, WIDE],
    [line[2] + 6, middle(SHORT), SHORT],
    [line[0] - SHORT[0] - 6, middle(SHORT), SHORT],
    [pageRight + 6, middle(SHORT), SHORT],
    [box.x - SHORT[0] - 6, middle(SHORT), SHORT],
    [Math.max(last[2] - SHORT[0], line[0]), gap, SHORT, 0.12],
    [Math.max(last[2] - SHORT[0] / 2, line[0]), gap, SHORT, 0.12],
    [line[0] - ROUND[0] - 8, middle(ROUND), ROUND],
    [line[2] + 6, middle(ROUND), ROUND],
    [pageRight + 6, middle(ROUND), ROUND],
    [box.x - ROUND[0] - 6, middle(ROUND), ROUND],
  ];
  const [left, top, size] = places.find(([left, top, size, slack = 0]) => isFree(left, top, size, slack)) ?? [last[2] - SHORT[0], gap, SHORT];
  return { left, top, form: size === WIDE ? "wide" : size === SHORT ? "short" : "round" };
}

// --- the light on a passage ------------------------------------------------------------------------

let flash = null;

export function flashPassage(page, words) {
  const from = textOf(openDocument(), page).indexOf(words);
  const mine = flash = { page, from, to: from + words.length, since: performance.now() };
  requestAnimationFrame(() => reveal(page, from < 0 ? 0 : rectanglesOf(page, from, mine.to)[0]?.y ?? 0));
  draw();
  setTimeout(() => { if (flash === mine) { flash = null; draw(); } }, 1800);
}

export function passageFlash(page) {
  if (flash?.page !== page) return null;
  const places = flash.from < 0 ? [{ x: 0, y: 0, width: openDocument().size[0], height: openDocument().size[1] }] : rectanglesOf(page, flash.from, flash.to);
  return places.map(({ x, y, width, height }) => html`<i class="flash" data-key="${flash.since}:${y}" style="left:${x}px;top:${y}px;width:${width}px;height:${height}px"></i>`);
}
