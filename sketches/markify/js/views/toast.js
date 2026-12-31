// The pill that says what was just done (render_toast in views/overlays.rs)

import { address, isCovered } from "../address.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { player } from "../player.js";
import { isManySelected } from "../rows.js";
import { keyHint, textAction } from "../widgets.js";

let toast = null;
let hiding = 0;
let number = 0;

export function showToast(text, { canUndo } = {}) {
  toast = { text, canUndo, number: ++number };
  clearTimeout(hiding);
  hiding = setTimeout(hideToast, canUndo ? 6000 : 3500);
  draw();
}

export function hideToast() { toast = null; draw(); }

export function toastPill() {
  if (address.options.update === "ready" && !toast) return html`
    <div class="pill toast" data-key="update" data-name="Update ready"><span>Update ready</span>${textAction("Restart", "restart", "accented strong")}</div>`;
  return toast && html`
    <div class="pill toast ${toast.canUndo && "with-undo"} ${isManySelected() && "above-selection"} ${player.isQueueOpen && !isCovered() && "beside-queue"} ${isCovered() && "over-window"}" data-key="${toast.number}" data-name="Toast">
      <span class="truncated">${toast.text}</span>${toast.canUndo && html`<span class="with-key">${textAction("Undo", "undo", "accented strong")}${keyHint("⌘Z")}</span>`}
    </div>`;
}
