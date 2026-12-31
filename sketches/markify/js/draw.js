// Drawing. A view is a function that gives the markup of one layer of index.html, from the address
// and the library. After any change call draw(): every view is asked again, and only what differs
// is changed on the page, so fields keep their text, the caret and the scrolling.
//
// In the markup:
//   data-key="…"   the same thing as the one with this key before, even if it moved
//   data-keep      what is inside belongs to someone else (the lyrics, which move by themselves): leave it

const layers = [];
const afterDrawing = [];

export function layer(id, view) { layers.push({ element: document.getElementById(id), view }); }

/** `task` runs after each drawing: to focus, scroll or measure what was drawn */
export function whenDrawn(task) { afterDrawing.push(task); }

/** After the next drawing, put the keys in the field that `selector` finds */
export function focusOn(selector) { toFocus = selector; }

let toFocus = null;

export function draw() {
  for (const { element, view } of layers) {
    const wanted = document.createElement("template");
    wanted.innerHTML = String(view() || "");
    matchChildren(element, wanted.content);
  }
  for (const task of afterDrawing) task();
  if (toFocus) putKeysIn(document.querySelector(toFocus));
  toFocus = null;
}

function putKeysIn(field) {
  // In a frame that nobody is using, leave the keys where they are
  if (!document.hasFocus()) return;
  field?.focus({ preventScroll: true });
  if (field instanceof HTMLInputElement) field.setSelectionRange(field.value.length, field.value.length);
  if (!field?.isContentEditable) return;
  getSelection().selectAllChildren(field);
  getSelection().collapseToEnd();
}

function matchChildren(parent, wantedParent) {
  let current = parent.firstChild;
  for (const wanted of [...wantedParent.childNodes]) {
    const key = keyOf(wanted);
    if (key && keyOf(current) !== key) {
      // Only among those not matched yet: a list may have the same thing twice
      let moved = current;
      while (moved && keyOf(moved) !== key) moved = moved.nextSibling;
      if (moved) parent.insertBefore(moved, current);
      if (moved) current = moved;
    }
    if (current && isSameThing(current, wanted)) {
      match(current, wanted);
      current = current.nextSibling;
    } else {
      parent.insertBefore(wanted, current);
    }
  }
  while (current) {
    const next = current.nextSibling;
    current.remove();
    current = next;
  }
}

function match(current, wanted) {
  if (current.nodeType !== Node.ELEMENT_NODE) {
    if (current.data !== wanted.data) current.data = wanted.data;
    return;
  }
  for (const { name } of [...current.attributes]) if (!wanted.hasAttribute(name)) current.removeAttribute(name);
  for (const { name, value } of wanted.attributes) {
    if (current.getAttribute(name) === value) continue;
    current.setAttribute(name, value);
    if (name === "value" && current.value !== value) current.value = value;   // once typed in, a field no longer follows its attribute
  }
  if (!wanted.hasAttribute("data-keep")) matchChildren(current, wanted);
}

const keyOf = (node) => node?.getAttribute?.("data-key") ?? null;
const isSameThing = (a, b) => a.nodeName === b.nodeName && keyOf(a) === keyOf(b);
