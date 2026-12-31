// Walking the cards of a page with the keys (step_card and walk in views/pages.rs): what the page has
// is asked of the page itself. On search and an artist's page the cards follow the songs, or go before them.

import { isPage, whenArriving } from "./address.js";
import { whenDrawn } from "./draw.js";
import { clearSelection, cursor, moveCursor, selectRow, songsOnPage } from "./rows.js";

const CARDS = ".card, .tile, .library-row, .recent-row, .liked-songs-card";

/** Which card the keys are on, counted from 0 over those in sight */
let at = null;
whenArriving(() => { at = null; });

/** Without those a shelf cuts off */
const cards = () => [...document.querySelectorAll(`#page :is(${CARDS})`)].filter((card) => card.offsetTop < card.parentElement.offsetTop + card.parentElement.clientHeight || !card.matches(".card"));

const mark = () => { if (at != null) cards()[at]?.classList.add("at"); };
whenDrawn(mark);

const isAmongSongs = () => isPage("search") || isPage("library-search") || isPage("artist");

/** The card the keys are on, if they aren't on a song; and what it leads to: "album/fever", "song:fever/2" */
export function keyedCard() {
  if (cursor() || at == null) return null;
  return cards()[at] ?? null;
}
export const targetOf = (card) => card.dataset.key ?? card.dataset.do.split(" ")[1];

export function pickCard(i) {
  at = i;
  document.querySelectorAll("#page .at").forEach((other) => other.matches(CARDS) && other.classList.remove("at"));
  mark();
  cards()[i]?.scrollIntoView({ block: "nearest" });
}
export const forgetCard = () => { at = null; };

/** Up or down over songs and cards, one after the other */
export function step(delta) {
  const songs = songsOnPage().length, all = cards();
  if (!songs) return all.length && pickCard(at == null ? 0 : within(at + delta, 0, all.length - 1));
  if (!isAmongSongs()) return moveCursor(delta);
  const above = isPage("artist") && all[0]?.matches(".liked-songs-card") ? 1 : 0;
  const row = cursor(), card = row ? null : at;
  if (card != null) {
    const next = card + delta;
    if (card < above ? next >= above : next < above) return toRow(card < above ? 1 : songs);
    return pickCard(card < above ? within(next, 0, above - 1) : within(next, above, all.length - 1));
  }
  if (!row && above && delta > 0) return toCard(0);
  if (row === songs && delta > 0 && all.length > above) return toCard(above);
  if (row === 1 && delta < 0 && above) return toCard(above - 1);
  moveCursor(delta);
}

const within = (n, least, most) => Math.min(Math.max(n, least), most);
function toRow(number) { at = null; selectRow(number); }
function toCard(i) { clearSelection(); pickCard(i); }
