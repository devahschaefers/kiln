// The small parts every view shares (hearth/src/widgets.rs, music.rs and art.rs).
// Their looks are in css/widgets.css.

import { html } from "./html.js";
import { pictureOf } from "./covers.js";
import { library } from "./library.js";

/** (With its whole address: browsers differ in what a relative one in a CSS variable is relative to) */
export const icon = (name, size) => html`<span class="icon" style="--shape:url(${new URL(`../icons/${name}.svg`, import.meta.url)})${size && `;--glyph:${size}px`}"></span>`;

const nameOf = (tip) => tip.split("  ")[0];

/** A glyph that does something. `tip` says what, and after two spaces with which keys. */
export const glyphButton = (tip, shape, does, { kind = "glyph-button", on, inert, glyph, box, hasTip = true } = {}) => html`
  <button class="${kind} ${on && "on"}" data-do="${does}" ${hasTip && html`data-tip="${tip}"`} aria-label="${nameOf(tip)}" data-name="${nameOf(tip)} button" ${inert && "disabled"}
    style="${box && `--box:${box}px;`}${glyph && `--glyph:${glyph}px`}">${icon(shape)}</button>`;

/** The larger ones, of the player: these show no tip, unless `hasTip` */
export const transportButton = (tip, shape, does, options) => glyphButton(tip, shape, does, { kind: "transport-button", hasTip: false, ...options });
export const toggleButton = (tip, shape, does, options) => transportButton(tip, shape, does, { kind: "transport-button toggle", ...options });
export const pillIcon = (tip, shape, does, options) => glyphButton(tip, shape, does, { kind: "pill-icon", ...options });

export const playButton = (does, size, isPlaying, { inert, hasTip, name = isPlaying ? "Pause" : "Play" } = {}) => html`
  <button class="play-button" style="--box:${size}px" data-do="${does}" ${hasTip && html`data-tip="${name}"`} aria-label="${name}" data-name="${name} button" ${inert && "disabled"}>${icon(isPlaying ? "pause-fill" : "play-fill")}</button>`;

export const textAction = (name, does, kind) => html`<button class="text-action ${kind}" data-do="${does}" data-name="${name} button">${name}</button>`;
export const primaryButton = (name, does, { disabled, kind } = {}) => html`<button class="primary-button ${kind}" data-do="${does}" data-name="${name} button" ${disabled && "disabled"}>${name}</button>`;
export const outlineButton = (name, does) => html`<button class="outline-button" data-do="${does}" data-name="${name} button">${name}</button>`;

/** A heading over a part of a page, with what can be done at its right end */
export const sectionRow = (name, after, kind) => html`<div class="section-row ${kind}"><h2 data-name="${name} heading">${name}</h2>${after}</div>`;

export const popoverItem = (name, does, { chosen, keys, icon: shape, opens, isAt } = {}) => html`
  <button class="popover-item ${chosen && "chosen"} ${isAt && "at"}" data-do="${does}" data-name="${name} menu item">
    ${chosen != null && html`<span class="check-mark">${chosen && "✓"}</span>`}${shape && icon(shape, 13)}<span class="truncated">${name}</span>
    ${keys && html`<span class="key-hint">${keys}</span>`}${opens && icon("chevron-right", 13)}
  </button>`;

export const keyHint = (keys) => html`<span class="key-hint">${keys}</span>`;

// Covers

const corner = (size) => (size <= 48 ? 4 : size <= 120 ? 6 : 8);

/** The cover of an album, a playlist or an artist, `size` points wide; without one a tile with a note.
    "liked" is Liked Songs. */
export function cover(thing, size, { round, name = "Cover", fluid } = {}) {
  const box = `${fluid ? "" : `width:${size}px;height:${size}px;`}border-radius:${round ? "50%" : `${corner(size)}px`}`;
  if (thing === "liked") return likedCover(size, box, fluid);
  if (thing.cover) return html`<img class="cover ${fluid && "fluid"}" src="${pictureOf(thing.cover)}" alt="" draggable="false" data-name="${name}" style="${box}">`;
  return html`<span class="cover missing ${fluid && "fluid"}" data-name="${name}" style="${box}">${icon(round ? "user" : "music", Math.max(size * 0.34, 12))}</span>`;
}

/** Liked Songs: the covers of the latest four albums, and from 120 points on a heart; only a heart without songs */
function likedCover(size, box, fluid) {
  const albums = [...new Set(library().liked.map((song) => song.album))].slice(0, 4);
  if (!albums.length) return html`<span class="cover liked-cover without-songs ${fluid && "fluid"}" data-name="Liked Songs cover" style="${box}">${icon("heart", Math.max(size * 0.42, 11))}</span>`;
  return html`<span class="cover liked-cover ${fluid && "fluid"}" data-name="Liked Songs cover" style="${box}">
    ${albums.map((album) => html`<img src="${pictureOf(album.cover)}" alt="" draggable="false">`)}
    ${size >= 120 && html`<span class="heart">${icon("heart-fill")}</span>`}</span>`;
}

export const folderTile = (size) => html`<span class="folder-tile" style="width:${size}px;height:${size}px;border-radius:${corner(size)}px">${icon("folder", Math.max(size * 0.5, 13))}</span>`;

/** What is over the page when there is little to show: a glyph, a title, what to do */
export const message = (shape, title, { detail, actions } = {}) => html`
  <div class="message" data-name="${title} message">
    ${shape && html`<span class="badge">${icon(shape, 20)}</span>`}
    <div class="title">${title}</div>
    ${detail && html`<div class="detail">${detail}</div>`}
    ${actions && html`<div class="actions">${actions}</div>`}
  </div>`;

/** `text` with the starts of its words that were searched for brighter */
export function marked(text, words) {
  const wanted = (words ?? "").split(/\s+/).filter(Boolean).map((word) => word.replace(/[^\p{L}\p{N}]/gu, "\\$&"));
  if (!wanted.length) return text;
  return text.split(new RegExp(`(?<![\\p{L}\\p{N}])(${wanted.join("|")})`, "giu")).map((part, i) => (i % 2 ? html`<mark>${part}</mark>` : part));
}
