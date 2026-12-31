// The queue beside the page: what plays, what was queued, what comes next (render_queue in views/root.rs)

import { actions } from "../actions.js";
import { address, change, isCovered } from "../address.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { clock, namesOf, placeAt } from "../library.js";
import * as playing from "../player.js";
import { player } from "../player.js";
import { done, justQueued } from "../song-actions.js";
import { cover, glyphButton, sectionRow, textAction, transportButton } from "../widgets.js";

/** The rows picked: "queued:0", "upcoming:3" */
let picked = null;

export function queuePanel() {
  document.body.classList.toggle("queue-open", player.isQueueOpen && !isCovered());
  if (!player.isQueueOpen || isCovered()) return null;
  const { song, queued, context } = player;
  const place = context && placeAt(context);
  const isAlbum = context?.startsWith("album/");
  const rest = playing.upcoming().slice(0, 60);
  const after = playing.autoplay();
  return html`
    <div class="queue" data-name="Queue">
      <div class="queue-head"><h1 class="page-title" data-name="Queue title">Queue</h1>${transportButton("Close  Q", "x", "toggle-queue", { box: 28 })}</div>
      ${song && html`${sectionRow("Now playing")}${row(song, "now", 0, { isNow: true })}`}
      ${queued.length > 0 && html`${sectionRow("Next in queue", textAction("Clear", "clear-queue"))}${queued.map((one, i) => row(one, "queued", i))}`}
      ${rest.length > 0 && html`${sectionRow(place ? `Next from ${place.name}` : "Next up")}${rest.map((one, i) => row(one, "upcoming", i, { isCompact: isAlbum }))}`}
      ${after.length > 0 && html`${sectionRow("Autoplay")}${after.map((one, i) => row(one, "autoplay", i))}`}
      ${!song && !queued.length && html`<div class="queue-empty">Nothing playing</div>`}
    </div>
    <div class="queue-fade"></div>`;
}

function row(song, list, i, { isNow, isCompact } = {}) {
  const others = song.artists.filter((artist) => artist !== song.album.artist);
  const at = `${list}:${i}`;
  const canRemove = list === "queued" || list === "upcoming";
  return html`
    <div class="queue-row ${isCompact && "compact"} ${isNow && "current"} ${picked === at && "at"} ${list === "queued" && justQueued.includes(song) && "just-put"}" data-key="${at}:${song.id}"
      data-name="Queue row" data-do="pick-queued ${at}" data-twice="play-queued ${at}" data-menu="queued:${at}" ${list === "queued" && html`data-moves="${i}"`}>
      ${!isCompact && cover(song.album, 40)}
      <span class="text">
        <span class="title"><span class="truncated">${song.name}</span>${isCompact && others.length > 0 && html`<span class="artists truncated">with ${namesOf(others)}</span>`}</span>
        ${!isCompact && html`<span class="artists truncated">${namesOf(song.artists)}</span>`}
      </span>
      <span class="time">${clock(song.ms)}</span>
      ${canRemove && glyphButton("Remove  ⌫", "x", `remove-queued ${at}`, { box: 36 })}
    </div>`;
}

export const pickedInQueue = () => picked;
export const forgetPicked = () => { picked = null; };

export function songQueuedAt(at) {
  const [list, i] = at.split(":");
  return { now: () => player.song, queued: () => player.queued[i], upcoming: () => playing.upcoming()[i], autoplay: () => playing.autoplay()[i] }[list]();
}

export function playQueued(at) {
  const [list, i] = at.split(":");
  picked = null;
  ({ now: () => playing.playOrPause(), queued: () => playing.skipToQueued(+i), upcoming: () => playing.skipToUpcoming(+i), autoplay: () => playing.playAutoplay(+i) })[list]();
}

/** Take a song out; `where` "top" or "bottom" puts it back there */
export function moveQueued(at, where) {
  const [list, i] = at.split(":");
  const song = songQueuedAt(at);
  const restore = playing.rememberQueue();
  if (list === "queued") player.queued = player.queued.filter((_, n) => n !== +i);
  if (list === "upcoming") player.order = player.order.filter((_, n) => n !== player.place + 1 + +i);
  if (where === "top") playing.putNext([song]);
  if (where === "bottom") playing.putLast([song]);
  picked = null;
  if (address.options.menu) change({ menu: null, at: null });
  where ? change({}) : done("Removed from queue", restore);
}

actions({
  "pick-queued": (at) => { picked = at; draw(); },
  "play-queued": (at) => { if (address.options.menu) change({ menu: null, at: null }); playQueued(at); },
  "remove-queued": (at) => moveQueued(at),
  "move-queued": (rest) => { const [where, at] = rest.split(" "); moveQueued(at, where); },
  "clear-queue"() {
    const restore = playing.rememberQueue();
    player.queued = [];
    if (address.options.menu) change({ menu: null, at: null });
    done("Queue cleared", restore);
  },
});

// Pulling a queued row up or down

export function followQueueDrags() {
  let from = null, to = null, startY = 0;
  document.addEventListener("pointerdown", (event) => {
    const row = event.target.closest("[data-moves]");
    if (!row || event.button || event.target.closest("button")) return;
    from = Number(row.dataset.moves);
    to = null;
    startY = event.clientY;
  });
  document.addEventListener("pointermove", (event) => {
    if (from == null || Math.abs(event.clientY - startY) < 5) return;
    const rows = [...document.querySelectorAll("[data-moves]")];
    to = rows.filter((row) => { const { top, height } = row.getBoundingClientRect(); return event.clientY > top + height / 2; }).length;
    rows.forEach((row, i) => { row.classList.toggle("drop-above", i === to); row.classList.toggle("drop-below", to === rows.length && i === to - 1); });
  });
  document.addEventListener("pointerup", () => {
    if (from != null && to != null) {
      const [song] = player.queued.splice(from, 1);
      player.queued.splice(to > from ? to - 1 : to, 0, song);
      picked = null;
      change({});
    }
    from = null;
  });
}
