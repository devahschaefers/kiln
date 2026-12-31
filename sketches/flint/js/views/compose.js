// The composer: a new message, a forward, or a draft taken up again (views/compose.rs, views/compose_files.rs)

import { actions, when } from "../actions.js";
import { address, change, go, goBack, here, isPage, whenArriving, whenLeaving } from "../address.js";
import { draw, focusOn } from "../draw.js";
import { fileLabel } from "../files.js";
import { html } from "../html.js";
import { everyoneOn, hasContent, hasRecipients, letterChanged, letterOnScreen, mistakeOn, newLetter, putOnScreen, writtenInAddress } from "../letter.js";
import * as mailbox from "../mailbox.js";
import { accounts, conversationWith, latest } from "../mailbox.js";
import { nameOf } from "../people.js";
import { forwardQuote, forwardSubject, messageToAnswer } from "../replying.js";
import { accountDot, cornerButton, icon, isMenuOpen, popoverItem } from "../widgets.js";
import { openConversation } from "./conversation.js";
import { editor, quoteRow, toolbar, writingHint } from "./editor.js";
import { recipientFields } from "./recipients.js";
import { answeredMessage, closeReply, messageFrom, sendReply } from "./reply.js";
import { toast } from "./toast.js";

// ---------- what is drawn ----------

export function composer() {
  if (!isPage("compose")) return null;
  const letter = letterOnScreen();
  return html`
    <div class="composer-window">
      <div class="composer-card ${filesOver && "files-over"}" data-name="Composer">
        <div class="title-row"><span class="title truncated">${title()}</span>${cornerButton("Close", "✕", "go-back")}</div>
        ${fromRow(letter)}
        ${recipientFields(letter)}
        <div class="subject-row"><input class="subject-field" value="${letter.subject}" placeholder="Subject" aria-label="Subject" data-name="Subject field"></div>
        ${toolbar()}
        ${editor(letter, "Write something...")}
        ${quoteRow(letter)}
        ${letter.files.length > 0 && html`<div class="composer-files files">${letter.files.map(attachedFile)}</div>`}
        <div class="foot">
          <button class="primary-button" data-do="send" ${hasRecipients(letter) ? "" : "disabled"} data-name="Send button">Send</button>
          <button class="quiet-button" data-do="go-back" ${hasContent(letter) || letter.quote ? "" : "disabled"} data-name="Save draft button">Save draft</button>
          <button class="attach-button" data-do="attach" data-name="Attach button">${icon("paperclip")}Attach</button>
          <input class="file-picker" type="file" multiple hidden>
          <span class="spacer"></span>
          ${writingHint(letter)}
        </div>
      </div>
    </div>`;
}

function title() {
  const { draft, forward } = address.options;
  if (draft && conversationWith(draft)) return conversationWith(draft).subject;
  return forward ? "Forward" : "New Message";
}

function fromRow({ account: id }) {
  const account = mailbox.accountOf({ account: id });
  const open = isMenuOpen("from");
  return html`
    <div class="from-row" data-name="From row">
      <span class="field-label">From</span>
      <div class="from-picker">
        <button data-do="toggle-menu from" data-name="From picker">
          ${accountDot(account)}<span class="truncated">${account.name}</span><span class="address truncated">${account.address}</span><span class="arrow">▾</span>
        </button>
        ${open && html`<div class="popover" data-name="From menu">${accounts.map((one) => popoverItem(one.address, `write-from ${one.id}`, { before: accountDot(one) }))}</div>`}
      </div>
    </div>`;
}

const attachedFile = (file, i) => html`
  <div class="file" data-name="Attached file ${file.name}">${fileLabel(file, 30)}${cornerButton(`Remove ${file.name}`, "✕", `remove-file ${i}`)}</div>`;

// ---------- opening, sending, putting away ----------

whenArriving(() => {
  if (!isPage("compose")) return;
  const letter = newLetter({ account: address.options.account ?? "personal", ...startingFrom(address.options), ...writtenInAddress() });
  if (address.options.sender) letter.account = address.options.sender;
  putOnScreen(letter);
  focusOn(!everyoneOn(letter).length ? '[data-field="to"]' : !letter.subject ? ".subject-field" : ".composer-card .editor");
});

/** What a draft or a forward brings along */
function startingFrom({ draft, forward, answers }) {
  if (draft && conversationWith(draft)) {
    const { account, subject } = conversationWith(draft);
    const { to, cc = [], bcc = [], text, markdown, files = [] } = latest(conversationWith(draft));
    return { account, subject, to: [...to], cc: [...cc], bcc: [...bcc], body: markdown ?? text, files: [...files] };
  }
  if (forward) {
    const conversation = conversationWith(forward);
    const message = conversation.messages[answers ?? messageToAnswer(conversation)];
    const subject = conversation.subject;
    return { account: conversation.account, subject: forwardSubject(subject), quote: { text: forwardQuote(message, subject) }, files: [...(message.files ?? [])] };
  }
  return {};
}

const draftBeingWritten = () => address.options.draft && conversationWith(address.options.draft);

/** Left without sending, what was written becomes a draft; an emptied draft is deleted */
whenLeaving(() => {
  const letter = letterOnScreen();
  if (!isPage("compose") || !letter) return;
  putOnScreen(null);
  const draft = draftBeingWritten();
  const isUntouchedForward = address.options.forward && !hasRecipients(letter) && !letter.body.trim();
  if (hasContent(letter) && !isUntouchedForward) mailbox.saveDraft({ ...messageFrom(letter), text: letter.body, markdown: letter.body, html: undefined }, { ...letter, draft });
  else if (draft) mailbox.deleteDraft(draft);
});

function sendComposed() {
  const letter = letterOnScreen();
  const mistake = mistakeOn(letter);
  if (mistake) return toast(`“${mistake}” isn't an email address`);
  if (!hasRecipients(letter)) return;
  const draft = draftBeingWritten();
  if (draft) mailbox.deleteDraft(draft);
  mailbox.send(messageFrom(letter), letter);
  putOnScreen(null);
  goBack();
  toast(`Message sent to ${nameOf(everyoneOn(letter)[0])}`);
}

export const send = () => (isPage("compose") ? sendComposed() : letterOnScreen() && sendReply());

/** Escape, from the inside out: the From menu is a menu like others; here the card itself */
export const putAway = () => (isPage("compose") ? goBack() : closeReply());

when("input", ".subject-field", ({ value }) => { letterOnScreen().subject = value; letterChanged(); });

// ---------- files ----------

let filesOver = false;
const showFilesOver = (over) => { if (over !== filesOver) { filesOver = over; draw(); } };

function attach(files) {
  letterOnScreen().files.push(...[...files].map(({ name, size }) => ({ name, size })));
  draw();
}

when("change", ".file-picker", (picker) => { attach(picker.files); picker.value = ""; });
when("dragover", ".composer-card", (card, event) => { event.preventDefault(); showFilesOver(true); });
when("dragleave", ".composer-card", (card, event) => { if (!card.contains(event.relatedTarget)) showFilesOver(false); });
when("drop", ".composer-card", (card, event) => { event.preventDefault(); filesOver = false; attach(event.dataTransfer.files); });

actions({
  send,
  attach: () => document.querySelector(".file-picker").click(),
  "remove-file": (i) => { letterOnScreen().files.splice(i, 1); draw(); },
  "write-from": (id) => { letterOnScreen().account = id; change({ menu: null, sender: id }); },
  forward: () => {
    const conversation = openConversation();
    go("compose", { forward: conversation.id, answers: conversation.messages.indexOf(answeredMessage(conversation)), from: here() });
  },
  "forward-message": (place) => { const [forward, answers] = place.split(":"); go("compose", { forward, answers, from: here() }); },
});
