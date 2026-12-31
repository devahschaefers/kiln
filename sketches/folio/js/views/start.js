// The start screen: open a file, or go back to a recent one (app.rs, render_start). Its look: css/start.css.

import { actions } from "../actions.js";
import { address } from "../address.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { documentCalled, isLocked, recents, show } from "../library.js";
import { button, icon, printedPage } from "../widgets.js";

export const startScreen = () => html`
  <div class="start ${address.options.drop && "dropping"}" data-name="Start screen">
    ${address.options.drop && html`<div class="start-drop"></div>`}
    <div class="start-mark" data-name="Folio mark">${icon(address.options.drop ? "drop" : "mark")}</div>
    ${address.options.drop ? html`<p class="start-drop-words">Drop to open</p>` : button("Open a PDF…", "open-file", "primary")}
    ${recents.length > 0 && html`<div class="recents" data-name="Recent documents">${recents.map(card)}</div>`}
  </div>`;

function card(recent) {
  const [w, h] = recent.size;
  const scale = Math.min(132 / w, 160 / h);
  const count = recent.pages.length ?? recent.pages;
  return html`
    <div class="recent ${recent.missing && "missing"}" data-key="${recent.id}" data-do="open-recent ${recent.id}" data-name="${recent.file} recent">
      <div class="recent-box">
        <div class="thumbnail" style="width:${w * scale}px;height:${h * scale}px">
          ${documentCalled(recent.id) && !isLocked(recent) ? printedPage(recent, 1, scale) : recent.password && icon("lock")}
        </div>
        <button class="recent-remove" data-do="forget-recent ${recent.id}" data-tip="Remove from Recents" aria-label="Remove from Recents" data-name="Remove from Recents button">${icon("x")}</button>
      </div>
      <div class="recent-title truncated">${recent.file}</div>
      <div class="recent-meta">${recent.missing ? "Not found" : `${count === 1 ? "1 page" : `${count} pages`} · ${recent.opened}`}</div>
    </div>`;
}

actions({
  "open-recent": (id) => show(id),
  "forget-recent": (id) => {
    recents.splice(recents.findIndex((recent) => recent.id === id), 1);
    draw();
  },
  // The computer's own window for choosing a file can't be shown here: this opens the next document
  "open-file": () => {
    const id = recents.find((recent) => !recent.missing && !address.options.tabs?.split(",").includes(recent.id) && address.page !== `read/${recent.id}`)?.id;
    if (id) show(id);
  },
});
