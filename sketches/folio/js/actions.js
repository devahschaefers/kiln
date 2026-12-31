// What a click does. An element says it in the markup, data-do="open marsh", and the view that draws
// it says what "open" is: actions({ open: (id) => … }). Of elements inside each other, the innermost
// wins. A click outside an open menu closes it (views/menus.js).

import { address, change } from "./address.js";

const known = {};

export const actions = (more) => Object.assign(known, more);

export function run(action, event, element) {
  const [name, ...rest] = action.split(" ");
  known[name](rest.join(" "), event, element);
}

/** when("input", ".find-field", (element, event) => …): events of the fields a view draws */
export function when(type, selector, task) {
  document.addEventListener(type, (event) => {
    const element = event.target.closest?.(selector);
    if (element) task(element, event);
  });
}

export function followClicks() {
  document.addEventListener("mousedown", (event) => {
    if (address.options.menu && !event.target.closest(".menu, .markup-card, .signature-menu, [data-opens-menu]")) change({ menu: null, at: null });
    // A button doesn't take the keys from the field being typed in, nor the selection from the text
    if (event.target.closest("button, .menu, .markup-card, .signature-menu") && !event.target.closest("input, textarea")) event.preventDefault();
  });
  document.addEventListener("click", (event) => {
    const element = event.target.closest("[data-do]");
    if (element && !element.disabled) run(element.dataset.do, event, element);
  });
  document.addEventListener("contextmenu", (event) => {
    if (!event.target.closest("input, textarea")) event.preventDefault();
  });
}
