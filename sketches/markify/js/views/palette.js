// ⌘K: go to, play or queue anything, and every command (views/palette.rs). palette=<words> in the
// address opens it. How a title is found: js/fuzzy.js.

import { isSignedIn } from "../account.js";
import { actions, run, when } from "../actions.js";
import { address, change, changeWhileTyping, isPage, nameInPage, whenArriving } from "../address.js";
import { draw, focusOn } from "../draw.js";
import { fuzzyMatch, piecesOf } from "../fuzzy.js";
import { html } from "../html.js";
import { describe, find, isLiked, library, namesOf, placeAt, playlistWith } from "../library.js";
import { canUndoQueue, nextSongs, player } from "../player.js";
import { isAnySelected, isManySelected, selectedSongs } from "../rows.js";
import { addToQueue, playNext } from "../song-actions.js";
import { cover, icon, keyHint } from "../widgets.js";
import { isInQueue, pickedInQueue } from "./queue.js";

/** How many rows at most, and of one kind below the best one */
const MOST = 10;
const MOST_OF_A_KIND = 3;
/** The kinds of rows, in the order their groups are in */
const GROUPS = { playlist: "Playlists", album: "Albums", artist: "Artists", song: "Your songs", page: "Go to", command: "Commands" };

/** Which row ↩ takes */
let at = 0;

// A row: its `kind`, `title`, `subtitle`, a `shape` or a `picture`, the action it `does`, a hint of the `keys`,
// and the `target` that ⌥↩ and ⇧↩ put in the queue

const command = (title, shape, does, keys) => ({ kind: "command", title, shape, does, keys });

function commands() {
  const { song, playing, shuffle, repeat, isQueueOpen, queued, volume, muted } = player;
  const isOverLyrics = address.page === "lyrics";
  const own = isPage("playlist") && playlistWith(nameInPage())?.own && playlistWith(nameInPage());
  const isSilent = muted || volume === 0;
  return [
    command(playing ? "Pause" : "Play", playing ? "pause-fill" : "play-fill", "toggle-play", "space"),
    command("Next song", "next-fill", "next", "⌘→"),
    command("Previous song", "previous-fill", "previous", "⌘←"),
    command(shuffle ? "Turn shuffle off" : "Turn shuffle on", "shuffle", "toggle-shuffle"),
    command({ off: "Repeat all", all: "Repeat this song", one: "Turn repeat off" }[repeat], "repeat", "step-repeat"),
    command(isQueueOpen ? "Hide queue" : "Show queue", "list-music", isQueueOpen ? "toggle-queue" : "enter-queue", "q"),
    queued.length > 0 && command("Clear queue", "x", "clear-queue"),
    song && command("Go to the playing song", "disc-3", `reveal ${song.id}`, "⌘J"),
    song && command(isLiked(song) ? "Remove playing song from Liked Songs" : "Save playing song to Liked Songs", isLiked(song) ? "heart-fill" : "heart", `toggle-like song:${song.id}`, "⌘S"),
    canUndoQueue() && command("Undo queue change", "undo-2", "undo", "⌘Z"),
    (song || isOverLyrics) && command(isOverLyrics ? "Hide lyrics" : "Show lyrics", "mic-vocal", "toggle-lyrics", "l"),
    !isOverLyrics && isAnySelected() && command("Play selected songs next", "list-start", "play-next selection", "⌥↩"),
    !isOverLyrics && isAnySelected() && command("Add selected songs to queue", "list-end", "add-to-queue selection", "⇧↩"),
    isSignedIn() && command("New playlist", "plus", "new-playlist", "⌘N"),
    own && command(`Edit details: ${own.name}`, "ellipsis", `edit-playlist ${own.id}`),
    own && command(`Delete playlist: ${own.name}`, "x", `ask-to-delete ${own.id}`),
    command(isSilent ? "Unmute" : "Mute", isSilent ? "volume-2" : "volume-x", "toggle-mute"),
    command("Volume up", "volume-2", "nudge-volume 1", "⌘↑"),
    command("Volume down", "volume-1", "nudge-volume -1", "⌘↓"),
    isPage("set-up") && command("Set up playback", "info", "go set-up"),
    isSignedIn() && command("Sign out", "log-out", "ask-to-sign-out"),
  ].filter(Boolean);
}

const PAGES = [
  ["Home", "house", "go home", "⌘1"], ["Library", "library", "go library/playlists", "⌘L"], ["Saved albums", "disc-3", "go library/albums"],
  ["Followed artists", "user", "go library/artists"], ["Search", "search", "open-search search", "⌘F"],
].map(([title, shape, does, keys]) => ({ kind: "page", title, shape, does, keys }));

const collection = (kind, page, title, picture, subtitle) => ({ kind, title, subtitle, picture, round: kind === "artist", does: `go ${page}`, target: page });
const playlistRow = (playlist) => collection("playlist", `playlist/${playlist.id}`, playlist.name, playlist, !playlist.own && playlist.owner);
const songRow = (song, does) => ({ kind: "song", title: song.name, subtitle: namesOf(song.artists), picture: song.album, does, target: `song:${song.id}` });

function entries() {
  const { playlists, mixes, savedAlbums, followedArtists, liked } = library();
  return [
    ...commands(),
    ...PAGES,
    collection("playlist", "liked", "Liked Songs", "liked"),
    ...[...playlists, ...mixes].map(playlistRow),
    ...savedAlbums.map((album) => collection("album", `album/${album.id}`, album.name, album, album.artist.name)),
    ...followedArtists.map((artist) => collection("artist", `artist/${artist.id}`, artist.name, artist)),
    ...liked.map((song, i) => songRow(song, `play-liked-from ${i}`)),
  ];
}

/** [name of the group, its rows] of all that is shown for `words` */
function groupsFor(words) {
  return words ? groupsFound(words) : groupsAtFirst();
}

function groupsFound(words) {
  const found = entries().flatMap((row) => {
    const match = fuzzyMatch(words, row.title);
    return match?.isTidy ? [{ ...row, ranges: match.ranges, score: match.score + (row.kind === "command" ? 0 : 2) }] : [];
  });
  // The library's other songs, by their artist or album too: below all that has the words in its title
  for (const song of find(words, { inLibrary: true }).songs.slice(0, 12)) {
    if (found.some((row) => row.target === `song:${song.id}`)) continue;
    const match = fuzzyMatch(words, song.name);
    found.push({ ...songRow(song, `play song:${song.id}`), ...(match?.isTidy ? { ranges: match.ranges, score: match.score + 1 } : { score: -1000 }) });
  }
  const [best, ...rest] = found.sort((a, b) => b.score - a.score);
  let room = MOST - 1;
  const groups = Object.entries(GROUPS).map(([kind, name]) => {
    const rows = rest.filter((row) => row.kind === kind).slice(0, Math.min(MOST_OF_A_KIND, room));
    room -= rows.length;
    return [name, rows];
  });
  return [["Top result", best ? [best] : []], ...groups, ["Spotify", [{ title: `Search Spotify for “${words}”`, shape: "search", does: `search-for ${words}` }]]].filter(([, rows]) => rows.length);
}

function groupsAtFirst() {
  const recent = visited.filter((page) => page !== address.page && placeAt(page)).slice(0, 3).map(visitedRow);
  const playlists = entries().filter((row) => row.kind === "playlist" && row.target !== address.page).slice(0, 4);
  return [whatIsHere(), recent.length ? ["Recent", recent] : ["Playlists", playlists], ["Commands", commands().slice(0, 3)]].filter(([, rows]) => rows.length);
}

/** For what is selected, or else the page: play it next, or last. In the queue what the keys do to its row. */
function whatIsHere() {
  const queueing = (what, target) => [
    { ...command(`Play next: ${what}`, "list-start", `play-next ${target}`, "⌥↩"), isNext: true },
    { ...command(`Add to queue: ${what}`, "list-end", `add-to-queue ${target}`, "⇧↩"), isLast: true },
  ];
  if (address.page === "lyrics") return ["", []];
  if (isInQueue()) {
    const i = pickedInQueue();
    if (i == null) return ["", []];
    const what = describe([nextSongs()[i]]);
    return ["In the queue", [
      command(`Play now: ${what}`, "play-fill", `play-queued ${i}`, "↩"),
      { ...command(`Move to the top: ${what}`, "list-start", `move-queued top ${i}`, "⌥↩"), isNext: true },
      { ...command(`Move to the end: ${what}`, "list-end", `move-queued end ${i}`, "⇧↩"), isLast: true },
      command(`Remove from queue: ${what}`, "x", `remove-queued ${i}`, "⌫"),
    ]];
  }
  if (isAnySelected()) {
    const songs = selectedSongs();
    return ["Selection", queueing(isManySelected() ? `${songs.length} selected songs` : describe(songs), "selection")];
  }
  const name = { album: "This album", playlist: "This playlist", liked: "This playlist", "liked-by": "These songs" }[address.page.split("/")[0]];
  const place = name && placeAt(address.page);
  return place ? [name, queueing(place.name, place.page)] : ["", []];
}

// The pages opened lately, for "Recent": the last one first

const VISITED = { album: "Album", playlist: "Playlist", liked: "Playlist", artist: "Artist" };
let visited = [];
whenArriving(() => { if (address.page.split("/")[0] in VISITED) visited = [address.page, ...visited.filter((page) => page !== address.page)].slice(0, 8); });

function visitedRow(page) {
  const { name, thing } = placeAt(page);
  const kind = page.split("/")[0];
  return collection(kind, page, name, thing ?? "liked", VISITED[kind]);
}

export function palette() {
  const words = address.options.palette;
  if (words == null) return null;
  const groups = groupsFor(words.trim());
  const rows = groups.flatMap(([, list]) => list);
  if (at >= rows.length) at = 0;
  return html`
    <div class="scrim" data-do="dismiss-scrim">
      <div class="modal palette" data-name="⌘K">
        <label class="palette-field">${icon("search", 28)}<input class="palette-words" value="${words}" placeholder="Go to, play, queue…" spellcheck="false" autocomplete="off" aria-label="Go to, play, queue" data-name="⌘K field">${keyHint("esc")}</label>
        <div class="palette-rows">${groups.map(([name, list]) => html`<div class="palette-label">${name}</div>${list.map((row) => paletteRow(row, rows.indexOf(row)))}`)}</div>
      </div>
    </div>`;
}

const paletteRow = ({ title, subtitle, picture, round, shape, keys, ranges = [] }, i) => html`
  <button class="palette-row ${i === at && "at"}" data-do="take-palette-row ${i}" data-name="${title}">
    <span class="lead">${picture ? cover(picture, 28, { round }) : icon(shape, 15)}</span>
    <span class="title truncated">${piecesOf(title, ranges).map(({ text, isFound }) => (isFound ? html`<mark>${text}</mark>` : text))}</span><span class="subtitle truncated">${subtitle}</span>${keys && keyHint(keys)}
  </button>`;

const rowsNow = () => groupsFor((address.options.palette ?? "").trim()).flatMap(([, rows]) => rows);
export const isPaletteOpen = () => address.options.palette != null;
export function openPalette() { at = 0; focusOn(".palette-words"); change({ palette: "", menu: null, at: null }); }
whenArriving(() => { if (isPaletteOpen()) focusOn(".palette-words"); });

/** ↩ on a row; with ⌥ what it stands for plays next, with ⇧ last. A command has nothing to queue: then what is here is. */
function take(i, { altKey, shiftKey } = {}) {
  const row = rowsNow()[i];
  if (!row) return;
  const here = whatIsHere()[1];
  change({ palette: null });
  if (!altKey && !shiftKey) return run(row.does);
  if (row.target) return (altKey ? playNext : addToQueue)(row.target);
  const instead = here.find((entry) => (altKey ? entry.isNext : entry.isLast));
  if (instead) run(instead.does);
}

/** The keys while it is open; gives whether it was one of its own */
export function paletteKey(event) {
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    const many = rowsNow().length;
    at = (at + (event.key === "ArrowDown" ? 1 : -1) + many) % many;
    draw();
    document.querySelector(".palette-row.at").scrollIntoView({ block: "nearest" });
    return true;
  }
  if (event.key !== "Enter") return false;
  take(at, event);
  return true;
}

when("input", ".palette-words", (field) => { at = 0; changeWhileTyping({ palette: field.value }); });
actions({
  "take-palette-row": (i, event) => take(+i, rowsNow()[i].target ? event : {}),
});
