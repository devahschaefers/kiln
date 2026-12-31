// Dialogs: a new playlist, a playlist's details, deleting one, signing out (views/playlist_dialog.rs,
// account.rs). The address says which is open: dialog=new-playlist, edit:<id>, delete:<id>, sign-out

import { isSignedIn, leaveAccount } from "../account.js";
import { actions, when } from "../actions.js";
import { address, change, forgetTrail, go, leaveForGood, whenArriving } from "../address.js";
import { draw, focusOn, whenDrawn } from "../draw.js";
import { html } from "../html.js";
import * as library from "../library.js";
import { playlistWith } from "../library.js";
import { stopAll } from "../player.js";
import { done, songsOf } from "../song-actions.js";
import { cover, outlineButton, primaryButton, textAction } from "../widgets.js";

/** The songs a new playlist begins with */
let firstSongs = [];
/** What the name field holds since it was typed in; a playlist needs a name */
let nameTyped = null;

export function dialogs() {
  const box = boxNow();
  return box && html`<div class="scrim" data-do="dismiss-scrim">${box}</div>`;
}

function boxNow() {
  if (!address.options.dialog || !isSignedIn()) return null;
  const [kind, id] = address.options.dialog.split(":");
  const playlist = playlistWith(id);
  return { "new-playlist": () => details("New playlist", null, "Create"), edit: () => playlist && details("Edit details", playlist, "Save"), delete: () => playlist && ask(`Delete “${playlist.name}”?`, "Delete", `delete-playlist ${id}`, "danger"), "sign-out": () => ask("Sign out of Spotify?", "Sign out", "sign-out") }[kind]?.();
}

/** The address may ask for one about a playlist that isn't there: then nothing is open */
whenDrawn(() => { if (address.options.dialog && !boxNow()) close(); });

const buttons = (name, does, { kind, disabled } = {}) => html`<div class="buttons">${outlineButton("Cancel", "close-dialog")}${primaryButton(name, does, { kind, disabled })}</div>`;

const ask = (question, name, does, kind) => html`<div class="modal dialog narrow" data-name="${question}"><h1>${question}</h1>${buttons(name, does, { kind })}</div>`;

function details(title, playlist, name) {
  const fields = html`
    <div class="fields">
      <input class="playlist-name" value="${playlist?.name}" placeholder="Name" aria-label="Name" data-name="Name field">
      <input class="playlist-description" value="${playlist?.description}" placeholder="Description" aria-label="Description" data-name="Description field">
    </div>`;
  return html`
    <div class="modal dialog ${playlist && "with-cover"}" data-name="${title} dialog">
      <h1>${title}</h1>
      ${playlist ? html`<div class="beside"><div class="cover-side">${cover(playlist, 128)}${textAction("Change cover", "close-dialog")}</div>${fields}</div>` : fields}
      ${buttons(name, playlist ? `save-playlist ${playlist.id}` : "create-playlist", { disabled: !(nameTyped ?? playlist?.name) })}
    </div>`;
}

const written = (field) => document.querySelector(`.playlist-${field}`).value.trim();
const close = () => change({ dialog: null });

export function confirmDialog() { document.querySelector(".dialog .primary-button")?.click(); }

when("input", ".playlist-name", (field) => { nameTyped = field.value.trim(); draw(); });
whenArriving(() => { if (address.options.dialog) focusOn(".playlist-name"); });

actions({
  "new-playlist": (target) => { firstSongs = target ? songsOf(target) : []; nameTyped = null; focusOn(".playlist-name"); change({ dialog: "new-playlist", menu: null, at: null }); },
  "edit-playlist": (id) => { nameTyped = null; focusOn(".playlist-name"); change({ dialog: `edit:${id}`, menu: null, at: null }); },
  "ask-to-delete": (id) => change({ dialog: `delete:${id}`, menu: null, at: null }),
  "ask-to-sign-out": () => change({ dialog: "sign-out", palette: null }),
  "close-dialog": close,
  "dismiss-scrim": (_, event) => { if (event.target.classList.contains("scrim")) change({ dialog: null, palette: null }); },
  "create-playlist"() {
    const playlist = library.makePlaylist(written("name"), written("description"), firstSongs);
    close();
    go(`playlist/${playlist.id}`);
  },
  "save-playlist"(id) {
    library.changePlaylist(id, { name: written("name"), description: written("description") });
    close();
  },
  "delete-playlist"(id) {
    const { name } = playlistWith(id);
    library.deletePlaylist(id);
    close();
    leaveForGood(`playlist/${id}`);
    done(`Deleted “${name}”`);
  },
  "sign-out"() {
    leaveAccount();
    stopAll();
    go("home");
    forgetTrail();
  },
});
