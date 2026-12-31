// Who a reply goes to, and what it carries of the message it answers (util/replying.rs)

import { longDate } from "./dates.js";
import { plainSubject } from "./mailbox.js";
import { firstNameOf, isMe, nameOf } from "./people.js";

/** The message Reply acts on when none was chosen: the newest that isn't a draft */
export function messageToAnswer({ messages }) {
  const sent = messages.filter(({ folder, failed }) => folder !== "drafts" && !failed);
  return Math.max(0, messages.indexOf(sent.findLast((message) => !(isMe(message.from) && /^fwd?:/i.test(message.subject ?? ""))) ?? sent.at(-1)));
}

/** { to, cc } of a reply. My own message is answered to the people it went to. */
export function recipientsOf(message, everyone) {
  const { from, to, cc = [] } = message;
  const others = (people) => people.filter((person) => !isMe(person));
  if (isMe(from)) return { to: others(to).length ? others(to) : to, cc: everyone ? others(cc) : [] };
  const isSender = (person) => person.address === from.address;
  return { to: [from, ...(everyone ? others(to).filter((person) => !isSender(person)) : [])], cc: everyone ? others(cc).filter((person) => !isSender(person)) : [] };
}

/** Whether Reply all would reach anyone Reply wouldn't */
export const hasOthers = (message) => JSON.stringify(recipientsOf(message, true)) !== JSON.stringify(recipientsOf(message, false));

/** "Reply to Maya…" */
export function replyLabel(message) {
  const [one, two, ...more] = recipientsOf(message, false).to.map(firstNameOf);
  if (!one) return "Reply…";
  if (!two) return `Reply to ${one}…`;
  return more.length ? `Reply to ${one} and ${more.length + 1} others…` : `Reply to ${one} and ${two}…`;
}

export const replyQuote = (message) => `On ${longDate(message.date)}, ${nameOf(message.from)} wrote:\n\n${message.text}`;

export const forwardSubject = (subject) => `Fwd: ${subject ? plainSubject(subject) : ""}`.trim();

export function forwardQuote(message, subject) {
  const written = (person) => (person.name ? `${person.name} <${person.address}>` : person.address);
  const lines = [`From: ${written(message.from)}`, `Date: ${longDate(message.date)}`, `Subject: ${subject}`, `To: ${message.to.map(written).join(", ")}`];
  return `---------- Forwarded message ---------\n${lines.join("\n")}\n\n${message.text}`;
}
