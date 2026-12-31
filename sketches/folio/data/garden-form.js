// An invented form of two pages, with boxes and lines to write on.

const line = (name, wide = 1) => `<div class="field" style="flex:${wide}"><span>${name}</span><i></i></div>`;
const row = (...fields) => `<div class="fields">${fields.join("")}</div>`;
const box = (words) => `<div class="tick"><i></i><span>${words}</span></div>`;

export const gardenForm = {
  id: "form",
  file: "Garden Plot Application.pdf",
  folder: "Home",
  look: "form",
  size: [595, 842],
  outline: [],
  pages: [
    `<div class="form-head"><div><h1>Application for a garden plot</h1><p>Merrow Community Gardens, season 2026</p></div><div class="form-number">Form G-2</div></div>
    <p class="hint">Please write in capital letters. Send both pages to the Gardens Office, 3 Mill Lane, Merrow, by 31 January 2026.</p>
    <h2>1. About you</h2>
    ${row(line("First name"), line("Last name"))}${row(line("Street and number", 3), line("Postcode"))}${row(line("Email", 2), line("Telephone"))}
    ${box("I live in Merrow")}${box("I have had a plot here before. Number of the plot: ________")}
    <h2>2. The plot</h2>
    <table><thead><tr><th>Size</th><th>Area</th><th>Fee for a year</th><th>Your choice</th></tr></thead><tbody>
      <tr><td>Small</td><td>25 m²</td><td>40.00</td><td><i></i></td></tr><tr><td>Medium</td><td>50 m²</td><td>70.00</td><td><i></i></td></tr><tr><td>Large</td><td>100 m²</td><td>120.00</td><td><i></i></td></tr><tr><td>Raised bed, step-free</td><td>6 m²</td><td>15.00</td><td><i></i></td></tr></tbody></table>
    ${box("I would share a plot with someone else")}${box("I need a plot near the gate")}
    <h2>3. What you would like to grow</h2>
    <div class="writing"><i></i><i></i><i></i><i></i></div>
    <div class="form-foot"><span>Merrow Community Gardens</span><span>Page 1 of 2</span></div>`,
    `<h2>4. Tools and water</h2>
    ${box("I have my own tools")}${box("I would like to borrow tools from the shed (deposit 20.00)")}${box("I would like a key to the water tap")}
    <h2>5. Rules of the gardens</h2>
    <ol><li>A plot is worked from April to October. A plot left alone for six weeks goes to the next person on the list.</li><li>No fires, and no weedkiller. Compost goes in the bays by the north wall.</li><li>Water in the morning or in the evening. The tap is closed when there is frost.</li><li>Everyone gives two mornings a year to the hedges and the paths.</li><li>Dogs are welcome on a lead. Hens are welcome after a word with the committee.</li></ol>
    <h2>6. Signature</h2>
    <p>I have read the rules and will keep to them. The office may keep my details for as long as I have a plot.</p>
    ${row(line("Place and date"), line("Signature", 1.4))}
    <div class="office"><b>For the office</b>${row(line("Received on"), line("Plot number"), line("Fee paid"))}</div>
    <div class="form-foot"><span>Merrow Community Gardens</span><span>Page 2 of 2</span></div>`,
  ],
};
