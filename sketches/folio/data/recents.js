// The start screen's documents, newest first, and how long ago each was opened.
// `missing` ones were moved or deleted since; `damaged` ones don't open.

export const recents = [
  { id: "marsh", opened: "just now" },
  { id: "report", opened: "2 h ago" },
  { id: "slides", opened: "5 h ago" },
  { id: "form", opened: "yesterday" },
  { id: "lease", opened: "3 days ago", pages: 1 },
  { id: "floor-plan", file: "Old Floor Plan.pdf", folder: "Home", size: [842, 595], pages: 1, opened: "12 days ago", missing: true },
];
