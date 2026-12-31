// The bar along the bottom: what plays, the transport, the time, and the buttons at the right end
// (render_bar in views/root.rs)

import { actions } from "../actions.js";
import { address, cover as coverWindow, uncover, change, go } from "../address.js";
import { draw } from "../draw.js";
import { html } from "../html.js";
import { clock, isLiked } from "../library.js";
import * as playing from "../player.js";
import { player, whenTimePasses } from "../player.js";
import { tintOf } from "../colour.js";
import { isWithoutMusic } from "./states.js";
import { justQueued } from "../song-actions.js";
import { cover, glyphButton, icon, playButton, toggleButton, transportButton } from "../widgets.js";

export function bar() {
  if (address.page === "now-playing") return null;
  const song = isWithoutMusic() ? null : player.song;
  const over = address.page === "lyrics";
  return html`
    <div class="bar ${over && "over-lyrics"} ${!song && !isWithoutMusic() && "nothing-loaded"}" data-name="Player bar" style="--tint:${song && !over ? tintOf(song.album.cover.main).bar : "var(--bg)"}">
      ${song ? nowPlaying(song) : isWithoutMusic() ? html`<div class="now"></div>` : resume()}
      ${transport(song)}
      <div class="bar-end">
        ${toggleButton("Lyrics  L", "mic-vocal", "toggle-lyrics", { box: 32, on: over, inert: !song })}
        <span class="queue-button">${toggleButton("Queue  Q", "list-music", "toggle-queue", { box: 32, on: player.isQueueOpen })}
          ${justQueued.length > 0 && !player.isQueueOpen && html`<span class="just-queued" data-key="+${justQueued[0].id}">+${justQueued.length}</span>`}</span>
        ${!isWithoutMusic() && toggleButton("Devices", "monitor-speaker", "open-devices", { box: 32, on: !player.device.isHere })}
        ${volume()}
      </div>
    </div>`;
}

const nowPlaying = (song) => html`
  <div class="now" data-name="Now playing" data-menu="playing">
    <span class="bar-art" data-do="go album/${song.album.id}">${cover(song.album, 56)}<button class="expand" data-do="open-now-playing" data-tip="Now Playing  F" aria-label="Now Playing" data-name="Now Playing button">${icon("maximize", 12)}</button></span>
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
  const inert = isWithoutMusic();
  return html`
  <div class="transport">
    <div class="transport-buttons">
      ${toggleButton("Shuffle", "shuffle", "toggle-shuffle", { inert, box: 32, on: player.shuffle })}
      ${transportButton("Previous  ⌘←", "previous-fill", "previous", { inert, box: 32 })}
      ${playButton("toggle-play", 36, player.playing, { inert })}
      ${transportButton("Next  ⌘→", "next-fill", "next", { inert, box: 32 })}
      ${toggleButton({ off: "Repeat", all: "Repeat one", one: "Repeat off" }[player.repeat], player.repeat === "one" ? "repeat-1" : "repeat", "step-repeat", { inert, box: 32, on: player.repeat !== "off" })}
    </div>
    ${song && seekRow(song)}
  </div>`;
}

/** The time, the line to seek on, the length. The clock moves it by itself (below). */
export const seekRow = (song) => html`
  <div class="seek-row" data-name="Progress">
    <span class="elapsed" data-time="elapsed">${clock(player.at)}</span>
    ${line("seek", player.at / song.ms, "Progress bar")}
    <span class="duration">${clock(song.ms)}</span>
  </div>`;

/** A line to pull on: kind "seek" or "volume", filled to `share` of its width */
export const line = (kind, share, name) => html`
  <span class="line ${kind}" data-line="${kind}" style="--share:${share.toFixed(5)}" data-name="${name}"><span class="track"><span class="reach"></span><span class="fill"></span></span><span class="knob"></span></span>`;

const volume = () => {
  const loud = player.muted ? 0 : player.volume;
  return html`
    ${toggleButton(loud ? "Mute" : "Unmute", loud === 0 ? "volume-x" : loud < 0.5 ? "volume-1" : "volume-2", "toggle-mute", { box: 32 })}
    <span class="volume-box">${line("volume", loud, "Volume")}</span>`;
};

whenTimePasses(() => {
  const { song, at } = player;
  if (!song) return;
  for (const element of document.querySelectorAll("[data-line='seek']")) element.style.setProperty("--share", (at / song.ms).toFixed(5));
  for (const element of document.querySelectorAll("[data-time='elapsed']")) if (!pointed) element.textContent = clock(at);
});

// Pulling on a line, and what time is under the pointer

let held = null;
let pointed = false;

const shareAt = (element, x) => { const { left, width } = element.getBoundingClientRect(); return Math.min(Math.max((x - left) / width, 0), 1); };

function pull(share) {
  if (held.dataset.line === "seek") return playing.seek(share * player.song.ms);
  setVolume(share);
}

export function setVolume(share) {
  player.muted = false;
  player.volume = Math.min(Math.max(share, 0), 1);
  change({});
}

export function followLines() {
  document.addEventListener("pointerdown", (event) => {
    held = event.target.closest("[data-line]");
    if (!held || event.button) return;
    held.setPointerCapture(event.pointerId);
    pull(shareAt(held, event.clientX));
  });
  document.addEventListener("pointermove", (event) => {
    if (held?.isConnected) return pull(shareAt(held, event.clientX));
    const seek = event.target.closest?.("[data-line='seek']");
    if (seek) {
      pointed = true;
      seek.style.setProperty("--pointer", shareAt(seek, event.clientX).toFixed(4));
      seek.parentElement.querySelector("[data-time]").textContent = clock(shareAt(seek, event.clientX) * player.song.ms);
      seek.parentElement.querySelector("[data-time]").classList.add("pointed");
    } else if (pointed) {
      pointed = false;
      document.querySelectorAll(".pointed").forEach((element) => element.classList.remove("pointed"));
      playing.tellTime();
    }
  });
  for (const type of ["pointerup", "pointercancel"]) document.addEventListener(type, () => { held = null; });
}

const andDraw = (task) => () => { task(); change({}); };

actions({
  "toggle-play": playing.playOrPause,
  next: playing.next,
  previous: playing.previous,
  "toggle-shuffle": andDraw(() => playing.setShuffle(!player.shuffle)),
  "step-repeat": andDraw(() => { player.repeat = { off: "all", all: "one", one: "off" }[player.repeat]; }),
  "toggle-mute": andDraw(() => { player.muted = !player.muted; }),
  "toggle-queue": andDraw(() => { player.isQueueOpen = !player.isQueueOpen; }),
  "toggle-lyrics": () => (address.page === "lyrics" ? uncover() : player.song && coverWindow("lyrics")),
  "open-now-playing": () => coverWindow("now-playing"),
  "close-over-window": uncover,
  "open-devices": (_, event) => change({ menu: "devices", at: `${event.clientX},${event.clientY}` }),
});
