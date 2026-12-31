// Dragging songs from a page onto a playlist in the sidebar, or onto the queue (src/song_drag.rs, and
// DragPreview in views/overlays.rs)

import { html } from "./html.js";
import { count, playlistWith } from "./library.js";
import { targetOfRow } from "./rows.js";
import { addToPlaylist, addToQueue, songsOf } from "./song-actions.js";
import { cover } from "./widgets.js";

/** The row pulled at and where it was taken hold of; once it moves, the songs' target and their picture */
let drag = null;

const FAR_ENOUGH = 5;
const ASIDE = 14;

/** Three covers at most, the first in front, and how many songs there are */
function preview(songs) {
  const albums = [...new Set(songs.map((song) => song.album))].slice(0, 3);
  const box = document.createElement("div");
  box.className = "dragged-songs";
  box.innerHTML = String(html`
    <span class="stack" style="--behind:${albums.length - 1}">${albums.map((album, i) => html`<span style="--place:${i}">${cover(album, 36)}</span>`)}${songs.length > 1 && html`<b>${songs.length}</b>`}</span>
    <span class="truncated">${songs.length > 1 ? count(songs.length, "song") : songs[0].name}</span>`);
  return box;
}

/** The playlist or the queue under the pointer, if songs can be put there */
function dropUnder(event) {
  const under = document.elementFromPoint(event.clientX, event.clientY);
  const row = under?.closest("#sidebar [data-do^='go playlist/']");
  if (row) return playlistWith(row.dataset.do.split("/")[1])?.editable ? row : null;
  return under?.closest(".queue");
}

function light(place) {
  document.querySelectorAll(".drop-here").forEach((lit) => lit !== place && lit.classList.remove("drop-here"));
  place?.classList.add("drop-here");
}

function end() {
  drag?.picture?.remove();
  light(null);
  drag = null;
}

export function followSongDrags() {
  document.addEventListener("pointerdown", (event) => {
    const row = event.target.closest(".song-row");
    if (row && !event.button && !event.target.closest("button")) drag = { number: Number(row.dataset.menu.split(":")[1]), x: event.clientX, y: event.clientY };
  });
  document.addEventListener("pointermove", (event) => {
    if (!drag || (!drag.picture && Math.hypot(event.clientX - drag.x, event.clientY - drag.y) < FAR_ENOUGH)) return;
    if (!drag.picture) {
      drag.target = targetOfRow(drag.number);
      drag.picture = preview(songsOf(drag.target));
      document.body.append(drag.picture);
    }
    drag.picture.style.transform = `translate(${event.clientX + ASIDE}px, ${event.clientY + ASIDE}px)`;
    light(dropUnder(event));
  });
  document.addEventListener("pointerup", (event) => {
    const { picture, target } = drag ?? {};
    const place = picture && dropUnder(event);
    end();
    if (place?.matches(".queue")) addToQueue(target);
    else if (place) addToPlaylist(place.dataset.do.split("/")[1], target);
  });
  document.addEventListener("pointercancel", end);
}
