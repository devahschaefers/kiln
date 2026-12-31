// When there are no pages to show: a document asks for its password (unlock.rs), or can't be opened
// (app.rs, render_failed). Their looks: css/sheets.css.

import { actions, when } from "../actions.js";
import { address, change } from "../address.js";
import { focusOn } from "../draw.js";
import { html } from "../html.js";
import { closeTab, idInAddress, openDocument, recents, unlocked } from "../library.js";
import { button, icon } from "../widgets.js";

export const passwordScreen = () => html`<div class="no-pages" data-key="locked:${openDocument().id}" data-name="Password screen">
  <div class="lock-mark">${icon("lock")}</div>
  <p class="lock-title">“${openDocument().file}” is protected with a password</p>
  <input class="password-field ${address.options.password === "wrong" && "wrong"}" type="password" placeholder="Password" data-name="Password field">
  ${address.options.password === "wrong" && html`<p class="lock-wrong">That password didn't open it. Try again.</p>`}
  <div class="no-pages-buttons">${button("Cancel", "cancel-password")}${button("Open", "try-password", "primary")}</div>
</div>`;

export function cannotOpen() {
  const recent = recents.find(({ id }) => id === idInAddress());
  return html`<div class="no-pages" data-name="Can’t open screen">
    <p class="fail-title">Folio can't open “${recent?.file ?? `${idInAddress()}.pdf`}”</p>
    <p class="fail-why">${recent?.missing ? "The file was moved or deleted." : "It isn't a PDF, or it's damaged."}</p>
    <div class="no-pages-buttons">${button("Open Another…", "open-file", "primary")}</div>
  </div>`;
}

function tryPassword() {
  const field = document.querySelector(".password-field");
  if (field.value !== openDocument().password) { focusOn(".password-field"); return change({ password: "wrong" }); }
  unlocked.add(openDocument().id);
  change({ password: null });
}

when("keydown", ".password-field", (_, event) => event.key === "Enter" && tryPassword());
actions({ "try-password": tryPassword, "cancel-password": () => closeTab(idInAddress()) });
