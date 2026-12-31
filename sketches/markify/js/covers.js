// Covers, drawn from a few numbers as SVG (the app draws the same six shapes, in fixture.rs).
// Everything is in shares of the cover's side, 0 to 1 from the top left.
//
//   sun       a disc of colour 3 with a thin ring, on a slope from colour 1 to 2
//   rings     around `at`, each `width` wide, in colours 1 2 3 2
//   stripes   turned by `angle`, `width` wide, in colours 1 2 3 4 4
//   tiles     `across` × `across`: 0 1 2 3 a plain tile of that colour, a b c d the same with a circle
//   horizon   a sky from colour 4 to 2, a striped sun of colour 3, the ground of colour 1
//   waves     `bands` bands with `count` waves of `height`, in colours 1 2 3 4 2
//
// `main` is a cover's strongest colour: what the page and the bar are tinted with.

const addresses = new Map();

/** The address of the picture of a cover. The whole picture is in it: a blob: address would be good
    only in this tab, and tools/sketch shows a page again in another browser. */
export function pictureOf(cover) {
  if (!addresses.has(cover)) {
    const drawn = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1" width="600" height="600">${shapes[cover.shape](cover)}</svg>`;
    addresses.set(cover, "data:image/svg+xml," + drawn.replaceAll('"', "'").replace(/[%#<>]/g, encodeURIComponent));
  }
  return addresses.get(cover);
}

const round = (number) => +number.toFixed(4);
const fill = (colour) => `<rect width="1" height="1" fill="${colour}"/>`;
const slope = (id, from, to, [x, y]) => `<linearGradient id="${id}" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="${round(x)}" y2="${round(y)}"><stop stop-color="${from}"/><stop offset="1" stop-color="${to}"/></linearGradient>`;

const shapes = {
  sun: ({ colours: [a, b, c, d], at: [x, y], radius }) =>
    slope("sky", a, b, [0.2 / 0.68, 0.8 / 0.68]) + fill("url(#sky)") +
    `<circle cx="${x}" cy="${y}" r="${radius}" fill="${c}"/>` +
    `<circle cx="${x}" cy="${y}" r="${round(radius + 0.06)}" fill="none" stroke="${d}" stroke-width=".012" opacity=".6"/>`,

  rings({ colours: [a, b, c], at: [x, y], width }) {
    const colours = [a, b, c, b];
    const many = Math.ceil(1.42 / width);
    return fill(a) + Array.from({ length: many }, (_, i) => many - 1 - i)
      .map((i) => `<circle cx="${x}" cy="${y}" r="${round((i + 1) * width)}" fill="${colours[i % 4]}"/>`).join("");
  },

  stripes({ colours: [a, b, c, d], angle, width }) {
    const colours = [a, b, c, d, d];
    const many = Math.ceil(1.42 / width);
    return `<g transform="rotate(${round((angle * 180) / Math.PI)})">` + Array.from({ length: many }, (_, i) =>
      `<rect x="${round(i * width)}" y="-2" width="${round(width + 0.002)}" height="4" fill="${colours[i % 5]}"/>`).join("") + "</g>";
  },

  tiles({ colours: [a, b, c, d], across, tiles }) {
    const side = 1 / across;
    return [...tiles].map((tile, i) => {
      const n = "0123".includes(tile) ? +tile : "abcd".indexOf(tile);
      const x = (i % across) * side, y = Math.floor(i / across) * side;
      const square = `<rect x="${round(x)}" y="${round(y)}" width="${round(side + 0.002)}" height="${round(side + 0.002)}" fill="${[a, b, c, d][n]}"/>`;
      const circle = `<circle cx="${round(x + side / 2)}" cy="${round(y + side / 2)}" r="${round(side * 0.36)}" fill="${[d, a, b, c][n]}"/>`;
      return "0123".includes(tile) ? square : square + circle;
    }).join("");
  },

  horizon({ colours: [a, b, c, d], horizon, at, radius }) {
    const low = radius * 0.55;   // from here down the sun is cut into five
    const bars = [0, 1, 2, 3, 4].map((i) => `<rect y="${round(horizon - ((i + 1) / 5) * low)}" width="1" height="${round((0.55 / 5) * low)}"/>`).join("");
    return slope("sky", d, b, [0, horizon]) + slope("ground", a, b, [0, 1.25]) + fill("url(#sky)") +
      `<clipPath id="cut"><rect width="1" height="${round(horizon - low)}"/>${bars}</clipPath>` +
      `<circle cx="${at}" cy="${horizon}" r="${radius}" fill="${c}" clip-path="url(#cut)"/>` +
      `<g transform="translate(0 ${horizon})"><rect width="1" height="1" fill="url(#ground)"/></g>`;
  },

  waves({ colours: [a, b, c, d], count, height, shift, bands }) {
    const colours = [a, b, c, d, b];
    const edge = Array.from({ length: 81 }, (_, i) => i / 80)
      .map((x) => `${round(x)} ${round(-Math.sin(x * count * 2 * Math.PI + shift) * height)}`).join("L");
    return fill(b) + `<defs><path id="wave" d="M${edge}L1 1.2L0 1.2Z"/></defs>` + Array.from({ length: bands + 1 }, (_, i) =>
      `<use href="#wave" y="${round(i / bands)}" fill="${colours[i % 5]}"/>`).join("");
  },
};
