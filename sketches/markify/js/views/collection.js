// The pages of songs that belong together: an album, a playlist, Liked Songs, an artist's liked songs
// (collection_header, render_album, render_playlist in views/pages.rs)

import { actions } from "../actions.js";
import { address, change, nameInPage } from "../address.js";
import { html } from "../html.js";
import { albumWith, artistWith, count, length, library, likedOf, playlistWith } from "../library.js";
import { isPlayingFrom, player } from "../player.js";
import { noSongsOnPage, songRows } from "../rows.js";
import { cover, message, pillIcon, playButton, toggleButton } from "../widgets.js";

export function collectionHeader({ picture, round, kind, name, description, lead, facts = [], isQueueable = true, more }) {
  const { page } = address;
  const isOn = isPlayingFrom(page) && player.playing;
  return html`
    <header class="collection-header" data-name="Header">
      <span class="header-art">${cover(picture, 200, { round, fluid: true })}</span>
      <div class="words">
        ${kind && html`<div class="kind" data-name="Kind">${kind}</div>`}
        <h1 class="name" data-name="Title">${name}</h1>
        ${description && html`<p class="description" data-name="Description">${description}</p>`}
        <div class="facts" data-name="Facts">${[lead && html`<span class="lead">${lead}</span>`, ...facts].filter(Boolean).map((fact, i) => html`${i > 0 && html`<span class="dot">·</span>`}${fact}`)}</div>
      </div>
    </header>
    <div class="collection-actions" data-name="Actions">
      ${playButton(`play-or-pause ${page}`, 48, isOn)}
      ${toggleButton("Shuffle", "shuffle", "toggle-shuffle", { box: 36, on: player.shuffle })}
      ${isQueueable && toggleButton("Play all next  ⌥↩", "list-start", `play-next ${page}`, { box: 36 })}
      ${isQueueable && toggleButton("Add all to queue  ⇧↩", "list-end", `add-to-queue ${page}`, { box: 36 })}
      ${more && toggleButton("More", "ellipsis", more, { box: 36 })}
    </div>`;
}

const amount = (songs) => (songs.length ? `${count(songs.length, "song")}, ${length(songs)}` : "No songs yet");
const artistLink = (artist) => html`<a class="link" data-do="go artist/${artist.id}" data-name="Artist link">${artist.name}</a>`;

export function albumPage() {
  const album = albumWith(nameInPage());
  if (!album) return notFound();
  return html`
    ${collectionHeader({ picture: album, kind: album.kind, name: album.name, lead: artistLink(album.artist), facts: [album.year, amount(album.songs)] })}
    ${songRows(album.songs, { from: address.page, lead: "number", compact: true, by: album.artist })}
    <footer class="album-foot" data-name="Label">℗ ${album.year} ${album.label}</footer>`;
}

export function playlistPage() {
  const playlist = playlistWith(nameInPage());
  if (!playlist) return notFound();
  return html`
    ${collectionHeader({
      picture: playlist, kind: "Playlist", name: playlist.name, description: playlist.description,
      lead: playlist.owner, facts: [amount(playlist.songs)], more: playlist.own && `open-more ${playlist.id}`,
    })}
    ${songRows(playlist.songs, { from: address.page, hasAlbum: true })}`;
}

export function likedPage() {
  const { liked } = library();
  return html`
    ${collectionHeader({ picture: "liked", name: "Liked Songs", facts: [amount(liked)] })}
    ${songRows(liked, { from: address.page, hasAlbum: true })}`;
}

export function likedByPage() {
  const artist = artistWith(nameInPage());
  if (!artist) return notFound();
  const songs = likedOf(artist);
  return html`
    ${collectionHeader({ picture: artist, round: true, name: `Liked songs by ${artist.name}`, facts: [amount(songs)] })}
    ${songRows(songs, { from: address.page, hasAlbum: true })}`;
}

export function notFound() {
  noSongsOnPage();
  return message("music", "Nothing here");
}

actions({
  "open-more": (id, _, element) => { const { left, bottom } = element.getBoundingClientRect(); change({ menu: `more:${id}`, at: `${Math.round(left)},${Math.round(bottom + 4)}` }); },
});
