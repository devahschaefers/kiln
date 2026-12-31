// The queue beside the page: what plays, what was queued, what comes next (render_queue in views/root.rs)

import { actions } from "../actions.js";
import { change, isCovered } from "../address.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { clock, namesOf, placeAt } from "../library.js";
import * as playing from "../player.js";
import { player } from "../player.js";
import { closingMenu, justQueued, queueDone } from "../song-actions.js";
import { cover, glyphButton, sectionRow, textAction, transportButton } from "../widgets.js";

/** The row picked, counted over all that comes next (nextSongs in player.js) */
let picked = null;
/** Whether the keys walk this list or the page's */
let hasKeys = false;

export function queuePanel() {
  document.body.classList.toggle("queue-open", player.isQueueOpen && !isCovered());
  if (!player.isQueueOpen || isCovered()) return null;
  const { song, context } = player;
  const all = playing.nextSongs();
  const byHand = player.queued.length, end = playing.movable();
  const isAlbum = context?.startsWith("album/") && all.slice(byHand, end).every((one) => one.album === all[byHand].album);
  const rows = (from, to, options) => all.slice(from, to).map((one, i) => row(one, from + i, options));
  return html`
    <div class="queue" data-name="Queue">
      <div class="queue-head"><h1 class="page-title" data-name="Queue title">Queue</h1>${transportButton("Close", "x", "toggle-queue", { box: 28 })}</div>
      ${song && html`${sectionRow("Now playing")}${row(song, null)}`}
      ${byHand > 0 && html`${sectionRow("Next in queue", textAction("Clear", "clear-queue"))}${rows(0, byHand)}`}
      ${end > byHand && html`${sectionRow(`Next from ${nameOfContext(context)}`)}${rows(byHand, end, { isCompact: isAlbum })}`}
      ${all.length > end && html`${sectionRow("Autoplay")}${rows(end)}`}
      ${!song && !byHand && html`<div class="queue-empty">Nothing playing</div>`}
    </div>
    <div class="queue-fade"></div>`;
}

/** What the songs come from; without a name if it is no more, as a playlist that was deleted */
const nameOfContext = (context) => (context ? placeAt(context)?.name ?? `this ${context.split("/")[0]}` : "your selection");

/** The song at `i` of what comes next, or the one that plays */
function row(song, i, { isCompact } = {}) {
  const others = song.artists.filter((artist) => artist !== song.album.artist);
  const isNext = i != null, canMove = isNext && i < playing.movable();
  const does = isNext && html`data-do="pick-queued ${i}" data-twice="play-queued ${i}" data-menu="queued:${i}" ${canMove && "data-moves"}`;
  return html`
    <div class="queue-row ${isCompact && "compact"} ${!isNext && "current"} ${isNext && picked === i && "at"} ${isNext && i < player.queued.length && justQueued.includes(song) && "just-put"}" data-key="${isNext ? `${i}:` : "now:"}${song.id}"
      data-name="Queue row" ${does}>
      ${!isCompact && cover(song.album, 40)}
      <span class="text">
        <span class="title"><span class="truncated">${song.name}</span>${isCompact && others.length > 0 && html`<span class="artists truncated">with ${namesOf(others)}</span>`}</span>
        ${!isCompact && html`<span class="artists truncated">${namesOf(song.artists)}</span>`}
      </span>
      <span class="time">${clock(song.ms)}</span>
      ${canMove && glyphButton("Remove  ⌫", "x", `remove-queued ${i}`, { box: 36 })}
    </div>`;
}

// The keys in it

export const isInQueue = () => player.isQueueOpen && hasKeys;
export const leaveQueue = () => { hasKeys = false; };
export function enterQueue() {
  player.isQueueOpen = true;
  hasKeys = true;
  if (picked == null || picked >= playing.movable()) picked = playing.movable() ? 0 : null;
}
export const pickedInQueue = () => (picked < playing.movable() ? picked : null);

export function pickInQueue(i) {
  picked = playing.movable() ? Math.min(Math.max(i, 0), playing.movable() - 1) : null;
  draw();
  document.querySelector(".queue-row.at")?.scrollIntoView({ block: "nearest" });
}

export function playQueued(i) {
  picked = null;
  playing.skipTo(i);
}

export function removeQueued(i) {
  playing.removeFromQueue(i);
  if (picked != null) pickInQueue(Math.min(picked, playing.movable() - 1));
  queueDone("Removed from queue");
}

/** `where`: "top", "end" (of what was queued by hand), or a place among all that comes next */
export function moveQueued(i, where) {
  if (where === "top") { picked = playing.moveToTop(i); return queueDone("Moved to the top of the queue"); }
  if (where === "end") { picked = playing.moveToEndOfQueued(i); return queueDone("Moved to the end of Next in queue"); }
  const to = Math.min(Math.max(where, 0), playing.movable() - 1);
  if (to === i) return;
  playing.moveInQueue(i, to);
  pickInQueue(to);
  change();
}

actions({
  "enter-queue": () => { enterQueue(); change(); },
  "pick-queued": (i) => { hasKeys = true; picked = Number(i); draw(); },
  "play-queued": closingMenu((i) => playQueued(Number(i))),
  "remove-queued": closingMenu((i) => removeQueued(Number(i))),
  "move-queued": closingMenu((rest) => { const [where, i] = rest.split(" "); moveQueued(Number(i), where); }),
  "clear-queue": closingMenu(() => {
    playing.clearQueued();
    picked = null;
    queueDone("Queue cleared");
  }),
});

// Pulling a row up or down

export function followQueueDrags() {
  let from = null, to = null, startY = 0;
  const rows = () => [...document.querySelectorAll("[data-moves]")];
  document.addEventListener("pointerdown", (event) => {
    const row = event.target.closest("[data-moves]");
    if (!row || event.button || event.target.closest("button")) return;
    from = rows().indexOf(row);
    to = null;
    startY = event.clientY;
  });
  document.addEventListener("pointermove", (event) => {
    if (from == null || Math.abs(event.clientY - startY) < 5) return;
    to = rows().filter((row) => { const { top, height } = row.getBoundingClientRect(); return event.clientY > top + height / 2; }).length;
    rows().forEach((row, i, all) => { row.classList.toggle("drop-above", i === to); row.classList.toggle("drop-below", to === all.length && i === to - 1); });
  });
  document.addEventListener("pointerup", () => {
    const [start, end] = [from, to > from ? to - 1 : to];
    from = null;
    if (start != null && to != null) moveQueued(start, end);
  });
}
