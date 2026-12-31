// A frozen screen over a sketch, with the drawing on it: to mark up, or to look back at.

import { frozenFrameAddress, showFrozen } from './frozen.js'
import { placeScaled } from './live-sketch.js'
import { badgePlace, drawNotes } from './marks.js'
import { boundsOf, elementsOfMark } from './elements.js'

const SAME_DRAWING_WITHIN = 1200 // ms between two strokes of the pen
const SAME_DRAWING_NEAR = 36 // pixels on the glass

export class FrozenScreen {
  #notes = []
  #selected = null
  #stroke = null // the mark under the pen right now
  #hasMoved = false
  #penLifted = 0
  #scale = 1
  #afterTouch = null

  /** Covers `box` with `screen`. To be drawn on, `pen` says how: `kind()` is the tool, `edit(change)`
      makes a change, `select(note)` is told which note was made or tapped. */
  constructor(box, screen, { pen = null, onSelect = () => {} }) {
    this.box = box
    this.screen = screen
    this.pen = pen
    this.onSelect = onSelect
    this.frame = document.createElement('iframe')
    this.frame.className = 'frozen arriving'
    this.frame.title = 'Frozen sketch'
    this.frame.sandbox = 'allow-same-origin' // no scripts
    this.frame.tabIndex = -1
    this.svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
    this.svg.classList.add('drawing')
    this.svg.classList.toggle('draws', pen !== null)
    box.append(this.frame, this.svg)
    this.resizing = new ResizeObserver(() => this.#fit())
    this.resizing.observe(box)
    this.svg.addEventListener('pointerdown', (event) => this.#press(event))
    this.svg.addEventListener('pointermove', (event) => this.#move(event))
    this.svg.addEventListener('pointerup', (event) => this.#lift(event))
    this.svg.addEventListener('pointercancel', () => this.#cancel())
    // Chrome gives a touch to the nearest element that listens for the mouse: without this, one that
    // starts just below the top bar would go to the bar
    this.svg.addEventListener('mousedown', () => {})
    // Without this an iPhone zooms, scrolls or selects while one draws
    this.svg.addEventListener('touchstart', (event) => event.preventDefault(), { passive: false })
    this.svg.addEventListener('touchend', () => {
      // An iPhone shows its keyboard only for a focus set in here
      this.#afterTouch?.()
      this.#afterTouch = null
    })
    this.#fit()
    this.shown = this.#show()
  }

  async #show() {
    this.frame.src = frozenFrameAddress(this.screen.edition, this.screen.view)
    await new Promise((loaded) => { this.frame.onload = loaded })
    if (!this.frame.isConnected) return
    await showFrozen(this.frame, this.screen.html)
    this.frame.classList.remove('arriving')
  }

  remove() {
    this.resizing.disconnect()
    this.frame.remove()
    this.svg.remove()
  }

  draw(notes, selected) {
    this.#notes = notes
    this.#selected = selected
    this.#redraw()
  }

  /** Where the number of `note` is, in the window. */
  placeOf(note) {
    const place = badgePlace(note, 1 / this.#scale, this.screen)
    const area = this.svg.getBoundingClientRect()
    return { x: area.x + place.x * this.#scale, y: area.y + place.y * this.#scale }
  }

  #fit() {
    const { clientWidth, clientHeight } = this.box
    if (!clientWidth || !clientHeight) return
    const { width, height } = this.screen
    this.#scale = Math.min(1, clientWidth / width, clientHeight / height)
    placeScaled(this.frame, this.box, this.screen, this.#scale)
    placeScaled(this.svg, this.box, {
      width: width * this.#scale, height: height * this.#scale,
    }, 1)
    this.#redraw()
  }

  #redraw() {
    const { width, height, dark } = this.screen
    let notes = this.#notes
    if (this.#stroke) {
      const { joins, note } = this.#stroke
      notes = joins
        ? notes.map((one) => one === joins ? joined(joins, note) : one)
        : [...notes, note]
    }
    const selected = this.#stroke ? null : this.#selected
    drawNotes(this.svg, notes, { width, height, dark, scale: this.#scale, selected })
  }

  #point(event) {
    const area = this.svg.getBoundingClientRect()
    const within = (value, most) => Math.round(Math.max(0, Math.min(most, value)) * 10) / 10
    return [
      within((event.clientX - area.x) / this.#scale, this.screen.width - 1),
      within((event.clientY - area.y) / this.#scale, this.screen.height - 1),
    ]
  }

  #press(event) {
    if (!event.isPrimary || event.button !== 0) return
    const badge = event.target.closest('.badge')?.parentElement
    const tapped = badge ? this.#notes[Number(badge.dataset.note)] : null
    if (!this.pen) {
      this.#finish(event, () => this.onSelect(tapped, this))
      return
    }
    event.preventDefault()
    this.svg.setPointerCapture(event.pointerId)
    const [x, y] = this.#point(event)
    this.#hasMoved = false
    const kind = this.pen.kind()
    const note = { kind, text: '', elements: [], shape: startOf(kind, x, y) }
    this.#stroke = {
      note, tapped, from: [x, y], joins: kind === 'pen' ? this.#drawingGoingOn(x, y) : null,
    }
    this.onSelect(null, this)
    this.#redraw()
  }

  // Handwriting is many strokes and one note
  #drawingGoingOn(x, y) {
    const last = this.#notes.at(-1)
    if (last?.kind !== 'pen') return null
    if (performance.now() - this.#penLifted < SAME_DRAWING_WITHIN) return last
    const near = SAME_DRAWING_NEAR / this.#scale
    const area = boundsOf(last)
    const isNear = x > area.x - near && x < area.x + area.w + near &&
      y > area.y - near && y < area.y + area.h + near
    return isNear && !last.text ? last : null
  }

  #move(event) {
    if (!this.#stroke || !event.isPrimary) return
    const { note, from } = this.#stroke
    const [x, y] = this.#point(event)
    this.#hasMoved ||= Math.hypot(x - from[0], y - from[1]) * this.#scale > 5
    const steps = event.getCoalescedEvents?.() ?? []
    for (const step of steps.length ? steps : [event]) {
      extend(note, from, this.#point(step), 1.5 / this.#scale)
    }
    this.#redraw()
  }

  #lift(event) {
    if (!this.#stroke || !event.isPrimary) return
    this.#move(event)
    const { note, tapped, joins } = this.#stroke
    this.#stroke = null
    // One can also draw from a number on, as one does all the time in handwriting
    if (tapped && !this.#hasMoved) {
      this.#redraw()
      this.#finish(event, () => this.onSelect(tapped, this))
      return
    }
    if (note.kind === 'pen') this.#penLifted = performance.now()
    if (isTooSmall(note, 8 / this.#scale)) {
      this.#redraw()
      return
    }
    const about = joins ? joined(joins, note) : note
    const elements = elementsOfMark(about, this.frame.contentDocument)
    this.pen.edit(() => {
      if (joins) Object.assign(joins, { shape: about.shape, elements })
      else this.screen.notes.push(Object.assign(note, { elements }))
    })
    this.#finish(event, () => this.pen.made(joins ?? note, this))
  }

  #finish(event, then) {
    if (event.pointerType === 'touch') this.#afterTouch = then
    else setTimeout(then) // after the browser has moved the focus because of the press
  }

  #cancel() {
    this.#stroke = null
    this.#redraw()
  }
}

function startOf(kind, x, y) {
  switch (kind) {
    case 'pen': return { strokes: [[x, y]] }
    case 'arrow': return { x1: x, y1: y, x2: x, y2: y }
    case 'pin': return { x, y }
    default: return { x, y, w: 0, h: 0 }
  }
}

function extend({ kind, shape }, [startX, startY], [x, y], least) {
  switch (kind) {
    case 'pen': {
      const stroke = shape.strokes[0]
      if (Math.hypot(x - stroke.at(-2), y - stroke.at(-1)) >= least) stroke.push(x, y)
      break
    }
    case 'arrow':
      Object.assign(shape, { x2: x, y2: y })
      break
    case 'pin':
      Object.assign(shape, { x, y })
      break
    default:
      Object.assign(shape, {
        x: Math.min(startX, x), y: Math.min(startY, y),
        w: Math.abs(x - startX), h: Math.abs(y - startY),
      })
  }
}

function joined(drawing, stroke) {
  return {
    ...drawing,
    shape: { strokes: [...drawing.shape.strokes, ...stroke.shape.strokes] },
  }
}

function isTooSmall(note, least) {
  if (note.kind === 'pin' || note.kind === 'pen') return false
  const { w, h } = boundsOf(note)
  return Math.max(w, h) < least
}
