// Numbers that look like chance but are the same each time, as in the app's made-up library
// (splitmix64: fixture.rs in markify-core and markify-lyrics)

const WHOLE = (1n << 64n) - 1n;
export const within64 = (number) => number & WHOLE;

/** A function that gives the next whole number, 0 to 2^64, each time */
export function chance(seed) {
  let state = seed;
  return () => {
    state = within64(state + 0x9e3779b97f4a7c15n);
    let z = state;
    z = within64((z ^ (z >> 30n)) * 0xbf58476d1ce4e5b9n);
    z = within64((z ^ (z >> 27n)) * 0x94d049bb133111ebn);
    return z ^ (z >> 31n);
  };
}

/** What the app's made-up library calls a song */
export const appsNameOf = (song) => `spotify:track:fx${String(song.album.fixture).padStart(4, "0")}${String(song.number - 1).padStart(2, "0")}`;
