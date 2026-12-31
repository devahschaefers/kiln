// Menus: what a right-click opens (menus.rs, render_context_menu in views/overlays.rs), the devices,
// the library's order; and what closes any of them. The address says which is open:
//   menu=row:3   song:<id>   card:<page>   sidebar:<page>   playing   queued:<place>   more:<playlist>
//   menu=devices   sort

import { actions } from "../actions.js";
import { address, change } from "../address.js";
import { draw, whenDrawn } from "../draw.js";
import { html } from "../html.js";
import { isLiked, library, placeAt, playlistWith } from "../library.js";
import { player } from "../player.js";
import { targetOfRow } from "../rows.js";
import { songsOf } from "../song-actions.js";
import { DEVICES } from "../../data/devices.js";
import { popoverItem } from "../widgets.js";
import { sortNow, sortsHere } from "./library-pages.js";
import { songQueuedAt } from "./queue.js";

/** While a playlist is being chosen: the songs that go in it */
let addingTo = null;

export function menus() {
  const { menu } = address.options;
  if (!menu) { addingTo = null; return null; }
  const [kind, ...place] = menu.split(":");
  const items = addingTo ? playlistsToAddTo(addingTo) : kinds[kind]?.(place.join(":"));
  return html`
    <div class="menu-backdrop" data-do="close-menu"></div>
    ${items && html`
      <div class="popover context-menu ${kind}" data-name="${{ devices: "Devices menu", sort: "Sort menu" }[kind] ?? "Right-click menu"}">
        ${items.map((item) => (item === "divider" ? html`<div class="popover-divider"></div>` : item && popoverItem(...item)))}
      </div>`}`;
}

function aboutSongs(target, { first, playlist, likeKeys, isInQueue } = {}) {
  const songs = songsOf(target);
  const [song] = songs;
  const liked = songs.every(isLiked);
  return [
    ...first,
    "divider",
    [liked ? "Remove from Liked Songs" : "Save to Liked Songs", `toggle-like ${target}`, { keys: likeKeys }],
    ["Add to playlist", `choose-playlist ${target}`, { opens: true }],
    playlist && ["Remove from this playlist", `remove-from-playlist ${playlist} ${target}`],
    songs.length === 1 && "divider",
    songs.length === 1 && (isInQueue || address.page !== `album/${song.album.id}`) && ["Go to album", `go album/${song.album.id}`],
    ...(songs.length === 1 ? song.artists.filter((artist) => isInQueue || address.page !== `artist/${artist.id}`).map((artist) => [song.artists.length > 1 ? `Go to ${artist.name}` : "Go to artist", `go artist/${artist.id}`]) : []),
    !isInQueue && songs.length === 1 && "divider",
    songs.length === 1 && ["Copy song link", "copy-link"],
  ];
}

const songMenu = (target, play, playlist) => aboutSongs(target, {
  playlist,
  first: [
    [songsOf(target).length > 1 ? `Play ${songsOf(target).length} songs` : "Play", play, { keys: "↩" }],
    ["Play next", `play-next ${target}`, { keys: "⌥↩" }],
    ["Add to queue", `add-to-queue ${target}`, { keys: "⇧↩" }],
  ],
});

function pageMenu(page, keys = {}) {
  const [kind, id] = page.split(/\/(.*)/s);
  const own = kind === "playlist" && playlistWith(id)?.own;
  const artist = kind === "album" && placeAt(page).songs[0].album.artist;
  return [
    ["Play", `play ${page}`, { keys: keys.play }],
    ["Play next", `play-next ${page}`, { keys: keys.next }],
    ["Add to queue", `add-to-queue ${page}`, { keys: keys.last }],
    "divider",
    address.page !== page && [{ album: "Go to album", artist: "Go to artist", playlist: "Open playlist", liked: "Open Liked Songs", "liked-by": "Open liked songs" }[kind], `go ${page}`],
    artist && ["Go to artist", `go artist/${artist.id}`],
    kind !== "liked" && kind !== "liked-by" && ["Copy link", "copy-link"],
    ...(own ? ownPlaylistMenu(id) : []),
  ];
}

const ownPlaylistMenu = (id) => ["divider", ["Edit details", `edit-playlist ${id}`], ["Delete playlist", `ask-to-delete ${id}`]];

const kinds = {
  row(number) {
    const target = targetOfRow(Number(number));
    const [page, id] = address.page.split("/");
    return songMenu(target, target === "selection" ? "play selection" : `play-row-from-menu ${number}`, page === "playlist" && playlistWith(id)?.editable && id);
  },
  song: (id) => songMenu(`song:${id}`, `play song:${id}`),
  card: (page) => pageMenu(page, { play: "↩", next: "⌥↩", last: "⇧↩" }),
  sidebar: (page) => pageMenu(page),
  more: (id) => ownPlaylistMenu(id).slice(1),
  playing() {
    const { song, context } = player;
    const place = context && placeAt(context);
    return aboutSongs(`song:${song.id}`, { likeKeys: "⌘S", first: [
      [place && context !== `album/${song.album.id}` ? `Show in ${place.name}` : "Show in album", `reveal ${song.id}`, { keys: "⌘J" }],
      ["Play next", `play-next song:${song.id}`],
      ["Add to queue", `add-to-queue song:${song.id}`],
    ] });
  },
  queued(at) {
    const song = songQueuedAt(at);
    if (!song) return null;
    return aboutSongs(`song:${song.id}`, { isInQueue: true, first: at.startsWith("now") ? [["Play next", `play-next song:${song.id}`], ["Add to queue", `add-to-queue song:${song.id}`]] : [
      ["Play", `play-queued ${at}`, { keys: "↩" }],
      ["Move to top", `move-queued top ${at}`, { keys: "⌥↩" }],
      ["Move to bottom", `move-queued bottom ${at}`, { keys: "⇧↩" }],
      "divider",
      !at.startsWith("autoplay") && ["Remove from queue", `remove-queued ${at}`, { keys: "⌫" }],
      player.queued.length > 0 && ["Clear queue", "clear-queue"],
    ] });
  },
  devices: () => DEVICES.map((device) => [device.name + (device.isHere ? " (this Mac)" : ""), `use-device ${device.id}`, { chosen: device === player.device }]),
  sort: () => sortsHere().map((sort) => [sort, `sort-by ${sort}`, { chosen: sort === sortNow() }]),
};

const playlistsToAddTo = (target) => [
  ["Add to playlist", "stop-choosing", { icon: "chevron-left" }], "divider",
  ["New playlist", `new-playlist ${target}`],
  ...library().playlists.filter((playlist) => playlist.editable).map((playlist) => [playlist.name, `add-to-playlist ${playlist.id} ${target}`]),
];

/** Where it was opened, but whole and 8 px inside the window; the sort ends under its button's right end */
whenDrawn(() => {
  const menu = document.querySelector(".context-menu");
  if (!menu) return;
  const [x, y] = (address.options.at ?? "300,200").split(",").map(Number);
  const left = address.options.menu === "sort" ? x - menu.offsetWidth : x;
  menu.style.left = `${Math.max(Math.min(left, innerWidth - menu.offsetWidth - 8), 8)}px`;
  menu.style.top = `${Math.max(Math.min(y, innerHeight - menu.offsetHeight - 8), 8)}px`;
});

export function closeMenu() {
  if (addingTo) { addingTo = null; return draw(); }
  change({ menu: null, at: null });
}

actions({
  "close-menu": () => { addingTo = null; closeMenu(); },
  "choose-playlist": (target) => { addingTo = target; draw(); },
  "stop-choosing": closeMenu,
  "use-device": (id) => { player.device = DEVICES.find((device) => device.id === id); change({ menu: null, at: null }); },
});
