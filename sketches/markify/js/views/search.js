// Search, all of Spotify or only the library (render_search in views/pages.rs, recents.rs)

import { isSignedIn } from "../account.js";
import { actions, when } from "../actions.js";
import { address, changeWhileTyping, go, isPage, whenArriving } from "../address.js";
import { albumCard, artistCard, playlistCard, shelf } from "../cards.js";
import { draw, focusOn } from "../draw.js";
import { html } from "../html.js";
import { albumWith, artistWith, find, keepInLibrary, library, playlistWith, songWith } from "../library.js";
import { noSongsOnPage, songRows } from "../rows.js";
import { closingMenu } from "../song-actions.js";
import { cover, glyphButton, icon, keyHint, sectionRow, textAction } from "../widgets.js";

export const searchPage = () => page(findEverywhere, { keys: "⌘F", placeholder: "Songs, albums, artists, playlists", nothing: (q) => html`Nothing found for “${q}”.` });
export const librarySearchPage = () => page(findInLibrary, {
  keys: "⇧⌘F", placeholder: "Search your library", rows: 2,
  nothing: (q) => html`Nothing in your library matches “${q}”. ${textAction("Search Spotify", "search-spotify", "accented")}`,
});

/** The words each of the two pages was left with */
const lastWords = {};

/** To one of the pages, with the words it had last or with others, and the keys in its field */
export function openSearch(page, words = lastWords[page]) {
  focusOn(".search-field");
  go(page, { q: words || null });
}

function page(look, { keys, placeholder, nothing, rows = 1 }) {
  const words = address.options.q ?? "";
  lastWords[address.page] = words;
  return html`
    <label class="search-title ${words && "with-words"}" data-name="Search field">
      ${icon("search", 20)}<input class="search-field" value="${words}" placeholder="${placeholder}" spellcheck="false" autocomplete="off" aria-label="${placeholder}">
      ${words ? glyphButton("Clear", "x", "clear-search", { box: 26, glyph: 14 }) : keyHint(keys)}${keyHint("esc")}
    </label>
    ${words.trim() ? results(words.trim(), look(words), nothing, rows) : recent()}`;
}

function results(words, { songs, artists, albums, playlists }, nothing, rows) {
  if (!songs.length) noSongsOnPage();
  const cards = html`
    ${shelf("Artists", artists.map((artist) => ({ ...artistCard(artist), subtitle: "Artist" })), { rows })}
    ${shelf("Albums", albums.map(albumCard), { rows })}
    ${shelf("Playlists", playlists.map(playlistCard), { rows })}`;
  if (![songs, artists, albums, playlists].some((list) => list.length)) return html`<p class="nothing-found" data-name="Nothing found">${nothing(words)}</p>`;
  return html`${songs.length > 0 && html`<section data-name="Songs">${sectionRow("Songs", null, "shelf")}${songRows(songs.slice(0, 8), { from: null, hasAlbum: true, words, cursorAtFirst: true })}</section>`}${cards}`;
}

const findEverywhere = (words) => (isSignedIn() ? find(words) : { songs: [], albums: [], artists: [], playlists: [] });

const findInLibrary = (words) => find(words, { inLibrary: true });

/** Which of the library's lists this page shows: each of the two pages has its own */
const recentsKey = () => (isPage("library-search") ? "recentLibrarySearches" : "recentSearches");

function recent() {
  noSongsOnPage();
  const list = library()[recentsKey()];
  if (!list.length) return null;
  return html`
    <section data-name="Recent searches">${sectionRow("Recent", textAction("Clear", "clear-recents"), "shelf")}
      ${list.map((page) => {
        const { title, subtitle, picture, round, does } = recentRow(page);
        return html`
          <div class="recent-row" data-key="${page}" data-do="${does}" data-menu="recent:${page}" data-name="Recent search">
            ${cover(picture, 40, { round })}<span class="text"><span class="title truncated">${title}</span><span class="subtitle truncated">${subtitle}</span></span>
            ${glyphButton("Remove", "x", `forget-recent ${page}`, { box: 36 })}
          </div>`;
      })}
    </section>`;
}

export function recentRow(page) {
  const [kind, id] = page.split(/[/:](.*)/s);
  if (kind === "artist") { const artist = artistWith(id); return { title: artist.name, subtitle: "Artist", picture: artist, round: true, does: `go ${page}` }; }
  if (kind === "album") { const album = albumWith(id); return { title: album.name, subtitle: `${album.kind} · ${album.artist.name}`, picture: album, does: `go ${page}` }; }
  if (kind === "playlist") { const playlist = playlistWith(id); return { title: playlist.name, subtitle: `Playlist · ${playlist.owner}`, picture: playlist, does: `go ${page}` }; }
  const song = songWith(id);
  return { title: song.name, subtitle: `Song · ${song.artists[0].name}`, picture: song.album, does: `play ${page}` };
}

const type = (words) => changeWhileTyping({ q: words || null, rows: null });
when("input", ".search-field", (field) => type(field.value));
whenArriving(() => { if (isPage("search") || isPage("library-search")) focusOn(".search-field"); });

actions({
  "clear-search": () => { type(""); focusOn(".search-field"); draw(); },
  "clear-recents": () => { keepInLibrary({ [recentsKey()]: [] }); draw(); },
  "forget-recent": closingMenu((page) => { keepInLibrary({ [recentsKey()]: library()[recentsKey()].filter((other) => other !== page) }); draw(); }),
  "open-search": (page) => openSearch(page),
  "search-spotify": () => openSearch("search", address.options.q ?? address.options.filter),
  "search-for": (words) => openSearch("search", words),
  "search-library": () => openSearch("library-search", address.options.filter),
});
