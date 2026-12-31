// The small parts every view shares (app.rs, view.rs, and crates/kiln-ui). Their looks are in css/widgets.css.

import { html } from "./html.js";

/** (With its whole address: browsers differ in what a relative one in a CSS variable is relative to) */
export const icon = (name) => html`<span class="icon" style="--shape:url(${new URL(`../icons/${name}.svg`, import.meta.url)})"></span>`;

/** A page of a document as it is printed; `scale` makes it small. js/views/reader.js puts its HTML in. */
export const printedPage = ({ id, look, size: [width, height] }, number, scale) => html`
  <div class="sheet ${look}" data-key="${id}:${number}" data-keep data-sheet="${id}:${number}" style="width:${width}px;height:${height}px;${scale && `transform:scale(${scale})`}"></div>`;

/** An icon that does something. `tip`: its tooltip, with its keys */
export const iconButton = (name, shape, does, { on, tip = name, look = "", disabled, opensMenu } = {}) => html`
  <button class="icon-button ${look} ${on && "on"}" data-do="${does}" data-tip="${tip}" aria-label="${name}" ${disabled && "disabled"} ${opensMenu && "data-opens-menu"} data-name="${name} button">${icon(shape)}</button>`;

/** look: primary, secondary, ghost or danger */
export const button = (words, does, look = "secondary", { shape, disabled } = {}) => html`
  <button class="button ${look}" data-do="${does}" ${disabled && "disabled"} data-name="${words} button">${shape && icon(shape)}${words}</button>`;

export const menuItem = (name, does, { shape, checked, key, mark } = {}) => html`
  <button class="menu-item" data-do="${does}" data-name="${name} menu item">
    ${checked != null && html`<span class="check">${checked && icon("check")}</span>`}${shape && icon(shape)}
    <span class="menu-words truncated">${name}</span>${mark}${key && html`<span class="key-hint">${key}</span>`}
  </button>`;

export const divider = html`<hr class="menu-divider">`;

export const toggle = (name, on, does) => html`
  <button class="toggle ${on && "on"}" role="switch" aria-checked="${on ? "true" : "false"}" data-do="${does}" data-name="${name} switch"><i></i></button>`;
