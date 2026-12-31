// Finding mail. Every word must be somewhere in one message; the words with a colon narrow it down.

import { isWithinDays } from "./dates.js";
import { conversations, inFolder, isIn, isUnread, filesOf, latest } from "./mailbox.js";
import { nameOf } from "./people.js";

const textOf = (people) => people.map((person) => `${nameOf(person)} ${person.address}`).join(" ").toLowerCase();
const recipients = ({ to, cc = [] }) => textOf([...to, ...cc]);

const narrowing = {
  from: (conversation, value) => conversation.messages.some(({ from }) => textOf([from]).includes(value)),
  to: (conversation, value) => conversation.messages.some((message) => recipients(message).includes(value)),
  subject: ({ subject }, value) => subject.toLowerCase().includes(value),
  is: (conversation, value) => ({ unread: isUnread(conversation), read: !isUnread(conversation), pinned: Boolean(conversation.pinned) })[value] ?? false,
  has: (conversation, value) => value === "attachment" && filesOf(conversation).length > 0,
  in: (conversation, value) => inFolder(value).includes(conversation),
  newer_than: (conversation, value) => isWithinDays(latest(conversation).date, parseInt(value) * ({ m: 30, y: 365 }[value.at(-1)] ?? 1)),
};

/** The conversations that match, newest first. Trash and spam only when asked for with in: */
export function search(query, account) {
  const words = query.toLowerCase().match(/-?(\w+:)?("[^"]*"|\S+)/g) ?? [];
  return conversations
    .filter((conversation) => conversation.messages.length && (!account || conversation.account === account))
    .filter((conversation) => /\bin:/.test(query) || !(isIn(conversation, "trash") || isIn(conversation, "spam")))
    .filter((conversation) => words.every((word) => matches(conversation, word.replaceAll('"', ""))))
    .sort((a, b) => latest(b).date.localeCompare(latest(a).date));
}

function matches(conversation, word) {
  if (word.length > 1 && word.startsWith("-")) return !matches(conversation, word.slice(1));
  const [, name, value] = word.match(/^(\w+):(.*)$/) ?? [];
  if (narrowing[name]) return !value || narrowing[name](conversation, value);
  return conversation.messages.some((message) =>
    `${conversation.subject} ${message.text} ${textOf([message.from])} ${recipients(message)}`.toLowerCase().includes(word));
}
