// What plays. There is no sound: only a clock, which stands still until something is played, so
// that pictures of the sketch look the same each time. All of it is in the hash (see address.js).

import { alsoInHash, write, writeSoon } from "./address.js";
import { draw } from "./draw.js";
import { allSongs, library, placeAt, playedLast, songWith } from "./library.js";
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

/** What was played last, offered in the bar while nothing is loaded */
export const toResume = () => ({ song: playedLast[0], context: `album/${playedLast[0].album.id}` });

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

/** Play a page's songs from one of them on; `songs` when they aren't the page's own list */
export function play(context, song, songs = placeAt(context)?.songs ?? [song]) {
  const first = song ?? (player.shuffle ? shuffled(songs) : songs).find((one) => one.playable);
  if (!first) return;
  player.context = context;
  player.order = player.shuffle ? [first, ...shuffled(songs.filter((one) => one !== first))] : [...songs];
  player.place = player.order.indexOf(first);
  start(first);
}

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
  const { song, context } = toResume();
  play(context, song);
}

export function next() {
  if (!player.song) return;
  if (player.queued.length) return start(player.queued.shift());
  while (player.place + 1 < player.order.length) if (player.order[++player.place].playable) return start(player.order[player.place]);
  if (player.repeat === "all") { player.place = player.order.findIndex((song) => song.playable); return start(player.order[player.place]); }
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

/** From the queue panel: a queued song, or one further on in the context */
export function skipToQueued(i) { player.queued.splice(0, i); start(player.queued.shift()); }
export function skipToUpcoming(i) { player.place += i + 1; start(player.order[player.place]); }
export function playAutoplay(i) { const song = autoplay()[i]; player.order.push(song); player.place = player.order.length - 1; start(song); }

// The queue

export function putNext(songs) { player.queued = [...songs, ...player.queued]; }
export function putLast(songs) { player.queued = [...player.queued, ...songs]; }

export function setShuffle(shuffle) {
  player.shuffle = shuffle;
  if (!player.song) return;
  const songs = [...(placeAt(player.context)?.songs ?? player.order)];
  const now = player.order[player.place] ?? player.song;
  player.order = shuffle ? [now, ...shuffled(songs.filter((song) => song !== now))] : songs;
  player.place = player.order.indexOf(now);
}

/** Shuffled, but the same way each time */
function shuffled(songs) {
  const weigh = (song) => [...song.id].reduce((sum, letter) => (sum * 131 + letter.charCodeAt(0)) % 100003, 11);
  return [...songs].sort((a, b) => weigh(a) - weigh(b));
}

/** For Undo: what the queue is now, as a function that brings it back */
export function rememberQueue() {
  const { queued, order, place, context } = player;
  const before = { queued: [...queued], order: [...order], place, context };
  return () => Object.assign(player, before);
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

const idsOf = (songs) => songs.map((song) => song.id).join(",");

alsoInHash({
  names: ["song", "t", "context", "queued", "shuffle", "repeat", "volume", "device", "queue"],
  save: () => ({
    song: player.song?.id,
    t: player.song && Math.floor(player.at / 1000) || null,
    context: player.song && player.context,
    queued: idsOf(player.queued) || null,
    shuffle: player.shuffle ? "on" : null,
    repeat: player.repeat === "off" ? null : player.repeat,
    volume: player.muted ? 0 : player.volume === 0.7 ? null : Math.round(player.volume * 100),
    device: player.device === DEVICES[0] ? null : player.device.id,
    queue: player.isQueueOpen ? "open" : null,
  }),
  load({ song, t, context, queued, shuffle, repeat, volume, device, queue }) {
    player.song = songWith(song) ?? null;
    player.playing = false;
    player.at = Math.min(Number(t ?? 0) * 1000, (player.song?.ms ?? 0));
    player.context = player.song ? context ?? `album/${player.song.album.id}` : null;
    player.queued = (queued ?? "").split(",").map(songWith).filter(Boolean);
    player.shuffle = false;
    player.order = player.song ? [...(placeAt(player.context)?.songs ?? [player.song])] : [];
    player.place = player.order.indexOf(player.song);
    if (shuffle === "on") setShuffle(true);
    player.repeat = repeat ?? "off";
    player.muted = volume === "0";
    player.volume = volume && volume !== "0" ? Number(volume) / 100 : 0.7;
    player.device = DEVICES.find((one) => one.id === device) ?? DEVICES[0];
    player.isQueueOpen = queue === "open";
  },
});

export const isPlaying = (song) => player.song === song;
export const isPlayingFrom = (page) => Boolean(player.song) && player.context === page;
export const likedNow = () => library().liked.includes(player.song);
