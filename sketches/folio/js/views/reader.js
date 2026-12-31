// The pages of the open document, and what lies on them: links, the selection, what was found, marks,
// bookmarks, the scrollbar and the pills (app.rs, render_doc; painted by canvas.rs). Its look:
// css/reading.css. Where the pages lie is worked out in js/pages.js.

import { when } from "../actions.js";
import { address } from "../address.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { bookmarksOf, documentCalled, openDocument, placeOf } from "../library.js";
import { currentPage, goToAnchor, layout, noticePlace, pushedPastPage, viewSize, wasScrolledByReader, zoomBy } from "../pages.js";
import { icon, printedPage } from "../widgets.js";
import { askPill, passageFlash } from "./ask-pill.js";
import { findBar, matchesOn } from "./find.js";
import { besideMarks, marksOn, markupStrip, pointerLook } from "./markup.js";
import { noticePill } from "./notice.js";
import { selectionOn } from "./selecting.js";

export function reader() {
  const { width, height, boxes, zoom, turn } = layout();
  return html`<div class="reader" data-key="${openDocument().id}">
    <div id="pages" class="pages ${pointerLook()}" data-name="Pages">
      <div class="canvas" style="width:${width}px;height:${height}px">${boxes.map((box) => page(box, zoom, turn))}${askPill()}${besideMarks()}</div>
    </div>
    ${scrollbar(height)}
    ${pageIndicator()}
    ${findBar()}
    ${markupStrip()}
    ${linkHint()}
    ${noticePill()}
    ${address.options.drop && html`<div data-key="drop" class="drop-over"><span>Drop to open</span></div>`}
  </div>`;
}

const TURNED = ["", "rotate(90deg) translateY(-100%)", "rotate(180deg) translate(-100%, -100%)", "rotate(270deg) translateX(-100%)"];

function page({ page: number, x, y, width, height }, zoom, turn) {
  const document_ = openDocument();
  const [w, h] = document_.size;
  const bookmark = bookmarksOf(document_).some((mark) => mark.page === number);
  return html`<div class="page" data-key="${document_.id}:${number}" data-page="${number}" data-turn="${turn}" data-name="Page ${number}" style="left:${x}px;top:${y}px;width:${width}px;height:${height}px">
    <div class="page-inside" style="width:${w}px;height:${h}px;transform:scale(${zoom}) ${TURNED[turn]}">
      <div class="page-paper">${printedPage(document_, number)}${marksOn(number)}</div>
      <div class="on-page">${selectionOn(number)}${matchesOn(number)}${passageFlash(number)}</div>
    </div>
    ${bookmark && html`<i class="ribbon" data-name="Bookmark on page ${number}"></i>`}
  </div>`;
}

/** Puts the documents' own HTML in the places drawn for it (printedPage in js/widgets.js) */
const filled = new WeakMap();
export function fillPages() {
  let some = false;
  for (const element of document.querySelectorAll("[data-sheet]")) {
    const name = element.dataset.sheet;
    if (filled.get(element) === name) continue;
    const [id, number] = name.split(":");
    element.innerHTML = documentCalled(id).pages[number - 1];
    filled.set(element, name);
    some = true;
  }
  // What lies on the text could not be measured before the text was there
  if (some) queueMicrotask(draw);
}

// --- the scrollbar, there while the pages move -----------------------------------------------------

let barShown = false;
let barTimer = 0;
let barHeld = false;

/** The scrollbar and the page number show for a while */
export function showBar() {
  if (!barShown) { barShown = true; draw(); }
  clearTimeout(barTimer);
  barTimer = setTimeout(() => { if (barHeld) return showBar(); barShown = false; draw(); }, 1200);
}

function scrollbar(height) {
  const view = viewSize().height;
  if (height <= view + 1) return null;
  const scrolled = document.getElementById("pages")?.scrollTop ?? 0;
  const size = Math.max(36, (view / height) * (view - 6));
  const top = 3 + (scrolled / (height - view)) * (view - 6 - size);
  return html`<div data-key="scrollbar" class="scrollbar ${(barShown || barHeld) && "shown"}" data-name="Scrollbar"><i style="top:${top}px;height:${size}px"></i>
    ${barHeld && html`<div class="scrub-preview" style="top:${Math.min(view - 190, Math.max(8, top - 60))}px">${preview(currentPage())}<span>Page ${currentPage()} of ${openDocument().pages.length}</span></div>`}</div>`;
}

function preview(number) {
  const document_ = openDocument();
  const scale = 120 / Math.max(...document_.size);
  return html`<div class="thumbnail" style="width:${document_.size[0] * scale}px;height:${document_.size[1] * scale}px">${printedPage(document_, number, scale)}</div>`;
}

const pageIndicator = () => openDocument().pages.length > 1 && !barHeld && address.options.find == null && html`
  <div data-key="page-indicator" class="pill page-indicator ${barShown && "shown"}" data-name="Page indicator">${currentPage()} of ${openDocument().pages.length}</div>`;

// (scroll events don't bubble: this listens on the way down)
document.addEventListener("scroll", (event) => {
  if (event.target.id !== "pages") return;
  noticePlace();
  const bar = document.querySelector(".scrollbar i");
  const { scrollTop, scrollHeight, clientHeight } = event.target;
  if (bar) bar.style.top = `${3 + (scrollTop / (scrollHeight - clientHeight)) * (clientHeight - 6 - bar.offsetHeight)}px`;
  if (wasScrolledByReader()) showBar();
}, true);

when("mousedown", ".scrollbar", (element, event) => {
  event.preventDefault();
  const bar = element.querySelector("i"), pages = document.getElementById("pages");
  const box = bar.getBoundingClientRect();
  const grip = event.clientY >= box.top && event.clientY <= box.bottom ? event.clientY - box.top : box.height / 2;
  const move = ({ clientY }) => {
    const room = element.clientHeight - 6 - bar.offsetHeight;
    pages.scrollTop = ((clientY - grip - element.getBoundingClientRect().top - 3) / room) * (pages.scrollHeight - pages.clientHeight);
    draw();
  };
  barHeld = true;
  move(event);
  addEventListener("mousemove", move);
  addEventListener("mouseup", () => { barHeld = false; removeEventListener("mousemove", move); showBar(); }, { once: true });
});

// --- links ----------------------------------------------------------------------------------------

let hoveredLink = null;

function linkHint() {
  if (!hoveredLink) return null;
  const { to, web } = hoveredLink;
  return html`<div data-key="link-hint" class="pill link-hint" data-name="Link hint">${web ? html`${icon("external")}${web}` : `Go to page ${placeOf(openDocument(), to).page}`}</div>`;
}

document.addEventListener("mouseover", (event) => {
  const link = event.target.closest?.("#pages .sheet a");
  const next = link ? { to: link.dataset.to, web: link.dataset.web } : null;
  if (next?.to === hoveredLink?.to && next?.web === hoveredLink?.web) return;
  hoveredLink = next;
  draw();
});

when("click", "#pages .sheet a[data-to]", (link) => {
  if (!address.options.markup && getSelection().isCollapsed) goToAnchor(link.dataset.to);
});

// --- wheel ----------------------------------------------------------------------------------------

document.addEventListener("wheel", (event) => {
  const pages = event.target.closest?.("#pages");
  if (!pages) return;
  const { left, top } = pages.getBoundingClientRect();
  if (event.ctrlKey || event.metaKey) {
    event.preventDefault();
    zoomBy(Math.exp(-event.deltaY * 0.01), event.clientX - left, event.clientY - top);
  } else if (address.options.layout === "paged" && pushedPastPage(event.deltaY, 140)) event.preventDefault();
}, { passive: false });

