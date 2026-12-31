// Presentation: one page fills the window, on black (view.rs). Its look: css/sheets.css.

import { actions } from "../actions.js";
import { address, change } from "../address.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { openDocument } from "../library.js";
import { currentPage, goToPage } from "../pages.js";
import { icon, printedPage } from "../widgets.js";

let shown = 0;    // the page on show; 0 before the first
let barShown = true;
let timer = 0;

export function presentation() {
  const document_ = openDocument();
  if (!address.options.present || !document_) return null;
  shown ||= currentPage();
  const [w, h] = document_.size;
  const scale = Math.min(innerWidth / w, innerHeight / h);
  return html`<div class="presentation ${barShown && "with-bar"}" data-name="Presentation">
    <div class="presented" style="width:${w * scale}px;height:${h * scale}px" data-name="Page ${shown}">${printedPage(document_, shown, scale)}</div>
    <div class="presentation-bar" data-name="Presentation bar">
      <button data-do="present-step -1" ${shown === 1 && "disabled"} aria-label="Previous Page" data-tip="Previous Page  ←">${icon("chevron-left")}</button>
      <span>${shown} of ${document_.pages.length}</span>
      <button data-do="present-step 1" ${shown === document_.pages.length && "disabled"} aria-label="Next Page" data-tip="Next Page  →">${icon("chevron-right")}</button>
      <i></i><button data-do="end-presentation" aria-label="Leave Presentation" data-tip="Leave Presentation  Esc">${icon("exit-fullscreen")}</button>
    </div>
  </div>`;
}

export function startPresentation() {
  shown = currentPage();
  document.activeElement?.blur();
  showPresentationBar();
  change({ present: 1, menu: null });
}

export function hidePresentation() {
  change({ present: null });
  goToPage(shown, { gently: false });
}

function step(by) {
  shown = Math.min(openDocument().pages.length, Math.max(1, shown + by));
  draw();
}

function showPresentationBar() {
  barShown = true;
  clearTimeout(timer);
  timer = setTimeout(() => { barShown = false; draw(); }, 1800);
}

document.addEventListener("mousemove", () => {
  if (!address.options.present) return;
  const was = barShown;
  showPresentationBar();
  if (!was) draw();
});
document.addEventListener("keydown", (event) => {
  if (!address.options.present) return;
  const by = { ArrowRight: 1, ArrowDown: 1, " ": 1, PageDown: 1, ArrowLeft: -1, ArrowUp: -1, PageUp: -1 }[event.key];
  if (!by) return;
  event.preventDefault();
  event.stopPropagation();
  step(by);
}, true);

actions({ present: startPresentation, "present-step": (by) => step(Number(by)), "end-presentation": hidePresentation });
