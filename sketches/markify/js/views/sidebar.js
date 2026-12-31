// The sidebar: Home, Search, Library, and the playlists with their folders (render_sidebar in
// views/root.rs, folders.rs)

import { actions } from "../actions.js";
import { address } from "../address.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { playlistTree } from "../library.js";
import { isPlayingFrom, player } from "../player.js";
import { cover, folderTile, glyphButton, icon } from "../widgets.js";

const openFolders = new Set();

export const sidebar = () => html`
  ${navItem("Home", "house", "home", "home", "Home  ⌘1")}
  ${navItem("Search", "search", "search", "search", "Search  ⌘F")}
  ${navItem("Library", "library", "library", "library/playlists", "Library  ⌘3")}
  <div class="playlists-heading"><span data-name="Playlists heading">Playlists</span>${glyphButton("New playlist  ⌘N", "plus", "new-playlist", { glyph: 15 })}</div>
  <div class="playlists" data-name="Playlists">
    ${playlistRow({ id: null, name: "Liked Songs" }, 0)}
    ${rows(playlistTree(), 0)}
  </div>
  <div class="playlists-fade"></div>`;

const navItem = (name, shape, kind, page) => html`
  <button class="nav-item ${address.page.split("/")[0] === kind && "active"}" data-do="go ${page}" data-name="${name}"><span class="box">${icon(shape, 17)}</span>${name}</button>`;

const rows = (tree, depth) => tree.map(({ playlist, folder, path, inside }) => {
  if (playlist) return playlistRow(playlist, depth);
  const isOpen = openFolders.has(path);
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

actions({
  "toggle-folder"(path) {
    openFolders.has(path) ? openFolders.delete(path) : openFolders.add(path);
    draw();
  },
});

/** The page after or before this one in the sidebar, for ⌥⌘↓ and ⌥⌘↑ */
export function pageBeside(step) {
  const all = [...document.querySelectorAll("#sidebar [data-do^='go ']")].map((row) => row.dataset.do.slice(3));
  return all[(all.indexOf(address.page) + step + all.length) % all.length];
}
