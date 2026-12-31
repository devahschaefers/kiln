// An artist's page (render_artist in views/pages.rs)

import { actions } from "../actions.js";
import { address, change, nameInPage } from "../address.js";
import { albumCard, artistCard, grid, shelf } from "../cards.js";
import { html } from "../html.js";
import { albumsOf, alikeTo, artistWith, count, library, likedOf, popularOf } from "../library.js";
import { isPlayingFrom, player } from "../player.js";
import { songRows } from "../rows.js";
import { cover, glyphButton, icon, playButton, sectionRow, textAction } from "../widgets.js";
import { collectionHeader, notFound } from "./collection.js";

export function artistPage() {
  const artist = artistWith(nameInPage());
  if (!artist) return notFound();
  const liked = likedOf(artist);
  const { savedAlbums, followedArtists } = library();
  const saved = savedAlbums.filter((album) => album.artist === artist);
  const facts = [liked.length && count(liked.length, "liked song"), saved.length && count(saved.length, "saved album"), followedArtists.includes(artist) && "Following"].filter(Boolean);
  const [lead, ...rest] = facts.length ? facts : [`${artist.followers.toLocaleString("en")} followers`, artist.genres.join(", ")];
  const popular = popularOf(artist);
  const albums = albumsOf(artist);
  const { more, fans } = address.options;
  const alike = alikeTo(artist).map((other) => ({ ...artistCard(other), subtitle: "Artist" }));
  return html`
    ${collectionHeader({ picture: artist, round: true, kind: "Artist", name: artist.name, facts: [lead, ...rest], isQueueable: false })}
    ${liked.length > 0 && likedSongsCard(artist, liked)}
    <section data-name="Popular">
      ${sectionRow("Popular", null, "shelf")}
      ${songRows(more ? popular : popular.slice(0, 5), { from: address.page, compact: true, by: artist, hasAlbum: true })}
      ${popular.length > 5 && html`<div class="show-more">${textAction(more ? "Show less" : "Show more", "toggle-more-popular")}</div>`}
    </section>
    ${shelf("Albums", albums.filter((album) => album.kind !== "Single").map(yearCard), { rows: 9 })}
    ${shelf("Singles and EPs", albums.filter((album) => album.kind === "Single").map(yearCard), { rows: 9 })}
    <section data-name="Fans also like">
      ${sectionRow("Fans also like", textAction(fans ? "Show less" : "Show all", "toggle-all-fans"), "shelf")}
      ${grid(alike, { rows: fans ? null : 1 })}
    </section>`;
}

const yearCard = (album) => ({ ...albumCard(album), subtitle: album.kind === "Album" ? String(album.year) : `${album.year} · ${album.kind}` });

function likedSongsCard(artist, liked) {
  const page = `liked-by/${artist.id}`;
  const isOn = isPlayingFrom(page) && player.playing;
  return html`
    <div class="liked-songs-card" data-do="go ${page}" data-menu="card:${page}" data-name="Liked songs card">
      <span class="picture">${cover(artist, 56, { round: true })}<span class="heart">${icon("heart-fill", 10)}</span></span>
      <span class="text"><span class="title">Liked songs</span><span class="subtitle truncated">${count(liked.length, "song")} by ${artist.name}</span></span>
      <span class="verbs">${glyphButton("Play next  ⌥↩", "list-start", `play-next ${page}`)}${glyphButton("Add to queue  ⇧↩", "list-end", `add-to-queue ${page}`)}</span>
      ${playButton(`play-or-pause ${page}`, 40, isOn, { hasTip: true })}
    </div>`;
}

actions({
  "toggle-more-popular": () => change({ more: address.options.more ? null : "yes" }),
  "toggle-all-fans": () => change({ fans: address.options.fans ? null : "all" }),
});
