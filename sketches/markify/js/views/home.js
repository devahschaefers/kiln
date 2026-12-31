// Home (render_home in views/pages.rs)

import { albumCard, artistCard, likedCard, playlistCard, shelf, songsAlbumCard, tiles } from "../cards.js";
import { html } from "../html.js";
import { followedArtists, library, mixes, playedLast, savedAlbums } from "../library.js";
import { noSongsOnPage } from "../rows.js";
import { sectionRow } from "../widgets.js";

export function homePage() {
  noSongsOnPage();
  const seen = new Set();
  const last = playedLast.filter(({ album }) => !seen.has(album) && seen.add(album)).slice(0, 8);
  return html`
    <h1 class="page-title" data-name="Page title">Home</h1>
    <section data-name="Recently played">${sectionRow("Recently played", null, "shelf")}${tiles(last.map(songsAlbumCard))}</section>
    ${shelf("Your playlists", [likedCard(), ...library().playlists.map(playlistCard)], { all: "library/playlists" })}
    ${shelf("Saved albums", savedAlbums.map(albumCard), { all: "library/albums" })}
    ${shelf("Artists you follow", followedArtists.map(artistCard), { all: "library/artists" })}
    ${shelf("Made for you", mixes.map(playlistCard))}`;
}
