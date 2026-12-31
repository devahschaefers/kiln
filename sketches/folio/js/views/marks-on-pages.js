// How marks look on a page (folio-core's marks.rs), in points of the page. Every mark is one <g> of the
// page's drawing. They are printed on the paper: at night they are dimmed with it.

import { html } from "../html.js";
import { arrowheadLength, isOnWords, LINE, ROOM } from "../marks.js";
import { rectanglesOf } from "../page-text.js";
import { signatureArt } from "./signature.js";

const NAMES = { highlight: "Highlight", underline: "Underline", strike: "Strike through", pen: "Pen drawing", rect: "Rectangle", oval: "Oval", line: "Line", arrow: "Arrow", text: "Text box", note: "Note", signature: "Signature" };

export const drawingOf = (marks, [width, height]) => marks.length > 0 && html`
  <svg class="marks" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}">${marks.map((mark) => html`
    <g class="${isOnWords(mark) && "on-words"}" data-key="${mark.id}" data-name="${NAMES[mark.kind]}">${looks[mark.kind](mark)}</g>`)}</svg>`;

const onLines = (part) => ({ page, from, to, color }) => rectanglesOf(page, from, to).map(({ x, y, width, height }) => {
  const thick = Math.min(3, Math.max(0.5, height * 0.07));
  return part ? html`<rect x="${x}" y="${y + height * part - thick / 2}" width="${width}" height="${thick}" fill="${color}"/>`
    : html`<rect x="${x}" y="${y}" width="${width}" height="${height}" fill="${color}" fill-opacity=".4"/>`;
});

const looks = {
  highlight: onLines(),
  underline: onLines(0.86),
  strike: onLines(0.56),
  pen: ({ strokes, color, width }) => strokes.map((stroke) => html`<path d="${smooth(stroke)}" fill="none" stroke="${color}" stroke-width="${width}" stroke-linecap="round" stroke-linejoin="round"/>`),
  // (The border lies inside the box)
  rect: ({ x, y, w, h, width, color, filled }) => html`<rect x="${x + width / 2}" y="${y + width / 2}" width="${Math.max(0, w - width)}" height="${Math.max(0, h - width)}" stroke="${color}" stroke-width="${width}" fill="${filled ? tint(color) : "none"}"/>`,
  oval: ({ x, y, w, h, width, color, filled }) => html`<ellipse cx="${x + w / 2}" cy="${y + h / 2}" rx="${Math.max(0.5, (w - width) / 2)}" ry="${Math.max(0.5, (h - width) / 2)}" stroke="${color}" stroke-width="${width}" fill="${filled ? tint(color) : "none"}"/>`,
  line: ({ ends: [a, b], width, color }) => html`<path d="${`M${a}L${b}`}" fill="none" stroke="${color}" stroke-width="${width}" stroke-linecap="round"/>`,
  arrow: ({ ends: [a, b], width, color }) => html`<path d="${`M${a}L${b}M${wing(a, b, width, 1)}L${b}L${wing(a, b, width, -1)}`}" fill="none" stroke="${color}" stroke-width="${width}" stroke-linecap="round" stroke-linejoin="round"/>`,
  text: ({ x, y, text, size, color }) => text.split("\n").map((line, i) => html`<text x="${x + ROOM * size}" y="${y + (ROOM + (i + 0.5) * LINE + 0.364) * size}" font-family="Inter" font-size="${size}" fill="${color}" xml:space="preserve">${line}</text>`),
  note: ({ x, y, color }) => html`<g transform="translate(${x} ${y})" stroke="${shade(color)}"><rect x="2" y="2.5" width="16" height="15" rx="2" fill="${color}" stroke-width=".8"/><path d="M5 6.5h11M5 9.5h11M5 12.5h7" fill="none" stroke-width="1.1" stroke-linecap="round"/></g>`,
  signature: ({ x, y, w, h, signature }) => signatureArt(signature, { x, y, width: w, height: h }),
};

/** A pen's line: round through the middles between its points */
export function smooth(points) {
  if (points.length < 3) return `M${points[0]}L${points.at(-1)}`;
  const middle = (a, b) => [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
  return `M${points[0]}${points.slice(1, -1).map((point, i) => `Q${point} ${i + 3 === points.length ? points.at(-1) : middle(point, points[i + 2])}`).join("")}`;
}

function wing([ax, ay], [bx, by], width, side) {
  const length = Math.hypot(bx - ax, by - ay) || 1;
  const long = Math.max(2, Math.min(arrowheadLength(width), length * 0.6));
  const turn = Math.atan2(ay - by, ax - bx) + (side * 28 * Math.PI) / 180;
  return [bx + Math.cos(turn) * long, by + Math.sin(turn) * long];
}

const mixed = (color, mix) => `rgb(${[1, 3, 5].map((at) => Math.round(mix(Number.parseInt(color.slice(at, at + 2), 16)))).join(" ")})`;
const tint = (color) => mixed(color, (part) => part * 0.3 + 255 * 0.7);
const shade = (color) => mixed(color, (part) => part * 0.55);
