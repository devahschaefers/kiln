// An invented annual report: a cover, a table of contents with links, many pages with charts and tables.

import { bars, chart } from "./drawing.js";

const page = (number, chapter, body) => `<div class="report-head"><span>Port of Merrow</span><span>${chapter}</span></div>${body}<div class="report-foot">${number}</div>`;
const entry = (title, to, number, minor = "") => `<a class="${minor}" data-to="${to}"><span>${title}</span><i></i><span>${number}</span></a>`;
const see = (to, words) => `<a data-to="${to}">${words}</a>`;

const months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const monthly = (values) => values.map((value, i) => [i + 1, value]);

const cover = `<svg width="612" height="420" viewBox="0 0 612 420">
  <rect width="612" height="420" fill="#143a52"/><circle cx="452" cy="128" r="44" fill="#f0c987"/>
  <path d="M0 212C90 176 150 190 236 172S420 196 612 156V420H0Z" fill="#1f5470"/>
  <path d="M0 262C120 236 200 268 320 248S520 262 612 236V420H0Z" fill="#2f7391"/>
  <path d="M0 330C100 312 240 340 360 318S540 334 612 314V420H0Z" fill="#5fa3b5"/>
  <g fill="#f7f3ea"><path d="M176 250h176l-20 34H204Z"/><path d="M212 226h104v22H212Z"/><path d="M232 206h50v18h-50Z"/><path d="M294 190h12v34h-12Z"/></g>
  <path d="M222 236h84" stroke="#143a52" stroke-width="5" stroke-dasharray="8 6"/>
</svg>`;

const passengers = bars({
  width: 484, height: 190, colors: ["#a9c4cf", "#1f5470"], to: 240, ticks: [0, 60, 120, 180, 240],
  groups: [["Jan", 88, 92], ["Feb", 84, 90], ["Mar", 101, 112], ["Apr", 128, 139], ["May", 152, 168], ["Jun", 181, 203], ["Jul", 214, 236], ["Aug", 209, 231], ["Sep", 163, 180], ["Oct", 131, 142], ["Nov", 97, 74], ["Dec", 92, 101]],
});

const punctual = chart({
  width: 484, height: 180, left: 36, grid: true,
  x: { from: 1, to: 12, ticks: months.map((name, i) => [i + 1, name]) },
  y: { from: 70, to: 100, ticks: [[70, "70%"], [80, "80%"], [90, "90%"], [100, "100%"]] },
  series: [
    { points: monthly([91, 89, 93, 95, 96, 95, 92, 91, 95, 94, 81, 90]), color: "#1f5470", thick: 1.8 },
    { points: monthly([88, 90, 91, 92, 93, 92, 88, 87, 91, 90, 88, 86]), color: "#d08a3c", dashed: true, thick: 1.4 },
  ],
});

const energy = chart({
  width: 484, height: 176, left: 36, grid: true,
  x: { from: 2016, to: 2025, ticks: [2016, 2018, 2020, 2022, 2024].map((year) => [year]) },
  y: { from: 0, to: 12, ticks: [[0], [4], [8], [12]], name: "Thousand tonnes" },
  series: [
    { points: [[2016, 10.8], [2017, 10.9], [2018, 10.4], [2019, 10.1], [2020, 7.2], [2021, 8.6], [2022, 8.1], [2023, 7.0], [2024, 6.1], [2025, 5.2]], color: "#1f5470", thick: 2 },
    { points: [[2025, 5.2], [2025, 5.2]], color: "#1f5470", dots: 3 },
  ],
});

const routes = `<svg class="chart" width="484" height="230" viewBox="0 0 484 230">
  <rect width="484" height="230" fill="#e4eef2"/>
  <path d="M0 0H190C176 26 152 34 146 60S104 96 92 124 40 150 0 156Z" fill="#dfe5d3"/><path d="M484 0V92C450 96 432 74 408 70S372 30 376 0Z" fill="#dfe5d3"/>
  <path d="M300 230C296 200 322 184 352 182S420 196 484 176V230Z" fill="#dfe5d3"/><ellipse cx="248" cy="128" rx="30" ry="18" fill="#dfe5d3"/>
  <path d="M146 60C200 40 300 34 390 58" fill="none" stroke="#1f5470" stroke-width="3"/><path d="M146 60C170 90 200 112 226 122" fill="none" stroke="#d08a3c" stroke-width="3"/><path d="M268 138C292 158 310 172 330 184" fill="none" stroke="#d08a3c" stroke-width="3"/><path d="M92 124C150 190 240 208 306 204" fill="none" stroke="#5c8a5a" stroke-width="3" stroke-dasharray="7 4"/>
  ${[[146, 60, "Merrow", -44], [390, 58, "Aldermere", 8], [248, 128, "Gannet Isle", -26], [330, 184, "Southpoint", 12], [92, 124, "Net Loft", -54]].map(([x, y, name, off]) => `<circle cx="${x}" cy="${y}" r="4.5" fill="#fff" stroke="#143a52" stroke-width="2"/><text x="${x + off}" y="${name === "Gannet Isle" ? y + 28 : y + 4}">${name}</text>`).join("")}
  <text x="262" y="34">Line 1</text><text x="164" y="108">Line 2</text><text x="128" y="212">Line 3, summer only</text>
</svg>`;

export const harbourReport = {
  id: "report",
  file: "Port of Merrow Annual Report 2025.pdf",
  folder: "Work",
  look: "report",
  size: [612, 792],
  outline: [
    { title: "Contents", to: "contents" },
    { title: "The year in short", to: "short" },
    { title: "1 Ferries", to: "ferries", under: [{ title: "1.1 Passengers", to: "passengers" }, { title: "1.2 Running on time", to: "on-time" }, { title: "1.3 The routes", to: "routes" }] },
    { title: "2 The harbour", to: "harbour", under: [{ title: "2.1 Quays and moorings", to: "quays" }, { title: "2.2 The storm of 14 November", to: "storm" }] },
    { title: "3 Energy", to: "energy" },
    { title: "4 People", to: "people" },
    { title: "5 Money", to: "money", under: [{ title: "5.1 Income and costs", to: "income" }, { title: "5.2 What we owe and own", to: "balance" }] },
    { title: "6 The year ahead", to: "ahead" },
  ],
  pages: [
    `<div class="cover">${cover}<h1>Annual Report 2025</h1><p>Port of Merrow</p><p class="small">Ferries, harbour and quays<br>For the year that ended on 31 December 2025</p></div>`,
    page(2, "Contents", `<h1 data-anchor="contents">Contents</h1><div class="contents">
      ${entry("The year in short", "short", 3)}${entry("1 Ferries", "ferries", 4)}${entry("1.1 Passengers", "passengers", 4, "minor")}${entry("1.2 Running on time", "on-time", 5, "minor")}${entry("1.3 The routes", "routes", 6, "minor")}
      ${entry("2 The harbour", "harbour", 7)}${entry("2.1 Quays and moorings", "quays", 7, "minor")}${entry("2.2 The storm of 14 November", "storm", 8, "minor")}
      ${entry("3 Energy", "energy", 9)}${entry("4 People", "people", 10)}${entry("5 Money", "money", 11)}${entry("5.1 Income and costs", "income", 11, "minor")}${entry("5.2 What we owe and own", "balance", 12, "minor")}${entry("6 The year ahead", "ahead", 12)}</div>
      <p class="note">This report can be read at <a data-web="https://port.example.org/report-2025">port.example.org/report-2025</a>. Printed copies lie at the ticket office on Mill Quay.</p>`),
    page(3, "The year in short", `<h1 data-anchor="short">The year in short</h1>
      <p class="lead">More people took the ferry than in any year since the bridge was built, one storm closed the harbour for four days, and the port made a small surplus.</p>
      <div class="figures"><div><b>1.77 m</b><span>passengers, 7% more than in 2024</span></div><div><b>92%</b><span>of departures on time</span></div><div><b>5,200 t</b><span>of CO<sub>2</sub>, half of what it was in 2016</span></div><div><b>0.6 m</b><span>surplus, after 0.2 m in 2024</span></div></div>
      <p>The second electric ferry, <i>Guillemot</i>, went into service in March. She replaced the oldest ship of the fleet, which had carried people across the Sound for forty-one years and is now a café in Aldermere.</p>
      <p>In June we opened the new waiting room on Mill Quay. It is warm, it has a step-free way to the ships, and it is open until the last ferry has left. Travellers asked for these three things more than for anything else in the survey of 2023.</p>
      <p>The storm of 14 November was the heaviest since our records began. Nobody was hurt. The north quay lost twenty metres of its edge, and the harbour was closed for four days. What we learned from it is told in ${see("storm", "Section 2.2")}.</p>
      <blockquote>“A harbour is a promise that somebody will be there when you arrive.”<cite>Wilhelmina Drost-Adeyemi, harbour master</cite></blockquote>`),
    page(4, "1 Ferries", `<h1 data-anchor="ferries">1 Ferries</h1><h2 data-anchor="passengers">1.1 Passengers</h2>
      <p>The ferries carried 1,768,000 people in 2025, against 1,640,000 the year before. The rise was largest in June, July and August, when the third ship on Line 1 allowed a departure every twenty minutes.</p>
      <figure>${passengers}<figcaption><b>Figure 1.</b> Passengers in each month, in thousands. Light: 2024. Dark: 2025.</figcaption></figure>
      <p>November was the only month with fewer passengers than the year before. The harbour was closed for four days after the storm, and for a week after that the ships to Gannet Isle ran only when the wind allowed it.</p>
      <p>About one passenger in three now travels with a monthly ticket. We take this as a sign that the ferry has become part of the way to work, and no longer only of a day out. The share of travellers with a bicycle rose from 11% to 14%, and on fine Sundays the bicycle deck of the <i>Guillemot</i> is full before the ship is.</p>`),
    page(5, "1 Ferries", `<h2 data-anchor="on-time">1.2 Running on time</h2>
      <p>A departure counts as on time when the ship leaves within three minutes of the timetable. By that measure 92% of departures were on time, two points better than in 2024 and one point short of our aim.</p>
      <figure>${punctual}<figcaption><b>Figure 2.</b> Departures on time. Solid: 2025. Dashed: 2024.</figcaption></figure>
      <p>The dip in July and August has one cause: it takes longer to board a full ship. From next summer, tickets will be checked on the quay instead of on the gangway. In a trial on six Saturdays this saved almost two minutes at each departure.</p>
      <div class="table"><p class="table-title"><b>Table 1.</b> Why departures were late</p><table><thead><tr><th>Cause</th><th>Departures</th><th>Share</th></tr></thead><tbody><tr><td>Boarding took longer than planned</td><td>1,204</td><td>48%</td></tr><tr><td>Wind and waves</td><td>702</td><td>28%</td></tr><tr><td>Late arrival of a bus or tram</td><td>326</td><td>13%</td></tr><tr><td>Technical faults</td><td>201</td><td>8%</td></tr><tr><td>Other, among them one seal</td><td>75</td><td>3%</td></tr></tbody></table></div>`),
    page(6, "1 Ferries", `<h2 data-anchor="routes">1.3 The routes</h2>
      <p>We run three lines. Line 1 crosses the Sound between Merrow and Aldermere and carries four out of five passengers. Line 2 calls at Gannet Isle on its way to Southpoint. Line 3 runs from May to September.</p>
      <figure>${routes}<figcaption><b>Figure 3.</b> The three lines and the places they serve.</figcaption></figure>
      <p>Gannet Isle has 212 inhabitants and no other link to the mainland. The town council pays for the two crossings a day that would not pay for themselves, and has promised to do so until 2031.</p>
      <p>Line 3 was a trial, and it did better than we hoped: 41,000 people used it in five months. It will run again in 2026, one month longer and with a later boat back on Fridays.</p>`),
    page(7, "2 The harbour", `<h1 data-anchor="harbour">2 The harbour</h1><h2 data-anchor="quays">2.1 Quays and moorings</h2>
      <p>The harbour has 1.9 kilometres of quay and 340 moorings. Of these, 285 are let for the year, 40 are kept for visitors and 15 belong to the fishing fleet. The waiting list for a mooring is four years long, a year shorter than in 2024.</p>
      <div class="table"><p class="table-title"><b>Table 2.</b> Ships and boats that called at Merrow</p><table><thead><tr><th>Kind</th><th>2023</th><th>2024</th><th>2025</th></tr></thead><tbody><tr><td>Ferries, arrivals</td><td>21,900</td><td>22,400</td><td>24,150</td></tr><tr><td>Fishing boats, landings</td><td>2,310</td><td>2,280</td><td>2,265</td></tr><tr><td>Coasters</td><td>146</td><td>131</td><td>138</td></tr><tr><td>Visiting yachts</td><td>3,020</td><td>3,405</td><td>3,760</td></tr></tbody></table></div>
      <p>Mill Quay was paved again in the spring. The old stones were taken up, turned over and laid once more: their undersides had not been walked on since 1887. The work took eleven weeks and cost less than new stone would have.</p>
      <p>The fish hall has a new cold store, and its roof carries 260 square metres of solar panels. In summer they supply more than the hall can use, and the rest goes to the ferries on the other side of the basin.</p>`),
    page(8, "2 The harbour", `<h2 data-anchor="storm">2.2 The storm of 14 November</h2>
      <p>The warning came at noon on the 13th. By six in the evening the ferries were in the inner basin, the visitors’ pontoon had been towed away, and every boat owner had been telephoned. The wind reached 41 metres a second at twenty past three in the morning.</p>
      <p>The water rose to 2.94 metres above the ordinary high tide, 31 centimetres more than in 2011. It stood on Mill Quay for two hours. The north quay gave way at about four o’clock, where the old wall meets the new one.</p>
      <h3>What went well</h3><ul><li>Everyone who works here knew where to be. The drill of September had been the same drill.</li><li>The new waiting room stayed dry and was open to anyone who did not want to be alone.</li><li>The ferries ran again after four days, on a timetable that had been ready in a drawer.</li></ul>
      <h3>What we will change</h3><ul><li>The join between the old and the new wall is weak in two more places. Both are repaired by the summer of 2026.</li><li>Eleven owners could not be reached. We now ask for a second telephone number.</li><li>The tide gauge stopped at the worst moment. It gets a battery, and a twin.</li></ul>
      <p>The repair of the north quay will cost about 2.3 million, of which insurance pays 1.7 million.</p>`),
    page(9, "3 Energy", `<h1 data-anchor="energy">3 Energy</h1>
      <p>The ferries, the harbour and our buildings gave off 5,200 tonnes of CO<sub>2</sub> in 2025. In 2016 it was 10,800 tonnes. Nearly all of the difference comes from two electric ships on Line 1.</p>
      <figure>${energy}<figcaption><b>Figure 4.</b> Emissions of the port and its ships.</figcaption></figure>
      <p>An electric crossing uses 310 kilowatt hours, about as much as a household uses in a month. The ships charge for seven minutes at each end. That is short enough to keep the timetable, and long enough for the crew to drink a coffee.</p>
      <p>The last diesel ship on Line 1 will be replaced in 2027. Line 2 is harder: the crossing to Southpoint takes ninety minutes, and in winter the waves are high. We are studying a ship that charges at Gannet Isle, together with the council of the island.</p>`),
    page(10, "4 People", `<h1 data-anchor="people">4 People</h1>
      <p>At the end of the year 186 people worked for the port, eight more than a year before. Eleven came and three left, two of them to retire after more than thirty years.</p>
      <div class="table"><p class="table-title"><b>Table 3.</b> Who works here</p><table><thead><tr><th></th><th>People</th><th>Women</th><th>Mean years here</th></tr></thead><tbody><tr><td>Ships’ crews</td><td>94</td><td>31%</td><td>9.4</td></tr><tr><td>Quays and moorings</td><td>41</td><td>22%</td><td>12.1</td></tr><tr><td>Workshop</td><td>23</td><td>26%</td><td>11.8</td></tr><tr><td>Office and tickets</td><td>28</td><td>61%</td><td>7.3</td></tr></tbody></table></div>
      <p>We trained four apprentices, two in the workshop and two on the ships. For the first time there were more applications than we could answer in a week.</p>
      <p>There were five accidents that kept someone from work for more than a day, against nine in 2024. None was serious. Three of the five were slips on wet steps, and the steps at the inner basin have since been given a rough edge.</p>
      <p>On the last Sunday in August the crews raced the fishing fleet across the basin in borrowed rowing boats. The fishing fleet won, as it does every year.</p>`),
    page(11, "5 Money", `<h1 data-anchor="money">5 Money</h1><h2 data-anchor="income">5.1 Income and costs</h2>
      <p>The port took in 24.8 million and spent 24.2 million. The surplus of 0.6 million goes into the fund for new ships.</p>
      <div class="table"><p class="table-title"><b>Table 4.</b> Income and costs, in thousands</p><table class="money"><thead><tr><th></th><th>2025</th><th>2024</th></tr></thead><tbody><tr><td>Ferry tickets</td><td>14,920</td><td>13,610</td></tr><tr><td>Moorings and harbour dues</td><td>4,310</td><td>4,180</td></tr><tr><td>Rents</td><td>2,270</td><td>2,150</td></tr><tr><td>Support from the town council</td><td>3,300</td><td>3,300</td></tr><tr class="sum"><td>Income</td><td>24,800</td><td>23,240</td></tr><tr><td>Wages</td><td>11,640</td><td>10,980</td></tr><tr><td>Ships: energy and upkeep</td><td>5,870</td><td>6,120</td></tr><tr><td>Quays and buildings</td><td>3,460</td><td>2,790</td></tr><tr><td>Wear of ships and quays</td><td>3,230</td><td>3,150</td></tr><tr class="sum"><td>Costs</td><td>24,200</td><td>23,040</td></tr><tr class="sum"><td>Surplus</td><td>600</td><td>200</td></tr></tbody></table></div>
      <p>Tickets brought in 10% more, with fares unchanged since 2023. Energy cost less, although there were more departures, because the electric ships are cheaper to run. The costs of the storm that fall in 2025 come to 0.4 million and are part of the line for quays and buildings.</p>`),
    page(12, "5 Money", `<h2 data-anchor="balance">5.2 What we owe and own</h2>
      <p>The ships, quays and buildings are worth 88 million in our books. Against that stand loans of 31 million, most of them for the electric ships, to be paid back by 2039.</p>
      <h1 data-anchor="ahead">6 The year ahead</h1>
      <p>Four things will keep us busy in 2026.</p>
      <ol><li><b>The north quay.</b> Work begins in February and should end before the summer timetable does.</li><li><b>Tickets on the quay.</b> New gates at Merrow and Aldermere from May, so that full ships can leave on time.</li><li><b>Line 3.</b> From April to September, with a late boat on Fridays.</li><li><b>The winter plan.</b> Written together with the people of Gannet Isle, who have the most winters behind them.</li></ol>
      <p>We expect about 1.8 million passengers and a surplus close to zero. The repair of the quay will take what is left over, and we think that is what it is for.</p>
      <div class="signed"><p>Merrow, 2 December 2025</p><p><b>Wilhelmina Drost-Adeyemi</b><br>Harbour master</p><p><b>Casimir Lund-Okoye</b><br>Chair of the board</p></div>`),
  ],
};
