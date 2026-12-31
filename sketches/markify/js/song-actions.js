// What can be done with songs, from a row, a card, a menu, a key or ⌘K: play, queue, like, add to a
// playlist, and take it back (interact.rs, edits.rs). A `target` names them:
//   song:<id>   album/<id>   playlist/<id>   artist/<id>   liked   liked-by/<id>   selection

import { actions } from "./actions.js";
import { address, change, go } from "./address.js";
import { draw } from "./draw.js";
import * as library from "./library.js";
import { describe, placeAt, songWith } from "./library.js";
import * as player from "./player.js";
import { selectedSongs } from "./rows.js";
import { showToast } from "./views/toast.js";

export function songsOf(target) {
  if (target === "selection") return selectedSongs();
  if (target.startsWith("song:")) return target.slice(5).split(",").map(songWith);
  return placeAt(target)?.songs ?? [];
}

const undos = [];

/** Say what was done; Undo and ⌘Z call `restore` */
export function done(text, restore) {
  if (restore) undos.push(restore);
  showToast(text, { canUndo: Boolean(restore) });
  draw();
}

export function undo() {
  const restore = undos.pop();
  restore?.();
  showToast(restore ? "Undone" : "Nothing to undo");
  draw();
}

// Playing

export function play(target) {
  if (target.startsWith("song:")) return player.play(null, songsOf(target)[0], songsOf(target));
  player.play(target);
}

/** Play this place, or pause it when it is what plays */
export const playOrPause = (target) => (player.isPlayingFrom(target) ? player.playOrPause() : play(target));

/** The songs in the queue that were just put there: they light up */
export let justQueued = [];

function place(target, isNext) {
  const songs = songsOf(target).filter((song) => song.playable);
  if (!songs.length) return;
  const restore = player.rememberQueue();
  if (!player.player.song) {
    player.play(null, songs[0], songs.slice(0, 1));
    player.putLast(songs.slice(1));
    return done(`Playing ${describe(songs)}`);
  }
  (isNext ? player.putNext : player.putLast)(songs);
  justQueued = songs;
  setTimeout(() => { justQueued = []; draw(); }, 1200);
  done(`${isNext ? "Playing next" : "Added to queue"}: ${describe(songs)}`, restore);
}

export const playNext = (target) => place(target, true);
export const addToQueue = (target) => place(target, false);

// The library

const kept = () => { const before = library.library(); return () => library.keepLibrary(before); };
const said = (verb, songs, towards, name) => (songs.length === 1 ? `${verb} ${towards} ${name}` : `${verb} ${songs.length} songs ${towards} ${name}`);

export function toggleLike(target) {
  const songs = songsOf(target);
  if (!songs.length) return;
  const restore = kept();
  const { liked } = library.library();
  const removes = songs.every(library.isLiked);
  const rest = liked.filter((song) => !songs.includes(song));
  library.keepLibrary({ liked: removes ? rest : [...songs, ...rest] });
  done(removes ? said("Removed", songs, "from", "Liked Songs") : said("Added", songs, "to", "Liked Songs"), restore);
}

export function addToPlaylist(id, target) {
  const restore = kept();
  const songs = songsOf(target);
  const playlist = library.playlistWith(id);
  library.changePlaylist(id, { songs: [...playlist.songs, ...songs] });
  done(said("Added", songs, "to", playlist.name), restore);
}

export function removeFromPlaylist(id, target) {
  const restore = kept();
  const songs = songsOf(target);
  const playlist = library.playlistWith(id);
  library.changePlaylist(id, { songs: playlist.songs.filter((song) => !songs.includes(song)) });
  if (address.options.rows) change({ rows: null });
  done(said("Removed", songs, "from", playlist.name), restore);
}

/** To where a song comes from: what plays when it plays, or else its album */
export function reveal(song) {
  const place = player.isPlaying(song) && player.player.context && placeAt(player.player.context);
  const page = place ? place.page : `album/${song.album.id}`;
  go(page, { rows: String((place?.songs ?? song.album.songs).indexOf(song) + 1) });
}

const closing = (task) => (rest) => { if (address.options.menu) change({ menu: null, at: null }); task(rest); };

actions({
  go: closing((page) => go(page)),
  play: closing(play),
  "play-or-pause": playOrPause,
  "play-next": closing(playNext),
  "add-to-queue": closing(addToQueue),
  "toggle-like": closing(toggleLike),
  "add-to-playlist": closing((rest) => { const [id, target] = rest.split(" "); addToPlaylist(id, target); }),
  "remove-from-playlist": closing((rest) => { const [id, target] = rest.split(" "); removeFromPlaylist(id, target); }),
  reveal: closing((id) => reveal(songWith(id))),
  "copy-link": closing(() => done("Link copied")),
  undo,
});
