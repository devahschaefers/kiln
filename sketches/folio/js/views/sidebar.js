// The panel on the left: thumbnails, the outline, bookmarks (panels.rs). Its look: css/sidebar.css.

import { actions, when } from "../actions.js";
import { address, change } from "../address.js";
import { columns, setWidth } from "../columns.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { bookmarksOf, isLocked, openDocument, outlineOf, setBookmarks } from "../library.js";
import { currentPage, goToAnchor, goToPageRemembering } from "../pages.js";
import { keys } from "../system.js";
import { icon, printedPage } from "../widgets.js";
import { notice } from "./notice.js";

const PANELS = { thumbnails, outline, bookmarks };

export function sidebar() {
  const width = columns().sidebar;
  const { sidebar: open } = address.options;
  if (!width || !openDocument() || isLocked(openDocument())) return null;
  const tab = (name, words, shape, number) => html`
    <button class="panel-tab ${open === name && "on"}" data-do="show-panel ${name}" data-tip="${words}  ${keys(`alt cmd ${number}`)}" aria-label="${words}" data-name="${words} button">${icon(shape)}</button>`;
  return html`<div class="sidebar" style="width:${width}px" data-name="Sidebar">
    <div class="panel-tabs">${tab("thumbnails", "Thumbnails", "thumbnails", 1)}${tab("outline", "Outline", "outline", 2)}${tab("bookmarks", "Bookmarks", "bookmark", 3)}</div>
    <div class="panel" data-key="${openDocument().id}:${open}">${(PANELS[open] ?? thumbnails)(width)}</div>
    <i class="panel-edge" data-panel="sidebar"></i>
  </div>`;
}

function thumbnails(panel) {
  const document_ = openDocument();
  const width = Math.min(200, Math.max(120, 0.52 * panel));
  const scale = width / document_.size[0];
  return html`<div class="thumbnails" data-name="Thumbnails">${document_.pages.map((_, i) => html`
    <div class="page-thumbnail ${i + 1 === currentPage() && "current"}" data-key="${i + 1}" data-do="go-to-thumbnail ${i + 1}" style="width:${width}px" data-name="Thumbnail of page ${i + 1}">
      <div class="thumbnail" style="height:${document_.size[1] * scale}px">${printedPage(document_, i + 1, scale)}</div>
      <span>${i + 1}</span>
    </div>`)}</div>`;
}

const shut = new Set();

function outline() {
  const entries = outlineOf(openDocument());
  if (!entries.length) return html`<p class="panel-empty">No outline</p>`;
  let hiddenBelow = Infinity;
  const shown = entries.filter((entry) => {
    if (entry.level > hiddenBelow) return false;
    hiddenBelow = shut.has(entry.to) ? entry.level : Infinity;
    return true;
  });
  const current = currentSection(entries, shown);
  return shown.map((entry) => html`
    <div class="outline-row ${entry === current && "current"} ${entry.level === 0 && "top"}" style="padding-left:${10 + 14 * entry.level - 6}px" data-key="${entry.to}" data-do="go-to-place ${entry.to}" data-name="${entry.title} outline row">
      <button class="chevron" ${entry.under ? html`data-do="fold ${entry.to}"` : ""} aria-label="Fold">${entry.under && icon(shut.has(entry.to) ? "chevron-right" : "chevron-down")}</button>
      <span class="outline-title truncated">${entry.title}</span><span class="outline-page">${entry.page}</span>
    </div>`);
}

/** The last entry that begins above a third of the view; its nearest shown parent if it is folded away */
function currentSection(entries, shown) {
  const pages = document.getElementById("pages");
  const line = pages ? pages.getBoundingClientRect().top + pages.clientHeight / 3 : 0;
  const top = ({ page, to }) => document.querySelector(`#pages .page[data-page="${page}"] [data-anchor="${to}"]`)?.getBoundingClientRect().top;
  const at = entries.findLastIndex((entry) => (top(entry) ?? (entry.page <= currentPage() ? -Infinity : Infinity)) <= line);
  return entries.slice(0, at + 1).findLast((entry) => shown.includes(entry));
}

function bookmarks() {
  const list = bookmarksOf(openDocument());
  if (!list.length) return html`<p class="panel-empty">No bookmarks</p>`;
  return list.map(({ page, title }) => html`
    <div class="bookmark-row ${page === currentPage() && "current"}" data-key="${page}" data-do="go-to-thumbnail ${page}" data-name="${title} bookmark">
      ${icon("bookmark")}<div class="bookmark-words"><span class="truncated">${title}</span><span>Page ${page}</span></div>
      <button class="bookmark-remove" data-do="remove-bookmark ${page}" data-tip="Remove Bookmark" aria-label="Remove Bookmark" data-name="Remove bookmark button">${icon("x")}</button>
    </div>`);
}

export function toggleBookmark(page = currentPage()) {
  const document_ = openDocument();
  const list = bookmarksOf(document_);
  const had = list.some((mark) => mark.page === page);
  const title = outlineOf(document_).findLast((entry) => entry.page <= page)?.title ?? `Page ${page}`;
  setBookmarks(document_, had ? list.filter((mark) => mark.page !== page) : [...list, { page, title }]);
  notice(had ? "Bookmark removed" : "Bookmarked");
}

/** The current page's thumbnail comes into view as the reader moves */
let shownPage = "";
export function fillThumbnails() {
  const current = document.querySelector(".page-thumbnail.current");
  const name = `${address.page}:${currentPageOrNone()}`;
  if (!current || name === shownPage) return;
  shownPage = name;
  const panel = current.closest(".panel");
  const top = current.offsetTop, bottom = top + current.offsetHeight;
  if (top < panel.scrollTop + 18 || bottom + 34 > panel.scrollTop + panel.clientHeight) panel.scrollTop = (top + bottom - panel.clientHeight) / 2;
}
const currentPageOrNone = () => (openDocument() ? currentPage() : 0);

actions({
  "show-panel": (name) => change({ sidebar: name }),
  "go-to-thumbnail": (page) => goToPageRemembering(Number(page)),
  "go-to-place": goToAnchor,
  fold: (to) => { if (!shut.delete(to)) shut.add(to); draw(); },
  "remove-bookmark": (page) => toggleBookmark(Number(page)),
});

// The panels' edges can be dragged (also the Ask panel's)
when("mousedown", ".panel-edge", (edge, event) => {
  event.preventDefault();
  const panel = edge.dataset.panel;
  const box = edge.parentElement.getBoundingClientRect();
  const move = ({ clientX }) => { setWidth(panel, panel === "ask" ? box.right - clientX : clientX - box.left); draw(); };
  addEventListener("mousemove", move);
  addEventListener("mouseup", () => removeEventListener("mousemove", move), { once: true });
});
