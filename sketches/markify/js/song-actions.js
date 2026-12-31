// What can be done with songs, from a row, a card, a menu, a key or ⌘K: play, queue, like, add to a
// playlist (interact.rs, edits.rs). A `target` names them:
//   song:<id>   album/<id>   playlist/<id>   artist/<id>   liked   liked-by/<id>   selection

import { actions } from "./actions.js";
import { address, change, go } from "./address.js";
import { draw } from "./draw.js";
import { numbersIn } from "./number-ranges.js";
import * as library from "./library.js";
import { describe, placeAt, songWith } from "./library.js";
import * as player from "./player.js";
import { selectedSongs } from "./rows.js";
import { showToast } from "./views/toast.js";

export function songsOf(target) {
  if (target === "selection") return selectedSongs();
  if (target.startsWith("song:")) return target.slice(5).split(",").map(songWith).filter(Boolean);
  return placeAt(target)?.songs ?? [];
}

/** Say what was done, and keep it in the address. Only what was done to the queue can be undone. */
export function done(text, { canUndo } = {}) {
  showToast(text, { canUndo });
  change();
}
export const queueDone = (text) => done(text, { canUndo: true });

export function undo() {
  const canUndo = player.canUndoQueue();
  player.undoQueue();
  done(canUndo ? "Undone" : "Nothing to undo");
}

// Playing

export function play(target) {
  if (placeAt(target)) player.play(target);
  else player.play(null, { songs: songsOf(target) });
}

/** Play this place, or pause it when it is what plays */
export const playOrPause = (target) => (player.isPlayingFrom(target) ? player.playOrPause() : play(target));

/** The songs in the queue that were just put there: they light up */
export let justQueued = [];

function place(target, isNext) {
  const songs = songsOf(target).filter((song) => song.playable);
  if (!songs.length) return;
  if (!player.player.song) {
    player.play(null, { songs: songs.slice(0, 1) });
    if (songs.length > 1) player.putLast(songs.slice(1));
    return done(`Playing ${describe(songs)}`);
  }
  (isNext ? player.putNext : player.putLast)(songs);
  justQueued = songs;
  setTimeout(() => { justQueued = []; draw(); }, 1200);
  queueDone(`${isNext ? "Playing next" : "Added to queue"}: ${describe(songs)}`);
}

export const playNext = (target) => place(target, true);
export const addToQueue = (target) => place(target, false);

// The library

const said = (verb, songs, towards, name) => (songs.length === 1 ? `${verb} ${towards} ${name}` : `${verb} ${songs.length} songs ${towards} ${name}`);

export function toggleLike(target) {
  const songs = songsOf(target);
  if (!songs.length) return;
  const { liked } = library.library();
  const removes = songs.every(library.isLiked);
  const rest = liked.filter((song) => !songs.includes(song));
  library.keepInLibrary({ liked: removes ? rest : [...songs, ...rest] });
  done(removes ? said("Removed", songs, "from", "Liked Songs") : said("Added", songs, "to", "Liked Songs"));
}

export function addToPlaylist(id, target) {
  const songs = songsOf(target);
  const playlist = library.playlistWith(id);
  library.changePlaylist(id, { songs: [...playlist.songs, ...songs] });
  done(said("Added", songs, "to", playlist.name));
}

/** `rows` of its list, "2-5,8": the same song further down stays */
export function removeFromPlaylist(id, rows) {
  const numbers = numbersIn(rows);
  const playlist = library.playlistWith(id);
  const songs = numbers.map((number) => playlist.songs[number - 1]);
  library.changePlaylist(id, { songs: playlist.songs.filter((_, i) => !numbers.includes(i + 1)) });
  if (address.options.rows) change({ rows: null });
  done(said("Removed", songs, "from", playlist.name));
}

/** To where a song comes from: what plays when it plays, or else its album */
export function reveal(song) {
  const place = player.isPlaying(song) && player.player.context && placeAt(player.player.context);
  const page = place ? place.page : `album/${song.album.id}`;
  go(page, { rows: String((place?.songs ?? song.album.songs).indexOf(song) + 1) });
}

/** What a menu does closes it first */
export const closingMenu = (task) => (...given) => { if (address.options.menu) change({ menu: null, at: null }); task(...given); };

actions({
  go: closingMenu((page) => go(page)),
  play: closingMenu(play),
  "play-liked-from": (i) => player.play("liked", { place: Number(i) }),
  "play-or-pause": playOrPause,
  "play-next": closingMenu(playNext),
  "add-to-queue": closingMenu(addToQueue),
  "toggle-like": closingMenu(toggleLike),
  "add-to-playlist": closingMenu((rest) => { const [id, target] = rest.split(" "); addToPlaylist(id, target); }),
  "remove-from-playlist": closingMenu((rest) => { const [id, rows] = rest.split(" "); removeFromPlaylist(id, rows); }),
  reveal: closingMenu((id) => reveal(songWith(id))),
  "copy-link": closingMenu(() => done("Link copied")),
  undo,
});
