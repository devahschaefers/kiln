// A letter being written: a new message, a forward, or a reply. The composer (views/compose.js) and
// the reply card (views/reply.js) each put theirs on screen; the recipient fields, the editor and
// the quote work on whichever that is. What is typed goes into the address too, so a reload keeps it.

import { address, changeWhileTyping } from "./address.js";
import { isAddress, personFrom, nameOf } from "./people.js";

let made = 0;

/** A letter with nothing in it yet but `filled` */
export function newLetter(filled = {}) {
  made += 1;
  return {
    key: made,            // tells its editor from another letter's
    account: "personal",
    to: [], cc: [], bcc: [],   // people, or { mistake: "what was typed" }
    subject: "",
    body: "",             // Markdown
    files: [],
    quote: null,          // { text, open, leftOut }
    showsCc: Boolean(filled.cc?.length),
    showsBcc: Boolean(filled.bcc?.length),
    ...filled,
  };
}

let current = null;

/** The letter on screen, or null */
export const letterOnScreen = () => current;
export const putOnScreen = (letter) => { current = letter; };

/** After a change to it: draw, and note it in the address */
export function letterChanged() {
  const letter = current;
  const written = { to: inAddress(letter.to), cc: inAddress(letter.cc), bcc: inAddress(letter.bcc), subject: letter.subject, body: letter.body };
  if (address.options.reply) delete written.subject;
  // On top of a draft, a forward or a reply an empty field says something: it was emptied
  const isNew = !address.options.reply && !address.options.draft && !address.options.forward;
  if (isNew) for (const field in written) written[field] ||= null;
  changeWhileTyping(written);
}

const inAddress = (recipients) => recipients.map((one) => one.mistake ?? one.address).join(",");

/** The fields of a letter that the address has */
export function writtenInAddress() {
  const { to, cc, bcc, subject, body } = address.options;
  const people = (text) => text.split(",").filter(Boolean).map(recipientFrom);
  const written = { to: to != null && people(to), cc: cc != null && people(cc), bcc: bcc != null && people(bcc), subject, body };
  return Object.fromEntries(Object.entries(written).filter(([, value]) => value != null && value !== false));
}

/** What was typed as a recipient: a person, or a mistake */
export function recipientFrom(text) {
  const person = personFrom(text.trim());
  if (!isAddress(person.address)) return { mistake: text.trim() };
  const name = nameOf(person);
  return { ...person, name: name === person.address ? "" : name };
}

export const everyoneOn = (letter) => [...letter.to, ...letter.cc, ...letter.bcc];
export const mistakeOn = (letter) => everyoneOn(letter).find(({ mistake }) => mistake)?.mistake;
export const hasRecipients = (letter) => everyoneOn(letter).length > 0;
export const hasContent = (letter) => hasRecipients(letter) || Boolean(letter.subject.trim() || letter.body.trim() || letter.files.length);
