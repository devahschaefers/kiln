// An invented slide deck, wide pages with few words.

import { bars, chart } from "./drawing.js";

const slide = (number, body, look = "") => `<div class="slide ${look}">${body}<span class="slide-foot">Merrow Transit – Line 4 stops</span><span class="slide-number">${number}</span></div>`;

const street = `<svg class="chart" width="840" height="250" viewBox="0 0 840 250">
  <rect width="840" height="250" fill="#eef1ec"/>
  <rect y="0" width="840" height="46" fill="#dcd5c6"/><rect y="204" width="840" height="46" fill="#dcd5c6"/>
  <rect y="46" width="840" height="30" fill="#f6f3ea"/><rect y="174" width="840" height="30" fill="#f6f3ea"/>
  <path d="M0 112H840M0 120H840M0 134H840M0 142H840" stroke="#5b6770" stroke-width="2"/>
  <rect x="300" y="80" width="240" height="26" rx="3" fill="#e08a2e"/><rect x="300" y="148" width="240" height="26" rx="3" fill="#e08a2e"/>
  <rect x="330" y="108" width="180" height="17" rx="6" fill="#17494d"/>
  ${[60, 130, 200, 600, 670, 740, 800].map((x) => `<circle cx="${x}" cy="61" r="12" fill="#7ea172"/><circle cx="${x + 18}" cy="189" r="12" fill="#7ea172"/>`).join("")}
  <text x="420" y="97" text-anchor="middle" fill="#fff" font-size="13">Platform</text><text x="24" y="28" font-size="13">Bakery, library</text><text x="690" y="232" font-size="13">School, clinic</text>
  <path d="M300 226h240M300 221v10M540 221v10" stroke="#333"/><text x="420" y="243" text-anchor="middle" font-size="13">42 m</text>
</svg>`;

export const tramSlides = {
  id: "slides",
  file: "Line 4 Stops.pdf",
  folder: "Work",
  look: "deck",
  size: [960, 540],
  outline: [
    { title: "Six stops, one idea", to: "slide-1" },
    { title: "Where the time goes", to: "slide-3" },
    { title: "The new stop", to: "slide-4" },
    { title: "What people said", to: "slide-6" },
    { title: "Decisions for today", to: "slide-8" },
  ],
  pages: [
    `<div class="slide title" data-anchor="slide-1"><h1>Six stops,<br>one idea</h1><p>A calmer Line 4 between Harbour and Hill Street</p><p class="small">Merrow Transit, design review, 12 May 2025<br>Noor Abernathy and Felix Quist</p></div>`,
    slide(2, `<h2>Line 4 today</h2><div class="numbers"><div><b>11,400</b><span>people a day</span></div><div><b>31 min</b><span>end to end</span></div><div><b>6</b><span>stops with a step to climb</span></div></div>
      <ul><li>The line is full from 7:30 to 9:00 and nearly empty after 20:00.</li><li>At six stops people board from the road.</li><li>Four of the six are next to a school or a clinic.</li></ul>`),
    `<div data-anchor="slide-3">${slide(3, `<h2>Where the time goes</h2><div class="side-by-side"><div>${bars({
      width: 520, height: 300, colors: ["#17494d", "#e08a2e"], to: 60, ticks: [0, 15, 30, 45, 60], left: 40, bottom: 26,
      groups: [["Harbour", 48, 20], ["Net Loft", 39, 18], ["Library", 57, 22], ["Clinic", 52, 21], ["School", 55, 23], ["Hill Street", 34, 17]],
    })}<p class="key"><i style="background:#17494d"></i>Seconds at the stop now <i style="background:#e08a2e"></i>With a level platform</p></div>
      <div class="aside"><p><b>Nearly three minutes</b> of each trip are spent standing at these six stops.</p><p>Level boarding brings that down to two minutes.</p></div></div>`)}</div>`,
    `<div data-anchor="slide-4">${slide(4, `<h2>The new stop</h2>${street}<p class="under">Platforms as long as a tram, level with its floor. The road narrows, and the trees stay.</p>`)}</div>`,
    slide(5, `<h2>What changes for whom</h2><table class="plain"><thead><tr><th></th><th>Now</th><th>Then</th></tr></thead><tbody>
      <tr><td>On foot</td><td>Two lanes to cross</td><td>One lane at a time, with a refuge</td></tr>
      <tr><td>With a wheelchair or pram</td><td>A ramp, on request</td><td>Straight on</td></tr>
      <tr><td>By bicycle</td><td>Between the rails</td><td>Behind the platform</td></tr>
      <tr><td>By car</td><td>May pass a standing tram</td><td>Waits behind it, about 20 seconds</td></tr></tbody></table>`),
    `<div data-anchor="slide-6">${slide(6, `<h2>What people said</h2><div class="voices"><blockquote>“I let two trams go by until someone can help me with the pram.”<cite>Library, a Tuesday morning</cite></blockquote><blockquote>“Leave the lime trees alone and I will sign anything.”<cite>Net Loft, evening meeting</cite></blockquote><blockquote>“Twenty seconds behind a tram? I have waited longer for a duck.”<cite>Hill Street, by post</cite></blockquote></div>`)}</div>`,
    slide(7, `<h2>Cost and time</h2><div class="side-by-side"><div>${chart({
      width: 520, height: 290, left: 44, bottom: 34, grid: true,
      x: { from: 0, to: 24, ticks: [[0], [6], [12], [18], [24]], name: "Months from the start" },
      y: { from: 0, to: 10, ticks: [[0], [2], [4], [6], [8], [10]], name: "Spent (millions)" },
      series: [
        { points: [[0, 0], [3, 0.4], [6, 1.1], [9, 2.9], [12, 4.8], [15, 6.3], [18, 7.4], [21, 7.9], [24, 8.1]], color: "#17494d", thick: 2.6 },
        { points: [[0, 0], [3, 0.5], [6, 1.6], [9, 3.7], [12, 5.9], [15, 7.7], [18, 8.8], [21, 9.3], [24, 9.5]], color: "#e08a2e", dashed: true, thick: 2 },
      ],
    })}<p class="key"><i style="background:#17494d"></i>Two stops at a time <i style="background:#e08a2e"></i>All six at once</p></div>
      <div class="aside"><p><b>8.1 million</b> if we build two stops at a time, and the tram never stops running for more than a weekend.</p></div></div>`),
    `<div data-anchor="slide-8">${slide(8, `<h2>Decisions for today</h2><ol><li>Start with Library and Clinic, in the spring of 2026.</li><li>Keep all 23 lime trees.</li><li>Move the bicycle lane behind the platforms.</li><li>Come back to Hill Street after the bridge is repaired.</li></ol>`)}</div>`,
    `<div class="slide title"><h1>Thank you</h1><p>Questions, and there is cake</p><p class="small">line4@transit.example.org</p></div>`,
  ],
};
