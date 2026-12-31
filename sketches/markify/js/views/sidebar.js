// The sidebar: Home, Search, Library, and the playlists with their folders (render_sidebar in
// views/root.rs, folders.rs)

import { isSignedIn } from "../account.js";
import { address, isPage, nameInPage } from "../address.js";
import { isFolderOpen } from "../folders.js";
import { html } from "../html.js";
import { playlistTree, playlistWith } from "../library.js";
import { isPlayingFrom, player } from "../player.js";
import { libraryTab } from "./library-pages.js";
import { cover, folderTile, glyphButton, icon } from "../widgets.js";

export const sidebar = () => html`
  ${navItem("Home", "house", "home", "go home")}
  ${navItem("Search", "search", "search", "open-search search")}
  ${navItem("Library", "library", "library", `go library/${libraryTab()}`)}
  <div class="playlists-heading"><span data-name="Playlists heading">Playlists</span>${isSignedIn() && glyphButton("New playlist  ⌘N", "plus", "new-playlist", { glyph: 15 })}</div>
  <div class="playlists" data-name="Playlists">
    ${playlistRow({ id: null, name: "Liked Songs" }, 0)}
    ${rows(playlistTree(), 0)}
  </div>
  <div class="playlists-fade"></div>`;

const navItem = (name, shape, kind, does) => html`
  <button class="nav-item ${isPage(kind) && "active"}" data-do="${does}" data-name="${name}"><span class="box">${icon(shape, 17)}</span>${name}</button>`;

const rows = (tree, depth) => tree.map(({ playlist, folder, path, inside }) => {
  if (playlist) return playlistRow(playlist, depth);
  const isOpen = isFolderOpen(path);
  return html`
    <button class="playlist-row" style="--depth:${depth}" data-key="folder:${path}" data-do="toggle-folder ${path}" data-name="${folder} folder">
      ${folderTile(26)}<span class="truncated">${folder}</span><span class="spacer"></span>${icon(isOpen ? "chevron-down" : "chevron-right", 13)}
    </button>
    ${isOpen && rows(inside, depth + 1)}`;
});

function playlistRow(playlist, depth) {
  const page = playlist.id ? `playlist/${playlist.id}` : "liked";
  const isCurrent = isPlayingFrom(page);
  return html`
    <button class="playlist-row ${address.page === page && "active"} ${isCurrent && "current"}" style="--depth:${Math.min(depth, 4)}" data-key="${page}"
      data-do="go ${page}" data-twice="play ${page}" data-menu="sidebar:${page}" data-name="${playlist.name} playlist">
      ${cover(playlist.id ? playlist : "liked", 26)}<span class="truncated">${playlist.name}</span>
      ${isCurrent && player.playing && html`<span class="spacer"></span>${icon("volume-2", 13)}`}
    </button>`;
}

/** The playlist after this one in the sidebar, or before it, for ⌥⌘↓ and ⌥⌘↑: from one in a closed folder
    on from that folder, from another page the first or last. None at the end. */
export function playlistBeside(step) {
  const all = [...document.querySelectorAll("#sidebar .playlist-row")].map((row) => row.dataset.key);
  let at = all.indexOf(address.page);
  const { folders = [] } = (address.page.startsWith("playlist/") && playlistWith(nameInPage())) || {};
  if (at < 0) at = Math.max(...folders.map((_, depth) => all.indexOf(`folder:${folders.slice(0, depth + 1).join("/")}`)), -1);
  if (at < 0 && step < 0) at = all.length;
  while (all[at += step]) if (!all[at].startsWith("folder:")) return all[at];
}
