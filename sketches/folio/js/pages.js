// Where the pages lie, and how the reader moves over them: zoom, scrolling, going to a page and back
// (folio-core's layout.rs, and viewer.rs). css/reading.css has the look; views/reader.js draws them.
//
// Lengths on a page are in points. `zoom` is pixels to a point.

import { address, change, changeWhileMoving } from "./address.js";
import { draw } from "./draw.js";
import { openDocument } from "./library.js";
import { actualSize } from "./system.js";

const PAD_X = 36, PAD_Y = 28, GAP = 24, SPINE = 2;
const WIDEST_FIT = 2.5;       // of the actual size: a letter page on a huge window stays readable
const STOPS = [10, 25, 33, 50, 67, 75, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400, 600, 800, 1200, 1600];

const scroller = () => document.getElementById("pages");

// --- where the pages lie --------------------------------------------------------------------------

/** { zoom, width, height, rows, boxes: [{ page, x, y, width, height }] } of the open document in this window */
export function layout() {
  const { options } = address;
  const view = viewSize();
  const turn = Number(options.turn ?? 0);
  const [w, h] = turn % 2 ? openDocument().size.toReversed() : openDocument().size;
  const rows = rowsOf(openDocument().pages.length, options.spread);
  const across = options.spread ? 2 : 1;
  const wide = w * across, spine = (across - 1) * SPINE;
  const widthFit = Math.max(0.1, Math.min((view.width - 2 * PAD_X - spine) / wide, WIDEST_FIT * actualSize()));
  const pageFit = Math.max(0.1, Math.min((view.width - 2 * PAD_X - spine) / wide, (view.height - 2 * GAP) / h));
  const zoom = zoomUnderWay?.now ?? (options.zoom === "page" ? pageFit : options.zoom ? (Number(options.zoom) / 100) * actualSize() : widthFit);
  const shown = options.layout === "paged" ? [rows[rowOf(rows, currentPage())]] : rows;
  const width = Math.max(view.width, wide * zoom + spine + 2 * PAD_X);
  const content = shown.length * h * zoom + (shown.length - 1) * GAP + 2 * PAD_Y;
  const height = Math.max(view.height, content);
  const top = options.layout === "paged" || content < view.height ? (height - content) / 2 + PAD_Y : PAD_Y;
  const boxes = shown.flatMap((row, r) => row.map((page, i) => {
    // Beside each other, a cover alone lies on the right, and a last page alone on the left
    const right = options.spread === "cover" && page === 1 ? 1 : i;
    return { page, x: (width - wide * zoom - spine) / 2 + right * (w * zoom + SPINE), y: top + r * (h * zoom + GAP), width: w * zoom, height: h * zoom };
  }));
  return { zoom, width, height, rows, boxes, turn };
}

function rowsOf(count, spread) {
  const rows = [];
  for (let page = 1; page <= count;) {
    const row = spread === "cover" && page === 1 || !spread ? [page] : [page, page + 1].filter((n) => n <= count);
    rows.push(row);
    page += row.length;
  }
  return rows;
}

const rowOf = (rows, page) => Math.max(0, rows.findIndex((row) => row.includes(page)));

/** The room for pages, between the panels; measured, since the panels can be dragged */
export function viewSize() {
  const box = document.getElementById("page").getBoundingClientRect();
  const reading = scroller()?.getBoundingClientRect();
  return { width: Math.round(reading?.width || box.width), height: Math.round(reading?.height || box.height) };
}

export const zoomPercent = () => Math.round((layout().zoom / actualSize()) * 100);

// --- where the reader is --------------------------------------------------------------------------

/** What the page field says: the page at the middle of the view */
export function currentPage() {
  const at = Number.parseFloat(address.options.page ?? 1);
  return Math.min(openDocument().pages.length, Math.max(1, pageInMiddle ?? Math.floor(at)));
}

let pageInMiddle = null;

/** The spot of the document that stays where it is in the view when the layout changes:
    { page, across, down } in parts of the page, at { x, y } of the view */
let held = null;

const spotAt = (x, y) => {
  const { boxes } = laidOut;
  const px = scroller().scrollLeft + x, py = scroller().scrollTop + y;
  const box = boxes.findLast((b) => b.y <= py && b.x <= px + 1) ?? boxes.findLast((b) => b.y <= py) ?? boxes[0];
  return { page: box.page, across: (px - box.x) / box.width, down: (py - box.y) / box.height, beyond: py - box.y, x, y };
};

let laidOut = null;
let lastLook = "";

/** After a drawing: if the pages moved, put the reader back where they were */
export function keepPlace() {
  const element = scroller();
  if (!element) { laidOut = null; lastLook = ""; return; }
  const next = layout();
  const look = [address.page, next.zoom, next.width, next.height, next.boxes.length, next.boxes[0].page, address.options.spread].join();
  const first = !laidOut || lastLook.split(",")[0] !== address.page;
  laidOut = next;
  if (look === lastLook) return;
  lastLook = look;
  if (first) {
    const at = Number.parseFloat(address.options.page ?? 1);
    // (Opened at the start, the whole of the desk above the first page shows)
    held = address.options.page || address.options.zoom === "page" ? { page: Math.floor(at), down: at % 1, x: 0, y: at % 1 ? 0 : -1 } : { page: 1, down: 0, x: 0, y: next.boxes[0].y };
  }
  if (!held) return;
  const box = next.boxes.find((b) => b.page === held.page) ?? next.boxes[0];
  const before = element.scrollTop;
  element.scrollTop = held.y === -1 ? topOf(box) : box.y + held.down * box.height - held.y;
  element.scrollLeft = held.across == null ? (next.width - element.clientWidth) / 2 : box.x + held.across * box.width - held.x;
  if (element.scrollTop !== before) settingScroll = true;
  noticePlace();
}

const topOf = (box) => (address.options.zoom === "page" ? box.y - Math.max(0, (viewSize().height - box.height) / 2) : box.y - GAP);

/** True while the pages move because we put them somewhere, not because the reader scrolls */
let settingScroll = false;
export function wasScrolledByReader() {
  const byUs = settingScroll;
  settingScroll = false;
  return !byUs;
}

/** Called on every scroll (views/reader.js) */
export function noticePlace() {
  const element = scroller();
  if (!element || !laidOut) return;
  const { boxes } = laidOut;
  const middle = element.scrollTop + element.clientHeight / 2;
  const atEnd = element.scrollTop >= element.scrollHeight - element.clientHeight - 1 && element.scrollTop > 0;
  const page = element.scrollTop < 1 ? boxes[0].page : atEnd ? boxes.at(-1).page : (boxes.findLast((b) => b.y <= middle && b.page === rowFirst(b.page)) ?? boxes[0]).page;
  const spot = spotAt(0, 0);
  held = spot.down <= 0 || Math.abs(spot.beyond + GAP) < 1 ? { page: spot.page, down: 0, x: 0, y: -1 } : spot;
  if (element.scrollWidth <= element.clientWidth) held.across = null;
  const turned = page !== pageInMiddle;
  pageInMiddle = page;
  // A page's top is a little under the view's when the reader has just come to it
  const next = element.scrollTop < 1 ? boxes[0] : boxes.find((b) => b.y >= element.scrollTop && b.y <= element.scrollTop + GAP + 1);
  const place = next ? String(next.page) : (held.page + Math.min(0.99, Math.max(0, held.down))).toFixed(2);
  if (place !== address.options.page && !(place === "1" && !address.options.page)) changeWhileMoving({ page: place }, { drawing: false });
  if (turned) draw();
}

const rowFirst = (page) => laidOut.rows.find((row) => row.includes(page))[0];

/** Coming to another document, or by a link: the address says where to be */
export function forgetPlace() {
  pageInMiddle = null;
  held = null;
  lastLook = "";
  laidOut = null;
}

// --- going somewhere ------------------------------------------------------------------------------

const calm = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

function scrollToTop(top, { gently = true } = {}) {
  scroller().scrollTo({ top, behavior: gently && !calm() ? "smooth" : "auto" });
}

export function goToPage(page, options) {
  const count = openDocument().pages.length;
  page = Math.min(count, Math.max(1, page));
  if (address.options.layout === "paged") return turnTo(page);
  const box = layout().boxes.find((b) => b.page === page);
  scrollToTop(topOf(box), options);
}

function turnTo(page, atEnd = false) {
  pageInMiddle = page;
  held = { page, down: atEnd ? 1 : 0, x: 0, y: atEnd ? viewSize().height : -1 };
  change({ page: String(page) });
}

/** By whole pages, or by pairs of them */
export function stepPage(by) {
  const { rows } = layout();
  const row = rows[Math.min(rows.length - 1, Math.max(0, rowOf(rows, currentPage()) + by))];
  goToPage(row[0]);
}

/** To a link's or an outline entry's place, remembering this one for ⌘[ */
export function goToAnchor(anchor) {
  const index = openDocument().pages.findIndex((page) => page.includes(`data-anchor="${anchor}"`));
  if (index < 0) return;
  remember();
  if (address.options.layout === "paged") return turnTo(index + 1);
  const box = layout().boxes[index];
  const element = scroller().querySelector(`[data-anchor="${anchor}"]`);
  const down = element.getBoundingClientRect().top - scroller().getBoundingClientRect().top + scroller().scrollTop;
  scrollToTop(address.options.zoom === "page" || address.options.turn ? topOf(box) : down - GAP);
}

export function goToPageRemembering(page) {
  remember();
  goToPage(page);
}

const before = [], after = [];
const remember = () => { before.push(scroller().scrollTop); after.length = 0; };

export function goBack() { travel(before, after); }
export function goForward() { travel(after, before); }
function travel(from, to) {
  if (!from.length) return;
  to.push(scroller().scrollTop);
  scrollToTop(from.pop());
}

export function scrollBy(down, across = 0) {
  if (address.options.layout === "paged" && pushedPastPage(down)) return;
  scroller().scrollBy({ top: down, left: across, behavior: calm() ? "auto" : "smooth" });
}

/** One page at a time: scrolling on past its end turns the page */
let push = 0;
export function pushedPastPage(down, enough = 1) {
  const { scrollTop, scrollHeight, clientHeight } = scroller();
  const past = down > 0 ? scrollTop >= scrollHeight - clientHeight - 1 : scrollTop <= 0;
  if (!past) { push = 0; return false; }
  push = Math.sign(push) === Math.sign(down) ? push + Math.abs(down) * Math.sign(down) : down;
  if (Math.abs(push) < enough) return true;
  push = 0;
  const { rows } = layout();
  const row = rows[rowOf(rows, currentPage()) + Math.sign(down)];
  if (row) turnTo(row[0], down < 0);
  return true;
}

/** Show a part of a page (points from its top): a third of the way down the view, if it isn't in sight */
export function reveal(page, top, options) {
  if (address.options.layout === "paged" && !layout().boxes.some((b) => b.page === page)) turnTo(page);
  const { zoom, boxes, turn } = layout();
  const box = boxes.find((b) => b.page === page);
  const y = box.y + (turn ? 0 : top * zoom);
  const { scrollTop, clientHeight } = scroller();
  if (y < scrollTop + 60 || y > scrollTop + clientHeight - 60) scrollToTop(y - clientHeight / 3, options);
}

// --- zoom -----------------------------------------------------------------------------------------

/** A zoom on its way: { from, to, since, now } */
let zoomUnderWay = null;

/** Zoom to `zoom` (as in the address), the spot at (x, y) of the view staying where it is */
export function zoomTo(zoom, x = viewSize().width / 2, y = viewSize().height / 2, { gently = true } = {}) {
  const from = layout().zoom;
  zoomUnderWay = null;
  const spot = spotAt(x, y);
  address.options.zoom = zoom ?? undefined;
  if (!zoom) delete address.options.zoom;
  const to = layout().zoom;
  if (zoom === "page") spot.toPage = currentPage();
  if (!gently || calm() || Math.abs(to / from - 1) < 0.001) {
    held = spot.toPage ? { page: spot.toPage, down: 0, x: 0, y: -1 } : spot;
    lastLook = lastLook && `${lastLook.split(",")[0]},`;
    return change({});
  }
  zoomUnderWay = { from, to, since: performance.now(), now: from };
  const step = () => {
    if (!zoomUnderWay) return;
    const part = Math.min(1, (performance.now() - zoomUnderWay.since) / 190);
    const eased = 1 - (1 - part) ** 3;
    zoomUnderWay = part < 1 ? { ...zoomUnderWay, now: from * (to / from) ** eased } : null;
    held = !zoomUnderWay && spot.toPage ? { page: spot.toPage, down: 0, x: 0, y: -1 } : { ...spot };
    if (zoomUnderWay) { draw(); requestAnimationFrame(step); } else change({});
  };
  step();
}

export function zoomStep(up) {
  const now = (zoomUnderWay?.to ?? layout().zoom) / actualSize() * 100;
  zoomTo(up ? STOPS.find((stop) => stop > now + 0.5) ?? STOPS.at(-1) : STOPS.findLast((stop) => stop < now - 0.5) ?? STOPS[0]);
}

export const zoomBy = (factor, x, y) => zoomTo(Math.min(1600, Math.max(10, (layout().zoom / actualSize()) * 100 * factor)).toFixed(1), x, y, { gently: false });
