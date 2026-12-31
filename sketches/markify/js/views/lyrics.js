// The lyrics over the whole window, following the song (views/lyrics.rs, lyrics_layout.rs,
// lyrics_paint.rs, and the ground of the cover's colours in lyrics_backdrop.rs)

import { actions } from "../actions.js";
import { address } from "../address.js";
import { channels, css } from "../colour.js";
import { whenDrawn } from "../draw.js";
import { html } from "../html.js";
import { namesOf } from "../library.js";
import { lyricsOf } from "../lyrics.js";
import { player, seek, whenTimePasses } from "../player.js";
import { cover, icon, message } from "../widgets.js";

/** Where the line being sung is, from the top of the window */
const SUNG_AT = 0.36;
/** How bright the lines are that come next, and those that were */
const AHEAD = [0.5, 0.46, 0.36, 0.3, 0.26];
const BEHIND = [0.34, 0.3, 0.22, 0.18];
/** How blurred, 1, 2, 3 lines away and so on */
const BLUR = [0, 0, 0.9, 1.6, 2.4];

export function lyricsPage() {
  const { song } = player;
  if (!song) return html`<div class="lyrics" data-name="Lyrics">${message(null, "Nothing playing")}${closeButton()}</div>`;
  const { kind, lines, isDuet } = lyricsOf(song);
  const { field, pools } = groundOf(song.album.cover);
  return html`
    <div class="lyrics ${kind} ${isDuet && "duet"} ${kind === "none" && "poster"}" data-name="Lyrics" data-key="${song.id}" style="--field:${field}">
      <div class="pools">${pools.map((colour) => html`<span class="pool" style="--pool:${colour}"></span>`)}</div>
      <div class="companion" data-name="Cover beside the lyrics">
        ${cover(song.album, 317, { fluid: true })}
        <div class="song-name">${song.name}</div><div class="song-artists truncated">${namesOf(song.artists)}</div>
        ${kind === "none" && html`<div class="status">Instrumental</div>`}
      </div>
      ${kind !== "none" && html`<div class="lines-window" data-name="Lines"><div class="lines">
        ${lines.map((line, i) => lineOf(line, i, kind))}
        <div class="credit">Lyrics from Spotify</div>
      </div></div>`}
      ${closeButton()}
      <span class="thin-progress" style="--share:${player.at / song.ms}"></span>
    </div>`;
}

const closeButton = () => html`<button class="over-window-button close-lyrics" data-do="toggle-lyrics" data-tip="Close  esc" aria-label="Close" data-name="Close button">${icon("minimize", 16)}</button>`;

function lineOf(line, i, kind) {
  if (line.isRest) return html`<div class="rest ${line.isRight && "right"}" data-line-at="${i}">${kind !== "plain" && html`<i></i><i></i><i></i>`}</div>`;
  const words = line.words.length ? line.words.map((word, n) => html`${n > 0 && " "}<span class="word">${word.text}</span>`) : line.text;
  return html`<div class="lyric ${line.isEcho && "echo"} ${line.isRight && "right"}" data-line-at="${i}" ${kind !== "plain" && html`data-do="seek-to ${line.start}"`} data-name="${line.isEcho ? "Background voice" : "Lyric line"}"><span class="words">${words}</span></div>`;
}

// Following the song

/** The line sung now, or the last one that was: -1 before the first */
function lineNow(lines, at) {
  let now = -1;
  lines.forEach((line, i) => { if (!line.isEcho && line.start <= at + 150) now = i; });
  return now;
}

let shown = { song: null, now: null, width: 0 };
let pulled = 0;
let letGo = 0;

function follow() {
  if (address.page !== "lyrics" || !player.song) return;
  const lines = document.querySelector(".lines");
  const { kind, lines: all } = lyricsOf(player.song);
  document.querySelector(".thin-progress")?.style.setProperty("--share", player.at / player.song.ms);
  if (!lines || kind === "plain") { if (lines) lines.style.transform = `translateY(${-pulled}px)`; return; }
  const now = lineNow(all, player.at);
  const elements = [...lines.querySelectorAll("[data-line-at]")];
  light(all, elements, now, kind);
  const { song, width } = shown;
  if (song === player.song && shown.now === now && width === innerWidth && shown.pulled === pulled) return;
  const isSame = song === player.song && width === innerWidth;
  shown = { song: player.song, now, width: innerWidth, pulled };
  lines.classList.toggle("at-once", !isSame);
  lines.classList.toggle("pulled", pulled !== 0);
  let steps = 0;
  const distance = [];
  // Counted in lines sung: a voice in the background goes with its line, a break doesn't count
  for (let i = Math.max(now, 0); i < all.length; i++) { if (i > Math.max(now, 0) && !all[i].isEcho && !all[i].isRest) steps++; distance[i] = steps; }
  if (now < 0) distance.forEach((d, i) => { distance[i] = d + 1; });
  steps = 0;
  for (let i = now - 1; i >= 0; i--) { if (!all[i].isEcho && !all[i].isRest) steps++; distance[i] = -Math.max(steps, all[i].isEcho ? steps + 1 : 1); }
  elements.forEach((element, i) => {
    const away = distance[i];
    const isNow = away === 0 && !all[i].isRest;
    element.classList.toggle("now", i === now || isNow);
    const list = away > 0 ? AHEAD : BEHIND;
    element.style.setProperty("--light", isNow ? 1 : list[Math.min(Math.abs(away) - 1, list.length - 1)]);
    element.style.setProperty("--blur", pulled ? "0px" : `${BLUR[Math.min(Math.abs(away), 4)]}px`);
  });
  const sung = elements[Math.max(now, 0)];
  lines.style.transform = `translateY(${innerHeight * SUNG_AT - (sung.offsetTop + sung.offsetHeight / 2) - pulled}px)`;
}

/** The words sung so far are white, the one being sung fills from the left */
function light(all, elements, now, kind) {
  elements.forEach((element, i) => {
    const line = all[i];
    if (line.isRest) {
      if (i !== now) return;
      const share = (player.at - line.start) / (line.end - line.start);
      [...element.children].forEach((dot, n) => dot.style.setProperty("--lit", Math.min(Math.max(share * 3 - n, 0), 1)));
      return;
    }
    if (kind !== "by-word" || Math.abs(line.start - player.at) > 20000) return;
    element.querySelectorAll(".word").forEach((word, n) => {
      const { start, end } = line.words[n];
      const share = Math.min(Math.max((player.at - start) / (end - start), 0), 1);
      word.style.setProperty("--sung", share);
      word.classList.toggle("singing", share > 0 && share < 1);
    });
  });
}

whenTimePasses(follow);
whenDrawn(() => { shown.now = null; follow(); });
addEventListener("resize", follow);

/** The wheel moves the lines; a while after it, they go back to the song */
document.addEventListener("wheel", (event) => {
  if (!event.target.closest?.(".lyrics")) return;
  const plain = player.song && lyricsOf(player.song).kind === "plain";
  const most = plain ? Math.max(document.querySelector(".lines").offsetHeight - innerHeight + 260, 0) : Infinity;
  pulled = Math.min(Math.max(pulled + event.deltaY, plain ? 0 : -Infinity), most);
  follow();
  clearTimeout(letGo);
  if (!plain) letGo = setTimeout(() => { pulled = 0; follow(); }, 3000);
}, { passive: true });

/** To the next line sung, or back to the start of this one, or to the one before (step_from in markify-lyrics) */
export function stepLine(delta) {
  const { kind, lines } = lyricsOf(player.song);
  if (kind === "plain" || kind === "none") return;
  const sung = lines.filter((line) => !line.isEcho && !line.isRest);
  const now = sung.findLastIndex((line) => line.start <= player.at);
  const to = delta > 0 || (now >= 0 && player.at - sung[now].start > RESTART_AFTER) ? now + Math.max(delta, 0) : Math.max(now - 1, 0);
  if (!sung[to] || (delta < 0 && now < 0)) return;
  pulled = 0;
  seek(sung[to].start);
}
const RESTART_AFTER = 1500;

actions({ "seek-to": (start) => { pulled = 0; seek(Number(start)); } });

// The bar and the close button go when nobody has moved for a while and the song plays

let resting = 0;
function wake() {
  document.body.classList.remove("resting");
  clearTimeout(resting);
  resting = setTimeout(() => { if (player.playing) document.body.classList.add("resting"); }, 2500);
}
for (const type of ["pointermove", "pointerdown", "keydown", "wheel", "hashchange"]) addEventListener(type, wake, { passive: true });
whenDrawn(() => { if (!player.playing) document.body.classList.remove("resting"); });

// The ground: three soft pools of the cover's colours on a dark field, worked out in OKLab

const linear = (v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
const encoded = (v) => (v <= 0.0031308 ? v * 12.92 : 1.055 * v ** (1 / 2.4) - 0.055);

function toLab(hex) {
  const [r, g, b] = channels(hex).map((v) => linear(v / 255));
  const l = Math.cbrt(0.41222146 * r + 0.53633255 * g + 0.051445995 * b);
  const m = Math.cbrt(0.2119035 * r + 0.6806995 * g + 0.10739696 * b);
  const s = Math.cbrt(0.08830246 * r + 0.28171885 * g + 0.6299787 * b);
  return [0.21045426 * l + 0.7936178 * m - 0.004072047 * s, 1.9779985 * l - 2.4285922 * m + 0.4505937 * s, 0.025904037 * l + 0.78277177 * m - 0.80867577 * s];
}

function fromLch(light, chroma, hue) {
  const at = (c) => {
    const a = c * Math.cos(hue), b = c * Math.sin(hue);
    const l = (light + 0.39633778 * a + 0.21580376 * b) ** 3, m = (light - 0.105561346 * a - 0.06385417 * b) ** 3, s = (light - 0.08948418 * a - 1.2914855 * b) ** 3;
    return [4.0767417 * l - 3.3077116 * m + 0.23096994 * s, -1.268438 * l + 2.6097574 * m - 0.34131938 * s, -0.0041960863 * l - 0.7034186 * m + 1.7076147 * s];
  };
  let c = chroma;
  while (c > 0 && at(c).some((v) => v < -0.0005 || v > 1.0005)) c -= 0.002;
  return css(at(Math.max(c, 0)).map((v) => encoded(Math.min(Math.max(v, 0), 1)) * 255));
}

const chromaOf = ([, a, b]) => Math.hypot(a, b);
/** Dark yellows look like mud: they are drawn toward amber */
const warm = (hue) => { const deg = (((hue * 180) / Math.PI) % 360 + 360) % 360; return ((deg >= 68 && deg < 128 ? 68 + (deg - 68) * 0.3 : deg) * Math.PI) / 180; };

export function groundOf({ colours, main }) {
  const labs = [main, ...colours].map(toLab).sort((a, b) => chromaOf(b) - chromaOf(a));
  const picked = [];
  for (const lab of labs) if (picked.length < 3 && picked.every((other) => Math.hypot(...lab.map((v, i) => v - other[i])) >= 0.12)) picked.push(lab);
  while (picked.length < 3) { const [l, a, b] = picked[0], turn = picked.length === 2 ? -0.45 : 0.45, c = Math.hypot(a, b), h = Math.atan2(b, a) + turn; picked.push([l + turn * 0.3, c * Math.cos(h), c * Math.sin(h)]); }
  const pools = picked.map((lab) => {
    const c = chromaOf(lab), light = Math.min(0.245 + 0.055 * lab[0], 0.3), hue = Math.atan2(lab[2], lab[1]);
    return c < 0.018 ? fromLch(light - 0.02, c, hue) : fromLch(light, Math.min(Math.max(c * 0.8, 0.045), 0.095), warm(hue));
  });
  const mean = [0, 1, 2].map((i) => labs.reduce((sum, lab) => sum + lab[i], 0) / labs.length);
  return { pools, field: fromLch(0.205, Math.min(chromaOf(mean), 0.022), warm(Math.atan2(mean[2], mean[1]))) };
}
