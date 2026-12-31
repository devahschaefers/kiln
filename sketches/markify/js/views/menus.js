// Menus: what a right-click opens (menus.rs, render_context_menu in views/overlays.rs), the devices,
// the library's order; and what closes any of them. The address says which is open:
//   menu=row:3   song:<id>   card:<page>   recent:<page or song>   sidebar:<page>   playing
//   menu=playing-cover   queued:<place in the queue>   more:<playlist>   devices   sort

import { actions, run } from "../actions.js";
import { address, change, isPage, nameInPage } from "../address.js";
import { draw, whenDrawn } from "../draw.js";
import { html } from "../html.js";
import { isLiked, library, placeAt, playlistWith, songWith } from "../library.js";
import { movable, nextSongs, player } from "../player.js";
import { rowsWith, targetOfRow } from "../rows.js";
import { songsOf } from "../song-actions.js";
import { DEVICES } from "../../data/devices.js";
import { popoverItem } from "../widgets.js";
import { sortNow, sortsHere } from "./library-pages.js";

/** While a playlist is being chosen: the songs that go in it */
let addingTo = null;
/** The item the keys or the pointer are on, counted without the dividers */
let at = null;

export function menus() {
  const { menu } = address.options;
  if (!menu) { addingTo = null; at = null; return null; }
  const [kind] = menu.split(":");
  const items = itemsNow();
  if (!items) return null;
  let i = 0;
  return html`
    <div class="menu-backdrop" data-do="close-menu"></div>
    <div class="popover context-menu" data-name="${{ devices: "Devices menu", sort: "Sort menu", more: "More menu" }[kind] ?? "Right-click menu"}">
      ${items.map((item) => (item === "divider" ? html`<div class="popover-divider"></div>` : popoverItem(item[0], item[1], { ...item[2], isAt: i++ === at })))}
    </div>`;
}

/** What the open menu is about may not be there, or no more: then nothing is open */
whenDrawn(() => { if (address.options.menu && !itemsNow()) change({ menu: null, at: null }); });

/** [name, action, { keys, chosen, opens, icon }] or "divider"; none when what the menu is about isn't there */
function itemsNow() {
  const [kind, ...about] = address.options.menu.split(":");
  const items = addingTo ? playlistsToAddTo(addingTo) : kinds[kind]?.(about.join(":"));
  return items && items.filter(Boolean).filter((item, i, all) => item !== "divider" || (all[i - 1] !== "divider" && i > 0 && i < all.length - 1));
}

const goToAlbum = (album) => ["Go to album", `go album/${album.id}`];
const goToArtists = (song) => song.artists.slice(0, 3).map((artist) => [song.artists.length > 1 ? `Go to ${artist.name}` : "Go to artist", `go artist/${artist.id}`]);
const isElsewhere = ([, does]) => does !== `go ${address.page}`;

/** Liking the songs and putting them in a playlist; `rows` of this playlist can be taken out */
function keeping(target, { keys, rows } = {}) {
  const editable = rows && isPage("playlist") && playlistWith(nameInPage())?.editable;
  return [
    [songsOf(target).every(isLiked) ? "Remove from Liked Songs" : "Save to Liked Songs", `toggle-like ${target}`, { keys }],
    ["Add to playlist", `choose-playlist ${target}`, { opens: true }],
    editable && ["Remove from this playlist", `remove-from-playlist ${nameInPage()} ${rows}`],
  ];
}

const queueing = (target, { play, keys = {} }) => [
  ["Play", play, { keys: keys.play }],
  ["Play next", `play-next ${target}`, { keys: keys.next }],
  ["Add to queue", `add-to-queue ${target}`, { keys: keys.last }],
];
const KEYS = { next: "⌥↩", last: "⇧↩" };

function songMenu(target, play, rows) {
  const songs = songsOf(target);
  if (!songs.length) return null;
  const [[, ...playing], ...others] = queueing(target, { play, keys: { ...KEYS, play: "↩" } });
  return [
    [songs.length > 1 ? `Play ${songs.length} songs` : "Play", ...playing], ...others,
    "divider",
    ...keeping(target, { rows }),
    "divider",
    ...(songs.length === 1 ? [...[goToAlbum(songs[0].album), ...goToArtists(songs[0])].filter(isElsewhere), "divider", ["Copy song link", "copy-link"]] : []),
  ];
}

const goToPage = (page) => [{ album: "Go to album", artist: "Go to artist", playlist: "Open playlist", liked: "Open Liked Songs", "liked-by": "Show liked songs" }[page.split("/")[0]], `go ${page}`];

function pageMenu(page, keys) {
  if (!placeAt(page)) return null;
  const [kind, id] = page.split(/\/(.*)/s);
  return [
    ...queueing(page, { play: `play ${page}`, keys }),
    "divider",
    goToPage(page),
    !kind.startsWith("liked") && ["Copy link", "copy-link"],
    ...(kind === "playlist" && ownPlaylistMenu(id) ? ["divider", ...ownPlaylistMenu(id)] : []),
  ];
}

const ownPlaylistMenu = (id) => playlistWith(id)?.own && [["Edit details", `edit-playlist ${id}`], ["Delete playlist", `ask-to-delete ${id}`]];

const kinds = {
  row(number) {
    const target = targetOfRow(Number(number));
    return songMenu(target, target === "selection" ? "play selection" : `play-row-from-menu ${number}`, rowsWith(Number(number)));
  },
  song: (id) => songMenu(`song:${id}`, `play song:${id}`),
  card: (page) => pageMenu(page, KEYS),
  sidebar: (page) => pageMenu(page),
  recent(page) {
    const song = page.startsWith("song:") && songWith(page.slice(5));
    if (!song && !placeAt(page)) return null;
    return [
      ...queueing(page, { play: `play ${page}`, keys: KEYS }),
      "divider",
      ...(song ? [goToAlbum(song.album), ...goToArtists(song)] : [goToPage(page)]),
      [song ? "Copy song link" : "Copy link", "copy-link"],
      "divider",
      ["Remove from Recent", `forget-recent ${page}`, { keys: "⌫" }],
    ];
  },
  more: ownPlaylistMenu,
  playing() {
    const { song, context } = player;
    if (!song) return null;
    const album = `album/${song.album.id}`;
    const place = context && context !== album && placeAt(context);
    return [
      [place ? `Show in ${place.name}` : "Show in album", `reveal ${song.id}`, { keys: "⌘J" }],
      ...queueing(`song:${song.id}`, {}).slice(1),
      "divider",
      ...keeping(`song:${song.id}`, { keys: "⌘S" }),
      "divider",
      place && goToAlbum(song.album),
      ...goToArtists(song),
      "divider",
      ["Copy song link", "copy-link"],
    ];
  },
  "playing-cover"() {
    const { song } = player;
    return song && [goToAlbum(song.album), ...goToArtists(song), "divider", ["Copy song link", "copy-link"], "divider", ["Lyrics", "toggle-lyrics", { keys: "L" }], ["Close", "toggle-now-playing", { keys: "F" }]];
  },
  queued(place) {
    const song = nextSongs()[place];
    if (!song) return null;
    return [
      ["Play", `play-queued ${place}`, { keys: "↩" }],
      ...(place < movable() ? [
        ["Move to top", `move-queued top ${place}`, { keys: "⌥↩" }],
        ["Move to bottom", `move-queued end ${place}`, { keys: "⇧↩" }],
        "divider",
        ["Remove from queue", `remove-queued ${place}`, { keys: "⌫" }],
      ] : []),
      player.queued.length > 0 && ["Clear queue", "clear-queue"],
      "divider",
      ...keeping(`song:${song.id}`),
      "divider",
      goToAlbum(song.album),
      ["Go to artist", `go artist/${song.artists[0].id}`],
      ["Copy song link", "copy-link"],
    ];
  },
  devices: () => DEVICES.map((device) => [device.name + (device.isHere ? " (this Mac)" : ""), `use-device ${device.id}`, { chosen: device === player.device }]),
  sort: () => isPage("library") && sortsHere().map((sort) => [sort, `sort-by ${sort}`, { chosen: sort === sortNow() }]),
};

function playlistsToAddTo(target) {
  const editable = library().playlists.filter((playlist) => playlist.editable);
  return [
    ["Add to playlist", "stop-choosing", { icon: "chevron-left" }], "divider",
    ["New playlist", `new-playlist ${target}`], "divider",
    ...editable.map((playlist) => [playlist.name, `add-to-playlist ${playlist.id} ${target}`]),
  ];
}

// Where a menu is: at the pointer after a right-click; otherwise by what it is about, wherever that is now

/** [the element a menu belongs to, its place from that element's edges] */
const ANCHORS = {
  devices: ["[data-do='open-devices']", ({ left, top }) => ({ left: left + 16, top: top + 16 })],
  sort: [".sort", ({ right, bottom }, width) => ({ left: right - width, top: bottom + 4 })],
  more: ["[data-do^='open-more']", ({ left, bottom }) => ({ left, top: bottom + 4 })],
};
const byRow = ({ left, bottom }) => ({ left: left + 48, top: bottom - 4 });

function place() {
  const box = document.querySelector(".context-menu");
  if (!box) return;
  const { menu, at: pointer } = address.options;
  const [selector, beside] = ANCHORS[menu.split(":")[0]] ?? [`[data-menu="${CSS.escape(menu)}"]`, byRow];
  const element = document.querySelector(selector);
  const [x, y] = (pointer ?? "300,200").split(",").map(Number);
  const { left, top } = element && !pointer ? beside(element.getBoundingClientRect(), box.offsetWidth) : { left: x, top: y };
  const inside = (n, room) => `${Math.max(Math.min(n, room - 8), 8)}px`;
  box.style.left = inside(left, innerWidth - box.offsetWidth);
  box.style.top = inside(top, innerHeight - box.offsetHeight);
}
whenDrawn(place);
addEventListener("resize", place);

export function closeMenu() {
  if (addingTo) return stopChoosing();
  change({ menu: null, at: null });
}

function stopChoosing() {
  addingTo = null;
  at = isKeyed() ? choices().findIndex(([, , options]) => options?.opens) : null;
  draw();
}

// The keys in it

const choices = () => (itemsNow() ?? []).filter((item) => item !== "divider");
const isKeyed = () => at != null;

/** Open the menu of an element as its right-click does, on its first item */
export function openMenuOf(element) {
  if (!element?.dataset.menu) return;
  at = 0;
  change({ menu: element.dataset.menu, at: null });
}

export function stepInMenu(delta) {
  const last = choices().length - 1;
  at = isKeyed() ? Math.min(Math.max(at + delta, 0), last) : delta > 0 ? 0 : last;
  draw();
  document.querySelector(".popover-item.at")?.scrollIntoView({ block: "nearest" });
}

export function takeInMenu() {
  const item = choices()[at];
  if (item) run(item[1]);
}

/** One item is lit: the one the pointer went to last, or the keys */
document.addEventListener("mousemove", (event) => {
  if (!address.options.menu || !(event.movementX || event.movementY)) return;   // (it "moves" too when something is drawn under it)
  const i = [...document.querySelectorAll(".popover-item")].indexOf(event.target.closest?.(".popover-item"));
  if ((i < 0 ? null : i) === at) return;
  at = i < 0 ? null : i;
  draw();
});

actions({
  "close-menu": () => { addingTo = null; closeMenu(); },
  "choose-playlist": (target) => { addingTo = target; if (isKeyed()) at = 1; draw(); },
  "stop-choosing": stopChoosing,
  "use-device": (id) => { player.device = DEVICES.find((device) => device.id === id); change({ menu: null, at: null }); },
});
