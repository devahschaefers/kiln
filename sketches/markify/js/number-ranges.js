// Numbers as short text for the address: 2, 3, 4, 5, 8 is "2-5,8". They stay in the order given.

export function rangesOf(numbers) {
  const ranges = [];
  for (const number of numbers) (ranges.at(-1)?.[1] === number - 1 ? (ranges.at(-1)[1] = number) : ranges.push([number, number]));
  return ranges.map(([first, last]) => (first === last ? first : `${first}-${last}`)).join(",");
}

/** An address may ask for any range; no list is longer than this */
const LONGEST = 10000;

export function numbersIn(ranges) {
  return (ranges ?? "").split(",").filter(Boolean).flatMap((range) => {
    const [first, last = first] = range.split("-").map(Number);
    return Array.from({ length: Math.min(last - first + 1, LONGEST) }, (_, i) => first + i);
  });
}
