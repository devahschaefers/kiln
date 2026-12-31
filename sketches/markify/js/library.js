// The music, and what is kept of it: liked songs, playlists, saved albums, followed artists.
// What the owner changes here is gone at a reload.

import { ALBUMS, ARTISTS } from "../data/music.js";
import { appsNameOf, chance, within64 } from "./chance.js";
import { FOLLOWED_ARTISTS, LIKED, MIXES, PLAYED_LAST, PLAYLISTS, SAVED_ALBUMS } from "../data/playlists.js";
import { RECENT_SEARCHES } from "../data/recent-searches.js";

const byId = (list) => new Map(list.map((one) => [one.id, one]));

export const artists = ARTISTS;
export const albums = ALBUMS;
const artistById = byId(ARTISTS);
const albumById = byId(ALBUMS);
export const artistWith = (id) => artistById.get(id);
export const albumWith = (id) => albumById.get(id);

const songs = new Map();
for (const album of ALBUMS) {
  album.artist = artistWith(album.artist);
  album.songs = album.songs.map(({ name, ms, with: others = [], e, gone }, i) => {
    const song = { id: `${album.id}/${i + 1}`, number: i + 1, name, ms, album, artists: [album.artist, ...others.map(artistWith)], explicit: e, playable: !gone };
    songs.set(song.id, song);
    return song;
  });
}
export const allSongs = [...songs.values()];
export const songWith = (id) => songs.get(id);
const songsOf = (ids) => ids.map(songWith);

const withSongs = (playlist) => ({ ...playlist, songs: songsOf(playlist.songs) });

/** What is kept in the library, and what Spotify made and remembers for it */
let kept;
/** The same, as a reload brings it back */
let keptAtFirst;
export const library = () => kept;
export const keepInLibrary = (changes) => { kept = { ...kept, ...changes }; };
const beginWith = (contents) => { kept = contents; keptAtFirst = contents; };
export const fillLibrary = () => beginWith({
  liked: songsOf(LIKED), playlists: PLAYLISTS.map(withSongs), savedAlbums: ALBUMS.slice(0, SAVED_ALBUMS), followedArtists: ARTISTS.slice(0, FOLLOWED_ARTISTS),
  mixes: MIXES.map(withSongs), playedLast: songsOf(PLAYED_LAST),
  recentSearches: RECENT_SEARCHES.search, recentLibrarySearches: RECENT_SEARCHES["library-search"],
});
export const emptyLibrary = () => beginWith({ liked: [], playlists: [], savedAlbums: [], followedArtists: [], mixes: [], playedLast: [], recentSearches: [], recentLibrarySearches: [] });
export const isLibraryEmpty = () => Object.values(kept).every((list) => list.length === 0);
fillLibrary();

export const playlistWith = (id, { playlists, mixes } = kept) => [...playlists, ...mixes].find((playlist) => playlist.id === id);
export const isLiked = (song) => kept.liked.includes(song);
export const likedOf = (artist, { liked } = kept) => liked.filter((song) => song.artists.includes(artist));
export const albumsOf = (artist) => ALBUMS.filter((album) => album.artist === artist);

/** An artist's songs, the "most popular" first: an order that stays the same */
export function popularOf(artist) {
  const weigh = (song) => chance([...appsNameOf(song)].reduce((sum, letter) => within64(sum * 31n + BigInt(letter.charCodeAt(0))), 7n))();
  const weighed = albumsOf(artist).flatMap((album) => album.songs).map((song) => ({ song, weight: weigh(song) }));
  return weighed.sort((a, b) => (a.weight < b.weight ? -1 : 1)).slice(0, 10).map(({ song }) => song);
}

/** The next ones after this one, round and round */
export function alikeTo(artist) {
  const at = ARTISTS.indexOf(artist);
  return Array.from({ length: 20 }, (_, i) => ARTISTS[(at + 1 + i) % ARTISTS.length]);
}

// Playlists

let made = 0;

export function makePlaylist(name, description, songs = []) {
  made += 1;
  const id = `new-${made}`;
  const playlist = { id, name, description, owner: "You", own: true, editable: true, folders: [], cover: null, songs };
  keepInLibrary({ playlists: [playlist, ...kept.playlists] });
  return playlist;
}
export function changePlaylist(id, changes) {
  keepInLibrary({ playlists: kept.playlists.map((playlist) => (playlist.id === id ? { ...playlist, ...changes } : playlist)) });
}
export function deletePlaylist(id) {
  const withoutIt = (pages) => pages.filter((page) => page !== `playlist/${id}`);
  keepInLibrary({
    playlists: kept.playlists.filter((playlist) => playlist.id !== id),
    recentSearches: withoutIt(kept.recentSearches), recentLibrarySearches: withoutIt(kept.recentLibrarySearches),
  });
}

/** The library's playlists in the owner's order, folders where their first playlist is:
    { playlist } or { folder, path, inside: […] } */
export function playlistTree(playlists = kept.playlists, depth = 0) {
  const tree = [];
  for (const playlist of playlists) {
    const folder = playlist.folders[depth];
    if (!folder) { tree.push({ playlist }); continue; }
    if (tree.some((one) => one.folder === folder)) continue;
    const inside = playlists.filter((other) => other.folders[depth] === folder);
    tree.push({ folder, path: playlist.folders.slice(0, depth + 1).join("/"), many: inside.length, inside: playlistTree(inside, depth + 1) });
  }
  return tree;
}

// Search

/** What has all the words: in all of Spotify, or `inLibrary` in what is liked, saved, followed or in a playlist */
export function find(words, { inLibrary } = {}) {
  const wanted = words.trim().toLowerCase().split(/\s+/);
  const has = (...texts) => { const text = texts.join(" ").toLowerCase(); return wanted.every((word) => text.includes(word)); };
  return {
    songs: (inLibrary ? librarySongs() : allSongs).filter((song) => has(song.name, namesOf(song.artists), song.album.name)).slice(0, 20),
    albums: (inLibrary ? kept.savedAlbums : ALBUMS).filter((album) => has(album.name, album.artist.name)).slice(0, 12),
    artists: (inLibrary ? kept.followedArtists : ARTISTS).filter((artist) => has(artist.name)).slice(0, 12),
    playlists: kept.playlists.filter((playlist) => has(playlist.name)).slice(0, 12),
  };
}

const librarySongs = () => [...new Set([...kept.liked, ...kept.playlists.flatMap((playlist) => playlist.songs), ...kept.savedAlbums.flatMap((album) => album.songs)])];

// Places songs are played from: "album/fever", "playlist/deep-focus", "artist/…", "liked", "liked-by/…"

export const placeAt = (page) => placeIn(kept, page);
/** The place as it is after a reload: without what was changed since */
export const placeAfterReload = (page) => placeIn(keptAtFirst, page);

function placeIn(contents, page) {
  const [kind, id] = page.split(/\/(.*)/s);
  const thing = { album: albumWith, playlist: playlistWith, artist: artistWith, "liked-by": artistWith }[kind]?.(id, contents);
  if (kind === "liked") return { page, name: "Liked Songs", songs: contents.liked };
  if (!thing) return null;
  if (kind === "artist") return { page, thing, name: thing.name, songs: popularOf(thing) };
  if (kind === "liked-by") return { page, thing, name: `Liked songs by ${thing.name}`, songs: likedOf(thing, contents) };
  return { page, thing, name: thing.name, songs: thing.songs };
}

// Words

export const clock = (ms) => `${Math.floor(ms / 60000)}:${String(Math.floor(ms / 1000) % 60).padStart(2, "0")}`;
export const count = (n, one, many = `${one}s`) => `${n.toLocaleString("en")} ${n === 1 ? one : many}`;
export function length(songs) {
  const minutes = Math.round(songs.reduce((sum, song) => sum + song.ms, 0) / 60000);
  const hours = Math.floor(minutes / 60), rest = minutes % 60;
  return [hours && `${hours} hr`, (rest || !hours) && `${rest} min`].filter(Boolean).join(" ");
}
export const describe = (songs) => (songs.length === 1 ? `“${songs[0].name}”` : `${songs.length} songs`);
export const namesOf = (artists) => artists.map((artist) => artist.name).join(", ");
