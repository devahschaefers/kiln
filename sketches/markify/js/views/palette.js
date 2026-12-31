// ⌘K: go to, play or queue anything, and every command (views/palette.rs). palette=<words> in the
// address opens it.

import { actions, run, when } from "../actions.js";
import { address, change, changeWhileTyping, go, whenArriving } from "../address.js";
import { draw, focusOn } from "../draw.js";
import { html } from "../html.js";
import { find, namesOf, placeAt } from "../library.js";
import { RECENT_SEARCHES } from "../../data/recent-searches.js";
import { addToQueue, playNext } from "../song-actions.js";
import { cover, icon, keyHint, marked } from "../widgets.js";
import { recentRow } from "./search.js";

/** Which row ↩ takes */
let at = 0;

const COMMANDS = [
  ["Play", "play-fill", "toggle-play", "space"], ["Next song", "next-fill", "next", "⌘→"], ["Previous song", "previous-fill", "previous", "⌘←"],
  ["Shuffle", "shuffle", "toggle-shuffle"], ["Repeat", "repeat", "step-repeat"], ["Queue", "list-music", "toggle-queue", "q"], ["Lyrics", "mic-vocal", "toggle-lyrics", "l"],
  ["Now Playing", "disc-3", "open-now-playing", "f"], ["New playlist", "plus", "new-playlist", "⌘N"], ["Undo", "undo-2", "undo", "⌘Z"], ["Sign out", "log-out", "ask-to-sign-out"],
].map(([title, shape, does, keys]) => ({ title, shape, does, keys }));

const PLACES = [["Home", "house", "home", "⌘1"], ["Search", "search", "search", "⌘F"], ["Library", "library", "library/playlists", "⌘3"], ["Liked Songs", "heart", "liked", "⌘L"], ["Set up playback", "monitor-speaker", "set-up"]]
  .map(([title, shape, page, keys]) => ({ title, shape, does: `go ${page}`, page, keys }));

function groupsFor(words) {
  if (!words) return groupsAtFirst();
  const found = find(words);
  const has = ({ title }) => title.toLowerCase().split(" ").some((word) => word.startsWith(words.toLowerCase()));
  const groups = [
    ["Playlists", found.playlists.map((one) => ({ title: one.name, subtitle: "Playlist", picture: one, does: `go playlist/${one.id}`, page: `playlist/${one.id}` }))],
    ["Albums", found.albums.map((one) => ({ title: one.name, subtitle: one.artist.name, picture: one, does: `go album/${one.id}`, page: `album/${one.id}` }))],
    ["Artists", found.artists.map((one) => ({ title: one.name, subtitle: "Artist", picture: one, round: true, does: `go artist/${one.id}`, page: `artist/${one.id}` }))],
    ["Your songs", found.songs.map((one) => ({ title: one.name, subtitle: namesOf(one.artists), picture: one.album, does: `play song:${one.id}`, page: `song:${one.id}` }))],
    ["Go to", PLACES.filter(has)],
    ["Commands", COMMANDS.filter(has)],
  ].map(([name, rows]) => [name, rows.slice(0, 3)]).filter(([, rows]) => rows.length);
  const starts = ({ title }) => title.toLowerCase().startsWith(words.toLowerCase());
  const best = groups.flatMap(([, rows]) => rows).find(starts) ?? groups[0]?.[1][0];
  let room = 9;
  const rest = groups.map(([name, rows]) => { const some = rows.filter((row) => row !== best).slice(0, room); room -= some.length; return [name, some]; }).filter(([, rows]) => rows.length);
  return [...(best ? [["Top result", [best]]] : []), ...rest, ["Spotify", [{ title: `Search Spotify for “${words}”`, shape: "search", does: `search-for ${words}`, isPlain: true }]]];
}

function groupsAtFirst() {
  const place = /^(album|playlist|artist|liked)/.test(address.page) && placeAt(address.page);
  const kind = address.page.split("/")[0];
  return [
    ...(place ? [[{ album: "This album", artist: "This artist" }[kind] ?? "This playlist", [
      { title: `Play next: ${place.name}`, shape: "list-start", does: `play-next ${place.page}`, keys: "⌥↩" },
      { title: `Add to queue: ${place.name}`, shape: "list-end", does: `add-to-queue ${place.page}`, keys: "⇧↩" },
    ]]] : []),
    ["Recent", RECENT_SEARCHES.search.slice(0, 3).map((page) => ({ ...recentRow(page), page }))],
    ["Commands", COMMANDS.slice(0, 3)],
  ];
}

export function palette() {
  const words = address.options.palette;
  if (words == null) return null;
  const groups = groupsFor(words.trim());
  const rows = groups.flatMap(([, list]) => list);
  at = Math.min(at, rows.length - 1);
  return html`
    <div class="scrim" data-do="dismiss-scrim">
      <div class="modal palette" data-name="⌘K">
        <label class="palette-field">${icon("search", 28)}<input class="palette-words" value="${words}" placeholder="Go to, play, queue…" spellcheck="false" autocomplete="off" aria-label="Go to, play, queue" data-name="⌘K field">${keyHint("esc")}</label>
        ${groups.map(([name, list]) => html`<div class="palette-label">${name}</div>${list.map((row) => {
          const i = rows.indexOf(row);
          return html`<button class="palette-row ${i === at && "at"}" data-do="take-palette-row ${i}" data-row="${i}" data-name="${row.title}">
            <span class="lead">${row.picture ? cover(row.picture, 28, { round: row.round }) : icon(row.shape, 15)}</span>
            <span class="title truncated">${row.isPlain ? row.title : marked(row.title, words.trim())}</span><span class="subtitle truncated">${row.subtitle}</span>${row.keys && keyHint(row.keys)}
          </button>`;
        })}`)}
      </div>
    </div>`;
}

const rowsNow = () => groupsFor((address.options.palette ?? "").trim()).flatMap(([, rows]) => rows);
export const isPaletteOpen = () => address.options.palette != null;
export function openPalette() { at = 0; focusOn(".palette-words"); change({ palette: "", menu: null, at: null }); }
whenArriving(() => { if (isPaletteOpen()) focusOn(".palette-words"); });

function take(i) {
  const row = rowsNow()[i];
  change({ palette: null });
  run(row.does);
}

/** The keys while it is open */
export function paletteKey(event) {
  const rows = rowsNow();
  if (event.key === "ArrowDown" || event.key === "ArrowUp") { at = (at + (event.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length; draw(); return true; }
  if (event.key !== "Enter") return false;
  const { page } = rows[at];
  if (page && (event.altKey || event.shiftKey)) { change({ palette: null }); (event.altKey ? playNext : addToQueue)(page); } else take(at);
  return true;
}

when("input", ".palette-words", (field) => { at = 0; changeWhileTyping({ palette: field.value }); });
when("mouseover", ".palette-row", (row) => { if (at !== +row.dataset.row) { at = +row.dataset.row; draw(); } });
actions({ "take-palette-row": (i) => take(+i), "search-for": (words) => go("search", { q: words }) });
