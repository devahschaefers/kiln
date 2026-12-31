// html`<p>${text}</p>` makes markup and escapes what is put in it.
// Lists are joined; null, undefined, true and false leave nothing, so `${open && html`…`}` works.

class Markup {
  constructor(text) { this.text = text; }
  toString() { return this.text; }
}

export function html(strings, ...values) {
  return new Markup(strings.reduce((made, string, i) => made + textOf(values[i - 1]) + string));
}

/** Markup made elsewhere, such as a message's own HTML: not escaped */
export const raw = (text) => new Markup(text);

export const escape = (text) => String(text).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);

function textOf(value) {
  if (value == null || value === true || value === false) return "";
  if (Array.isArray(value)) return value.map(textOf).join("");
  return value instanceof Markup ? value.text : escape(value);
}
