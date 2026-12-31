// Where a letter is written: formatted as it is typed (views/editor.rs), and the quote under it (views/quote.rs)
//
// The text is the browser's own editable text; the letter keeps it as Markdown (js/markdown.js).

import { actions, when } from "../actions.js";
import { draw, whenDrawn } from "../draw.js";
import { html, raw } from "../html.js";
import { letterChanged, letterOnScreen } from "../letter.js";
import { settings } from "../mailbox.js";
import { htmlFrom, markdownFrom, plainText } from "../markdown.js";

// ---------- what is drawn ----------

const TOOLS = [
  ["Paragraph", "¶"], ["Heading", "<b>H1</b>"], ["Subheading", "<b>H2</b>"], null,
  ["Bold", "<b>B</b>"], ["Italic", '<i style="font-family:Georgia,serif">I</i>'], ["Underline", "<u>U</u>"], null,
  ["Bulleted list", "≡"], ["Numbered list", "1."], null,
  ["Quote", "❝"], ["Code block", "&lt;/&gt;"], null,
  ["Link", "<u>a</u>"], ["Image", "▣"],
];

export const toolbar = () => html`
  <div class="toolbar" data-name="Formatting toolbar">
    ${TOOLS.map((tool) => (tool ? html`<button data-do="format ${tool[0]}" aria-label="${tool[0]}" tabindex="-1" data-name="${tool[0]} button">${raw(tool[1])}</button>` : html`<span class="divider"></span>`))}
  </div>`;

export const editor = (letter, placeholder) => html`
  <div class="editor-place">
    <div class="editor ${!letter.body && "blank"}" data-key="letter-${letter.key}" data-keep contenteditable="true" role="textbox" aria-multiline="true" aria-label="Message"
         data-placeholder="${placeholder}" data-name="Message text"></div>
    ${insertMenuAt && insertMenu()}
  </div>`;

const INSERTS = [["Heading", "H1"], ["Bulleted list", "≡"], ["Quote", "❝"], ["Code block", "</>"], ["Image", "▣"]];

const insertMenu = () => html`
  <div class="popover insert-menu" style="left:${insertMenuAt.x}px;top:${insertMenuAt.y}px" data-name="Insert menu">
    <div class="popover-label">Insert</div>
    ${INSERTS.map(([name, glyph]) => html`
      <button class="popover-item" data-do="insert ${name}" tabindex="-1" data-name="${name} menu item"><span class="glyph">${glyph}</span>${name}</button>`)}
  </div>`;

/** "7 words · # heading · / commands · ⌘↵ send" */
export function writingHint(letter) {
  const words = plainText(letter.body).split(/\s+/).filter(Boolean).length;
  const count = settings.showWordCount && words > 0 && `${words} ${words === 1 ? "word" : "words"} · `;
  return html`<span class="key-hint truncated" data-name="Writing hint">${count}# heading · / commands · ⌘↵ send</span>`;
}

export function quoteRow({ quote }) {
  if (!quote) return null;
  if (quote.leftOut) {
    return html`<div class="quote-row">Quoted text left out <button class="quote-link" data-do="put-quote-back" data-name="Put back button">Put back</button></div>`;
  }
  const name = quote.open ? "Hide quoted text" : "Show quoted text";
  return html`
    <div class="quote-row">
      <button class="quote-toggle ${quote.open && "open"}" data-do="toggle-quote" data-tip="${name}" aria-label="${name}" data-name="Quoted text button">•••</button>
      ${quote.open && html`<button class="quote-link" data-do="leave-quote-out" data-name="Leave out button">Leave out</button>`}
    </div>
    ${quote.open && html`<div class="quote-text" data-name="Quoted text">${quote.text}</div>`}`;
}

const changeQuote = (changes) => { Object.assign(letterOnScreen().quote, changes); draw(); };

// ---------- typing ----------

const onScreen = () => document.querySelector(".editor");
let filled = null;

/** A new editor gets the letter's text */
whenDrawn(() => {
  const element = onScreen();
  if (element === filled) return;
  filled = element;
  insertMenuAt = null;
  if (!element) return;
  document.execCommand("defaultParagraphSeparator", false, "p");
  element.innerHTML = htmlFrom(letterOnScreen().body);
});

when("input", ".editor", (element) => {
  if (!element.firstElementChild) element.innerHTML = "<p><br></p>";
  formatWhatWasTyped();
  textChanged();
});

function textChanged() {
  letterOnScreen().body = markdownFrom(onScreen());
  placeInsertMenu();
  letterChanged();
}

/** The paragraph, heading or list item the caret is in, and its text up to the caret */
function lineAtCaret() {
  const selection = getSelection();
  if (!selection.rangeCount || !onScreen()?.contains(selection.anchorNode)) return null;
  const start = selection.anchorNode;
  const block = (start.nodeType === Node.TEXT_NODE ? start.parentElement : start).closest(".editor li, .editor > *");
  if (!block) return null;
  const range = document.createRange();
  range.setStart(block, 0);
  range.setEnd(start, selection.anchorOffset);
  return { block, range, text: range.toString().replace(/\u00a0/g, " ") };
}

const TYPED_MARKS = { "# ": "Heading", "## ": "Subheading", "- ": "Bulleted list", "* ": "Bulleted list", "1. ": "Numbered list", "> ": "Quote", "```": "Code block" };

/** "# " at the start of a line makes it a heading, "**so**" is bold, and so on */
function formatWhatWasTyped() {
  const line = lineAtCaret();
  if (!line || line.block.nodeName === "PRE") return;
  const format = line.block.nodeName === "P" && TYPED_MARKS[line.text];
  if (format) return replaceLine(line, format);
  const bold = line.text.match(/\*\*([^*]+)\*\*$/);
  const { anchorNode, anchorOffset } = getSelection();
  if (!bold || anchorNode.nodeType !== Node.TEXT_NODE || anchorOffset < bold[0].length) return;
  makeBold(anchorNode, anchorOffset - bold[0].length, anchorOffset, bold[1]);
}

/** What is typed after the bold words goes in a text of its own, held open by a zero-width space */
function makeBold(node, start, end, words) {
  const range = document.createRange();
  range.setStart(node, start);
  range.setEnd(node, end);
  range.deleteContents();
  const [bold, after] = [document.createElement("b"), document.createTextNode("\u200b")];
  bold.textContent = words;
  range.insertNode(after);
  range.insertNode(bold);
  getSelection().collapse(after, 1);
}

function replaceLine({ range }, format) {
  getSelection().removeAllRanges();
  getSelection().addRange(range);
  document.execCommand("delete");
  formats[format]();
}

const makeBlock = (tag) => () => document.execCommand("formatBlock", false, tag);
const command = (name) => () => document.execCommand(name);
const makeList = (name) => () => {
  document.execCommand(name);
  // Browsers leave the new list inside the paragraph it was made from
  const { anchorNode, anchorOffset } = getSelection();
  const paragraph = anchorNode.parentElement.closest("p:has(ul, ol)") ?? (anchorNode.matches?.("p:has(ul, ol)") ? anchorNode : null);
  if (!paragraph) return;
  paragraph.replaceWith(...paragraph.childNodes);
  if (anchorNode !== paragraph) getSelection().collapse(anchorNode, anchorOffset);
};
const formats = {
  Paragraph: () => {
    const { block } = lineAtCaret() ?? {};
    if (block?.nodeName === "LI") document.execCommand(block.parentElement.nodeName === "UL" ? "insertUnorderedList" : "insertOrderedList");
    else if (block?.nodeName === "BLOCKQUOTE") document.execCommand("outdent");
    document.execCommand("formatBlock", false, "p");
  },
  Heading: makeBlock("h1"),
  Subheading: makeBlock("h2"),
  Quote: makeBlock("blockquote"),
  "Code block": makeBlock("pre"),
  Bold: command("bold"),
  Italic: command("italic"),
  Underline: command("underline"),
  "Bulleted list": makeList("insertUnorderedList"),
  "Numbered list": makeList("insertOrderedList"),
  Link: () => document.execCommand("insertHTML", false, `<a href="https://example.com">${getSelection().toString() || "link"}</a>`),
  Image: () => document.execCommand("insertText", false, "[image]"),
};

/** A blank line at the end of a quote or of code leads out of it */
when("keydown", ".editor", (element, event) => {
  if (event.key !== "Enter" || event.shiftKey || event.metaKey || event.ctrlKey) return;
  const line = lineAtCaret();
  if (!line || !["BLOCKQUOTE", "PRE"].includes(line.block.nodeName) || !(line.text === "" || line.text.endsWith("\n"))) return;
  event.preventDefault();
  formats.Paragraph();
  textChanged();
});

// Only the text of what is pasted
when("paste", ".editor", (element, event) => {
  event.preventDefault();
  document.execCommand("insertText", false, event.clipboardData.getData("text/plain"));
});

// ---------- the menu that "/" on a line of its own opens ----------

let insertMenuAt = null;

function placeInsertMenu() {
  const line = lineAtCaret();
  insertMenuAt = null;
  if (line?.text !== "/" || line.block.textContent !== "/") return;
  const caret = getSelection().getRangeAt(0).getBoundingClientRect();
  const lineBottom = line.block.getBoundingClientRect().bottom;
  const [width, height] = [200, 214];
  const below = lineBottom + 4 + height < innerHeight - 4;
  insertMenuAt = { x: Math.round(Math.min(caret.left, innerWidth - width - 4)), y: Math.round(below ? lineBottom + 4 : Math.max(caret.top - 4 - height, 4)) };
}

export const isInsertMenuOpen = () => insertMenuAt !== null;

export function closeInsertMenu() {
  replaceLine(lineAtCaret(), "Paragraph");
  textChanged();
}

actions({
  format: (name) => {
    if (!onScreen().contains(document.activeElement)) onScreen().focus();
    formats[name]();
    textChanged();
  },
  insert: (name) => { replaceLine(lineAtCaret(), name); textChanged(); },
  "toggle-quote": () => changeQuote({ open: !letterOnScreen().quote.open }),
  "leave-quote-out": () => changeQuote({ open: false, leftOut: true }),
  "put-quote-back": () => changeQuote({ leftOut: false }),
});
