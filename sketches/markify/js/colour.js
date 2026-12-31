// Colours worked out from a cover's own (hearth/src/art.rs and kiln-core's color.rs)

const BG = [0x15, 0x15, 0x15];
const BODY = [0xcc, 0xcc, 0xcc];
const META = [0x7d, 0x7d, 0x7d];

export const channels = (hex) => [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16));
export const css = (rgb) => `rgb(${rgb.map(Math.round).join(" ")})`;
export const mix = (from, to, amount) => from.map((v, i) => v + (to[i] - v) * amount);

export function toHsl(rgb) {
  const [r, g, b] = rgb.map((v) => v / 255);
  const max = Math.max(r, g, b), min = Math.min(r, g, b), range = max - min, l = (max + min) / 2;
  if (!range) return [0, 0, l];
  const s = l > 0.5 ? range / (2 - max - min) : range / (max + min);
  const h = max === r ? (g - b) / range + (g < b ? 6 : 0) : max === g ? (b - r) / range + 2 : (r - g) / range + 4;
  return [h * 60, s, l];
}

export function fromHsl([h, s, l]) {
  const at = (n) => { const k = (n + h / 30) % 12; return l - s * Math.min(l, 1 - l) * Math.max(-1, Math.min(k - 3, 9 - k, 1)); };
  return [at(0), at(8), at(4)].map((v) => v * 255);
}

const light = (rgb) => rgb.map((v) => v / 255).map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)).reduce((sum, v, i) => sum + v * [0.2126, 0.7152, 0.0722][i], 0);
const contrast = (a, b) => { const [x, y] = [light(a), light(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };

/** The wash behind a page and the bar's tint, muted until text reads well on it (art_tint) */
export function tintOf(hex) {
  const [h, s] = toHsl(channels(hex));
  const wash = fromHsl([h, Math.min(s * 0.55, 0.38), 0.34]);
  const fit = (amount) => {
    for (; amount > 0; amount -= 0.01) {
      const ground = mix(BG, wash, amount);
      if (contrast(BODY, ground) >= 7 && contrast(META, ground) >= 3) return css(ground);
    }
    return css(BG);
  };
  return { top: fit(0.42), bar: fit(0.16) };
}
