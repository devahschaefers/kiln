// Cards with a cover, and shelves of them (card, tile and shelf_title in views/pages.rs)

import { html } from "./html.js";
import { count, likedOf, albumsOf, library } from "./library.js";
import { isPlayingFrom, player } from "./player.js";
import { cover, glyphButton, playButton, sectionRow, textAction } from "./widgets.js";

// What a card shows: { page, title, subtitle, picture, round }

export const likedCard = () => ({ page: "liked", title: "Liked Songs", subtitle: count(library().liked.length, "song"), picture: "liked" });
export const albumCard = (album) => ({ page: `album/${album.id}`, title: album.name, subtitle: album.artist.name + (album.kind === "Album" ? "" : ` · ${album.kind}`), picture: album, by: album.artist });
export const songsAlbumCard = (song) => ({ ...albumCard(song.album), subtitle: song.artists[0].name });
export function playlistCard(playlist) {
  const songs = count(playlist.songs.length, "song");
  const subtitle = playlist.owner === "Spotify" ? playlist.description : playlist.own ? songs : `${playlist.owner} · ${songs}`;
  return { page: `playlist/${playlist.id}`, title: playlist.name, subtitle, picture: playlist };
}
export function artistCard(artist) {
  const liked = likedOf(artist).length, albums = albumsOf(artist).length;
  return { page: `artist/${artist.id}`, title: artist.name, subtitle: [liked && `${liked} liked`, albums && count(albums, "album")].filter(Boolean).join(" · "), picture: artist, round: true };
}

const verbs = (page) => html`<span class="verbs">${glyphButton("Play next  ⌥↩", "list-start", `play-next ${page}`)}${glyphButton("Add to queue  ⇧↩", "list-end", `add-to-queue ${page}`)}</span>`;
const isOn = (page) => isPlayingFrom(page) && player.playing;

/** `rows`: how many rows of cards at most */
export const grid = (cards, { rows } = {}) => html`
  <div class="card-grid" ${rows && html`data-rows="${rows}"`}>
    ${cards.map(({ page, title, subtitle, picture, round }) => html`
      <div class="card ${round && "round"} ${isOn(page) && "playing"}" data-key="${page}" data-do="go ${page}" data-menu="card:${page}" data-name="Card">
        <span class="art">${cover(picture, 156, { round, fluid: true })}${playButton(`play-or-pause ${page}`, 40, isOn(page), { hasTip: true })}</span>
        <span class="title truncated" data-name="Card title">${title}</span>
        <span class="under"><span class="subtitle truncated" data-name="Card subtitle">${subtitle}</span>${!round && verbs(page)}</span>
      </div>`)}
  </div>`;

/** Low cards beside their cover, for "Recently played" */
export const tiles = (cards) => html`
  <div class="tiles">
    ${cards.map(({ page, title, subtitle, picture }) => html`
      <div class="tile" data-key="${page}" data-do="go ${page}" data-menu="card:${page}" data-name="Tile">
        ${cover(picture, 48)}
        <span class="text"><span class="title truncated">${title}</span><span class="subtitle truncated">${subtitle}</span></span>
        ${verbs(page)}
      </div>`)}
  </div>`;

export const shelf = (title, cards, { all, rows = 1 } = {}) => cards.length > 0 && html`
  <section data-key="${title}" data-name="${title}">
    ${sectionRow(title, all && textAction("Show all", `go ${all}`), "shelf")}
    ${grid(cards, { rows })}
  </section>`;
