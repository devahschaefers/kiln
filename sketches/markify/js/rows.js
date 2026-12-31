// Lists of songs (track_row in hearth/src/music.rs, and selection.rs): rows that can be selected,
// played, queued. The rows selected are in the address: rows=2-5,8. The last one picked is the cursor.

import { actions, when } from "./actions.js";
import { address, change } from "./address.js";
import { html } from "./html.js";
import { clock } from "./library.js";
import { numbersIn, rangesOf } from "./number-ranges.js";
import { isPlaying, play, player, playOrPause } from "./player.js";
import { cover, glyphButton, icon, marked } from "./widgets.js";

/** The list on this page: its songs, and the page they are played from */
let listed = { songs: [], from: null };
export const songsOnPage = () => listed.songs;
export const noSongsOnPage = () => { listed = { songs: [], from: null }; };

/**
 * Rows of `songs`.
 *   from      what plays on when one is played: "album/fever"
 *   lead      "number" or "art"      compact   lower rows, artists only where they differ from `by`
 *   hasAlbum  with a column for it   words     what was searched for, marked
 */
export function songRows(songs, { from, lead = "art", compact, by, hasAlbum, words, cursorAtFirst } = {}) {
  listed = { songs, from };
  const picked = selection();
  return html`<div class="song-rows ${compact && "compact"}" data-name="Songs" ${hasAlbum && "data-album"}>
    ${songs.map((song, i) => row(song, i, { lead, compact, by, hasAlbum, words, picked, isAt: picked.size ? false : cursorAtFirst && i === 0 }))}</div>`;
}

function row(song, i, { lead, compact, by, hasAlbum, words, picked, isAt }) {
  const isCurrent = isPlaying(song);
  const number = i + 1;
  const isPicked = picked.has(number);
  const isMany = picked.size > 1;
  const others = compact && by ? song.artists.filter((artist) => artist !== by) : song.artists;
  const looks = [
    isCurrent && "current", isCurrent && player.playing && "playing", isMany && isPicked && "among",
    isMany && isPicked && picked.has(number - 1) && "joined-above", isMany && isPicked && picked.has(number + 1) && "joined-below",
    (isAt || (isPicked && number === cursor())) && "at", !song.playable && "gone",
  ].filter(Boolean).join(" ");
  const artists = others.map((artist, n) => html`${n > 0 && ", "}<a class="link" data-do="go artist/${artist.id}" data-name="Artist link">${marked(artist.name, words)}</a>`);
  return html`
    <div class="song-row ${looks}" data-key="${song.id}" data-name="Song row" data-do="pick-row ${number}" data-twice="play-row ${number}" data-menu="row:${number}" ${!song.playable && html`data-tip="Not available in your country"`}>
      <span class="lead" data-lead="${lead}" data-do="play-row ${number}" data-name="Play from here">
        ${lead === "art" ? cover(song.album, 40) : html`<span class="number">${lead === "number" && by ? song.number : number}</span>`}
        <span class="over">${isCurrent && player.playing ? html`<span class="bars"><i></i><i></i><i></i></span>` : ""}${icon(isCurrent && player.playing ? "pause-fill" : "play-fill")}</span>
      </span>
      <span class="text">
        <span class="title"><span class="truncated" data-name="Song title">${marked(song.name, words)}</span>${song.explicit && html`<span class="explicit">E</span>`}
          ${compact && others.length > 0 && html`<span class="with truncated">with ${artists}</span>`}</span>
        ${!compact && html`<span class="artists truncated">${artists}</span>`}
      </span>
      ${hasAlbum && html`<span class="album truncated"><a class="link" data-do="go album/${song.album.id}" data-name="Album link">${marked(song.album.name, words)}</a></span>`}
      <span class="trail">${song.playable
        ? html`<span class="verbs">${glyphButton("Play next  ⌥↩", "list-start", `play-next song:${song.id}`)}${glyphButton("Add to queue  ⇧↩", "list-end", `add-to-queue song:${song.id}`)}</span>
          <span class="time">${clock(song.ms)}</span>`
        : html`<span class="why">Not available</span><span class="time">${clock(song.ms)}</span>`}</span>
    </div>`;
}

// Selecting

/** The numbers of the rows selected, counted from 1. The address may name some the list hasn't. */
const selection = () => new Set(numbersIn(address.options.rows).filter((number) => listed.songs[number - 1]));

let cursorRow = null;
let anchorRow = null;
/** The row the keys act on, counted from 1 */
export function cursor() {
  const picked = selection();
  return picked.has(cursorRow) ? cursorRow : [...picked].at(-1) ?? null;
}

export const selectedSongs = () => [...selection()].sort((a, b) => a - b).map((i) => listed.songs[i - 1]).filter(Boolean);
export const isManySelected = () => selection().size > 1;
export const isAnySelected = () => selection().size > 0;

function select(numbers, at) {
  cursorRow = at;
  change({ rows: rangesOf([...new Set(numbers)].sort((a, b) => a - b)) || null });
}

export function selectRow(number) {
  anchorRow = number;
  select([number], number);
  showCursor();
}
const showCursor = () => document.querySelector(".song-row.at")?.scrollIntoView({ block: "nearest" });

const between = (a, b) => Array.from({ length: Math.abs(a - b) + 1 }, (_, i) => Math.min(a, b) + i);

export const selectAll = () => listed.songs.length && select(between(1, listed.songs.length), 1);
export const clearSelection = () => change({ rows: null });

/** Up and down with the keys; `extend` takes the rows in between along */
export function moveCursor(step, extend) {
  if (!listed.songs.length) return;
  const from = cursor();
  const to = from == null ? 1 : Math.min(Math.max(from + step, 1), listed.songs.length);
  if (!extend) anchorRow = to;
  select(extend ? between(anchorRow ?? from ?? to, to) : [to], to);
  showCursor();
}

export function playRow(number) {
  const song = listed.songs[number - 1];
  if (!song?.playable) return;
  if (isPlaying(song)) return playOrPause();
  play(listed.from, { songs: listed.songs, place: number - 1 });
}

actions({
  "pick-row"(number, event) {
    const n = Number(number);
    const picked = selection();
    if (event.shiftKey) return select(between(anchorRow ?? cursor() ?? n, n), n);
    anchorRow = n;
    if (event.metaKey || event.ctrlKey) return select(picked.has(n) ? [...picked].filter((i) => i !== n) : [...picked, n], n);
    if (event.detail < 2) select([n], n);
  },
  "play-row": (number) => playRow(Number(number)),
  "clear-selection": clearSelection,
});

/** The songs a row's menu and a pull at it are about: all the selected ones, if it is one of them */
export const targetOfRow = (number) => (isAmongSelected(number) ? "selection" : `song:${listed.songs[number - 1]?.id}`);
/** The same as numbers of rows: "2-5,8" */
export const rowsWith = (number) => (isAmongSelected(number) ? address.options.rows : String(number));
const isAmongSelected = (number) => isManySelected() && selection().has(number);

/** A right-click takes a row that isn't selected yet */
when("contextmenu", ".song-row", (row) => {
  const number = Number(row.dataset.menu.split(":")[1]);
  if (!selection().has(number)) selectRow(number);
});
