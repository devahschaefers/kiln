// What is written is kept as Markdown, as Flint keeps it. The editor shows it formatted.
// Known: # and ## headings, - and 1. lists, > quotes, ``` code, **bold**, *italic*, <u>, `code`, [links](…), [image]

import { escape } from "./html.js";

export function htmlFrom(markdown) {
  const made = [];
  const lines = markdown.split("\n");
  while (lines.length) {
    const line = lines.shift();
    const item = line.match(/^(- |\d+\. )/);
    if (line === "```") {
      const code = takeWhile(lines, (next) => next !== "```");
      lines.shift();
      made.push(`<pre>${escape(code.join("\n")) || "<br>"}</pre>`);
    } else if (item) {
      const tag = item[1] === "- " ? "ul" : "ol";
      const items = [line, ...takeWhile(lines, (next) => (tag === "ul" ? /^- / : /^\d+\. /).test(next))];
      made.push(`<${tag}>${items.map((text) => `<li>${inline(text.replace(/^(- |\d+\. )/, ""))}</li>`).join("")}</${tag}>`);
    } else if (line.startsWith("> ")) {
      const quoted = [line, ...takeWhile(lines, (next) => next.startsWith("> "))];
      made.push(`<blockquote>${quoted.map((text) => inline(text.slice(2))).join("<br>")}</blockquote>`);
    } else {
      const [, marks, text] = line.match(/^(#{1,2}) (.*)$/) ?? [null, "", line];
      const tag = marks ? `h${marks.length}` : "p";
      made.push(`<${tag}>${inline(text)}</${tag}>`);
    }
  }
  return made.join("");
}

const inline = (text) =>
  escape(text)
    .replace(/`([^`]+)`/g, "<code>$1</code>")
    .replace(/\*\*(.+?)\*\*/g, "<b>$1</b>")
    .replace(/\*(.+?)\*/g, "<i>$1</i>")
    .replace(/&lt;u&gt;(.+?)&lt;\/u&gt;/g, "<u>$1</u>")
    .replace(/\[([^\]]+)\]\((https?:[^)\s]*)\)/g, '<a href="$2">$1</a>') || "<br>";

function takeWhile(lines, fits) {
  const taken = [];
  while (lines.length && fits(lines[0])) taken.push(lines.shift());
  return taken;
}

/** The Markdown of what stands in the editor */
export function markdownFrom(editor) {
  const lines = [];
  for (const node of editor.childNodes) lines.push(...linesOf(node));
  return lines.join("\n").replace(/\u00a0/g, " ").replace(/\u200b/g, "").replace(/\n+$/, "");
}

function linesOf(node) {
  const tag = node.nodeName;
  const text = marked(node).replace(/\n$/, "");
  if (tag === "UL" || tag === "OL") return [...node.children].map((item, i) => (tag === "UL" ? "- " : `${i + 1}. `) + marked(item).replace(/\n+/g, " ").trimEnd());
  if (tag === "BLOCKQUOTE") return text.split("\n").map((line) => `> ${line}`);
  if (tag === "PRE") return ["```", ...node.innerText.replace(/\n$/, "").split("\n"), "```"];
  if (tag === "H1") return [`# ${text}`];
  if (tag === "H2") return [`## ${text}`];
  if (tag === "DIV" && node.querySelector("ul, ol, h1, h2, blockquote, pre")) return [...node.childNodes].flatMap(linesOf);
  return text.split("\n");
}

function marked(node) {
  if (node.nodeType === Node.TEXT_NODE) return node.data;
  if (node.nodeName === "BR") return "\n";
  const text = [...node.childNodes].map(marked).join("");
  const around = { B: ["**", "**"], STRONG: ["**", "**"], I: ["*", "*"], EM: ["*", "*"], U: ["<u>", "</u>"], CODE: ["`", "`"], A: ["[", `](${node.getAttribute?.("href")})`] }[node.nodeName];
  if (around && text.trim()) return around[0] + text + around[1];
  return node.nodeName === "P" || node.nodeName === "DIV" ? `${text}\n`.replace(/\n\n$/, "\n") : text;
}

/** Without its marks: what a pill or a plain message shows */
export const plainText = (markdown) => markdown.replace(/^(#{1,2} |> |```$)/gm, "").replace(/\*\*(.+?)\*\*/g, "$1").replace(/\*(.+?)\*/g, "$1").replace(/<\/?u>/g, "").replace(/`([^`]+)`/g, "$1").replace(/\[([^\]]+)\]\([^)]*\)/g, "$1");

export const isFormatted = (markdown) => htmlFrom(markdown).replace(/<\/?p>|<br>/g, "").includes("<");
