// The documents there are, all invented. Each is { id, file, folder, look, size, outline, pages }:
//
//   size      [width, height] of a page in points
//   look      what css/documents.css calls it: its fonts and margins
//   pages     the HTML of each page. Text in it can be selected, found and marked, as in a PDF.
//             data-anchor="fig-2"   a place that can be gone to
//             <a data-to="fig-2">   a link to it; <a data-web="https://…"> a link out
//   outline   [{ title, to: "fig-2", under: […] }]
//   password  Folio asks for it before it shows anything
//
// A new one is a file like these, a line here and, if it is to be on the start screen, one in recents.js.

import { boathouseLease } from "./boathouse-lease.js";
import { gardenForm } from "./garden-form.js";
import { harbourReport } from "./harbour-report.js";
import { marshPaper } from "./marsh-paper.js";
import { tramSlides } from "./tram-slides.js";

export const documents = [marshPaper, harbourReport, tramSlides, gardenForm, boathouseLease];
