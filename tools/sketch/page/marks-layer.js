// The marks on a sketch, over whatever shows it: to draw, to tap on a number, or only to see.

import { placeScaled } from './live-sketch.js'
import { badgePlace, drawNotes } from './marks.js'
import { boundsOf } from './elements.js'

const SAME_DRAWING_WITHIN = 1200 // ms between two strokes of the pen
const SAME_DRAWING_NEAR = 36 // pixels on the glass
const GLIDES_AS_THE_LAST = 80 // ms before the fingers are lifted
const SECOND_FINGER_WITHIN = 250 // ms after the first, two fingers scroll; later it is a slip

export class MarksLayer {
  #marks = []
  #selected = null
  #nextNumber = 1
  #screen = { width: 1, height: 1, dark: false }
  #scale = 1
  #stroke = null // the mark being drawn right now
  #hasMoved = false
  #penLifted = 0
  #afterTouch = null
  #fingers = new Map()
  #scroll = null // by two fingers: the last steps of it, or how fast it goes on

  /** Covers `box`. `tool()` is what a press does: draw a mark of that kind, or with 'mouse' nothing,
      except on a number. `onDrawn(note, joins)` gets each new note, or a stroke that is part of the
      mark `joins`; `onTap(mark, layer)` the mark whose number was tapped, or null; and `onScroll(x,
      y, across, down)` how far to scroll what is at a point of the window. */
  constructor(box, { tool = () => 'mouse', onDrawn, onTap = () => {}, onScroll = () => {} }) {
    this.box = box
    this.tool = tool
    this.onDrawn = onDrawn
    this.onTap = onTap
    this.onScroll = onScroll
    this.svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
    this.svg.classList.add('drawing')
    box.append(this.svg)
    this.svg.addEventListener('pointerdown', (event) => this.#press(event))
    this.svg.addEventListener('pointermove', (event) => this.#move(event))
    this.svg.addEventListener('pointerup', (event) => this.#lift(event))
    this.svg.addEventListener('pointercancel', (event) => this.#cancel(event))
    // No press here takes the focus from the sketch. Chrome also gives a touch to the nearest element
    // that listens for the mouse: without this, one just below the top bar would go to the bar
    this.svg.addEventListener('mousedown', (event) => event.preventDefault())
    this.svg.addEventListener('wheel', (event) => this.#wheel(event), { passive: false })
    // Without this an iPhone zooms, scrolls or selects while one draws
    this.svg.addEventListener('touchstart', (event) => event.preventDefault(), { passive: false })
    this.svg.addEventListener('touchend', () => {
      // An iPhone shows its keyboard only for a focus set in here
      this.#afterTouch?.()
      this.#afterTouch = null
    })
  }

  get scale() {
    return this.#scale
  }

  get isDrawing() {
    return this.#stroke !== null
  }

  /** Lies exactly over `frame`, which shows a sketch. */
  cover(frame, dark) {
    const { offsetWidth: width, offsetHeight: height } = frame
    if (!width || !height) return
    this.#screen = { width, height, dark }
    this.#scale = frame.getBoundingClientRect().width / width
    placeScaled(this.svg, this.box, { width: width * this.#scale, height: height * this.#scale }, 1)
    this.#redraw()
  }

  /** Shows `marks`: of each its `note`, and `at`, the same note where it is to be drawn now. The
      next one drawn gets `nextNumber`. */
  show(marks, { selected = null, nextNumber = 1 } = {}) {
    this.#marks = marks
    this.#selected = selected
    this.#nextNumber = nextNumber
    this.#redraw()
  }

  has(note) {
    return this.#marks.some((mark) => mark.note === note)
  }

  /** Where the number of `note` is, in the window. */
  placeOf(note) {
    const mark = this.#marks.find((one) => one.note === note)
    if (!mark) return null
    const place = badgePlace(mark.at, 1 / this.#scale, this.#screen)
    const area = this.svg.getBoundingClientRect()
    return { x: area.x + place.x * this.#scale, y: area.y + place.y * this.#scale }
  }

  /** A point of the window as one of the sketch. */
  pointAt(x, y) {
    const area = this.svg.getBoundingClientRect()
    return [(x - area.x) / this.#scale, (y - area.y) / this.#scale]
  }

  #redraw() {
    this.svg.classList.toggle('draws', this.tool() !== 'mouse')
    const notes = this.#marks.map(({ note, at }) => ({ ...at, number: note.number }))
    if (this.#stroke) {
      const { joins, note } = this.#stroke
      const at = this.#marks.findIndex((mark) => mark.note === joins?.note)
      if (at >= 0) notes[at] = joined(notes[at], note)
      else notes.push({ ...note, number: this.#nextNumber })
    }
    const selected = this.#stroke ? -1 : this.#marks.findIndex(({ note }) => note === this.#selected)
    drawNotes(this.svg, notes, { ...this.#screen, scale: this.#scale, selected })
  }

  #point(event) {
    const [x, y] = this.pointAt(event.clientX, event.clientY)
    const within = (value, most) => Math.round(Math.max(0, Math.min(most, value)) * 10) / 10
    return [within(x, this.#screen.width - 1), within(y, this.#screen.height - 1)]
  }

  #press(event) {
    if (event.button !== 0) return
    this.#scroll = null
    const kind = this.tool()
    if (event.pointerType === 'touch' && kind !== 'mouse') {
      this.svg.setPointerCapture(event.pointerId)
      this.#fingers.set(event.pointerId, { x: event.clientX, y: event.clientY })
      if (this.#fingers.size > 1) this.#startScroll()
    }
    if (!event.isPrimary) return
    const badge = event.target.closest('.badge')?.parentElement
    const tapped = badge ? this.#marks[Number(badge.dataset.note)] : null
    if (kind === 'mouse') {
      this.#finish(event, () => this.onTap(tapped ?? null, this))
      return
    }
    event.preventDefault()
    this.svg.setPointerCapture(event.pointerId)
    const [x, y] = this.#point(event)
    this.#hasMoved = false
    const note = { kind, text: '', elements: [], shape: startOf(kind, x, y) }
    this.#stroke = {
      note, tapped, from: [x, y], since: performance.now(),
      joins: kind === 'pen' ? this.#drawingGoingOn(x, y) : null,
    }
    this.onTap(null, this)
    this.#redraw()
  }

  // Handwriting is many strokes and one note
  #drawingGoingOn(x, y) {
    const last = this.#marks.reduce((one, other) => one?.note.number > other.note.number ? one : other, null)
    if (last?.note.kind !== 'pen') return null
    if (performance.now() - this.#penLifted < SAME_DRAWING_WITHIN) return last
    const near = SAME_DRAWING_NEAR / this.#scale
    const area = boundsOf(last.at)
    const isNear = x > area.x - near && x < area.x + area.w + near &&
      y > area.y - near && y < area.y + area.h + near
    return isNear && !last.note.text ? last : null
  }

  #move(event) {
    if (this.#scroll) this.#scrollWithFinger(event)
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
    this.#fingers.delete(event.pointerId)
    if (this.#scroll && !this.#fingers.size) this.#glide()
    if (!this.#stroke || !event.isPrimary) return
    this.#move(event)
    const { note, tapped, joins } = this.#stroke
    this.#stroke = null
    // One can also draw from a number on, as one does all the time in handwriting
    if (tapped && !this.#hasMoved) {
      this.#redraw()
      this.#finish(event, () => this.onTap(tapped, this))
      return
    }
    if (note.kind === 'pen') this.#penLifted = performance.now()
    if (isTooSmall(note, 8 / this.#scale)) {
      this.#redraw()
      return
    }
    const then = this.onDrawn(joins ? { ...joined(joins.at, note) } : note, joins)
    if (then) this.#finish(event, then)
  }

  #finish(event, then) {
    if (event.pointerType === 'touch') this.#afterTouch = then
    else setTimeout(then) // after the browser has moved the focus because of the press
  }

  #cancel(event) {
    this.#fingers.delete(event.pointerId)
    this.#stroke = null
    this.#redraw()
  }

  // Scrolling, which goes on while one draws: with the wheel, or with two fingers

  #wheel(event) {
    if (event.ctrlKey) return // zooms the page
    event.preventDefault()
    const unit = [1, 16, this.box.clientHeight][event.deltaMode]
    this.onScroll(event.clientX, event.clientY, event.deltaX * unit, event.deltaY * unit)
  }

  #startScroll() {
    if (this.#stroke && performance.now() - this.#stroke.since > SECOND_FINGER_WITHIN) return
    this.#stroke = null
    this.#scroll = { steps: [] }
    this.#redraw()
  }

  #scrollWithFinger(event) {
    const before = this.#fingers.get(event.pointerId)
    if (!before) return
    const [x, y] = [event.clientX, event.clientY]
    this.#fingers.set(event.pointerId, { x, y })
    if (this.#fingers.size < 2) return
    const [across, down] = [(before.x - x) / this.#fingers.size, (before.y - y) / this.#fingers.size]
    this.#scroll.steps?.push({ at: performance.now(), x, y, across, down })
    this.onScroll(x, y, across, down)
  }

  /** Goes on for a moment after both fingers are lifted. */
  #glide() {
    let before = performance.now()
    const steps = this.#scroll.steps?.filter(({ at }) => before - at < GLIDES_AS_THE_LAST) ?? []
    if (!steps.length) { // they had come to rest
      this.#scroll = null
      return
    }
    const speed = (name) => steps.reduce((sum, step) => sum + step[name], 0) / GLIDES_AS_THE_LAST
    const { x, y } = steps.at(-1)
    const scroll = this.#scroll = { across: speed('across'), down: speed('down') }
    const step = () => {
      if (this.#scroll !== scroll) return
      const now = performance.now()
      const time = now - before
      before = now
      const slower = 0.996 ** time
      scroll.across *= slower
      scroll.down *= slower
      if (Math.hypot(scroll.across, scroll.down) < 0.03) {
        this.#scroll = null
        return
      }
      this.onScroll(x, y, scroll.across * time, scroll.down * time)
      requestAnimationFrame(step)
    }
    requestAnimationFrame(step)
  }

  remove() {
    this.svg.remove()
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
