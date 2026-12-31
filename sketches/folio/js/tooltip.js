// What a button is called, half a second after the pointer comes to rest on it: data-tip="Open  ⌘O".
// (kiln-ui's tooltip)

const tip = document.createElement("div");
tip.className = "tooltip";

let waiting = 0;
let named = null;

function hide() {
  clearTimeout(waiting);
  tip.remove();
}

export function followPointer() {
  document.addEventListener("mouseover", (event) => {
    const element = event.target.closest?.("[data-tip]");
    if (element === named) return;
    hide();
    named = element;
    if (element?.dataset.tip) waiting = setTimeout(() => show(element.dataset.tip, event), 500);
  });
  for (const type of ["mousedown", "keydown", "scroll", "hashchange"]) window.addEventListener(type, hide, true);
}

function show(name, { clientX, clientY }) {
  if (!named?.isConnected) return;
  tip.textContent = name;
  document.body.append(tip);
  tip.style.left = `${Math.min(clientX + 1, innerWidth - tip.offsetWidth - 4)}px`;
  tip.style.top = `${Math.min(clientY + 1, innerHeight - tip.offsetHeight - 4)}px`;
}
