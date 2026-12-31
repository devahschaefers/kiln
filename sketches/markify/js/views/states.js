// Pages with nothing on them yet: Home before signing in or with an empty library, and setting up
// playback (views/states.rs)

import { actions } from "../actions.js";
import { goBackOr } from "../address.js";
import { html } from "../html.js";
import { noSongsOnPage } from "../rows.js";
import { done } from "../song-actions.js";
import { icon, message, outlineButton, textAction } from "../widgets.js";

export const signInMessage = () => message("log-in", "Sign in to Spotify", { actions: html`<div class="one-below-another">${outlineButton("Copy sign-in command", "copy-sign-in")}<span>Run it in Terminal</span></div>` });

export const emptyLibraryMessage = () => message("library", "Your library is empty", { actions: outlineButton("Search", "open-search search") });

const STEPS = [
  ["Add your Spotify API key", "Markify plays through Spotify's own player, which needs a key from developer.spotify.com."],
  ["Pair this Mac", "Confirm the pairing once in Spotify. It moves what's playing to Markify once, at volume 0."],
];

export function setUpPage() {
  noSongsOnPage();
  return html`
    <div class="set-up">
      <h1 class="page-title" data-name="Page title">Set up playback</h1>
      <p class="reason">Playback needs a one-time setup.</p>
      <ol>${STEPS.map(([title, detail], i) => html`<li data-name="Step ${i + 1}"><span class="number">${i + 1}</span><span><span class="title">${title}</span><span class="detail">${detail}</span></span></li>`)}</ol>
      <p class="where">In Terminal, in the Markify folder:</p>
      <code data-name="Command">cargo run -p markify-cli -- playback setup</code>
      <p class="note">${icon("info", 14)}<span>Pairing moves what's playing to Markify once, at volume 0. Markify never takes over your other devices.</span></p>
      ${textAction("Back to your library", "leave-set-up", "accented")}
    </div>`;
}

actions({
  "copy-sign-in": () => done("Sign-in command copied"),
  "leave-set-up": () => goBackOr("library/playlists"),
});
