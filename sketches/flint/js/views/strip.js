// The icons beside the page: filter by account, search, compose (views/root.rs)

import { actions } from "../actions.js";
import { address, change, go, here } from "../address.js";
import { html } from "../html.js";
import { accounts } from "../mailbox.js";
import { accountDot, checkMark, icon, isMenuOpen, popoverItem } from "../widgets.js";

export function strip() {
  const filterOpen = isMenuOpen("filter");
  return html`
    <button class="strip-button ${filterOpen && "on"}" data-do="toggle-menu filter" aria-label="Filter" data-name="Filter button">
      ${icon("filter")}${address.options.account && html`<span class="marker"></span>`}
    </button>
    ${filterOpen && filterMenu()}
    <button class="strip-button ${address.options.search != null && "on"}" data-do="open-search" aria-label="Search" data-name="Search button">${icon("search")}</button>
    <button class="strip-button" data-do="compose" aria-label="Compose" data-name="Compose button">${icon("compose")}</button>`;
}

const filterMenu = () => html`
  <div class="popover filter-menu" data-name="Filter menu">
    <div class="popover-label">Filter</div>
    ${accountItems([null, ...accounts])}
  </div>`;

/** "All accounts" (null) and each account, with a check at the one shown */
export function accountItems(choices) {
  return choices.map((account) => {
    const chosen = (address.options.account ?? null) === (account?.id ?? null);
    return popoverItem(account?.address ?? "All accounts", `show-account ${account?.id ?? ""}`, { on: chosen, before: accountDot(account), after: chosen && checkMark });
  });
}

actions({
  compose: () => go("compose", { from: here() }),
  "toggle-menu": (name) => change({ menu: isMenuOpen(name) ? null : name }),
  "close-menu": () => change({ menu: null, at: null }),
  "show-account": (id) => change({ menu: null, account: id || null }),
});
