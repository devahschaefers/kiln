// What plays. There is no sound: only a clock, which stands still until something is played, so
// that pictures of the sketch look the same each time. All of it is in the hash (see address.js).

import "./account.js";   // its library comes first: songs are played from it
import { alsoInHash, write, writeSoon } from "./address.js";
import { draw } from "./draw.js";
import { allSongs, library, placeAfterReload, placeAt, songWith } from "./library.js";
import { numbersIn, rangesOf } from "./number-ranges.js";
import { DEVICES } from "../data/devices.js";

export const player = {
  song: null,
  /** Where in the song, in ms */
  at: 0,
  playing: false,
  /** The page the songs come from: "album/fever" (placeAt in library.js), or null */
  context: null,
  /** The context's songs in the order they are played, and where in it we are */
  order: [], place: -1,
  /** Songs put in the queue by hand: they come before the rest of the context */
  queued: [],
  shuffle: false,
  repeat: "off",          // off, all, one
  volume: 0.7, muted: false,
  device: DEVICES[0],
  isQueueOpen: false,
};

/** What was played last, offered in the bar while nothing is loaded; null in a library where nothing was */
export function toResume() {
  const [song] = library().playedLast;
  return song ? { song, context: `album/${song.album.id}` } : null;
}
export const canPlay = () => Boolean(player.song || toResume());

/** The rest of the context */
export const upcoming = () => player.order.slice(player.place + 1);

/** What Spotify goes on with when the context is nearly over */
export function autoplay() {
  if (!player.song || player.repeat !== "off" || upcoming().length > 2) return [];
  const from = allSongs.indexOf(player.song);
  return [3, 41, 87, 123, 158, 200, 243, 290].map((step) => allSongs[(from + step * 7) % allSongs.length]).filter((song) => song.playable && !player.order.includes(song));
}

export const nextSong = () => player.queued[0] ?? upcoming()[0] ?? (player.repeat === "all" ? player.order[0] : autoplay()[0]);

// Playing

/** Play a page's songs, from the one at `place` on; `songs` when they aren't the page's own list */
export function play(context, { songs = placeAt(context)?.songs ?? [], place = firstPlace(songs) } = {}) {
  if (!songs[place]) return;
  player.context = context;
  Object.assign(player, inOrder(songs, place, player.shuffle));
  start(songs[place]);
}

const firstPlace = (songs) => songs.indexOf((player.shuffle ? shuffled(songs) : songs).find((song) => song.playable));

/** The order `songs` are played in, and where in it we are when the one at `place` plays */
const inOrder = (songs, place, isShuffled) => (isShuffled
  ? { order: [songs[place], ...shuffled(songs.filter((_, i) => i !== place))], place: 0 }
  : { order: [...songs], place });

function start(song) {
  player.song = song;
  player.at = 0;
  setPlaying(true);
}

export function setPlaying(playing) {
  player.playing = playing;
  lastFrame = performance.now();
  if (playing && !frame) frame = requestAnimationFrame(advance);
  write();
  draw();
}

export function playOrPause() {
  if (player.song) return setPlaying(!player.playing);
  const last = toResume();
  if (last) play(last.context, { place: placeAt(last.context).songs.indexOf(last.song) });
}

export function next() {
  if (!player.song) return;
  if (player.queued.length) return start(player.queued.shift());
  while (player.place + 1 < player.order.length) if (player.order[++player.place].playable) return start(player.order[player.place]);
  if (player.repeat === "all") { player.place = player.order.findIndex((song) => song.playable); return start(player.order[player.place] ?? player.song); }
  const [song] = autoplay();
  if (song) { player.order.push(song); player.place += 1; start(song); }
}

export function previous() {
  if (!player.song) return;
  if (player.at > 3000 || player.place <= 0) return seek(0);
  while (player.place > 0) if (player.order[--player.place].playable) return start(player.order[player.place]);
  seek(0);
}

export function seek(ms) {
  if (!player.song) return;
  player.at = Math.min(Math.max(ms, 0), player.song.ms - 500);
  tellTime();
  writeSoon();
}

// The queue. What comes next is counted over the songs queued by hand, then the rest of the context,
// then what Spotify goes on with: 0 is the next song. Each change can be undone while the same song plays.

export const nextSongs = () => [...player.queued, ...upcoming(), ...autoplay()];
/** How many of them can be moved and taken out: those Spotify adds can't */
export const movable = () => player.queued.length + upcoming().length;

/** Play one of them now, without those before it in its part */
export function skipTo(i) {
  const byHand = player.queued.length;
  if (i < byHand) { player.queued.splice(0, i); return start(player.queued.shift()); }
  if (i >= movable()) { player.order.push(nextSongs()[i]); player.place = player.order.length - 1; }
  else player.place += 1 + i - byHand;
  start(player.order[player.place]);
}

export function putNext(songs) { rememberQueue(); player.queued = [...songs, ...player.queued]; }
export function putLast(songs) { rememberQueue(); player.queued = [...player.queued, ...songs]; }

/** In front of all, or behind those queued by hand; it is one of them then. Gives where it is now. */
export function moveToTop(i) { player.queued.unshift(pull(i)); return 0; }
export function moveToEndOfQueued(i) { return player.queued.push(pull(i)) - 1; }

export function moveInQueue(from, to) {
  const wasByHand = from < player.queued.length;
  const song = pull(from);
  const byHand = player.queued.length;
  if (to < byHand || (to === byHand && wasByHand)) player.queued.splice(to, 0, song);
  else player.order.splice(player.place + 1 + to - byHand, 0, song);
}

export const removeFromQueue = (i) => void pull(i);
export function clearQueued() { rememberQueue(); player.queued = []; }

function pull(i) {
  rememberQueue();
  const byHand = player.queued.length;
  return (i < byHand ? player.queued.splice(i, 1) : player.order.splice(player.place + 1 + i - byHand, 1))[0];
}

/** What the queue was before each change */
let queuesBefore = [];
function rememberQueue() {
  const { song, place, queued, order } = player;
  queuesBefore.push({ song, place, queued: [...queued], order: [...order] });
}
export function canUndoQueue() {
  const before = queuesBefore.at(-1);
  return Boolean(before) && before.song === player.song && before.place === player.place;
}
export function undoQueue() {
  if (canUndoQueue()) Object.assign(player, queuesBefore.pop());
  else queuesBefore = [];
}

export function setShuffle(shuffle) {
  player.shuffle = shuffle;
  if (!player.song) return;
  const now = player.order[player.place] ?? player.song;
  Object.assign(player, orderFrom(placeAt(player.context ?? "")?.songs ?? player.order, now, shuffle));
}

/** The order `songs` are played in when `song` plays, which needn't be one of them */
function orderFrom(songs, song, isShuffled) {
  const place = songs.indexOf(song);
  return place < 0 ? { order: isShuffled ? shuffled(songs) : [...songs], place } : inOrder(songs, place, isShuffled);
}

/** Shuffled, but the same way each time */
function shuffled(songs) {
  const weigh = (song) => [...song.id].reduce((sum, letter) => (sum * 131 + letter.charCodeAt(0)) % 100003, 11);
  return [...songs].sort((a, b) => weigh(a) - weigh(b));
}

// The clock

const listeners = [];
/** `task` runs on every frame while something plays, and when the time is changed by hand */
export const whenTimePasses = (task) => listeners.push(task);
export const tellTime = () => listeners.forEach((task) => task());

let frame = 0;
let lastFrame = 0;
let lastKept = 0;

function advance(now) {
  frame = 0;
  if (!player.playing) return;
  player.at += Math.max(now - lastFrame, 0);
  lastFrame = now;
  if (player.at >= player.song.ms) {
    if (player.repeat === "one") player.at = 0;
    else next();
  }
  tellTime();
  if (now - lastKept > 5000) { lastKept = now; write(); }
  if (player.playing && !frame) frame = requestAnimationFrame(advance);
}

// The hash

//   context    the page the songs come from: the song's album when it isn't said, "none" for songs played alone
//   queued     the songs queued by hand: fever/3,dear-fire/5
//   played     the context's songs up to where we are in it, and
//   upcoming   the rest of them, by the songs' numbers in the library, when they aren't what the context
//              gives by itself: after shuffling, or something was moved or taken out. "none" for no songs.

const idsOf = (songs) => songs.map((song) => song.id).join(",");
const numbersOf = (songs) => rangesOf(songs.map((song) => allSongs.indexOf(song))) || "none";

const songsWithNumbers = (numbers) => numbersIn(numbers === "none" ? "" : numbers).map((number) => allSongs[number]).filter(Boolean);

/** The two parts of the order, as the context gives them by itself after a reload */
function orderByItself() {
  if (!player.song) return { played: [], upcoming: [] };
  const { order, place } = orderFrom(placeAfterReload(player.context ?? "")?.songs ?? [player.song], player.song, player.shuffle);
  return { played: order.slice(0, place + 1), upcoming: order.slice(place + 1) };
}

/** Of one part of the order, what the hash says: nothing when it is as `byItself` */
const numbersIfChanged = (songs, byItself) => (numbersOf(songs) === numbersOf(byItself) ? null : numbersOf(songs));

alsoInHash({
  names: ["song", "t", "context", "queued", "played", "upcoming", "shuffle", "repeat", "volume", "device", "queue"],
  save: () => ({
    song: player.song?.id,
    t: player.song && Math.floor(player.at / 1000) || null,
    context: player.song && (player.context ?? "none"),
    queued: idsOf(player.queued) || null,
    played: numbersIfChanged(player.order.slice(0, player.place + 1), orderByItself().played),
    upcoming: numbersIfChanged(upcoming(), orderByItself().upcoming),
    shuffle: player.shuffle ? "on" : null,
    repeat: player.repeat === "off" ? null : player.repeat,
    volume: player.muted ? 0 : player.volume === 0.7 ? null : Math.round(player.volume * 100),
    device: player.device === DEVICES[0] ? null : player.device.id,
    queue: player.isQueueOpen ? "open" : null,
  }),
  load: loadPlayer,
});

/** Nothing plays, and all is as at first */
export const stopAll = () => loadPlayer({});

function loadPlayer({ song, t, context, queued, played, upcoming, shuffle, repeat, volume, device, queue }) {
  player.song = songWith(song) ?? null;
  player.playing = false;
  player.at = Math.min(Math.max(Number(t) || 0, 0) * 1000, (player.song?.ms ?? 0));
  player.context = !player.song || context === "none" ? null : context ?? `album/${player.song.album.id}`;
  player.queued = (queued ?? "").split(",").map(songWith).filter(Boolean);
  player.shuffle = shuffle === "on";
  const byItself = orderByItself();
  const before = played ? songsWithNumbers(played) : byItself.played;
  player.order = [...before, ...(upcoming ? songsWithNumbers(upcoming) : byItself.upcoming)];
  player.place = before.length - 1;
  queuesBefore = [];
  player.repeat = ["all", "one"].includes(repeat) ? repeat : "off";
  player.muted = volume === "0";
  player.volume = Math.min((Number(volume) || 70) / 100, 1);
  player.device = DEVICES.find((one) => one.id === device) ?? DEVICES[0];
  player.isQueueOpen = queue === "open";
}

export const isPlaying = (song) => player.song === song;
export const isPlayingFrom = (page) => Boolean(player.song) && player.context === page;
export const likedNow = () => library().liked.includes(player.song);
