// What every page has: the wash of its cover's colour, the arrows and the small header at the top,
// and the fades (wash.rs, and render_page_nav in views/root.rs)

import { actions } from "../actions.js";
import { address, goBack, goForward, isCovered, trail, whenArriving } from "../address.js";
import { tintOf } from "../colour.js";
import { whenDrawn } from "../draw.js";
import { html } from "../html.js";
import { albumWith, artistWith, library, playlistWith } from "../library.js";
import { isPlayingFrom, player } from "../player.js";
import { isManySelected, selectedSongs } from "../rows.js";
import { count, length } from "../library.js";
import { cover, keyHint, pillIcon, playButton } from "../widgets.js";

/** Of a page that is a collection: its name, its picture, and the colour behind it */
export function collectionOf(page) {
  const [kind, id] = page.split(/\/(.*)/s);
  if (kind === "liked") return { name: "Liked Songs", picture: "liked", colour: library().liked[0]?.album.cover.main };
  const thing = { album: albumWith, playlist: playlistWith, artist: artistWith, "liked-by": artistWith }[kind]?.(id);
  if (!thing) return null;
  return { name: kind === "liked-by" ? `Liked songs by ${thing.name}` : thing.name, picture: thing, colour: thing.cover?.main, round: kind === "artist" || kind === "liked-by" };
}

export function wash() {
  const colour = collectionOf(address.page)?.colour;
  return colour && html`<div class="wash" data-key="${colour}" style="--top:${tintOf(colour).top}"></div>`;
}

const arrow = (name, tip, shape, does, isOff) => html`
  <button class="page-arrow" data-do="${does}" data-tip="${tip}" aria-label="${name}" data-name="${name} button" ${isOff && "disabled"}><span class="icon" style="--shape:url(${new URL(`../../icons/${shape}.svg`, import.meta.url)})"></span></button>`;

export function overPage() {
  if (isCovered()) return null;
  const collection = collectionOf(address.page);
  const hasArrows = trail.back.length > 0 || trail.forward.length > 0;
  const isOn = isPlayingFrom(address.page) && player.playing;
  return html`
    <div class="page-fade-top"></div>
    <div class="page-fade-bottom"></div>
    <div class="page-arrows">
      ${hasArrows && arrow("Back", "Back  ⌘[", "chevron-left", "go-back", !trail.back.length)}
      ${trail.forward.length > 0 && arrow("Forward", "Forward  ⌘]", "chevron-right", "go-forward")}
      ${collection && html`<div class="mini-header" data-name="Small header">${playButton(`play-or-pause ${address.page}`, 26, isOn)}${cover(collection.picture, 24, { round: collection.round })}<span class="name truncated">${collection.name}</span></div>`}
    </div>
    ${isManySelected() && selectionBar()}`;
}

/** What is selected, when it is more than one row (render_selection_bar in overlays.rs) */
function selectionBar() {
  const songs = selectedSongs();
  return html`
    <div class="pill selection-bar" data-name="Selection bar">
      <span class="summary">${count(songs.length, "song")} · ${length(songs)}</span>
      <span class="with-key first">${pillIcon("Play next  ⌥↩", "list-start", "play-next selection")}${keyHint("⌥↩")}</span>
      <span class="with-key">${pillIcon("Add to queue  ⇧↩", "list-end", "add-to-queue selection")}${keyHint("⇧↩")}</span>
      <button data-do="clear-selection" data-tip="Clear selection" data-name="Clear selection">${keyHint("esc")}</button>
    </div>`;
}

actions({ "go-back": goBack, "go-forward": goForward });

// Scrolling: a page comes back where it was left

const scroller = document.getElementById("page");
let arrived = true;
whenArriving(() => { arrived = true; });
whenDrawn(() => {
  if (!arrived) return;
  arrived = false;
  scroller.scrollTop = Number(address.options.scroll ?? 0);
  followScroll();
});

function followScroll() {
  const top = scroller.scrollTop;
  document.getElementById("over-page").style.setProperty("--scrolled", top);
  document.getElementById("wash").style.transform = `translateY(${-Math.max(top, 0)}px)`;
}
scroller.addEventListener("scroll", followScroll, { passive: true });
