// To, Cc and Bcc: people as chips, and who is suggested while a name is typed (views/recipients.rs)

import { actions, when } from "../actions.js";
import { address, whenArriving } from "../address.js";
import { draw, focusOn } from "../draw.js";
import { html } from "../html.js";
import { everyoneOn, letterChanged, letterOnScreen, recipientFrom } from "../letter.js";
import { avatar, isAddress, nameOf, suggest } from "../people.js";

const LABELS = { to: "To", cc: "Cc", bcc: "Bcc" };

/** What is typed in one of the fields and not a chip yet, and which suggestion is chosen */
let typed = { field: null, text: "", chosen: 0 };

// #/compose?typing=in shows the suggestions for "in"
whenArriving(() => { typed = { field: "to", text: address.options.typing ?? "", chosen: 0 }; });

const suggested = () => suggest(typed.text, everyoneOn(letterOnScreen()));

export function recipientFields(letter) {
  const fields = ["to", letter.showsCc && "cc", letter.showsBcc && "bcc"].filter(Boolean);
  return html`<div class="recipients">${fields.map((field) => recipientRow(letter, field))}</div>`;
}

function recipientRow(letter, field) {
  const canShowMore = field === "to" && !(letter.showsCc && letter.showsBcc);
  return html`
    <div class="recipient-row" data-key="${field}" data-name="${LABELS[field]} row">
      <span class="field-label">${LABELS[field]}</span>
      <div class="recipient-field" data-do="write-in ${field}">
        ${letter[field].map((recipient, i) => chip(recipient, `${field} ${i}`))}
        <input data-field="${field}" value="${typed.field === field ? typed.text : ""}" aria-label="${LABELS[field]}" data-name="${LABELS[field]} field" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false">
      </div>
      ${canShowMore && html`<button class="more-recipients" data-do="show-more-recipients" data-name="Cc and Bcc button">${letter.showsCc ? "Bcc" : "Cc/Bcc"}</button>`}
      ${typed.field === field && suggestions()}
    </div>`;
}

function chip(recipient, place) {
  if (recipient.mistake) {
    return html`
      <span class="recipient mistake" data-do="edit-recipient ${place}" data-name="Mistaken address ${recipient.mistake}">
        <span class="truncated">${recipient.mistake}</span>${removeButton(recipient.mistake, place)}
      </span>`;
  }
  const name = nameOf(recipient);
  return html`
    <span class="recipient" data-do="nothing" data-tip="${name !== recipient.address && recipient.address}" data-name="Recipient ${name}">
      ${avatar(recipient, 18)}<span class="truncated">${name}</span>${removeButton(name, place)}
    </span>`;
}

const removeButton = (name, place) => html`<button data-do="remove-recipient ${place}" aria-label="Remove ${name}" tabindex="-1" data-name="Remove ${name} button">✕</button>`;

function suggestions() {
  const people = suggested();
  return people.length > 0 && html`
    <div class="popover suggestions" data-name="Suggestions">
      ${people.map((person, i) => html`
        <button class="popover-item ${i === typed.chosen && "current"}" data-do="take-suggestion ${i}" data-suggestion="${i}" tabindex="-1" data-name="Suggestion ${nameOf(person)}">
          ${avatar(person, 22)}
          <span class="words"><span class="name">${person.name}</span><span class="address truncated">${person.address}</span></span>
        </button>`)}
    </div>`;
}

// ---------- typing ----------

const inputOf = (field) => document.querySelector(`[data-field="${field}"]`);

function type(field, text) {
  typed = { field, text, chosen: 0 };
  if (inputOf(field).value !== text) inputOf(field).value = text;
}

function add(field, recipients) {
  const letter = letterOnScreen();
  const isNew = (one) => one.mistake || !letter[field].some((other) => other.address === one.address);
  letter[field].push(...recipients.filter(isNew).map((one) => ({ ...one, byHand: true })));
  type(field, "");
  letterChanged();
}

const addTyped = (field, text) => add(field, text.split(/[,;\n]/).filter((part) => part.trim()).map(recipientFrom));

when("input", "[data-field]", ({ dataset: { field }, value }) => {
  if (/[,;]/.test(value)) return addTyped(field, value);
  typed = { field, text: value, chosen: 0 };
  draw();
});

when("focusout", "[data-field]", ({ dataset: { field }, value }) => {
  // The window going to the back, or the field going away, isn't leaving the field
  if (!document.hasFocus() || !letterOnScreen()) return;
  if (value.trim()) addTyped(field, value);
});

when("keydown", "[data-field]", ({ dataset: { field }, value }, event) => {
  if (event.metaKey || event.ctrlKey || event.isComposing) return;
  const people = typed.field === field ? suggested() : [];
  const letter = letterOnScreen();
  if ((event.key === "ArrowDown" || event.key === "ArrowUp") && people.length) {
    typed.chosen = Math.min(Math.max(typed.chosen + (event.key === "ArrowDown" ? 1 : -1), 0), people.length - 1);
    draw();
  } else if ((event.key === "Enter" || event.key === "Tab") && value.trim()) {
    // A whole address is taken as it is
    if (people.length && !isAddress(value.trim())) add(field, [people[typed.chosen]]);
    else addTyped(field, value);
  } else if (event.key === "Backspace" && !value && letter[field].length) {
    letter[field].pop();
    letterChanged();
  } else if (event.key === "Escape" && people.length) {
    typed = { field: null, text: value, chosen: 0 };
    draw();
  } else if (event.key !== "Enter") {
    return;
  }
  event.preventDefault();
});

when("mousemove", "[data-suggestion]", ({ dataset: { suggestion } }) => {
  if (typed.chosen === Number(suggestion)) return;
  typed.chosen = Number(suggestion);
  draw();
});

const placeOf = (place) => { const [field, i] = place.split(" "); return [field, Number(i)]; };

actions({
  nothing: () => {},
  "write-in": (field) => inputOf(field).focus(),
  "take-suggestion": (i) => { const { field } = typed; add(field, [suggested()[i]]); inputOf(field).focus(); },
  "remove-recipient": (place) => {
    const [field, i] = placeOf(place);
    letterOnScreen()[field].splice(i, 1);
    letterChanged();
  },
  "edit-recipient": (place) => {
    const [field, i] = placeOf(place);
    const [{ mistake }] = letterOnScreen()[field].splice(i, 1);
    type(field, mistake);
    focusOn(`[data-field="${field}"]`);
    letterChanged();
  },
  "show-more-recipients": () => {
    const letter = letterOnScreen();
    const first = letter.showsCc ? "bcc" : "cc";
    letter.showsCc = letter.showsBcc = true;
    focusOn(`[data-field="${first}"]`);
    draw();
  },
});
