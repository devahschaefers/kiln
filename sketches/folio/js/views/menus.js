// The menus: open files, all tabs, how to read, and the right-click menu of selected text (app.rs,
// tabs.rs, view.rs, text.rs). The Ask panel and Markup draw their own.

import { actions, when } from "../actions.js";
import { address, change } from "../address.js";
import { focusOn } from "../draw.js";
import { html } from "../html.js";
import { idInAddress, nameWithoutEnding, openDocument, openTabs, recents } from "../library.js";
import { keys } from "../system.js";
import { divider, icon, menuItem } from "../widgets.js";
import { notice } from "./notice.js";
import { selectAll, selectedPieces, selectedText, selection, settle } from "./selecting.js";
import { offsetOf, textOf } from "../page-text.js";

const drawn = { file: fileMenu, tabs: tabsMenu, view: viewMenu, text: textMenu };

export function menus() {
  const { menu, at = "0,0" } = address.options;
  if (!drawn[menu]) return null;
  const { left, top, width, items } = drawn[menu](at.split(",").map(Number));
  return html`<div class="menu" data-name="${{ file: "Open", tabs: "All tabs", view: "Reading mode", text: "Text" }[menu]} menu"
    style="left:${Math.max(8, Math.min(left, innerWidth - width - 8))}px;top:${top}px;width:${width}px">${items}</div>`;
}

const leftOf = (name, otherwise) => document.querySelector(`[data-name="${name}"]`)?.getBoundingClientRect().left ?? otherwise;

function fileMenu() {
  const others = recents.filter((recent) => !recent.missing && recent.id !== idInAddress()).slice(0, 10);
  return { left: leftOf("Open button", 48), top: 48, width: 280, items: html`
    ${menuItem("Open…", "open-file", { shape: "open", key: keys("cmd O") })}
    ${others.length > 0 && divider}
    ${others.map(({ id, file }) => menuItem(file, `open-recent ${id}`, { shape: "page" }))}` };
}

function tabsMenu() {
  return { left: innerWidth - 300, top: 82, width: 290, items: openTabs().map((tab) => menuItem(nameWithoutEnding(tab), `show-tab ${tab.id}`, { checked: tab.id === idInAddress() })) };
}

function viewMenu() {
  const { layout, spread } = address.options;
  return { left: innerWidth - 310, top: 48, width: 300, items: html`
    ${menuItem("Continuous Scroll", "read-as continuous", { checked: !layout, shape: "scroll", key: keys("cmd 1") })}
    ${menuItem("Page by Page", "read-as paged", { checked: Boolean(layout), shape: "page", key: keys("cmd 2") })}
    ${divider}
    ${menuItem("Two Pages", "read-as two", { checked: spread === "two", shape: "spread", key: keys("cmd 3") })}
    ${menuItem("Two Pages with Cover", "read-as cover", { checked: spread === "cover", shape: "cover", key: keys("cmd 4") })}
    ${menuItem("One Page", "read-as one", { checked: !spread, shape: "one-up", key: keys("cmd 5") })}
    ${divider}
    ${menuItem("Rotate Left", "rotate -1", { checked: false, shape: "rotate-ccw", key: keys("cmd L") })}
    ${menuItem("Rotate Right", "rotate 1", { checked: false, shape: "rotate-cw", key: keys("cmd R") })}
    ${divider}
    ${menuItem("Presentation", "present", { checked: false, shape: "present", key: keys("shift cmd F") })}` };
}

function textMenu([x, y]) {
  return { left: x, top: Math.min(y, innerHeight - 170), width: 236, items: html`
    ${menuItem("Copy", "copy", { key: keys("cmd C") })}
    ${menuItem("Select All", "select-all", { key: keys("cmd A") })}
    ${address.options.account !== "none" && html`${divider}${menuItem("Ask", "ask-selection", { key: keys("cmd ↩") })}`}` };
}

/** A right-click on a word selects it, unless it is in the selection already */
when("contextmenu", "#pages .sheet", (sheet, event) => {
  if (address.options.markup) return;
  const at = `${event.clientX},${event.clientY}`;
  const caret = document.caretRangeFromPoint?.(event.clientX, event.clientY) ?? document.caretPositionFromPoint?.(event.clientX, event.clientY);
  const page = Number(sheet.closest(".page").dataset.page);
  const place = caret && offsetOf(sheet, caret.startContainer ?? caret.offsetNode, caret.startOffset ?? caret.offset);
  const inside = selectedPieces().some((piece) => piece.page === page && place >= piece.from && place <= piece.to);
  if (!inside && place != null) {
    const text = textOf(openDocument(), page);
    const from = text.slice(0, place).search(/[\p{L}\p{N}’]+$/u), rest = text.slice(place).match(/^[\p{L}\p{N}’]+/u)?.[0] ?? "";
    const start = from < 0 ? place : from;
    if (place + rest.length > start) settle({ from: { page, at: start }, to: { page, at: place + rest.length } });
  }
  if (selection()) change({ menu: "text", at });
});

export function readAs(how) {
  const words = { continuous: "Continuous scroll", paged: "Page by page", two: "Two pages", cover: "Two pages with cover", one: "One page" };
  change({ menu: null, ...(how === "continuous" ? { layout: null } : how === "paged" ? { layout: "paged" } : { spread: how === "one" ? null : how }) });
  notice(words[how]);
}

export function rotate(by) {
  change({ menu: null, turn: (Number(address.options.turn ?? 0) + by + 4) % 4 || null });
  notice(by > 0 ? "Rotated right" : "Rotated left");
}

export function copy() {
  if (!selection()) return;
  navigator.clipboard?.writeText(selectedText()).catch(() => {});
  change({ menu: null, at: null });
  notice("Copied");
}

actions({
  "toggle-menu": (name) => {
    if (name === "file" && !recents.length) return;
    if (address.options.menu === "model") focusOn(".ask-field textarea");
    change({ menu: address.options.menu === name ? null : name, at: null });
  },
  "read-as": readAs,
  rotate: (by) => rotate(Number(by)),
  copy,
  "select-all": () => { change({ menu: null, at: null }); selectAll(); },
});
