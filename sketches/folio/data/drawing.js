// What the documents' formulas and charts are drawn with. Lengths are in points, as on the page.

/** Formulas: frac("a", "b"), sub("τ", "m"), equation("…", 2) */
export const frac = (over, under) => `<span class="frac"><span>${over}</span><span>${under}</span></span>`;
export const sub = (of, below) => `<i>${of}</i><sub>${below}</sub>`;
export const equation = (formula, number) => `<div class="equation" data-anchor="eq-${number}"><span></span><span>${formula}</span><span>(${number})</span></div>`;

const round = (n) => Math.round(n * 10) / 10;
const pathOf = (points) => points.map(([x, y], i) => `${i ? "L" : "M"}${round(x)} ${round(y)}`).join("");

/** Noise that is the same each time: a number from -1 to 1 for each n */
export const noise = (n) => (Math.sin(n * 127.1 + 311.7) * 43758.5453 % 1 + 1) % 1 * 2 - 1;

/** A chart with axes. `series`: { points: [[x, y]…], color, dashed, dots, band } in the axes' units;
    x and y: { from, to, ticks: [[value, words]…], name } */
export function chart({ width, height, x, y, series, left = 30, bottom = 26, top = 6, right = 6, grid = false, after = "" }) {
  const across = (value) => left + ((value - x.from) / (x.to - x.from)) * (width - left - right);
  const down = (value) => height - bottom - ((value - y.from) / (y.to - y.from)) * (height - bottom - top);
  const base = height - bottom;
  const place = (points) => points.map(([a, b]) => [across(a), down(b)]);
  const drawn = series.map(({ points, color, dashed, dots, band, thick = 1.2 }) => {
    if (band) return `<path d="${pathOf([...place(points), ...place(band).reverse()])}Z" fill="${color}" opacity=".18"/>`;
    if (dots) return place(points).map(([a, b]) => `<circle cx="${round(a)}" cy="${round(b)}" r="${dots}" fill="${color}"/>`).join("");
    return `<path d="${pathOf(place(points))}" fill="none" stroke="${color}" stroke-width="${thick}" ${dashed ? 'stroke-dasharray="4 2.5"' : ""}/>`;
  });
  return `<svg class="chart" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}">
    ${grid ? y.ticks.map(([value]) => `<path d="M${left} ${round(down(value))}H${width - right}" stroke="#d8d8d8" stroke-width=".5"/>`).join("") : ""}
    ${drawn.join("")}
    <path d="M${left} ${top}V${base}H${width - right}" fill="none" stroke="#333" stroke-width=".7"/>
    ${x.ticks.map(([value, words = value]) => `<path d="M${round(across(value))} ${base}v3" stroke="#333" stroke-width=".7"/><text x="${round(across(value))}" y="${base + 11}" text-anchor="middle">${words}</text>`).join("")}
    ${y.ticks.map(([value, words = value]) => `<path d="M${left} ${round(down(value))}h-3" stroke="#333" stroke-width=".7"/><text x="${left - 5}" y="${round(down(value)) + 2.6}" text-anchor="end">${words}</text>`).join("")}
    ${x.name ? `<text x="${(left + width - right) / 2}" y="${height - 3}" text-anchor="middle">${x.name}</text>` : ""}
    ${y.name ? `<text transform="translate(8 ${(top + base) / 2}) rotate(-90)" text-anchor="middle">${y.name}</text>` : ""}
    ${after}
  </svg>`;
}

/** Upright bars side by side: groups [[name, value, value…]…], one color per value */
export function bars({ width, height, groups, colors, to, ticks, left = 34, bottom = 18, top = 8 }) {
  const slot = (width - left) / groups.length;
  const thick = Math.min(26, (slot * 0.7) / colors.length);
  const base = height - bottom;
  const tall = (value) => (value / to) * (base - top);
  return `<svg class="chart" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}">
    ${ticks.map((value) => `<path d="M${left} ${round(base - tall(value))}H${width}" stroke="#d5dade" stroke-width=".5"/><text x="${left - 5}" y="${round(base - tall(value)) + 2.6}" text-anchor="end">${value}</text>`).join("")}
    ${groups.map(([name, ...values], g) => values.map((value, i) => `<rect x="${round(left + slot * (g + 0.5) + thick * (i - values.length / 2))}" y="${round(base - tall(value))}" width="${round(thick - 1)}" height="${round(tall(value))}" fill="${colors[i]}"/>`).join("") + `<text x="${round(left + slot * (g + 0.5))}" y="${base + 12}" text-anchor="middle">${name}</text>`).join("")}
    <path d="M${left} ${base}H${width}" stroke="#444" stroke-width=".7"/>
  </svg>`;
}
