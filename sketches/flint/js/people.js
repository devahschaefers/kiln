// Names, initials and colours of people (util/contacts.rs), and who to suggest while a name is typed

import { accounts, conversations } from "../data/mail.js";
import { html } from "./html.js";

const AVATAR_COLORS = ["#a3575f", "#9f5f37", "#8b6d1f", "#677b34", "#33835c", "#008384", "#207ba1", "#576fac", "#7d62a2", "#975985"];

export const isMe = (person) => accounts.some((account) => account.address === person.address);

/** Everyone in the mail: address → { name, address, sent, received, latest } */
const contacts = new Map();
for (const { messages } of conversations) {
  for (const message of messages) {
    const others = [...message.to, ...(message.cc ?? [])];
    note(message.from, "sent", message);
    for (const person of others) note(person, isMe(message.from) ? "written" : "seen", message);
  }
}

function note(person, how, { date }) {
  const known = contacts.get(person.address) ?? { ...person, sent: 0, written: 0, seen: 0, latest: "" };
  known[how] += 1;
  known.name ||= person.name;
  if (date > known.latest) known.latest = date;
  contacts.set(person.address, known);
}

/** Their name, or the bare address when no name is known */
export const nameOf = (person) => person.name || contacts.get(person.address)?.name || person.address;
export const firstNameOf = (person) => (nameOf(person) === person.address ? person.address : nameOf(person).split(" ")[0]);
export const namesOf = (people) => people.map(nameOf).join(", ");

export function initialsOf(person) {
  if (!person) return "?";
  const name = nameOf(person);
  if (name === person.address) return name[0].toUpperCase();
  return name.split(/\s+/).slice(0, 2).map((word) => word[0].toUpperCase()).join("");
}

export function colorOf(person) {
  if (!person) return "var(--stack)";
  let sum = 0;
  for (const letter of person.address.toLowerCase()) sum = (Math.imul(sum, 31) + letter.charCodeAt(0)) | 0;
  return AVATAR_COLORS[Math.abs(sum % AVATAR_COLORS.length)];
}

/** A round with their initials. No person: a grey "?" */
export const avatar = (person, size, color = colorOf(person)) => disc(initialsOf(person), size, color);

export const disc = (letters, size, color) => html`
  <span class="avatar" style="width:${size}px;height:${size}px;font-size:${Math.round(size * 0.37 * 2) / 2}px;background:${color}">${letters}</span>`;

/** Addresses machines send from, which nobody means to write to */
const isAutomated = ({ address }) => /no-?reply|notification|newsletter|updates|alerts/.test(address.split("@")[0]);

/** Up to six people for what is typed: a name that begins with it before one that has it somewhere,
    then those written to most */
export function suggest(typed, except) {
  const wanted = typed.trim().toLowerCase();
  if (!wanted) return [];
  const fit = ({ name, address }) => {
    const text = `${name} ${address}`.toLowerCase();
    if (text.startsWith(wanted) || address.startsWith(wanted)) return 3;
    if (text.split(/[\s@.]+/).some((word) => word.startsWith(wanted))) return 2;
    return text.includes(wanted) ? 1 : 0;
  };
  return [...contacts.values()]
    .filter((person) => fit(person) && !isMe(person) && !except.some((other) => other.address === person.address))
    .sort((a, b) => fit(b) - fit(a) || isAutomated(a) - isAutomated(b) || b.written - a.written || b.sent - a.sent || b.latest.localeCompare(a.latest))
    .slice(0, 6);
}

export const isAddress = (text) => /^[^\s@]+@[^\s@.]+(\.[^\s@.]+)+$/.test(text);

/** "Maya Chen <maya@…>" or a bare address */
export function personFrom(text) {
  const [, name, address] = text.match(/^(.*)<(.+)>$/) ?? [null, "", text];
  return { name: name.trim(), address: address.trim() };
}
