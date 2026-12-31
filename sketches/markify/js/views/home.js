// Home (render_home in views/pages.rs)

import { albumCard, artistCard, likedCard, playlistCard, shelf, songsAlbumCard, tiles } from "../cards.js";
import { html } from "../html.js";
import { isSignedIn } from "../account.js";
import { isLibraryEmpty, library } from "../library.js";
import { noSongsOnPage } from "../rows.js";
import { sectionRow } from "../widgets.js";
import { emptyLibraryMessage, signInMessage } from "./states.js";

export function homePage() {
  noSongsOnPage();
  if (!isSignedIn()) return signInMessage();
  const title = html`<h1 class="page-title" data-name="Page title">Home</h1>`;
  if (isLibraryEmpty()) return html`${title}${emptyLibraryMessage()}`;
  const { playlists, savedAlbums, followedArtists, mixes, playedLast } = library();
  const seen = new Set();
  const last = playedLast.filter(({ album }) => !seen.has(album) && seen.add(album)).slice(0, 8);
  return html`
    ${title}
    <section data-name="Recently played">${sectionRow("Recently played", null, "shelf")}${tiles(last.map(songsAlbumCard))}</section>
    ${shelf("Your playlists", [likedCard(), ...playlists.map(playlistCard)], { all: "library/playlists" })}
    ${shelf("Saved albums", savedAlbums.map(albumCard), { all: "library/albums" })}
    ${shelf("Artists you follow", followedArtists.map(artistCard), { all: "library/artists" })}
    ${shelf("Made for you", mixes.map(playlistCard))}`;
}
