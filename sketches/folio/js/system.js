// Whose computer this is. On a Mac the window has its three lights and keys are written ⌥⌘S; on Linux
// they are written Ctrl+Alt+S (keys.rs). `system=mac` or `system=linux` in the address decides, or
// else the computer itself.

import { address } from "./address.js";

export const isMac = () => (address.options.system ?? (/Mac|iPhone|iPad/.test(navigator.platform) ? "mac" : "linux")) === "mac";

/** Keys as this system writes them: keys("alt cmd S") is ⌥⌘S or Ctrl+Alt+S */
export function keys(names) {
  const parts = names.split(" ");
  const key = parts.pop();
  if (isMac()) return ["ctrl", "alt", "shift", "cmd"].filter((name) => parts.includes(name)).map((name) => ({ ctrl: "⌃", alt: "⌥", shift: "⇧", cmd: "⌘" })[name]).join("") + key;
  return [...["cmd", "ctrl", "alt", "shift"].filter((name) => parts.includes(name)).map((name) => ({ cmd: "Ctrl", ctrl: "Ctrl", alt: "Alt", shift: "Shift" })[name]), { "↩": "Enter", "−": "-" }[key] ?? key].join("+");
}

/** 100% shows a point as a pixel on a Mac, and as 96/72 of one elsewhere (viewer.rs, BASE_ZOOM) */
export const actualSize = () => (isMac() ? 1 : 96 / 72);
