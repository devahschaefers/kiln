// What a click does. An element says it in the markup, data-do="play-next fever/2", and the view that
// draws it says what "play-next" is: actions({ "play-next": (id) => … }). Of elements inside each
// other, the innermost wins. data-twice="…" is the same for a double click.
// data-menu="song:fever/2" opens that menu (views/menus.js) on a right-click.

import { address, change } from "./address.js";

const known = {};

export const actions = (more) => Object.assign(known, more);

export function run(action, event, element) {
  const [name, ...rest] = action.split(" ");
  known[name](rest.join(" "), event, element);
}

/** when("input", ".search-field", (element, event) => …): events of the fields a view draws */
export function when(type, selector, task) {
  document.addEventListener(type, (event) => {
    const element = event.target.closest?.(selector);
    if (element) task(element, event);
  });
}

export function followClicks() {
  document.addEventListener("click", (event) => {
    const element = event.target.closest("[data-do]");
    if (element && !element.disabled) run(element.dataset.do, event, element);
  });
  document.addEventListener("dblclick", (event) => {
    const element = event.target.closest("[data-twice], [data-do]");
    if (element?.dataset.twice) run(element.dataset.twice, event, element);
  });
  document.addEventListener("contextmenu", (event) => {
    if (event.target.closest("input")) return;
    event.preventDefault();
    const element = event.target.closest("[data-menu]");
    if (element) change({ menu: element.dataset.menu, at: `${event.clientX},${event.clientY}` });
    else if (address.options.menu) change({ menu: null, at: null });
  });
}
