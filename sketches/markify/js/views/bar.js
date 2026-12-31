// The bar along the bottom: what plays, the transport, the time, and the buttons at the right end
// (render_bar in views/root.rs)

import { isSignedIn } from "../account.js";
import { actions } from "../actions.js";
import { address, cover as coverWindow, uncover, change } from "../address.js";
import { html } from "../html.js";
import { clock, isLiked } from "../library.js";
import * as playing from "../player.js";
import { player, whenTimePasses } from "../player.js";
import { tintOf } from "../colour.js";
import { justQueued } from "../song-actions.js";
import { leaveQueue } from "./queue.js";
import { cover, glyphButton, icon, playButton, toggleButton, transportButton } from "../widgets.js";

export function bar() {
  if (address.page === "now-playing") return null;
  const { song } = player;
  const over = address.page === "lyrics";
  return html`
    <div class="bar ${over && "over-lyrics"} ${!song && playing.canPlay() && "nothing-loaded"}" data-name="Player bar" style="--tint:${song && !over ? tintOf(song.album.cover.main).bar : "var(--bg)"}">
      ${song ? nowPlaying(song) : playing.canPlay() ? resume() : html`<div class="now"></div>`}
      ${transport(song)}
      <div class="bar-end">
        ${toggleButton("Lyrics", "mic-vocal", "toggle-lyrics", { box: 32, on: over, inert: !song })}
        <span class="queue-button">${toggleButton("Queue", "list-music", "toggle-queue", { box: 32, on: player.isQueueOpen })}
          ${justQueued.length > 0 && !player.isQueueOpen && html`<span class="just-queued" data-key="+${justQueued[0].id}">+${justQueued.length}</span>`}</span>
        ${isSignedIn() && toggleButton("Devices", "monitor-speaker", "open-devices", { box: 32, on: !player.device.isHere })}
        ${volume()}
      </div>
    </div>`;
}

const nowPlaying = (song) => html`
  <div class="now" data-name="Now playing" data-menu="playing">
    <span class="bar-art" data-do="go album/${song.album.id}">${cover(song.album, 56)}<button class="expand" data-do="toggle-now-playing" data-tip="Now Playing  F" aria-label="Now Playing" data-name="Now Playing button">${icon("maximize", 12)}</button></span>
    <span class="text">
      <span class="title truncated" data-do="reveal ${song.id}" data-name="Playing song title">${song.name}</span>
      <span class="artists truncated">${song.artists.map((artist, i) => html`${i > 0 && ", "}<a class="link" data-do="go artist/${artist.id}" data-name="Artist link">${artist.name}</a>`)}</span>
      ${!player.device.isHere && html`<span class="elsewhere">${icon(player.device.kind, 12)}<span class="truncated">Playing on ${player.device.name}</span></span>`}
    </span>
    ${glyphButton(isLiked(song) ? "Remove from Liked Songs  ⌘S" : "Save to Liked Songs  ⌘S", isLiked(song) ? "heart-fill" : "heart", `toggle-like song:${song.id}`, { kind: "glyph-button heart", on: isLiked(song), box: 28, glyph: 16 })}
  </div>`;

function resume() {
  const { song } = playing.toResume();
  return html`
    <div class="now"><button class="resume" data-do="toggle-play" data-name="Resume">
      ${cover(song.album, 56)}
      <span class="text"><span class="title truncated">Resume “${song.name}”</span><span class="artists truncated">${song.artists[0].name} · last played</span></span>
    </button></div>`;
}

function transport(song) {
  const inert = !playing.canPlay();
  return html`
  <div class="transport">
    <div class="transport-buttons">
      ${toggleButton("Shuffle", "shuffle", "toggle-shuffle", { inert, box: 32, on: player.shuffle })}
      ${transportButton("Previous", "previous-fill", "previous", { inert, box: 32 })}
      ${playButton("toggle-play", 36, player.playing, { inert })}
      ${transportButton("Next", "next-fill", "next", { inert, box: 32 })}
      ${toggleButton("Repeat", player.repeat === "one" ? "repeat-1" : "repeat", "step-repeat", { inert, box: 32, on: player.repeat !== "off" })}
    </div>
    ${song && seekRow(song)}
  </div>`;
}

/** The time, the line to seek on, the length. The clock moves it by itself (below). */
const seekRow = (song) => html`
  <div class="seek-row" data-name="Progress">
    <span class="elapsed ${isPointedAt() && "pointed"}" data-time="elapsed">${clock(timeShown())}</span>
    ${seekLine()}
    <span class="duration">${clock(song.ms)}</span>
  </div>`;

/** A line to pull on: kind "seek" or "volume", filled to `share` of its width */
const line = (kind, share, name) => html`
  <span class="line ${held?.dataset.line === kind && "held"}" data-line="${kind}" style="--share:${share.toFixed(5)}" data-name="${name}"><span class="track"><span class="reach"></span><span class="fill"></span></span><span class="knob"></span></span>`;

export const seekLine = () => line("seek", filledTo(), "Progress bar");

const volume = () => {
  const loud = player.muted ? 0 : player.volume;
  return html`
    ${toggleButton(loud ? "Mute" : "Unmute", loud === 0 ? "volume-x" : loud < 0.5 ? "volume-1" : "volume-2", "toggle-mute", { box: 32 })}
    <span class="volume-box">${line("volume", loud, "Volume")}</span>`;
};

// Pulling on a line. The song goes on till the line is let go; the line and the time beside it
// show where it would go to (slide_to and end_slide in views/root.rs).

let held = null;
/** Which part of the song the progress is pulled to: 0.5 is its middle */
let pulledTo = null;
/** Which part of it the pointer is at while it rests on the bar's line */
let pointedAt = null;

/** (In its first second a song's line is still empty) */
const filledTo = () => pulledTo ?? (player.at < 1000 ? 0 : player.at / player.song.ms);
/** Only the bar tells the time under the pointer: Now Playing doesn't */
const isPointedAt = () => pulledTo == null && pointedAt != null && address.page !== "now-playing";
export function timeShown() {
  const part = pulledTo ?? (isPointedAt() ? pointedAt : null);
  return part == null ? player.at : part * player.song.ms;
}

const shareAt = (element, x) => { const { left, width } = element.getBoundingClientRect(); return Math.min(Math.max((x - left) / width, 0), 1); };

function showTime() {
  if (!player.song) return;
  for (const element of document.querySelectorAll("[data-line='seek']")) element.style.setProperty("--share", filledTo().toFixed(5));
  for (const element of document.querySelectorAll("[data-time='elapsed']")) {
    element.textContent = clock(timeShown());
    element.classList.toggle("pointed", isPointedAt());
  }
}
whenTimePasses(showTime);

function pull(x) {
  const share = shareAt(held, x);
  if (held.dataset.line === "volume") return setVolume(share);
  pulledTo = share;
  showTime();
}

/** The pointer is over `element` now. (A finger rests on nothing.) */
function point(element, { clientX, pointerType }) {
  const seek = pointerType !== "touch" && element?.closest?.(".bar [data-line='seek']");
  if (!seek && pointedAt == null) return;
  pointedAt = seek ? shareAt(seek, clientX) : null;
  if (seek) seek.style.setProperty("--pointer", pointedAt.toFixed(4));
  showTime();
}

function letGo(event) {
  if (!held) return;
  held.classList.remove("held");
  held = null;
  const to = pulledTo;
  pulledTo = null;
  if (to != null) playing.seek(to * player.song.ms);
  point(document.elementFromPoint(event.clientX, event.clientY), event);
}

/** In tenths, as the keys do it: from nothing while it is muted */
const nudgeVolume = (tenths) => setVolume((Math.round((player.muted ? 0 : player.volume) * 10) + tenths) / 10);

function setVolume(share) {
  player.muted = false;
  player.volume = Math.min(Math.max(share, 0), 1);
  change();
}

export function followLines() {
  document.addEventListener("pointerdown", (event) => {
    const line = event.target.closest("[data-line]");
    if (!line || event.button) return;
    held = line;
    held.classList.add("held");
    held.setPointerCapture(event.pointerId);
    pull(event.clientX);
  });
  document.addEventListener("pointermove", (event) => {
    if (held) pull(event.clientX);
    else point(event.target, event);
  });
  for (const type of ["pointerup", "pointercancel"]) document.addEventListener(type, letGo);
}

const andDraw = (task) => () => { task(); change(); };

actions({
  "toggle-play": playing.playOrPause,
  next: playing.next,
  previous: playing.previous,
  "toggle-shuffle": andDraw(() => playing.setShuffle(!player.shuffle)),
  "step-repeat": andDraw(() => { player.repeat = { off: "all", all: "one", one: "off" }[player.repeat]; }),
  "toggle-mute": andDraw(() => { player.muted = !player.muted; }),
  "toggle-queue": andDraw(() => { player.isQueueOpen = !player.isQueueOpen; leaveQueue(); }),
  "nudge-volume": (tenths) => nudgeVolume(Number(tenths)),
  "toggle-lyrics": () => (address.page === "lyrics" ? uncover() : player.song && coverWindow("lyrics")),
  "toggle-now-playing": () => (address.page === "now-playing" ? uncover() : coverWindow("now-playing")),
  "close-over-window": uncover,
  "open-devices": () => change({ menu: "devices" }),
});
