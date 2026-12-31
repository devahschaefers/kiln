// The row of tabs, there once two documents are open (tabs.rs). Its look: css/window.css.

import { actions, when } from "../actions.js";
import { address, change } from "../address.js";
import { html } from "../html.js";
import { closeTab, idInAddress, isLocked, nameWithoutEnding, openTabs, show, unsaved } from "../library.js";
import { keys } from "../system.js";
import { icon, iconButton } from "../widgets.js";

const NARROWEST = 112;

export function tabStrip() {
  const tabs = openTabs();
  if (tabs.length < 2) return null;
  const tooMany = tabs.length * NARROWEST > innerWidth - 12;
  return html`<div class="tab-strip" data-name="Tabs">
    ${tabs.map(tab)}
    ${tooMany && html`<div class="all-tabs">${iconButton("All Tabs", "chevron-down", "toggle-menu tabs", { on: address.options.menu === "tabs", look: "small", opensMenu: true })}</div>`}
  </div>`;
}

const tab = (document_) => html`
  <div class="tab ${document_.id === idInAddress() && "front"}" data-key="${document_.id}" data-tab="${document_.id}" data-name="${nameWithoutEnding(document_)} tab">
    <div class="tab-body" data-do="show-tab ${document_.id}">
      ${isLocked(document_) && html`<span class="lock">${icon("lock")}</span>`}
      <span class="tab-name truncated">${nameWithoutEnding(document_)}</span>
      ${unsaved.has(document_.id) && html`<i class="edited-dot"></i>`}
      <button class="tab-close" data-do="close-tab ${document_.id}" data-tip="Close Tab  ${keys("cmd W")}" aria-label="Close Tab" data-name="Close tab button">${icon("x")}</button>
    </div>
  </div>`;

/** Closing asks first when there are edits (views/sheets.js) */
export function closeOrAsk(id) {
  if (!unsaved.has(id)) return closeTab(id);
  if (id !== idInAddress()) show(id);
  change({ closing: 1 });
}

export function stepTab(by) {
  const tabs = openTabs();
  const next = tabs[(tabs.findIndex(({ id }) => id === idInAddress()) + by + tabs.length) % tabs.length];
  if (tabs.length > 1) show(next.id);
}

actions({ "show-tab": (id) => id !== idInAddress() && show(id), "close-tab": closeOrAsk });

when("auxclick", ".tab", (element, event) => event.button === 1 && closeOrAsk(element.dataset.tab));

// Dragging a tab moves it among the others
when("mousedown", ".tab", (element, event) => {
  if (event.button || event.target.closest(".tab-close")) return;
  let x = event.clientX;
  const move = ({ clientX }) => {
    if (Math.abs(clientX - x) < 4 && !element.classList.contains("dragged")) return;
    element.classList.add("dragged");
    element.style.transform = `translateX(${clientX - x}px)`;
    const neighbour = clientX > x ? element.nextElementSibling : element.previousElementSibling;
    if (!neighbour?.matches(".tab") || Math.abs(clientX - x) < neighbour.offsetWidth / 2) return;
    x += clientX > x ? neighbour.offsetWidth : -neighbour.offsetWidth;
    const ids = openTabs().map(({ id }) => id);
    const from = ids.indexOf(element.dataset.tab), to = ids.indexOf(neighbour.dataset.tab);
    ids.splice(to, 0, ...ids.splice(from, 1));
    change({ tabs: ids.join(",") });
    element.classList.add("dragged");
    element.style.transform = `translateX(${clientX - x}px)`;
  };
  const end = () => {
    element.classList.remove("dragged");
    element.style.transform = "";
    removeEventListener("mousemove", move);
  };
  addEventListener("mousemove", move);
  addEventListener("mouseup", end, { once: true });
});
