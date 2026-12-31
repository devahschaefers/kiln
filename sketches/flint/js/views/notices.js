// What Flint says by itself, shown here with #/inbox?notice=sync-failed or update-ready
// (outbox_banner and update_pill in views/root.rs)

import { actions } from "../actions.js";
import { address, change } from "../address.js";
import { html } from "../html.js";

export function notices() {
  if (address.options.notice === "sync-failed") return syncFailed;
  if (address.options.notice === "update-ready") return updateReady;
  return null;
}

const syncFailed = html`
  <div class="pill-place">
    <div class="pill" data-name="Changes not synced message">
      <span class="status-dot"></span><span class="truncated">1 change couldn't sync to Gmail</span>
      <button class="pill-button lit" data-do="hide-notice" data-name="Retry button">Retry</button>
      <button class="pill-button" data-do="hide-notice" data-name="Discard button">Discard</button>
    </div>
  </div>`;

const updateReady = html`<button class="update-pill" data-do="hide-notice" data-name="Update button">Update ready</button>`;

actions({ "hide-notice": () => change({ notice: null }) });
