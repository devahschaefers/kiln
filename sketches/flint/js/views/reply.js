// A reply under its conversation: first a pill, then a card, or the whole window
// (views/reply.rs; the card is in views/thread.rs)

import { actions, when } from "../actions.js";
import { address, change, go, here, isPage, nameInPage, whenArriving, whenLeaving } from "../address.js";
import { draw, focusOn, whenDrawn } from "../draw.js";
import { html } from "../html.js";
import { everyoneOn, hasRecipients, letterOnScreen, mistakeOn, newLetter, putOnScreen, writtenInAddress } from "../letter.js";
import * as mailbox from "../mailbox.js";
import { htmlFrom, isFormatted, plainText } from "../markdown.js";
import { hasOthers, messageToAnswer, recipientsOf, replyLabel, replyQuote } from "../replying.js";
import { cornerButton, iconAction } from "../widgets.js";
import { openConversation } from "./conversation.js";
import { editor, quoteRow, toolbar, writingHint } from "./editor.js";
import { recipientFields } from "./recipients.js";
import { toast } from "./toast.js";

/** The replies begun, by conversation: letters that also know `answers`, the message's place, and
    `kind`, "reply" or "all". Kept while other mail is read. */
const replies = new Map();

const isOpen = () => isPage("email") && Boolean(address.options.reply);
const isWritten = (reply) => Boolean(reply?.body.trim());
const isBegun = (reply) => isWritten(reply) || (reply && everyoneOn(reply).some(({ byHand }) => byHand));

function answersOf(conversation) {
  const reply = replies.get(conversation.id);
  return reply && (isOpen() || isBegun(reply)) ? reply.answers : messageToAnswer(conversation);
}

/** The message that Reply would answer now, or the open reply does */
export const answeredMessage = (conversation) => conversation.messages[answersOf(conversation)];

// ---------- what is drawn ----------

/** Under the last message */
export function replyPlace(conversation) {
  if (!isOpen()) return pill(conversation);
  return address.options.size === "full" ? null : card(conversation);
}

/** Over the whole window */
export function fullReply() {
  return isOpen() && address.options.size === "full" && html`<div class="composer-window">${card(openConversation())}</div>`;
}

function pill(conversation) {
  const reply = replies.get(conversation.id);
  const message = answeredMessage(conversation);
  return html`
    <div class="reply-pill" data-do="take-up-reply" data-name="Reply pill">
      <div class="words truncated">${isWritten(reply) ? html`<span class="draft-mark">Draft</span> — ${plainText(reply.body).replaceAll("\n", " ")}` : replyLabel(message)}</div>
      <div class="buttons">
        ${hasOthers(message) && iconAction("Reply all", "reply-all", "reply all", "Reply all  ⇧⌘R")}
        ${iconAction("Forward", "forward", "forward", "Forward  ⇧⌘F")}
      </div>
    </div>`;
}

function card(conversation) {
  const reply = replies.get(conversation.id);
  const full = address.options.size === "full";
  const placeholder = reply.kind === "all" ? "Reply to all…" : replyLabel(answeredMessage(conversation));
  return html`
    <div class="reply-card" data-name="Reply card" style="${!full && height && `--text-height:${height}px`}">
      ${!full && html`<div class="reply-drag" data-name="Handle to drag the reply taller"></div>`}
      <div class="corner">
        ${cornerButton(full ? "Smaller" : "Full screen", full ? "⤡" : "⤢", "toggle-full-reply")}
        ${cornerButton("Close", "✕", "close-reply")}
      </div>
      ${recipientFields(reply)}
      ${toolbar()}
      ${editor(reply, placeholder)}
      ${quoteRow(reply)}
      <div class="foot">
        <button class="primary-button" data-do="send" ${canSend(reply) ? "" : "disabled"} data-name="Send button">Send</button>
        <button class="quiet-button" data-do="close-reply" data-name="Cancel button">Cancel</button>
        <span class="spacer"></span>
        ${writingHint(reply)}
      </div>
    </div>`;
}

const canSend = (reply) => isWritten(reply) && hasRecipients(reply);

// ---------- beginning, putting aside, sending ----------

/** Reply or Reply all on a message: a button always gives the people it names, plus those added by
    hand to a reply to the same message. What is written stays. */
function begin(kind, chosen) {
  const conversation = openConversation();
  const before = replies.get(conversation.id);
  const answers = chosen ?? answersOf(conversation);
  const isSame = before?.answers === answers;
  if (!(isOpen() && isSame && before.kind === kind)) {
    const reply = replyTo(conversation, kind, answers);
    if (isSame) for (const field of ["to", "cc", "bcc"]) reply[field].push(...before[field].filter((one) => one.byHand && !everyoneOn(reply).some((other) => other.address === one.address)));
    if (isWritten(before)) reply.body = before.body;
    replies.set(conversation.id, reply);
  }
  open(conversation, { to: null, cc: null, bcc: null });
}

function replyTo(conversation, kind, answers, written = {}) {
  const message = conversation.messages[answers];
  return newLetter({ ...recipientsOf(message, kind === "all"), quote: { text: replyQuote(message) }, account: conversation.account, kind, answers, ...written });
}

function open(conversation, options) {
  const reply = replies.get(conversation.id);
  putOnScreen(reply);
  scrollToEnd = true;
  focusOn(".reply-card .editor");
  change({ menu: null, at: null, reply: reply.kind, answers: reply.answers, body: reply.body || null, ...options });
}

export function closeReply() {
  const reply = letterOnScreen();
  putOnScreen(null);
  height = null;
  document.activeElement?.blur();
  if (isWritten(reply)) change({ reply: null, size: null });
  else change(NOTHING_WRITTEN);
}

const NOTHING_WRITTEN = { reply: null, size: null, answers: null, to: null, cc: null, bcc: null, body: null };

export function sendReply() {
  const reply = letterOnScreen();
  const mistake = mistakeOn(reply);
  if (mistake) return toast(`“${mistake}” isn't an email address`);
  if (!canSend(reply)) return;
  const conversation = openConversation();
  const takeBack = mailbox.send(messageFrom(reply), { conversation });
  replies.delete(conversation.id);
  putOnScreen(null);
  change(NOTHING_WRITTEN);
  toast("Message sent", {
    undo: () => {
      takeBack();
      replies.set(conversation.id, newLetter({ ...reply }));
      if (openConversation() === conversation) open(conversation);
      else draw();
    },
  });
}

/** The message a letter becomes */
export function messageFrom({ account, to, cc, bcc, body, files }) {
  const { name, address } = mailbox.accountOf({ account });
  const signed = [body.trim(), mailbox.settings.signature].filter(Boolean).join("\n\n");
  return { from: { name, address }, to, cc, bcc, files, text: plainText(signed), html: isFormatted(body) ? htmlFrom(signed) : undefined };
}

// A reload, or a link to a reply
whenArriving(() => {
  if (!isPage("email")) return;
  putOnScreen(null);
  height = null;
  const conversation = openConversation();
  const { reply: kind, answers, body } = address.options;
  if (!conversation) return;
  if (kind || body) replies.set(conversation.id, replyTo(conversation, kind ?? "reply", Number(answers ?? messageToAnswer(conversation)), writtenInAddress()));
  if (!kind) return;
  putOnScreen(replies.get(conversation.id));
  scrollToEnd = true;
  focusOn(".reply-card .editor");
});

whenLeaving(() => {
  if (!isPage("email")) return;
  putOnScreen(null);
  if (!isBegun(replies.get(Number(nameInPage())))) replies.delete(Number(nameInPage()));
});

// ---------- size and scrolling ----------

/** The text's height once the card's top edge was dragged */
let height = null;

/** The card is the page's end: bring all of it into view */
let scrollToEnd = false;
whenDrawn(() => {
  const page = document.getElementById("page");
  if (scrollToEnd) page.scrollTop = page.scrollHeight;
  scrollToEnd = false;
});

when("pointerdown", ".reply-drag", (handle, { clientY, pointerId }) => {
  const start = height ?? document.querySelector(".reply-card .editor").offsetHeight;
  handle.setPointerCapture(pointerId);
  handle.onpointermove = (event) => {
    height = Math.max(80, Math.min(start + clientY - event.clientY, innerHeight - 240));
    draw();
  };
  handle.onpointerup = handle.onpointercancel = () => { handle.onpointermove = null; };
});

actions({
  reply: (kind) => begin(kind),
  "reply-to-message": (place) => { const [kind, i] = place.split(" "); begin(kind, Number(i)); },
  "reply-from-list": (place) => { const [kind, id] = place.split(" "); go(`email/${id}`, { from: here(), reply: kind }); },
  "take-up-reply": () => { const conversation = openConversation(); if (isWritten(replies.get(conversation.id))) open(conversation); else begin("reply"); },
  "toggle-full-reply": () => { focusOn(".reply-card .editor"); change({ size: address.options.size === "full" ? null : "full" }); },
  "close-reply": closeReply,
});
