// What lies over the whole window: the settings, the card after signing in, the question about
// unsaved edits (settings.rs, signin.rs, saving.rs). A new signature is in views/signature.js.
// Their looks: css/sheets.css.

import { actions } from "../actions.js";
import { address, change } from "../address.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { closeTab, openDocument, unsaved } from "../library.js";
import { dropUnsavedMarks, saveMarks } from "../marks.js";
import { button, icon, toggle } from "../widgets.js";
import { chatgptButton } from "./ask.js";
import { notice } from "./notice.js";
import { signatureSheet } from "./signature.js";

export function sheets() {
  const { settings, welcome, closing, signing } = address.options;
  if (settings) return html`<div class="scrim" data-do="close-sheet"></div>${settingsSheet()}`;
  if (welcome) return html`<div class="scrim"></div>${welcomeCard()}`;
  if (signing) return html`<div class="scrim"></div>${signatureSheet(signing)}`;
  if (closing && openDocument()) return html`<div class="scrim"></div>${unsavedQuestion()}`;
  return null;
}

let calm = false;
let keyShown = false;

function settingsSheet() {
  const { night, account = "plan" } = address.options;
  return html`<div class="sheet-panel settings" data-name="Settings">
    <div class="settings-head"><b>Settings</b><button class="icon-button" data-do="close-sheet" aria-label="Close" data-name="Close settings button">${icon("x")}</button></div>
    <div class="settings-body">
      <h3>Reading</h3>
      <div class="setting"><span>Dim pages at night</span>${toggle("Dim pages at night", night, "toggle-night")}</div>
      <div class="setting"><span>Reduce motion</span>${toggle("Reduce motion", calm, "toggle-motion")}</div>
      <h3>Ask AI</h3>
      ${account === "key" ? html`<div class="setting with-key">${icon("key-round")}<span>API key<span class="quiet">…0000</span></span>${button("Disconnect", "use-account none")}</div><hr>${chatgptAccount(account)}`
      : html`${chatgptAccount(account)}
        <button class="disclosure" data-do="show-key" data-name="API key">${icon(keyShown ? "chevron-down" : "chevron-right")}API key</button>
        ${keyShown && html`<div class="key-row"><input class="text-field" placeholder="sk-…" spellcheck="false" data-name="API key field">${button("Connect", "use-account key", "primary")}</div>`}`}
      <p class="version">Folio 0.1.0, build 2</p>
    </div>
  </div>`;
}

const chatgptAccount = (account) => (account === "plan" ? html`
  <div class="account" data-name="ChatGPT account"><span class="account-mark">${icon("chatgpt")}</span><div><b>Mara Ellingsen</b><span>mara@example.com</span></div><button class="link" data-do="nothing">Manage Usage</button>${button("Sign Out", "use-account none", "ghost")}</div>`
  : html`<p class="setting-note">Ask with your ChatGPT plan. Folio has no charges of its own.</p>${chatgptButton("use-account plan")}`);

const welcomeCard = () => html`<div class="sheet-panel welcome" data-name="ChatGPT plan card">
  ${icon("chatgpt")}<b>You’re using your ChatGPT plan</b>
  <p>Eligible usage in this app uses your ChatGPT plan. Manage usage in your ChatGPT settings.</p>
  ${button("Got It", "close-sheet", "primary")}</div>`;

const unsavedQuestion = () => html`<div class="sheet-panel unsaved" data-name="Unsaved edits question">
  <b>Save your edits to “${openDocument().file}”?</b>
  <p>If you don’t save, your edits will be lost.</p>
  <div>${button("Don’t Save", "close-unsaved")}<span class="spacer"></span>${button("Cancel", "close-sheet")}${button("Save", "save-and-close", "primary")}</div></div>`;

export function closeSheet() { change({ settings: null, welcome: null, closing: null, signing: null }); }

export function save() {
  if (!unsaved.has(openDocument().id)) return;
  saveMarks(openDocument());
  notice("Saved");
}

actions({
  "open-settings": () => { keyShown = true; change({ settings: 1, menu: null }); },
  "close-sheet": closeSheet,
  "toggle-motion": () => { calm = !calm; document.documentElement.toggleAttribute("data-calm", calm); draw(); },
  "show-key": () => { keyShown = !keyShown; draw(); },
  "use-account": (account) => change({ account: account === "plan" ? null : account }),
  "close-unsaved": () => { const { id } = openDocument(); dropUnsavedMarks(openDocument()); change({ closing: null }); closeTab(id); },
  "save-and-close": () => { const { id } = openDocument(); saveMarks(openDocument()); change({ closing: null }); closeTab(id); },
});
