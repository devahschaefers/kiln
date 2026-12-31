// Now Playing: the cover and the transport over the whole window (views/now_playing.rs, and the
// ground of now_playing_backdrop.rs)

import { address } from "../address.js";
import { pictureOf } from "../covers.js";
import { html } from "../html.js";
import { clock, namesOf, placeAt } from "../library.js";
import { autoplay, player, upcoming } from "../player.js";
import { cover, icon, message, playButton, toggleButton, transportButton } from "../widgets.js";
import { line } from "./bar.js";

export function nowPlayingPage() {
  const { song, context } = player;
  if (!song) return html`<div class="now-playing" data-name="Now Playing">${message(null, "Nothing playing")}${corner()}</div>`;
  const place = context && placeAt(context);
  const next = [...player.queued, ...upcoming(), ...autoplay()].slice(0, 3);
  return html`
    <div class="now-playing" data-name="Now Playing">
      <div class="blurred" data-key="${song.album.id}"><img src="${pictureOf(song.album.cover)}" alt=""><img src="${pictureOf(song.album.cover)}" alt=""></div>
      <div class="shade"></div>
      <div class="column">
        ${cover(song.album, 516, { fluid: true })}
        <h1 class="name truncated" data-do="reveal ${song.id}" data-name="Playing song title">${song.name}</h1>
        <div class="under-name truncated"><span class="artists">${song.artists.map((artist, i) => html`${i > 0 && ", "}<a class="link" data-do="go artist/${artist.id}" data-name="Artist link">${artist.name}</a>`)}</span><span class="dot">·</span><a class="link" data-do="go album/${song.album.id}" data-name="Album link">${song.album.name}</a></div>
        <div class="progress" data-name="Progress">${line("seek", player.at / song.ms, "Progress bar")}<div class="times"><span data-time="elapsed">${clock(player.at)}</span><span>${clock(song.ms)}</span></div></div>
        <div class="transport-buttons" data-name="Transport">
          ${toggleButton("Shuffle", "shuffle", "toggle-shuffle", { box: 36, on: player.shuffle })}
          ${transportButton("Previous  ⌘←", "previous-fill", "previous", { box: 44 })}
          ${playButton("toggle-play", 56, player.playing)}
          ${transportButton("Next  ⌘→", "next-fill", "next", { box: 44 })}
          ${toggleButton("Repeat", player.repeat === "one" ? "repeat-1" : "repeat", "step-repeat", { box: 36, on: player.repeat !== "off" })}
        </div>
      </div>
      ${place && html`<button class="playing-from" data-do="go ${place.page}" data-name="Playing from"><span>Playing from</span><span class="place truncated">${place.name}</span></button>`}
      ${corner()}
      ${next.length > 0 && html`<div class="next-up" data-name="Next"><div class="label">Next</div>${next.map((one) => html`<div class="next-row">${cover(one.album, 36)}<span class="text"><span class="title truncated">${one.name}</span><span class="artists truncated">${namesOf(one.artists)}</span></span></div>`)}</div>`}
    </div>`;
}

const corner = () => html`
  <div class="corner">
    <button class="over-window-button" data-do="toggle-lyrics" data-tip="Lyrics  L" aria-label="Lyrics" data-name="Lyrics button">${icon("mic-vocal", 16)}</button>
    <button class="over-window-button" data-do="close-over-window" data-tip="Close  esc" aria-label="Close" data-name="Close button">${icon("minimize", 16)}</button>
  </div>`;
