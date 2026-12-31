// Settings (views/settings.rs)

import { actions, when } from "../actions.js";
import { address, change, whenArriving } from "../address.js";
import { draw, focusOn } from "../draw.js";
import { html } from "../html.js";
import { accounts, settings } from "../mailbox.js";
import { avatar } from "../people.js";
import { backLink } from "../widgets.js";
import { toast } from "./toast.js";

const APP_PASSWORD_HINT = "iCloud Mail needs an app-specific password, not your Apple Account password. Create one at account.apple.com → Sign-In and Security → App-Specific Passwords.";

/** "Waiting for Google sign-in…": in the sketch, until the page is left */
let isWaitingForGoogle = false;
whenArriving(() => { isWaitingForGoogle = false; });

export const settingsPage = () => html`
  <div class="top-row">${backLink()}</div>
  <div class="page-title" data-name="Page title">Settings</div>
  <div class="settings">
    <h2>Accounts</h2>
    ${accounts.map(accountRow)}
    ${isWaitingForGoogle
      ? html`<div class="add-account waiting" data-name="Waiting for Google sign-in"><span class="spinner"></span>Waiting for Google sign-in in your browser…</div>`
      : html`<button class="add-account" data-do="add-gmail" data-name="Add Gmail account button">+ Add Gmail account</button>`}
    ${address.options.adding === "icloud" ? icloudForm() : html`<button class="add-account" data-do="add-icloud" data-name="Add iCloud account button">+ Add iCloud account</button>`}
    <h2>Preferences</h2>
    ${preference("Hide done emails", "hideDone")}
    ${preference("Show word count while composing", "showWordCount")}
    <div class="signature-label">Signature</div>
    <textarea class="signature" placeholder="— Your name" aria-label="Signature" data-name="Signature field" spellcheck="false">${settings.signature}</textarea>
    <h2>About</h2>
    <div class="about" data-name="Version">Flint · v0.1.0 · live mail</div>
  </div>`;

const accountRow = (account) => html`
  <div class="account" data-name="Account ${account.address}">
    ${avatar(account, 28, account.color)}
    <span class="name truncated">${account.name}</span>
    <span class="spacer"></span>
    <span class="address truncated">${account.address}</span>
    <span class="synced">${account.synced.toLocaleString("en-US")} synced</span>
    <button class="remove" data-do="remove-account" aria-label="Remove account" data-name="Remove account button">✕</button>
  </div>`;

const preference = (name, setting) => html`
  <div class="preference" data-name="${name} row">
    <span>${name}</span>
    <button class="toggle" role="switch" aria-checked="${settings[setting] ? "true" : "false"}" aria-label="${name}" data-do="toggle-setting ${setting}" data-name="${name} switch"></button>
  </div>`;

const icloudForm = () => html`
  <form class="icloud-form" data-name="Add iCloud account form">
    <h3>Add iCloud account</h3>
    <p class="hint">${APP_PASSWORD_HINT}</p>
    <label>iCloud email<input class="icloud-email" placeholder="you@icloud.com" autocomplete="off" data-name="iCloud email field"></label>
    <label>App-specific password<input type="password" placeholder="xxxx-xxxx-xxxx-xxxx" autocomplete="off" data-name="App-specific password field"></label>
    <label>Your name<input placeholder="Shown to people you write to (optional)" autocomplete="off" data-name="Your name field"></label>
    <div class="buttons">
      <button type="button" class="primary-button" data-do="nothing" data-name="Sign in button">Sign in</button>
      <button type="button" class="quiet-button" data-do="cancel-icloud" data-name="Cancel button">Cancel</button>
    </div>
  </form>`;

when("input", ".signature", ({ value }) => { settings.signature = value; });

actions({
  "toggle-setting": (setting) => { settings[setting] = !settings[setting]; draw(); },
  "add-gmail": () => { isWaitingForGoogle = true; draw(); },
  "add-icloud": () => { focusOn(".icloud-email"); change({ adding: "icloud" }); },
  "cancel-icloud": () => change({ adding: null }),
  "remove-account": () => toast("The sketch keeps its two accounts"),
});
