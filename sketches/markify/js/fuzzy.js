// How ⌘K finds a title by some of its letters: "lnd" finds "Late Night Drive" (fuzzy_match and tidy
// in views/palette.rs)

const isInWord = (letter) => /[\p{L}\p{N}]/u.test(letter);

/** Whether `words` are in `text` in order, how well, and where: { score, ranges: [[from, to], …] }, or null.
    Starts of words count most, then letters that follow each other, then short titles. */
export function fuzzyMatch(words, text) {
  const wanted = [...words.toLowerCase().replace(/\s/g, "")];
  const letters = [...text];
  const startsWord = letters.map((_, i) => i === 0 || !isInWord(letters[i - 1]));
  let best = null;
  // From each word on: the first letters that fit aren't always the best
  for (let from = 0; from < letters.length; from++) {
    if (!startsWord[from]) continue;
    const ranges = [];
    let score = 0, found = 0;
    for (let i = from; i < letters.length && found < wanted.length; i++) {
      if (letters[i].toLowerCase() !== wanted[found]) continue;
      score += startsWord[i] ? 10 : 1;
      if (ranges.at(-1)?.[1] === i) { score += 5; ranges.at(-1)[1] = i + 1; } else ranges.push([i, i + 1]);
      found++;
    }
    score = score * 4 - Math.floor(letters.length / 4);
    if (found === wanted.length && (!best || score > best.score)) best = { score, ranges, isTidy: isTidy(ranges, startsWord) };
  }
  return best;
}

/** Not letters strewn over the title: one or two pieces, the first at the start of a word, or all at starts of words */
const isTidy = (ranges, startsWord) => (ranges.length <= 2 && startsWord[ranges[0][0]]) || ranges.every(([from]) => startsWord[from]);

/** `text` cut where the ranges begin and end: { text, isFound } */
export function piecesOf(text, ranges) {
  const letters = [...text];
  const pieces = [];
  let end = 0;
  for (const [from, to] of [...ranges, [letters.length, letters.length]]) {
    pieces.push({ text: letters.slice(end, from).join(""), isFound: false }, { text: letters.slice(from, to).join(""), isFound: true });
    end = to;
  }
  return pieces.filter((piece) => piece.text);
}
