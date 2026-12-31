// Drawing marks, on the page and in the picture alike.

import { boundsOf } from './elements.js'

const SVG = 'http://www.w3.org/2000/svg'
export const MARK_COLOUR = '#ff4b33'

/** Draws `notes` into `svg`, which covers a screen of `width` × `height`. `scale` is how large the
    screen is shown; lines and numbers are the same size at any scale. `selected` is the place of a
    note in `notes`. */
export function drawNotes(svg, notes, { width, height, dark, scale = 1, selected = -1 }) {
  svg.setAttribute('viewBox', `0 0 ${width} ${height}`)
  const unit = 1 / scale
  const halo = dark ? 'rgb(0 0 0 / .45)' : 'rgb(255 255 255 / .8)'
  svg.replaceChildren(...notes.map((note, index) => {
    const group = make('g', { 'data-note': index, class: index === selected ? 'selected' : '' })
    if (note.kind !== 'pin') {
      const outlines = outlinesOf(note, unit)
      const line = { fill: 'none', 'stroke-linecap': 'round', 'stroke-linejoin': 'round' }
      for (const [stroke, thick] of [[halo, 5.5], [MARK_COLOUR, 2.75]]) {
        for (const d of outlines) {
          group.append(make('path', { ...line, d, stroke, 'stroke-width': thick * unit }))
        }
      }
    }
    group.append(badge(note, note.number ?? index + 1, unit, { width, height }, halo))
    return group
  }))
}

function outlinesOf({ kind, shape }, unit) {
  switch (kind) {
    case 'pen':
      return shape.strokes.map(smooth)
    case 'arrow': {
      const { x1, y1, x2, y2 } = shape
      const angle = Math.atan2(y2 - y1, x2 - x1)
      const barb = Math.min(15 * unit, 0.5 * Math.hypot(x2 - x1, y2 - y1))
      const end = (turn) =>
        `${x2 - barb * Math.cos(angle + turn)} ${y2 - barb * Math.sin(angle + turn)}`
      return [`M${x1} ${y1}L${x2} ${y2}M${end(0.5)}L${x2} ${y2}L${end(-0.5)}`]
    }
    case 'box': {
      const { x, y, w, h } = shape
      const r = Math.min(5 * unit, w / 2, h / 2)
      return [`M${x + r} ${y}h${w - 2 * r}a${r} ${r} 0 0 1 ${r} ${r}v${h - 2 * r}` +
        `a${r} ${r} 0 0 1 ${-r} ${r}h${2 * r - w}a${r} ${r} 0 0 1 ${-r} ${-r}v${2 * r - h}` +
        `a${r} ${r} 0 0 1 ${r} ${-r}z`]
    }
    case 'circle': {
      const { x, y, w, h } = shape
      return [`M${x} ${y + h / 2}a${w / 2} ${h / 2} 0 1 1 ${w} 0a${w / 2} ${h / 2} 0 1 1 ${-w} 0z`]
    }
  }
}

/** A copy of `note`, `x` further to the right and `y` further down. */
export function moved(note, { x, y }) {
  const { shape } = note
  const along = ([name, value]) => [name, /^x/.test(name) ? value + x : /^y/.test(name) ? value + y : value]
  return {
    ...note,
    shape: shape.strokes
      ? { strokes: shape.strokes.map((stroke) => stroke.map((n, at) => n + (at % 2 ? y : x))) }
      : Object.fromEntries(Object.entries(shape).map(along)),
    elements: note.elements.map((element) => ({
      ...element,
      place: { ...element.place, x: element.place.x + x, y: element.place.y + y },
      ...(element.seenAt && { seenAt: { x: element.seenAt.x + x, y: element.seenAt.y + y } }),
    })),
  }
}

function smooth(stroke) {
  if (stroke.length <= 2) return `M${stroke[0]} ${stroke[1]}h.01`
  let path = `M${stroke[0]} ${stroke[1]}`
  for (let i = 2; i < stroke.length - 2; i += 2) {
    const [x, y, nextX, nextY] = stroke.slice(i, i + 4)
    path += `Q${x} ${y} ${(x + nextX) / 2} ${(y + nextY) / 2}`
  }
  return `${path}L${stroke.at(-2)} ${stroke.at(-1)}`
}

/** Where a note's number sits: on a pin, where an arrow starts, at the corner of all else. */
export function badgePlace(note, unit, { width, height }) {
  const { x, y, w } = boundsOf(note)
  const [left, top] = note.kind === 'arrow' ? [note.shape.x1, note.shape.y1]
    : note.kind === 'pin' ? [x, y]
    : [x + w, y]
  const edge = 12 * unit
  return {
    x: Math.max(edge, Math.min(width - edge, left)),
    y: Math.max(edge, Math.min(height - edge, top)),
  }
}

function badge(note, number, unit, size, halo) {
  const { x, y } = badgePlace(note, unit, size)
  const group = make('g', { class: 'badge', transform: `translate(${x} ${y}) scale(${unit})` })
  const words = make('text', {
    'text-anchor': 'middle', y: 3.9, fill: '#fff',
    style: 'font: 600 11px system-ui, -apple-system, Inter, sans-serif',
  })
  words.textContent = number
  group.append(
    make('circle', { r: 20, fill: 'transparent', class: 'reach' }), // what a finger can hit
    make('circle', { r: 11.5, fill: halo, class: 'rim' }),
    make('circle', { r: 10, fill: MARK_COLOUR }),
    words,
  )
  return group
}

function make(name, attributes) {
  const element = document.createElementNS(SVG, name)
  for (const [key, value] of Object.entries(attributes)) element.setAttribute(key, value)
  return element
}
