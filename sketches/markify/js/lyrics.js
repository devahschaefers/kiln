// The words of a song and when each is sung. The app's made-up library works its timing out of the
// song's number and length, and this does the same, so both show the same line at the same moment
// (markify-lyrics/src/fixture.rs, derive.rs, assemble.rs).
//
// lyricsOf(song) gives { kind, lines }.
//   kind    words   each word has its time            lines   only the lines have one
//           plain   nothing has                       none    instrumental: no lines
//   lines   { start, end, text, words: [{ text, start, end }], isRight, isEcho, isRest }
//           An echo is sung in the background; a rest is a long break, shown as three dots.

import { ALLOTMENT, NIGHT_BUS, PAPER_BOATS, TWO_KITCHENS } from "../data/lyrics.js";

const worked = new Map();

export function lyricsOf(song) {
  if (!worked.has(song)) worked.set(song, workOut(song));
  return worked.get(song);
}

function workOut(song) {
  const seed = numberOf(`spotify:track:fx${String(song.album.fixture).padStart(4, "0")}${String(song.number - 1).padStart(2, "0")}`);
  const which = Number(seed % 10n);
  if (which === 9) return { kind: "none", lines: [] };
  if (which === 8) return { kind: "plain", lines: ALLOTMENT.trim().split("\n").map((text) => ({ text: typeset(text), words: [], isRest: !text })) };
  const isByWord = which <= 5;
  const words = which <= 3 ? NIGHT_BUS : which <= 5 ? TWO_KITCHENS : PAPER_BOATS;
  return { kind: isByWord ? "words" : "lines", isDuet: words === TWO_KITCHENS, lines: withRests(timed(words, seed, song.ms, isByWord)) };
}

// Numbers that look like chance but are the same each time (FNV-1a and splitmix64, as in the app)

const WHOLE = (1n << 64n) - 1n;

function numberOf(text) {
  let number = 0xcbf29ce484222325n;
  for (const letter of text) number = ((number ^ BigInt(letter.charCodeAt(0))) * 0x100000001b3n) & WHOLE;
  return number;
}

function chance(seed) {
  let state = seed;
  return (low, high) => {
    state = (state + 0x9e3779b97f4a7c15n) & WHOLE;
    let z = state;
    z = ((z ^ (z >> 30n)) * 0xbf58476d1ce4e5b9n) & WHOLE;
    z = ((z ^ (z >> 27n)) * 0x94d049bb133111ebn) & WHOLE;
    z ^= z >> 31n;
    return low + (Number(z >> 11n) / 2 ** 53) * (high - low);
  };
}

// Singing

function syllables(word) {
  const letters = word.toLowerCase().replace(/[^a-z]/g, "");
  let many = (letters.replace(/^y/, "").match(/[aeiouy]+/g) ?? []).length;
  const isSilent = letters.length > 3 && /[^aeiou]e$/.test(letters) && !/[^aeiou]le$/.test(letters);
  if (isSilent && many > 1) many -= 1;
  return Math.max(many, 1);
}

function sing(text, start, unit, hold, between) {
  const parts = text.split(/\s+/);
  let at = start;
  const words = parts.map((part, i) => {
    const isLast = i === parts.length - 1;
    let lasts = (syllables(part) + 0.4) * unit * between(0.85, 1.15);
    if (isLast) lasts = lasts * 1.3 + hold;
    const word = { text: typeset(part), start: Math.round(at), end: Math.round(at + lasts) };
    at += lasts;
    if (!isLast && /[,;:?!]$/.test(part)) at += unit * between(0.6, 1.1);
    return word;
  });
  return { words, end: at };
}

function timed(song, seed, length, isByWord) {
  const between = chance(seed ^ 0x6c7972696373n);
  const pace = between(215, 265);
  const lines = [];
  let at = between(6500, 9500);
  for (;;) {
    for (const part of song.trim().split(/^\[/m).filter(Boolean)) {
      const [name, ...written] = part.trim().split("\n");
      for (const line of written) {
        if (at > length - 9000) return lines;
        const [, marks, sung] = line.match(/^([>= ]*)(.*)$/);
        const isRight = marks.includes(">");
        const hold = marks.includes("=") ? between(1300, 2100) : 0;
        const [, lead, echo] = sung.match(/^(.*?)(?: \((.*)\))?$/);
        const unit = pace * between(0.92, 1.08);
        const { words, end } = sing(lead, at, unit, hold, between);
        let next = end + between(320, 760);
        if (isByWord) {
          lines.push({ text: typeset(lead), words, start: Math.round(at), end: Math.round(end), isRight });
          if (echo) {
            const from = end - (end - at) * 0.22;
            const answer = sing(echo, from, unit * 0.95, 250, between);
            lines.push({ text: typeset(echo), words: answer.words, start: Math.round(from), end: Math.round(answer.end), isRight, isEcho: true });
            next = Math.max(next, answer.end + 150);
          }
        } else {
          if (echo) next += unit * 4;
          lines.push({ text: typeset(lead), words: [], start: Math.round(at), end: Math.round(next) });
          if (echo) lines.push({ text: typeset(echo), words: [], start: Math.round(at), end: Math.round(next), isEcho: true });
        }
        at = next;
      }
      if (name.includes("~")) {
        if (!isByWord) lines.push({ isBreak: true, start: Math.round(at + 600) });
        at += between(8000, 11000);
      } else at += between(900, 1600);
    }
  }
}

const LONG_REST = 3000;

function withRests(lines) {
  const all = [];
  let sungUntil = 0;
  let breakAt = null;
  for (const line of lines) {
    if (line.isBreak) { breakAt = line.start; continue; }
    if (!line.isEcho && line.start - sungUntil >= LONG_REST) {
      const start = breakAt ?? (sungUntil && sungUntil + 300);
      all.push({ isRest: true, start, end: line.start - 250, text: "", words: [], isRight: line.isRight });
    }
    breakAt = null;
    sungUntil = Math.max(sungUntil, line.end);
    all.push(line);
  }
  return all;
}

const typeset = (text) => text.replaceAll("'", "’");
