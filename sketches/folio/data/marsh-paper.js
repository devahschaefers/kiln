// An invented paper in two columns, with formulas, figures, a table and references.
// How a document is written is explained at the top of documents.js.

import { chart, equation, frac, noise, sub } from "./drawing.js";

const cite = (n, words = n) => `<a data-to="ref-${n}">${words}</a>`;
const see = (to, words) => `<a data-to="${to}">${words}</a>`;

const years = Array.from({ length: 61 }, (_, i) => i / 2);
const rise = (t, start, final, slow) => start + (final - start) * (1 - Math.exp(-t / slow));

const heights = chart({
  width: 243, height: 150,
  x: { from: 0, to: 30, ticks: [[0], [5], [10], [15], [20], [25], [30]], name: "Years since the dike was opened" },
  y: { from: 0, to: 1.6, ticks: [[0, "0"], [0.4], [0.8], [1.2], [1.6]], name: "Height above datum (m)" },
  series: [
    { points: years.map((t) => [t, rise(t, 0.35, 1.38, 7) + 0.08]), band: years.map((t) => [t, rise(t, 0.35, 1.38, 7) - 0.08]), color: "#1f5f8b" },
    { points: years.map((t) => [t, rise(t, 0.35, 1.38, 7)]), color: "#1f5f8b" },
    { points: years.map((t) => [t, rise(t, 0.2, 1.16, 13)]), color: "#b5532a", dashed: true },
    { points: years.filter((_, i) => i % 5 === 2).map((t, i) => [t, rise(t, 0.35, 1.38, 7) + noise(i) * 0.07]), color: "#1f5f8b", dots: 1.8 },
    { points: years.filter((_, i) => i % 6 === 3).map((t, i) => [t, rise(t, 0.2, 1.16, 13) + noise(i + 40) * 0.07]), color: "#b5532a", dots: 1.8 },
  ],
  after: `<text x="196" y="42">North Flat</text><text x="196" y="72">Tern Creek</text>`,
});

const memory = chart({
  width: 504, height: 176, left: 34,
  x: { from: 0, to: 24, ticks: [[0], [4], [8], [12], [16], [20], [24]], name: "Lag τ (months)" },
  y: { from: 0, to: 1, ticks: [[0, "0"], [0.25], [0.5], [0.75], [1, "1.0"]], name: "Memory M(τ)" },
  series: [
    { points: years.map((t) => [t * 0.8, Math.exp(-t * 0.8 / 12.5)]), band: years.map((t) => [t * 0.8, Math.exp(-t * 0.8 / 8.4)]), color: "#4a7c3f" },
    { points: years.map((t) => [t * 0.8, Math.exp(-t * 0.8 / 10.2)]), color: "#4a7c3f" },
    { points: years.map((t) => [t * 0.8, Math.exp(-t * 0.8 / 5.1)]), color: "#1f5f8b" },
    { points: years.map((t) => [t * 0.8, Math.exp(-t * 0.8 / 2.3)]), color: "#b5532a", dashed: true },
    ...[[10.2, "#4a7c3f"], [5.1, "#1f5f8b"], [2.3, "#b5532a"]].map(([slow, color], s) => ({
      points: Array.from({ length: 13 }, (_, i) => [i * 2, Math.max(0.01, Math.min(1, Math.exp((-i * 2) / slow) + noise(i + s * 20) * 0.03))]), color, dots: 1.9,
    })),
  ],
  after: `<text x="262" y="82">High marsh</text><text x="176" y="106">Middle marsh</text><text x="52" y="134">Pioneer zone</text>`,
});

const map = `<svg class="chart" width="243" height="168" viewBox="0 0 243 168">
  <rect width="243" height="168" fill="#dfe9ee"/>
  <path d="M0 0H243V52C214 60 196 44 170 54S132 82 108 74 62 62 40 76 12 84 0 80Z" fill="#e9e4d2"/>
  <path d="M0 80C12 84 18 90 40 76S84 66 108 74 144 64 170 54 214 60 243 52V86C220 98 204 92 184 104S140 118 116 112 70 118 48 114 14 122 0 116Z" fill="#b9c99a"/>
  <path d="M88 168C92 146 84 132 96 116S104 88 96 72 104 40 100 22" fill="none" stroke="#8fb3c4" stroke-width="5"/>
  <path d="M96 116C112 104 120 100 134 84M95 98C80 92 72 88 60 92M178 168C174 140 182 124 176 104S188 76 186 58" fill="none" stroke="#8fb3c4" stroke-width="2.6"/>
  <path d="M0 70C40 60 66 48 100 58S180 34 243 38" fill="none" stroke="#7a6a4a" stroke-width="1.6" stroke-dasharray="7 3"/>
  ${[[36, 96], [70, 104], [120, 96], [150, 84], [204, 78], [222, 88], [140, 104], [58, 82]].map(([x, y], i) => `<circle cx="${x}" cy="${y}" r="3" fill="#b5532a" stroke="#fff" stroke-width=".8"/><text x="${x + 5}" y="${y + 3}">${i + 1}</text>`).join("")}
  <text x="10" y="150">Merrow Sound</text><text x="14" y="30">Former pasture</text><text x="108" y="134">Tern Creek</text>
  <path d="M176 156H226M176 153v6M226 153v6" stroke="#333" stroke-width=".8"/><text x="201" y="151" text-anchor="middle">500 m</text>
</svg>`;

const page = (number, body) => `<div class="running-head"><span>${number % 2 ? "Slow water" : "M. Ellingsen, T. Lindqvist-Oyelaran and I. Varga"}</span><span>${number}</span></div>${body}`;
const columns = (left, right) => `<div class="columns"><div class="column">${left}</div><div class="column">${right}</div></div>`;

export const marshPaper = {
  id: "marsh",
  file: "Slow Water.pdf",
  folder: "Reading",
  look: "journal",
  size: [612, 792],
  outline: [
    { title: "Abstract", to: "abstract" },
    { title: "1 Introduction", to: "sec-1" },
    { title: "2 Site and methods", to: "sec-2", under: [
      { title: "2.1 The marsh", to: "sec-2-1" },
      { title: "2.2 Cores and clocks", to: "sec-2-2" },
      { title: "2.3 A model of slow water", to: "sec-2-3" },
    ] },
    { title: "3 Results", to: "sec-3", under: [
      { title: "3.1 How fast the ground rose", to: "sec-3-1" },
      { title: "3.2 How long it remembers", to: "sec-3-2" },
    ] },
    { title: "4 Discussion", to: "sec-4" },
    { title: "5 Conclusions", to: "sec-5" },
    { title: "References", to: "references" },
  ],
  pages: [
    `<div class="journal-head"><span>Notes on Quiet Coasts 14 (2025) 1–4</span><span>Merrow Field Station</span></div>
    <h1>Slow Water: What a Restored Salt Marsh Remembers</h1>
    <p class="authors">Mara Ellingsen<sup>1</sup>, Tobias Lindqvist-Oyelaran<sup>1,2</sup> and Ines Varga<sup>2</sup></p>
    <p class="affiliations"><sup>1</sup> Merrow Field Station, Shore Road, Merrow &nbsp; <sup>2</sup> Department of Tidal Studies, Aldermere College<br>Received 3 March 2025; accepted 19 August 2025</p>
    <div class="abstract"><h2 data-anchor="abstract">Abstract</h2>
      <p>When a dike is opened and the tide returns to land that was drained long ago, the ground begins to rise again. We followed thirty years of that rise at two sites in Merrow Sound, using 48 sediment cores and a record of water level taken every ten minutes. Both sites approach the height of an old marsh, but not at the same pace, and each keeps a trace of single storms for months after the water has gone. We describe that trace with one number, a memory time ${sub("τ", "m")}, and show that it grows from 2.3 months in the pioneer zone to 10.2 months in the high marsh. A model with three parameters explains 91% of the variance in height. The result suggests that restoration should be judged over decades, and that a poor first year says little about the thirtieth.</p>
      <p><b>Key words:</b> salt marsh – sediment – managed retreat – tidal flats – memory time</p></div>
    ${columns(`
      <h2 data-anchor="sec-1">1 Introduction</h2>
      <p>A salt marsh is a slow machine for turning muddy water into land. Twice a day the tide carries silt over the plants, the plants slow the water down, and some of the silt stays behind. Where the ground is low it is flooded often and rises quickly. Where it is high it is flooded seldom and rises slowly. Left alone for long enough, a marsh settles close to the level of the highest ordinary tides ${cite(1, "[1]")}.</p>
      <p>Much of the shore of Merrow Sound was diked in the nineteenth century and used as pasture. Behind a dike the soil dries, shrinks and sinks, so that when the sea is let in again the new flat lies well below the marsh outside it. How quickly it catches up decides whether the restored land will protect the shore behind it ${cite(2, "[2,")} ${cite(3, "3]")}.</p>
      <p>Most studies answer that question with an average rate, measured over a few years. We think an average hides the most useful part. A marsh does not rise smoothly: it rises in steps, and each step leaves the surface a little rougher, a little wetter or a little better drained than before. The next tide meets a different marsh.</p>
      <p>The idea is an old one among those who live by the water. Farmers in Merrow say that a marsh “sulks” after a hard winter, and the harbour log of 1911 notes that the flats were “still sour from October” in the following June. What has been missing is a number. Without one, a short series of measurements after a storm can be read in two ways: as the start of a decline, or as a mood that will pass.</p>`, `
      <p>In this paper we ask two things. How fast did the ground rise after the dike was opened? And for how long does a single event, such as a storm or a warm spring, still show in what the marsh does next? We call the second quantity the <i>memory</i> of the marsh, and we define it in ${see("sec-2-3", "Section 2.3")}.</p>
      <h2 data-anchor="sec-2">2 Site and methods</h2>
      <h3 data-anchor="sec-2-1">2.1 The marsh</h3>
      <p>The two sites lie on either side of Tern Creek (${see("fig-1", "Fig. 1")}). North Flat was opened to the tide in April 1994, through a gap 40 m wide.</p>
      <p>Tern Creek was opened four years later and through a narrower gap, so that less water, and less silt, comes in with each tide. The mean spring range in the Sound is 3.1 m. Both sites were grazed until the winter before they were opened.</p>
      <p>The silt comes from two places. Most of it is stirred up from the flats of the outer Sound when the wind stands in the west. A smaller part is brought down by the creek itself, and can be told by its colour, which is closer to red. In the cores from Tern Creek the red part makes up a fifth of the whole; at North Flat we could hardly find it.</p>`)}
    <div class="page-foot">1</div>`,

    page(2, columns(`
      <figure data-anchor="fig-1">${map}<figcaption><b>Fig. 1.</b> The study area. Green: marsh in 2024. Dashed: the line of the old dike. Numbered points: groups of six cores each.</figcaption></figure>
      <p>Three zones can be told apart by their plants: a pioneer zone that is flooded by almost every tide, a middle marsh, and a high marsh that is reached only by spring tides and storms. We treat them separately throughout.</p>
      <h3 data-anchor="sec-2-2">2.2 Cores and clocks</h3>
      <p>We took 48 cores, each 80 cm long, in eight groups of six. In every core the old pasture is easy to find: a dark band with roots in it, under paler silt. The depth of that band gives the total rise since the opening.</p>
      <p>Between the band and the surface we counted layers under a lens. A storm leaves a thin layer of sand that is lighter than what lies around it, and 17 of these could be matched to dates in the harbour log ${cite(4, "[4]")}. They are our clocks. Between two clocks we assume a constant rate.</p>
      <p>Every layer was counted twice, by two people who did not know each other’s result. Where the two counts differed by more than one, which happened in five cores, the core was counted a third time and the middle value kept. Compaction by the corer itself was measured in the hole and came to 4% on average. All depths given here have been corrected for it.</p>
      <p>Water level was read every ten minutes from a gauge at the mouth of the creek. The record has 1.57 million readings; 0.8% are missing, nearly all from two weeks in January 2007 when the gauge was struck by a drifting jetty.</p>
      <p>From the gauge and the height of each point we computed how long the ground lies under water, tide by tide. This is the quantity that drives the model, and it is known far better than the silt in the water, for which we have only 212 bottles, filled by hand on 53 days.</p>
      <h3 data-anchor="sec-2-3">2.3 A model of slow water</h3>
      <p>Let <i>η</i> be the height of the ground above datum. It rises with what settles on it, and falls with compaction and with the rise of the sea against which we measure it:</p>`, `
      ${equation(`${frac("d<i>η</i>", "d<i>t</i>")} = <i>S</i>(<i>η</i>) − <i>C</i>(<i>η</i>) − <i>R</i> ,`, 1)}
      <p class="follows">where <i>S</i> is the supply of sediment, <i>C</i> the compaction and <i>R</i> the rate of sea level rise. The supply depends on how long the ground is under water. For a tide of amplitude <i>A</i> we write</p>
      ${equation(`<i>S</i>(<i>η</i>) = ${frac(`${sub("w", "s")} ${sub("c", "0")}`, sub("ρ", "b"))} <span class="tall">(</span>1 − ${frac("<i>η</i>", "<i>A</i>")}<span class="tall">)</span><sup class="high"><i>β</i></sup> ,`, 2)}
      <p class="follows">with ${sub("w", "s")} the settling speed, ${sub("c", "0")} the concentration of silt at the creek mouth, ${sub("ρ", "b")} the bulk density of the soil, and <i>β</i> a number that says how sharply the supply falls as the ground rises. A stiff marsh has a large <i>β</i>.</p>
      <p>Let <i>η</i>′ be what remains of the height when the slow curve of ${see("eq-1", "Eq. (1)")} is taken away. We define the memory at a lag <i>τ</i> as</p>
      ${equation(`<i>M</i>(<i>τ</i>) = ${frac("‹<i>η</i>′(<i>t</i>) <i>η</i>′(<i>t</i> + <i>τ</i>)›", "‹<i>η</i>′(<i>t</i>)<sup>2</sup>›")} ≈ <i>e</i><sup>−<i>τ</i>/<i>τ</i><small>m</small></sup> ,`, 3)}
      <p class="follows">and call ${sub("τ", "m")} the memory time. A marsh with a long memory time is still answering the last storm when the next one comes.</p>
      <p>The three free parameters, <i>β</i>, the ratio in front of the bracket in ${see("eq-2", "Eq. (2)")} and the compaction of the topmost layer, were fitted to all cores of a site together. We left out one group of cores at a time and fitted again; none of the parameters moved by more than 8%.</p>
      <h2 data-anchor="sec-3">3 Results</h2>
      <h3 data-anchor="sec-3-1">3.1 How fast the ground rose</h3>
      <p>In its first year North Flat rose by 14 cm, more than twice what we had expected. The rate then fell steadily. By the tenth year it was 3 cm a year, and in the last five years it has been 6 mm a year, close to that of the old marsh outside the dike.</p>
      <p>Tern Creek started lower and rose more slowly (${see("fig-3", "Fig. 3")}). It has not caught up: in 2024 its mean height was still 22 cm below that of North Flat. If ${see("eq-1", "Eq. (1)")} holds, it needs another eleven years to reach the same level.</p>
      <p>The fit is good at both sites. With <i>β</i> = 1.7 the model explains 91% of the variance in height, and the residuals show no trend with time or with distance from the creek.</p>
      <p>The largest misfit is found where one would look for it: at points 3 and 4, on the inner bend of the creek, the ground is 9 cm higher than the model allows. The bend slows the water, and the model knows nothing of bends. Leaving out these two points raises the explained variance to 94% and changes nothing else.</p>`)),

    page(3, `
      <figure class="wide" data-anchor="fig-2">${memory}<figcaption><b>Fig. 2.</b> Memory of the three zones at North Flat. Points: measured. Lines: ${see("eq-3", "Eq. (3)")} with the memory times of ${see("table-1", "Table 1")}. The shaded band is the 95% interval for the high marsh. The dashed line is the pioneer zone, where almost nothing is left after eight months.</figcaption></figure>
      ${columns(`
      <h3 data-anchor="sec-3-2">3.2 How long it remembers</h3>
      <p>The memory falls with the lag in all three zones, and in all three an exponential describes it well (${see("fig-2", "Fig. 2")}). The memory times differ by more than a factor of four. In the pioneer zone the trace of a storm is gone after a season. In the high marsh it can still be seen after a year and a half.</p>
      <p>This is what the model predicts. For small departures from the slow curve, ${see("eq-1", "Eqs. (1)")} and ${see("eq-2", "(2)")} give</p>
      ${equation(`${sub("τ", "m")} = ${frac(`${sub("ρ", "b")} <i>A</i>`, `<i>β</i> ${sub("w", "s")} ${sub("c", "0")}`)} <span class="tall">(</span>1 − ${frac("<i>η</i>", "<i>A</i>")}<span class="tall">)</span><sup class="high">1−<i>β</i></sup> .`, 4)}
      <p class="follows">Since <i>β</i> is larger than one, the memory time grows as the ground rises. High ground is flooded seldom, so it takes long to repair a dent or to wear down a bump.</p>
      <p>With the parameters of the fit, ${see("eq-4", "Eq. (4)")} gives 2.6, 4.7 and 11.0 months for the three zones, against the measured 2.3, 5.1 and 10.2 (${see("table-1", "Table 1")}). None of the measured values was used to find the parameters, and the agreement is better than we had any right to expect.</p>
      <p>Tern Creek shows the same order, with memory times about a third longer in every zone. This too follows from the model: less silt comes in, so every repair takes more tides.</p>
      <p>One event stands out. The storm of 9 November 2011 left between 2 and 5 cm of sand on the middle marsh in a single night. For seven months afterwards the ground there rose at less than half its usual rate, as if it had been paid in advance.</p>
      <p>The warm spring of 2018 did the opposite. The plants came up four weeks early, stood taller, and held more silt until late in the autumn. The extra rise was only 8 mm, but it can be followed in the high marsh for fourteen months, longer than any storm. We have no explanation for the difference, and only one such spring.</p>`, `
      <figure data-anchor="fig-3">${heights}<figcaption><b>Fig. 3.</b> Height of the ground at the two sites. Lines: the model. Points: means of six cores. The band shows one standard deviation.</figcaption></figure>
      <h2 data-anchor="sec-4">4 Discussion</h2>
      <p>Our first result is an ordinary one: low ground rises quickly, high ground slowly, and the two meet. That a restored marsh follows the same rule as an old one is good news for those who have to decide where to open the next dike.</p>
      <p>The second result is less expected. A memory time of ten months means that the high marsh never quite comes to rest between two winters. A survey made in one spring measures not only that spring but also the storms of the autumn before it. Two surveys a year apart are not independent, and the error of a trend computed from them is larger than it seems ${cite(5, "[5]")}.</p>
      <p>For the high marsh the loss is easily worked out. Ten yearly surveys with a memory time of ten months carry about as much information as six independent ones, and the error of the trend grows by a third. Surveys two years apart lose almost nothing. If money allows only five surveys in ten years, they should be spread out evenly and not made in a row.</p>`)}`),

    page(4, columns(`
      <div class="table" data-anchor="table-1"><p class="table-title"><b>Table 1.</b> The three zones at North Flat.</p>
        <table><thead><tr><th>Zone</th><th>Height (m)</th><th>Flooded (%)</th><th>Rate (mm/yr)</th><th>${sub("τ", "m")} (months)</th></tr></thead>
        <tbody><tr><td>Pioneer</td><td>0.62</td><td>41</td><td>21.4</td><td>2.3 ± 0.4</td></tr><tr><td>Middle</td><td>1.05</td><td>18</td><td>9.8</td><td>5.1 ± 0.7</td></tr><tr><td>High</td><td>1.38</td><td>4</td><td>6.1</td><td>10.2 ± 1.9</td></tr></tbody></table></div>
      <p>We see three limits to what we did. The clocks are uneven: eleven of the seventeen storms fall in the second half of the record. We have no cores from the bed of the creek, which may have lost what the marsh gained. And two sites are only two sites.</p>
      <p>It would also be wrong to read the memory time as a property of the plants alone. We measured it on ground with plants on it, and the roots surely help to keep a layer in place once it is down. But the same law describes the bare flat in front of the pioneer zone, where nothing grows, with a memory time of only five weeks.</p>
      <p>There is also a practical side. A manager who sees little change in the first years after an opening may be tempted to help, by digging channels or by bringing in silt. Our numbers suggest patience. At Tern Creek the third year was the worst of all, with a rise of only 1 cm, and nothing in the cores of 2024 sets that year apart from its neighbours.</p>
      <p>Finally, the memory time may be of use as a warning. If the supply of silt falls, ${see("eq-4", "Eq. (4)")} says that ${sub("τ", "m")} grows before the height itself begins to lag. Six years of careful readings should be enough to see it. We plan to repeat the survey in 2030.</p>
      <h2 data-anchor="sec-5">5 Conclusions</h2>
      <p class="runs-on">Thirty years after the tide was let back in, North Flat is within 5 cm of the height of an old marsh, and Tern Creek is on its way. A model with three parameters describes</p>`, `
      <p class="follows">both.</p>
      <p>Each zone remembers what happened to it for a time that can be measured: about two months where the plants are young, and most of a year where the marsh is high. Whoever judges a restoration by its first years judges it by its weather.</p>
      <p>The method needs no more than a corer, a lens, a tide gauge and a harbour log, and it can be used wherever sand layers can be dated. We would be glad to see it tried on a coast with a larger tide than ours, where the memory should be shorter, and on one with hardly any tide, where we do not know what to expect.</p>
      <p class="thanks"><b>Acknowledgements.</b> We thank the harbour office for the log and the gauge, Pella Aumont for counting layers through a whole winter, and the owners of the last pasture for the use of their gate. The cores are kept at the field station and can be seen on request (<a data-web="https://marsh.example.org/cores">marsh.example.org/cores</a>).</p>
      <h2 data-anchor="references">References</h2>
      <ol class="references">
        <li data-anchor="ref-1">Aumont, P. and Reyes-Holm, D. 2009, How marshes level out, Notes on Quiet Coasts, 3, 41</li>
        <li data-anchor="ref-2">Varga, I. 2014, The sinking of drained pasture in Merrow Sound, Aldermere College Reports, 22</li>
        <li data-anchor="ref-3">Lindqvist-Oyelaran, T., Varga, I. and Stroud, K. 2018, What a dike keeps in, Tidal Letters, 7, 112</li>
        <li data-anchor="ref-4">Port of Merrow 2024, Harbour log 1990–2024, kept at the harbour office</li>
        <li data-anchor="ref-5">Ellingsen, M. 2021, On surveys that are not independent, Notes on Quiet Coasts, 11, 8</li>
        <li data-anchor="ref-6">Stroud, K. 2022, Sand layers as clocks, Tidal Letters, 11, 64</li>
      </ol>`)),
  ],
};
