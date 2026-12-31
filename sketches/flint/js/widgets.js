// The small parts every view shares (views/widgets.rs). Their looks are in css/widgets.css.

import { address, goBack, pageBefore } from "./address.js";
import { actions } from "./actions.js";
import { html } from "./html.js";
import { BUNDLES, FOLDERS } from "./mailbox.js";

/** (With its whole address: browsers differ in what a relative one in a CSS variable is relative to) */
export const icon = (name) => html`<span class="icon" style="--shape:url(${new URL(`../icons/${name}.svg`, import.meta.url)})"></span>`;

/** An icon that does something; its tooltip says what, and with which keys */
export const iconAction = (name, shape, does, tip = name) => html`
  <button class="icon-action" data-do="${does}" data-tip="${tip}" aria-label="${name}" data-name="${name} button">${icon(shape)}</button>`;

export const cornerButton = (name, glyph, does) => html`
  <button class="corner-button" data-do="${does}" aria-label="${name}" data-name="${name} button">${glyph}</button>`;

export const popoverItem = (name, does, { on, before, after } = {}) => html`
  <button class="popover-item ${on && "on"}" data-do="${does}" data-name="${name} menu item">
    ${before}<span class="truncated">${name}</span>${after && html`<span class="spacer"></span>${after}`}
  </button>`;

export const accountDot = (account) => (account ? html`<span class="dot" style="background:${account.color}"></span>` : html`<span class="dot of-all"></span>`);

export const checkMark = html`<span class="check-mark">✓</span>`;
export const keyHint = (keys) => html`<span class="key-hint">${keys}</span>`;

export const backLink = () => html`<button class="back-link" data-do="go-back" data-name="Back link">← ${titleOf(pageBefore())}</button>`;

function titleOf({ page }) {
  const [kind, name] = page.split("/");
  if (kind === "group") return BUNDLES[name];
  if (kind === "folder") return FOLDERS[name];
  return { results: "Results", email: "Conversation", settings: "Settings" }[kind] ?? "Inbox";
}

export const isMenuOpen = (name) => address.options.menu === name;

actions({ "go-back": goBack });
