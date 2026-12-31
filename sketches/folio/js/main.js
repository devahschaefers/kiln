// Which view draws which layer, and which page is which. Start reading here.

import { followClicks } from "./actions.js";
import { address, followHash, whenArriving } from "./address.js";
import { draw, layer, whenDrawn } from "./draw.js";
import { followKeys } from "./keys.js";
import { isLocked, openDocument } from "./library.js";
import { forgetPlace, keepPlace } from "./pages.js";
import { isMac } from "./system.js";
import { followPointer } from "./tooltip.js";
import { askPanel } from "./views/ask.js";
import { menus } from "./views/menus.js";
import { presentation } from "./views/presentation.js";
import { fillPages, reader } from "./views/reader.js";
import { sheets } from "./views/sheets.js";
import { fillThumbnails, sidebar } from "./views/sidebar.js";
import { startScreen } from "./views/start.js";
import { tabStrip } from "./views/tabs.js";
import { toolbar } from "./views/toolbar.js";
import { cannotOpen, passwordScreen } from "./views/unlock.js";

function page() {
  if (!address.page.startsWith("read/")) return startScreen();
  if (!openDocument()) return cannotOpen();
  return isLocked(openDocument()) ? passwordScreen() : reader();
}

function dressWindow() {
  const { appearance, night } = address.options;
  const dark = night || (appearance ?? (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light")) === "dark";
  document.documentElement.dataset.appearance = dark ? "dark" : "light";
  document.documentElement.toggleAttribute("data-night", Boolean(night));
  document.documentElement.dataset.system = isMac() ? "mac" : "linux";
  document.title = openDocument()?.file ?? "Folio";
}

// The panels first: the pages are laid out in the room they leave
layer("sidebar", sidebar);
layer("ask", askPanel);
layer("tabs", tabStrip);
layer("page", page);
layer("toolbar", toolbar);
layer("menu", menus);
layer("sheet", sheets);
layer("presentation", presentation);

whenArriving(dressWindow);
whenArriving(forgetPlace);
whenDrawn(dressWindow);
whenDrawn(fillPages);
whenDrawn(fillThumbnails);
whenDrawn(keepPlace);

followClicks();
followKeys();
followPointer();
followHash();
document.fonts.ready.then(draw);
new ResizeObserver(draw).observe(document.getElementById("page"));
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", draw);
