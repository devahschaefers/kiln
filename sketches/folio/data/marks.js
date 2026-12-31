// What is on the pages already when a document is opened. The kinds of mark, and what each has, are
// told in js/marks.js; here a mark on words says them, first…last, instead of where they are.

export const firstMarks = {
  marsh: [
    { id: "patience", page: 4, kind: "highlight", words: "Our numbers suggest patience.", color: "#ffcc00" },
    { id: "gate", page: 4, kind: "note", x: 566, y: 250, color: "#ffcc00", text: "Ask Pella whether the third year was also the wettest." },
  ],
};

/** The signatures the reader has made before */
export const savedSignatures = [{ id: "mara", name: "Mara Ellingsen", color: "#1f3fa8" }];
