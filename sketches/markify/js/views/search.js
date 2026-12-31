// Search, all of Spotify or only the library (render_search in views/pages.rs, recents.rs)

import { actions, when } from "../actions.js";
import { address, changeWhileTyping, go, isPage, whenArriving } from "../address.js";
import { albumCard, artistCard, playlistCard, shelf } from "../cards.js";
import { draw, focusOn } from "../draw.js";
import { html } from "../html.js";
import { albumWith, artistWith, find, followedArtists, library, playlistWith, savedAlbums, songWith } from "../library.js";
import { noSongsOnPage, songRows } from "../rows.js";
import { cover, glyphButton, icon, keyHint, sectionRow, textAction } from "../widgets.js";
import { RECENT_SEARCHES } from "../../data/recent-searches.js";

let recents = structuredClone(RECENT_SEARCHES);   // of all of Spotify, and of the library

export const searchPage = () => page(find, { keys: "⌘F", placeholder: "Songs, albums, artists, playlists", nothing: (q) => html`Nothing found for “${q}”.` });
export const librarySearchPage = () => page(findInLibrary, {
  keys: "⇧⌘F", placeholder: "Search your library", rows: 2,
  nothing: (q) => html`Nothing in your library matches “${q}”. ${textAction("Search Spotify", "search-spotify", "accented")}`,
});

function page(look, { keys, placeholder, nothing, rows = 1 }) {
  const words = address.options.q ?? "";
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

/** Only what is liked, saved, followed or in a playlist */
function findInLibrary(words) {
  const all = find(words);
  const kept = library();
  const owned = new Set([...kept.liked, ...kept.playlists.flatMap((playlist) => playlist.songs), ...savedAlbums.flatMap((album) => album.songs)]);
  return {
    songs: all.songs.filter((song) => owned.has(song)),
    albums: all.albums.filter((album) => savedAlbums.includes(album)),
    artists: all.artists.filter((artist) => followedArtists.includes(artist)),
    playlists: all.playlists,
  };
}

function recent() {
  noSongsOnPage();
  const list = recents[address.page];
  if (!list.length) return null;
  return html`
    <section data-name="Recent searches">${sectionRow("Recent", textAction("Clear", "clear-recents"), "shelf")}
      ${list.map((page) => {
        const { title, subtitle, picture, round, does } = recentRow(page);
        return html`
          <div class="recent-row" data-key="${page}" data-do="${does}" data-name="Recent search">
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
  "clear-search": () => { document.querySelector(".search-field").value = ""; type(""); focusOn(".search-field"); draw(); },
  "clear-recents": () => { recents[address.page] = []; draw(); },
  "forget-recent": (page) => { recents[address.page] = recents[address.page].filter((other) => other !== page); draw(); },
  "search-spotify": () => go("search", { q: address.options.q ?? address.options.filter }),
});
