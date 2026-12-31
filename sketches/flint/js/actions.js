// What a click does. An element says it in the markup, data-do="open 3", and the view that draws it
// says what "open" is: actions({ open: (id) => … }). Of elements inside each other, the innermost wins.
// data-menu="conversation:3" opens that menu (views/menus.js) on a right-click.

import { address, change } from "./address.js";

const known = {};

export const actions = (more) => Object.assign(known, more);

export function run(action, event, element) {
  const [name, ...rest] = action.split(" ");
  known[name](rest.join(" "), event, element);
}

/** when("input", ".signature", (element, event) => …): events of the fields a view draws */
export function when(type, selector, task) {
  document.addEventListener(type, (event) => {
    const element = event.target.closest?.(selector);
    if (element) task(element, event);
  });
}

export function followClicks() {
  document.addEventListener("click", (event) => {
    const link = event.target.closest(".mail-html a, .editor a");
    if (link) event.preventDefault();   // mail's links lead nowhere here
    const element = event.target.closest("[data-do]");
    if (element && !element.disabled && !link) run(element.dataset.do, event, element);
  });
  document.addEventListener("contextmenu", (event) => {
    const element = event.target.closest("[data-menu]");
    if (event.target.closest("input, textarea, [contenteditable]")) return;
    event.preventDefault();
    if (element) change({ menu: element.dataset.menu, at: `${event.clientX},${event.clientY}` });
    else if (address.options.menu) change({ menu: null, at: null });
  });
  // A button of a letter being written doesn't take the keys from its text
  document.addEventListener("mousedown", (event) => {
    if (event.target.closest(".composer-card, .reply-card, .insert-menu") && !event.target.closest("input, [contenteditable]")) event.preventDefault();
  });
}
