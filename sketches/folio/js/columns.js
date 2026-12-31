// How wide the panels beside the pages are (ask.rs, fit_columns). The pages keep room to be read:
// in a narrow window first the Ask panel gets narrower, then the sidebar goes.

import { address } from "./address.js";

const PAGES_COMFORTABLE = 320, PAGES_LEAST = 240, ASK_LEAST = 260;
const LIMITS = { sidebar: [180, 480], ask: [300, 760] };
const widths = { sidebar: 232, ask: 384 };

export function setWidth(panel, width) {
  const [least, most] = LIMITS[panel];
  widths[panel] = Math.min(most, Math.max(least, width));
}

export function columns() {
  const { sidebar, ask } = address.options;
  const side = sidebar ? widths.sidebar : 0;
  const askBeside = (side) => (ask ? Math.min(widths.ask, Math.max(LIMITS.ask[0], innerWidth - side - PAGES_COMFORTABLE), Math.max(ASK_LEAST, innerWidth - side - PAGES_LEAST)) : 0);
  if (side && innerWidth - side - askBeside(side) < PAGES_LEAST) return ask ? { sidebar: 0, ask: askBeside(0) } : { sidebar: Math.max(180, Math.min(side, innerWidth - PAGES_LEAST)), ask: 0 };
  return { sidebar: side, ask: askBeside(side) };
}
