// Attached files as Flint shows them (attachments.rs)

import { html } from "./html.js";

const TYPES = [
  [/^pdf$/, "var(--danger)"],
  [/^(png|jpe?g|gif|webp|heic|svg)$/, "#b57edc"],
  [/^(xlsx?|csv|numbers)$/, "#43b581"],
  [/^(pptx?|key)$/, "var(--warn)"],
  [/^(docx?|txt|md|pages|rtf)$/, "var(--accent)"],
  [/^(mp3|wav|m4a|mp4|mov)$/, "#5cc9c2"],
];

const extensionOf = (name) => name.match(/\.(\w+)$/)?.[1].toLowerCase() ?? "file";

/** Decimal units, as Finder shows sizes */
export function sizeText(bytes) {
  if (bytes < 1000) return `${bytes} bytes`;
  if (bytes < 1_000_000) return `${Math.round(bytes / 1000)} KB`;
  const megabytes = bytes / 1_000_000;
  return `${megabytes < 10 ? megabytes.toFixed(1) : Math.round(megabytes)} MB`;
}

/** A long name loses its middle, so its ending stays: "Q4 planning — platfor…nal, v3).pptx" */
export function shortened(name, longest) {
  if (name.length <= longest) return name;
  const end = Math.floor(longest / 3);
  return `${name.slice(0, longest - end - 1).trimEnd()}…${name.slice(-end)}`;
}

/** The coloured type, the name and the size: the inside of a file's box */
export function fileLabel({ name, size }, longest) {
  const extension = extensionOf(name);
  const color = TYPES.find(([pattern]) => pattern.test(extension))?.[1] ?? "var(--quiet)";
  return html`
    <span class="file-type" style="--type:${color}">${extension.toUpperCase()}</span>
    <span class="file-text">
      <div class="file-name truncated">${shortened(name, longest)}</div>
      <div class="file-size">${sizeText(size)}</div>
    </span>`;
}
