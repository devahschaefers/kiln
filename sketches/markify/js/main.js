// Which view draws which layer, and which page is which. Start reading here.

import { actions, followClicks } from "./actions.js";
import { address, change, followHash, isCovered } from "./address.js";
import { layer } from "./draw.js";
import { html } from "./html.js";
import { followKeys } from "./keys.js";
import { followSongDrags } from "./song-drag.js";
import { player } from "./player.js";
import { playRow } from "./rows.js";
import { followPointer } from "./tooltip.js";
import { artistPage } from "./views/artist.js";
import { bar, followLines } from "./views/bar.js";
import { albumPage, likedByPage, likedPage, playlistPage } from "./views/collection.js";
import { dialogs } from "./views/dialogs.js";
import { homePage } from "./views/home.js";
import { libraryPage } from "./views/library-pages.js";
import { lyricsPage } from "./views/lyrics.js";
import { menus } from "./views/menus.js";
import { nowPlayingPage } from "./views/now-playing.js";
import { overPage, wash } from "./views/page.js";
import { palette } from "./views/palette.js";
import { followQueueDrags, queuePanel } from "./views/queue.js";
import { librarySearchPage, searchPage } from "./views/search.js";
import { sidebar } from "./views/sidebar.js";
import { emptyLibraryPage, setUpPage, signInPage } from "./views/states.js";
import { toastPill } from "./views/toast.js";

const pages = {
  home: homePage,
  search: searchPage,
  "library-search": librarySearchPage,
  library: libraryPage,
  album: albumPage,
  playlist: playlistPage,
  liked: likedPage,
  "liked-by": likedByPage,
  artist: artistPage,
  "set-up": setUpPage,
  "sign-in": signInPage,
  "empty-library": emptyLibraryPage,
};

/** Pages over the whole window */
const overWindow = { lyrics: lyricsPage, "now-playing": nowPlayingPage };

const kindOfPage = () => address.page.split("/")[0];

function page() {
  document.body.classList.toggle("is-playing", player.playing);
  if (isCovered()) return null;
  const view = pages[kindOfPage()] ?? homePage;
  return html`<div class="page ${kindOfPage()}" data-key="${address.page}">${view()}</div>`;
}

layer("page", page);
layer("wash", wash);
layer("sidebar", () => (isCovered() ? null : sidebar()));
layer("over-page", overPage);
layer("queue", queuePanel);
layer("full-window", () => overWindow[address.page]?.());
layer("bar", bar);
layer("toast", toastPill);
layer("dialogs", dialogs);
layer("palette", palette);
layer("menu", menus);

actions({
  "play-row-from-menu": (number) => { change({ menu: null, at: null }); playRow(Number(number)); },
  restart: () => change({ update: null }),
});

followClicks();
followKeys();
followLines();
followQueueDrags();
followSongDrags();
followPointer();
followHash();
