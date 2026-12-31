// What was asked, and what Ask answers. All written by hand: nothing here is asked of a model.
//
//   chats     earlier ones, newest first. A turn is { passage, question, answer } or { …, failed }
//   answers   what a new question gets: the first of the document's whose `to` fits it, or its last
//
// In an answer, cite(3, "the ground rose") is a link "p. 3" that goes there and lights those words up.

import { frac, sub } from "./drawing.js";

const cite = (page, words) => `<a data-cite="${page}:${words}">p. ${page}</a>`;

const memoryAnswer = `<p>The <b>memory time</b> ${sub("τ", "m")} says how long a single event, such as a storm, still shows in the height of the ground.</p>
  <p>It comes from how alike the marsh is to itself after a lag <i>τ</i> ${cite(2, "We define the memory at a")}:</p>
  <div class="formula"><i>M</i>(<i>τ</i>) ≈ <i>e</i><sup>−<i>τ</i>/<i>τ</i><small>m</small></sup></div>
  <p>In words:</p>
  <ul><li>After one memory time about 37% of the trace is left.</li><li>In the pioneer zone that takes 2.3 months, in the high marsh 10.2 ${cite(4, "10.2 ± 1.9")}.</li><li>High ground is flooded seldom, so it repairs a dent slowly ${cite(3, "High ground is flooded seldom")}.</li></ul>`;

const stormAnswer = `<p>Because the storm did a season’s work in one night. It left <b>2 to 5 cm of sand</b> on the middle marsh ${cite(3, "left between 2 and 5 cm of sand")}, so the ground there stood higher than its slow curve.</p>
  <p>Higher ground is flooded less often and gathers less silt. For seven months it rose at less than half its usual rate, until the curve had caught up with it.</p>`;

const surveyAnswer = `<p>Not every year. With a memory time of ten months, yearly surveys of the high marsh are partly repeats of each other ${cite(3, "Two surveys a year apart are not")}.</p>
  <table><thead><tr><th>Plan</th><th>Surveys</th><th>Worth</th></tr></thead><tbody><tr><td>Every year, 10 years</td><td>10</td><td>about 6</td></tr><tr><td>Every two years</td><td>5</td><td>nearly 5</td></tr><tr><td>Five in a row</td><td>5</td><td>about 3</td></tr></tbody></table>
  <p>The last figure is my own estimate from ${sub("τ", "m")} = 10.2 months; the paper gives only the first two. To try it for other zones:</p>
  <pre><span>python</span>worth = n * (1 - r) / (1 + r)  # r = exp(-12 / tau)</pre>
  <p>If money allows five surveys, the authors would spread them out evenly ${cite(3, "they should be spread out evenly")}.</p>`;

const lateAnswer = `<p>Mostly because <b>boarding took too long</b>. It caused 1,204 late departures, almost half of them ${cite(5, "Boarding took longer than planned")}.</p>
  <ol><li>Boarding: 48%</li><li>Wind and waves: 28%</li><li>A bus or tram that came late: 13%</li><li>Technical faults: 8%</li></ol>
  <p>From next summer tickets are checked on the quay. In a trial this saved almost two minutes at each departure ${cite(5, "saved almost two minutes")}.</p>`;

export const chats = [
  { id: "memory-time", document: "marsh", when: "12 min ago", turns: [
    { passage: { page: 2, text: "and call τm the memory time. A marsh with a long memory time is still answering the last storm when the next one comes." }, question: "What does this mean in plain words?", answer: memoryAnswer },
    { question: "How often should one measure, then?", answer: surveyAnswer },
  ] },
  { id: "late-ferries", document: "report", when: "2 h ago", turns: [{ question: "Why were ferries late in 2025?", answer: lateAnswer }] },
  { id: "storm-2011", document: "marsh", when: "yesterday", turns: [{ passage: { page: 3, text: "For seven months afterwards the ground there rose at less than half its usual rate, as if it had been paid in advance." }, question: "Why did it slow down after the storm?", answer: stormAnswer }] },
  { id: "line-3", document: "report", when: "4 days ago", turns: [{ question: "Will Line 3 run again?", answer: `<p>Yes, from <b>April to September</b> 2026, a month longer than in its first year, with a later boat back on Fridays ${cite(6, "one month longer")}.</p>` }] },
  { id: "limit", document: "marsh", when: "2 weeks ago", turns: [{ question: "Translate the abstract into Norwegian", failed: { title: "You’ve reached your ChatGPT plan’s limit", detail: "It resets at 18:00.", usage: true } }] },
];

export const answers = {
  marsh: [
    { to: /often|survey|measure|spread/i, answer: surveyAnswer },
    { to: /storm|slow|sand|2011/i, answer: stormAnswer },
    { to: /./s, answer: memoryAnswer },
  ],
  report: [
    { to: /late|time|delay|punctual/i, answer: lateAnswer },
    { to: /./s, answer: `<p>The report tells of a good year with one bad night:</p><ul><li><b>1.77 million passengers</b>, 7% more than in 2024 ${cite(3, "1.77 m")}.</li><li>A storm on 14 November closed the harbour for four days ${cite(8, "The warning came at noon")}.</li><li>A surplus of <b>0.6 million</b>, which goes into the fund for new ships ${cite(11, "The surplus of 0.6 million")}.</li></ul><p>For 2026 the port expects about 1.8 million passengers and a result close to zero ${cite(12, "We expect about 1.8 million")}.</p>` },
  ],
  slides: [{ to: /./s, answer: `<p>The deck proposes level platforms at six stops of Line 4. Each trip would spend about <b>a minute less</b> standing ${cite(3, "Level boarding brings")}, for <b>8.1 million</b> if two stops are built at a time ${cite(7, "8.1 million")}.</p><p>Four decisions are asked for today ${cite(8, "Decisions for today")}.</p>` }],
  form: [{ to: /./s, answer: `<p>Fill in both pages and send them to the Gardens Office by <b>31 January 2026</b> ${cite(1, "by 31 January 2026")}. A medium plot of 50 m² costs 70.00 a year ${cite(1, "70.00")}.</p>` }],
  lease: [{ to: /./s, answer: `<p>The tenant can end the lease in writing, three months before the end of February, once the first three years are over ${cite(1, "unless one side ends it in writing")}.</p>` }],
};

export const usualModel = "GPT-6.2 Astra";
export const models = ["GPT-6.2 Astra", "GPT-6.2 Sol", "GPT-6 Luna"];
