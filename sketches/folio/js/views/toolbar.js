// The toolbar: panels and files on the left, the title, pages, zoom and views on the right
// (app.rs, render_toolbar). Its look: css/window.css.

import { actions, when } from "../actions.js";
import { address, change } from "../address.js";
import { draw, focusOn } from "../draw.js";
import { html } from "../html.js";
import { isLocked, openDocument, openTabs, unsaved } from "../library.js";
import { currentPage, goToPageRemembering, zoomPercent, zoomStep, zoomTo } from "../pages.js";
import { isMac, keys } from "../system.js";
import { iconButton } from "../widgets.js";

export function toolbar() {
  const document_ = openDocument();
  const readable = document_ && !isLocked(document_);
  const { sidebar, menu, night, zoom, layout, spread, markup, ask, account } = address.options;
  // On a narrow window the zoom buttons go; the keys still zoom
  const compact = innerWidth < leftWidth() + rightWidth(false) + 150;
  const tip = (name, shortcut) => `${name}  ${keys(shortcut)}`;
  return html`<div class="toolbar ${!address.page.startsWith("read/") && "bare"} ${openTabs().length > 1 && "over-tabs"}">
    ${isMac() && html`<div class="traffic-lights" data-name="Window buttons"><i></i><i></i><i></i></div>`}
    ${readable && html`<div class="toolbar-left">
      ${iconButton("Sidebar", "sidebar", "toggle-sidebar", { on: sidebar, tip: tip("Sidebar", "alt cmd S") })}
      ${iconButton("Open", "open", "toggle-menu file", { on: menu === "file", tip: tip("Open", "cmd O"), opensMenu: true })}
    </div>
    ${title(document_, compact)}
    <div class="toolbar-right">
      ${pageCount(document_)}
      ${!compact && html`<span class="toolbar-zoom">${zoomGroup(tip)}</span>`}
      <i class="toolbar-line"></i>
      ${iconButton("Night Mode", "moon", "toggle-night", { on: night, tip: tip("Night Mode", "shift cmd N") })}
      ${iconButton("Fit Width", "fit-width", "fit-width", { on: !zoom, tip: tip("Fit Width", "cmd 8") })}
      ${iconButton("Fit Page", "fit-page", "fit-page", { on: zoom === "page", tip: tip("Fit Page", "cmd 9") })}
      ${iconButton("Reading Mode", "view", "toggle-menu view", { on: menu === "view" || layout || spread, opensMenu: true })}
      ${iconButton("Markup", "square-pen", "toggle-markup", { on: markup, tip: tip("Markup", "shift cmd A") })}
      ${(ask || account !== "none") && html`<i class="toolbar-line"></i>
      ${iconButton("Ask", "sparkles", "toggle-ask", { on: ask, tip: tip("Ask", "cmd ↩") })}`}
    </div>`}
  </div>`;
}

/** In the middle of the window as far as there is room: a long title gives that up before it is cut short */
function title(document_, compact) {
  const edited = unsaved.has(document_.id);
  const left = leftWidth(), right = rightWidth(compact);
  const room = innerWidth - left - right;
  const wide = Math.min(420, (document_.file.length + (edited ? 9 : 0)) * 7) + 16;   // about 7 px a letter
  const spacer = Math.min(Math.abs(right - left), Math.max(0, room - wide));
  return html`<div class="window-title" data-name="Title" ${room < 70 && "hidden"}>
    ${right > left && html`<i style="width:${spacer}px"></i>`}<span class="truncated">${document_.file}</span>${edited && html`<span class="edited">— Edited</span>`}${right <= left && html`<i style="width:${spacer}px"></i>`}</div>`;
}

const leftWidth = () => (isMac() ? 78 : 12) + 66;
const rightWidth = (compact) => (compact ? 297 : 434) + (address.options.ask || address.options.account !== "none" ? 43 : 0);

const zoomGroup = (tip) => html`<i class="toolbar-line"></i>
  ${iconButton("Zoom Out", "minus", "zoom out", { tip: tip("Zoom Out", "cmd −") })}
  <button class="zoom-label" data-do="actual-size" data-tip="${tip("Actual Size", "cmd 0")}" data-name="Zoom">${zoomPercent()}%</button>
  ${iconButton("Zoom In", "plus", "zoom in", { tip: tip("Zoom In", "cmd +") })}`;

let typingPage = false;

const pageCount = (document_) => html`<div class="page-count">
  ${typingPage
    ? html`<input class="page-field" value="${currentPage()}" data-key="typed" data-name="Go to page field">`
    : html`<button class="page-field" data-key="shown" data-do="go-to-page" data-tip="Go to Page  ${keys("alt cmd G")}" data-name="Page number">${currentPage()}</button>`}
  <span data-name="Number of pages">of ${document_.pages.length}</span></div>`;

export function startTypingPage() {
  typingPage = true;
  focusOn("input.page-field");
  draw();
}

/** Esc, or a click elsewhere: true if it was open */
export function stopTypingPage() {
  const was = typingPage;
  typingPage = false;
  if (was) draw();
  return was;
}

when("keydown", "input.page-field", (field, event) => {
  if (event.key !== "Enter") return;
  const page = Number.parseInt(field.value, 10);
  stopTypingPage();
  if (page) goToPageRemembering(page);
});
when("focusout", "input.page-field", stopTypingPage);

let lastPanel = "thumbnails";

actions({
  "toggle-sidebar": () => {
    lastPanel = address.options.sidebar ?? lastPanel;
    change({ sidebar: address.options.sidebar ? null : lastPanel });
  },
  "toggle-night": () => change({ night: address.options.night ? null : 1 }),
  "go-to-page": startTypingPage,
  zoom: (which) => zoomStep(which === "in"),
  "actual-size": () => zoomTo(100),
  "fit-width": () => zoomTo(null),
  "fit-page": () => zoomTo("page"),
});
