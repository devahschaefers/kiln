// The library: playlists, albums and artists, as cards or as a list (views/library.rs)

import { actions, when } from "../actions.js";
import { address, change, changeWhileTyping, nameInPage } from "../address.js";
import { albumCard, artistCard, grid, likedCard, playlistCard } from "../cards.js";
import { focusOn } from "../draw.js";
import { html } from "../html.js";
import { count, followedArtists, library, playlistTree, savedAlbums } from "../library.js";
import { noSongsOnPage } from "../rows.js";
import { cover, folderTile, glyphButton, icon, keyHint, textAction } from "../widgets.js";

export const SORTS = {
  playlists: ["Your order", "A–Z", "Creator"],
  albums: ["Recently added", "A–Z", "Artist", "Release year"],
  artists: ["Recently followed", "A–Z"],
};

const TABS = { playlists: "Playlists", albums: "Albums", artists: "Artists" };
const tabNow = () => (nameInPage() in TABS ? nameInPage() : "playlists");
export const sortNow = () => address.options.sort ?? SORTS[tabNow()][0];
export const sortsHere = () => SORTS[tabNow()];

export function libraryPage() {
  noSongsOnPage();
  const tab = tabNow();
  const { filter, as = "grid" } = address.options;
  return html`
    <h1 class="page-title" data-name="Page title">Library</h1>
    <div class="library-toolbar" data-name="Toolbar">
      ${Object.entries(TABS).map(([id, name]) => html`<button class="tab ${id === tab && "active"}" data-do="go-tab ${id}" data-name="${name} tab">${name}</button>`)}
      <span class="spacer"></span>
      ${tab === "playlists" && glyphButton("New playlist  ⌘N", "plus", "new-playlist", { box: 30, glyph: 16 })}
      <label class="filter ${filter && "with-words"}" data-name="Filter field">${icon("list-filter", 14)}<input class="filter-field" value="${filter}" placeholder="Filter" spellcheck="false" aria-label="Filter">${keyHint(filter ? "esc" : "/")}</label>
      ${glyphButton("Search your library  ⇧⌘F", "search", "go library-search", { box: 30, glyph: 15 })}
      <span class="as">${glyphButton("Grid", "layout-grid", "show-as grid", { box: 30, glyph: 15, on: as === "grid" })}${glyphButton("List", "list", "show-as list", { box: 30, glyph: 15, on: as === "list" })}</span>
      <button class="sort" data-do="open-sort" data-name="Sort button">${sortNow()}${icon("chevron-down", 13)}</button>
    </div>
    ${tab === "playlists" ? playlists(filter, as) : cards(tab, filter, as)}`;
}

const matches = (filter) => (card) => !filter || `${card.title} ${card.subtitle}`.toLowerCase().includes(filter.trim().toLowerCase());
const byName = (a, b) => a.name.localeCompare(b.name);
const show = (cards, as) => (as === "list" ? cards.map((card) => listRow(card)) : grid(cards));

function cards(tab, filter, as) {
  const sort = sortNow();
  const all = tab === "albums" ? [...savedAlbums] : [...followedArtists];
  if (sort === "A–Z") all.sort(byName);
  if (sort === "Artist") all.sort((a, b) => byName(a.artist, b.artist));
  if (sort === "Release year") all.sort((a, b) => b.year - a.year);
  const found = all.map((one) => (tab === "albums" ? { ...albumCard(one), trail: String(one.year) } : artistCard(one))).filter(matches(filter));
  return found.length ? show(found, as) : nothing(filter);
}

function playlists(filter, as) {
  const kept = [...library().playlists];
  const sort = sortNow();
  if (filter || sort !== SORTS.playlists[0]) {
    if (sort === "A–Z") kept.sort(byName);
    if (sort === "Creator") kept.sort((a, b) => byName({ name: a.owner }, { name: b.owner }) || byName(a, b));
    const found = [likedCard(), ...kept.map(playlistCard)].filter(matches(filter));
    return found.length ? show(found, as) : nothing(filter);
  }
  const tree = playlistTree();
  const loose = [likedCard(), ...tree.filter((one) => one.playlist).map((one) => playlistCard(one.playlist))];
  if (as === "list") return html`${listRow(loose[0])}${listOf(tree, 0)}`;
  const folders = tree.filter((one) => one.folder);
  return html`${folders.map((one) => folderRow(one, 0, as))}<div class="loose ${isOpen(folders.at(-1)?.path) && "after-open"}">${grid(loose)}</div>`;
}

const isOpen = (path) => (address.options.folder ?? "").split(",").some((open) => open === path);

function folderRow({ folder, path, many, inside }, depth, as) {
  const open = isOpen(path);
  return html`
    <button class="folder-row" style="--depth:${depth}" data-key="folder:${path}" data-do="toggle-library-folder ${path}" data-name="${folder} folder">
      ${folderTile(40)}<span class="text"><span class="title truncated">${folder}</span><span class="subtitle">${count(many, "playlist")}</span></span>${icon(open ? "chevron-down" : "chevron-right", 15)}
    </button>
    ${open && (as === "list" ? listOf(inside, depth + 1) : html`${grid(inside.filter((one) => one.playlist).map((one) => playlistCard(one.playlist)))}${inside.filter((one) => one.folder).map((one) => folderRow(one, depth + 1, as))}`)}`;
}

const listOf = (tree, depth) => tree.map((one) => (one.folder ? folderRow(one, depth, "list") : listRow(playlistCard(one.playlist), depth)));

const listRow = ({ page, title, subtitle, picture, round, trail }, depth = 0) => html`
  <div class="library-row" style="--depth:${depth}" data-key="${page}" data-do="go ${page}" data-menu="card:${page}" data-name="Library row">
    ${cover(picture, 40, { round })}<span class="text"><span class="title truncated">${title}</span><span class="subtitle truncated">${subtitle}</span></span>
    <span class="verbs">${glyphButton("Play next  ⌥↩", "list-start", `play-next ${page}`)}${glyphButton("Add to queue  ⇧↩", "list-end", `add-to-queue ${page}`)}</span>
    ${trail && html`<span class="trail-value">${trail}</span>`}
  </div>`;

const nothing = (filter) => html`
  <p class="nothing-found" data-name="Nothing found">Nothing here matches “${filter}”. ${textAction("Search your library", "search-library", "accented")}${textAction("Search Spotify", "search-spotify", "accented")}</p>`;

when("input", ".filter-field", (field) => changeWhileTyping({ filter: field.value || null }));

actions({
  "go-tab": (tab) => { const { as } = address.options; address.page = `library/${tab}`; change({ as, filter: null, sort: null, folder: null, scroll: null }); },
  "show-as": (as) => change({ as: as === "grid" ? null : as }),
  "open-sort": (_, event, element) => { const { right, bottom } = element.getBoundingClientRect(); change({ menu: "sort", at: `${Math.round(right)},${Math.round(bottom + 4)}` }); },
  "sort-by": (sort) => change({ sort: sort === sortsHere()[0] ? null : sort, menu: null, at: null }),
  "toggle-library-folder"(path) {
    const open = (address.options.folder ?? "").split(",").filter(Boolean);
    change({ folder: (open.includes(path) ? open.filter((one) => one !== path) : [...open, path]).join(",") || null });
  },
});

export const focusFilter = () => { focusOn(".filter-field"); change({}); };
