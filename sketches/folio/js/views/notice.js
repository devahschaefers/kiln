// A few words at the bottom of the pages about what a key just did: "Two pages", "Copied" (app.rs, notice).

import { draw } from "../draw.js";
import { html } from "../html.js";

let words = "";
let timer = 0;

export function notice(text) {
  words = text;
  clearTimeout(timer);
  timer = setTimeout(() => { words = ""; draw(); }, 1600);
  draw();
}

export const noticePill = () => words && html`<div class="pill notice" data-key="notice" data-name="Notice">${words}</div>`;
