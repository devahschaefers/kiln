// The pill at the bottom that says what was just done, for 3.2 seconds, with Undo where there is one

import { actions } from "../actions.js";
import { draw } from "../draw.js";
import { html } from "../html.js";

let shown = null;
let fading = 0;

export function toast(words, { undo } = {}) {
  shown = { words, undo };
  clearTimeout(fading);
  fading = setTimeout(hide, 3200);
  draw();
}

function hide() {
  shown = null;
  draw();
}

export const toastPill = () => shown && html`
  <div class="pill-place">
    <div class="pill" data-name="Message at the bottom">
      <span class="truncated">${shown.words}</span>
      ${shown.undo && html`<button class="pill-button lit" data-do="undo" data-name="Undo button">Undo</button>`}
    </div>
  </div>`;

actions({
  undo: () => {
    const { undo } = shown;
    hide();
    undo();
  },
});
