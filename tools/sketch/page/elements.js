// Which elements of a sketch a mark is about, and how to name them to the agent.

const MOST = 12
const NEVER = new Set(['html', 'head', 'body', 'script', 'style', 'link', 'meta', 'title', 'br'])

/** The elements that a mark on the frozen `doc` is about, those it says most about first. */
export function elementsOfMark({ kind, shape }, doc) {
  switch (kind) {
    case 'pin':
      return unique([hit(doc, shape.x, shape.y, 'at')])
    case 'arrow':
      return unique([
        hit(doc, shape.x2, shape.y2, 'target'),
        hit(doc, shape.x1, shape.y1, 'start'),
      ])
    case 'pen': {
      const over = pointsAlong(shape.strokes).map(([x, y]) => hit(doc, x, y, 'under'))
      const area = boundsOf({ kind, shape })
      // A drawn ring is about what it encloses; a line through something is about that
      const around = isRing(shape.strokes) ? enclosed(doc, area) : []
      return unique([...around, ...over])
    }
    default: {
      const area = boundsOf({ kind, shape })
      const around = enclosed(doc, area)
      const middle = hit(doc, area.x + area.w / 2, area.y + area.h / 2, 'at')
      return unique(around.length ? around : [middle])
    }
  }
}

export function boundsOf({ kind, shape }) {
  if (kind === 'pin') return { x: shape.x, y: shape.y, w: 0, h: 0 }
  if (kind === 'box' || kind === 'circle') return shape
  const numbers = kind === 'arrow'
    ? [shape.x1, shape.y1, shape.x2, shape.y2]
    : shape.strokes.flat()
  const xs = numbers.filter((_, index) => index % 2 === 0)
  const ys = numbers.filter((_, index) => index % 2 === 1)
  const [x, y] = [min(xs), min(ys)]
  return { x, y, w: -min(xs.map((n) => -n)) - x, h: -min(ys.map((n) => -n)) - y }
}

// Math.min(...many) overflows the stack
const min = (numbers) => numbers.reduce((least, number) => Math.min(least, number), Infinity)

/** What one sees at a point. A layer over the whole window that is there to catch the click beside a
    menu isn't what one sees, or means. */
export function seenAtPoint(doc, x, y) {
  const all = doc.elementsFromPoint(x, y)
  return all.find((element, index) => !isSeeThrough(element) ||
    all.slice(index + 1).every((below) => below.contains(element))) ?? null
}

/** Whether it covers the window and one looks through it. */
function isSeeThrough(element) {
  const { innerWidth, innerHeight, getComputedStyle } = element.ownerDocument.defaultView
  const { width, height } = element.getBoundingClientRect()
  if (width < innerWidth || height < innerHeight) return false
  const { position, backgroundColor, backgroundImage } = getComputedStyle(element)
  if (position !== 'fixed' && position !== 'absolute') return false
  const opacity = /^rgba\(.*, ([\d.]+)\)$|\/ ([\d.]+)\)$/.exec(backgroundColor) // none if it is 1
  return backgroundImage === 'none' && opacity !== null && Number(opacity[1] ?? opacity[2]) < 0.9
}

function hit(doc, x, y, relation) {
  const found = seenAtPoint(doc, x, y)
  return found && !NEVER.has(found.localName) ? described(found, relation, { x, y }) : null
}

function pointsAlong(strokes) {
  const all = strokes.flatMap((stroke) => {
    const points = []
    for (let i = 0; i < stroke.length; i += 2) points.push([stroke[i], stroke[i + 1]])
    return points
  })
  const step = Math.max(1, Math.ceil(all.length / 60))
  return all.filter((_, index) => index % step === 0)
}

function isRing(strokes) {
  return strokes.some((stroke) => {
    const { w, h } = boundsOf({ kind: 'pen', shape: { strokes: [stroke] } })
    const gap = Math.hypot(stroke[0] - stroke.at(-2), stroke[1] - stroke.at(-1))
    return w > 12 && h > 12 && gap < 0.4 * Math.max(w, h)
  })
}

/** What lies inside `area` and can be seen: all that has a name, and the outermost of the rest. */
function enclosed(doc, area) {
  const inside = new Set()
  for (const element of doc.body?.querySelectorAll('*') ?? []) {
    if (NEVER.has(element.localName)) continue
    const box = element.getBoundingClientRect()
    if (!box.width || !box.height) continue
    const width = Math.min(box.right, area.x + area.w) - Math.max(box.left, area.x)
    const height = Math.min(box.bottom, area.y + area.h) - Math.max(box.top, area.y)
    if (width <= 0 || height <= 0) continue
    if (width * height < 0.8 * box.width * box.height) continue
    const top = seenAtPoint(doc, box.left + box.width / 2, box.top + box.height / 2)
    if (top && (element.contains(top) || top.contains(element))) inside.add(element)
  }
  const middleOf = (element) => {
    const box = element.getBoundingClientRect()
    return { x: box.left + box.width / 2, y: box.top + box.height / 2 }
  }
  const named = [...inside].filter((element) => element.dataset?.name)
  const rest = [...inside].filter((element) =>
    !element.dataset?.name && !inside.has(element.parentElement) &&
    !named.some((other) => element.contains(other)))
  return [...named, ...rest].map((element) => described(element, 'around', middleOf(element)))
}

function described(element, relation, seenAt) {
  // Of a word or an icon in a button, the button is what one would name
  const named = element.closest('[data-name]')
  const about = named ?? element
  const { x, y, width, height } = about.getBoundingClientRect()
  return {
    element: about,
    relation,
    place: { x, y, w: width, h: height },
    seenAt, // where nothing covered it
    name: named?.dataset.name ?? '',
    selector: selectorOf(about),
    text: textOf(about),
  }
}

export function textOf(element) {
  return Array.from((element.innerText ?? element.textContent ?? '').replace(/\s+/g, ' ')
    .trim().slice(0, 240)).slice(0, 120).join('') // not through an emoji
}

function unique(found) {
  const seen = new Set()
  return found
    .filter((one) => one && !seen.has(one.element) && seen.add(one.element))
    .slice(0, MOST)
    .map(({ element, ...rest }) => rest)
}

/** A selector that finds this element and no other, as short and telling as can be. */
export function selectorOf(element) {
  const doc = element.ownerDocument
  const steps = []
  for (let one = element; one && one !== doc.documentElement; one = one.parentElement) {
    const own = ownSelector(one)
    if (own && doc.querySelectorAll([own, ...steps].join(' > ')).length === 1) {
      return [own, ...steps].join(' > ')
    }
    const alike = [...(one.parentElement?.children ?? [])].filter(
      (other) => other.localName === one.localName)
    const place = alike.length > 1 ? `:nth-of-type(${alike.indexOf(one) + 1})` : ''
    steps.unshift((own || one.localName) + place)
  }
  return ['html', ...steps].join(' > ')
}

/** `text` as it is written between the quotes of a selector, where a line break ends all. */
function inQuotes(text) {
  return text.replace(/["\\]/g, '\\$&')
    .replace(/[\n\r\f]/g, (character) => `\\${character.charCodeAt(0).toString(16)} `)
}

function ownSelector(element) {
  if (element.id) return `#${CSS.escape(element.id)}`
  if (element.dataset?.name) return `[data-name="${inQuotes(element.dataset.name)}"]`
  return ''
}
