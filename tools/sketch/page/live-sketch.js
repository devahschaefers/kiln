// A sketch one can click around in. When its files change, the new edition is made ready behind the
// one on screen and takes its place only once it looks the same: same view, scrolled as far, with
// the same things typed.

import { atMost, contentLoaded, freeze } from './frozen.js'
import { selectorOf } from './elements.js'

export class LiveSketch {
  #frame = null
  #wanted = null
  #view
  #size = null

  /** Fills `box` with the sketch. `onViewChange` is told the hash each time it changes. */
  constructor(box, { view = '', onViewChange = () => {}, onKey = () => {} } = {}) {
    this.box = box
    this.#view = view
    this.onViewChange = onViewChange
    this.onKey = onKey
    this.resizing = new ResizeObserver(() => this.#fitAll())
    this.resizing.observe(box)
  }

  get view() {
    return this.#frame ? this.#hashOf(this.#frame) : this.#view
  }

  get ready() {
    return this.#frame !== null
  }

  get edition() {
    return this.#frame?.edition ?? null
  }

  get document() {
    return this.#frame.contentDocument
  }

  /** Goes to a view of the sketch, given as its hash. */
  go(view) {
    this.#view = view
    if (this.#frame) this.#frame.contentWindow.location.hash = view
  }

  /** Keeps the sketch at a size of its own, scaled down to fit; null for the size of the box. */
  setSize(size) {
    this.#size = size
    this.#fitAll()
  }

  /** Shows an edition. False if another was asked for before it was ready. */
  async show(edition) {
    if (edition === this.#wanted) return true
    this.#wanted = edition
    const frame = document.createElement('iframe')
    frame.className = 'sketch arriving'
    frame.title = 'Sketch'
    // It can't lead this page elsewhere or open windows
    frame.sandbox = 'allow-scripts allow-same-origin allow-forms allow-modals'
    frame.edition = edition
    frame.src = `/-/edition/${edition}/index.html${this.view}`
    this.#fit(frame)
    const loaded = new Promise((done) => frame.addEventListener('load', done, { once: true }))
    this.box.prepend(frame)
    await loaded
    this.#fit(frame) // now that its viewport is known
    await contentLoaded(frame.contentDocument)
    if (this.#wanted !== edition) {
      frame.remove()
      return false
    }

    const before = this.#frame
    if (before) {
      // They may have gone on clicking in the meantime
      if (this.#hashOf(before) !== this.#hashOf(frame)) {
        frame.contentWindow.location.hash = this.#hashOf(before)
        await new Promise((handled) => setTimeout(handled))
      }
      carryOver(before.contentDocument, frame.contentDocument)
      for (const animation of frame.contentDocument.getAnimations?.() ?? []) {
        if (animation.effect?.getComputedTiming().endTime !== Infinity) animation.finish()
      }
    }
    // Two frames, so that it has been painted once; none come while the page is in the background
    await atMost(120, new Promise((painted) =>
      requestAnimationFrame(() => requestAnimationFrame(painted))))
    if (this.#wanted !== edition) {
      frame.remove()
      return false
    }
    const hadFocus = before && document.activeElement === before
    this.#frame = frame
    this.#listen(frame)
    frame.classList.remove('arriving')
    if (hadFocus) frame.focus()
    before?.remove()
    this.onViewChange(this.view)
    return true
  }

  /** What is on screen now, without scripts, and what the picture of it needs to know. */
  freeze() {
    const { offsetWidth: width, offsetHeight: height } = this.#frame
    return {
      edition: this.edition,
      view: this.view,
      width,
      height,
      html: freeze(this.#frame.contentDocument),
    }
  }

  remove() {
    this.#wanted = null
    this.resizing.disconnect()
    for (const frame of this.box.querySelectorAll('iframe.sketch')) frame.remove()
  }

  #hashOf(frame) {
    try {
      return frame.contentWindow.location.hash
    } catch {
      return this.#view
    }
  }

  #listen(frame) {
    const inside = frame.contentWindow
    const changed = () => {
      this.#view = this.#hashOf(frame)
      this.onViewChange(this.#view)
    }
    inside.addEventListener('hashchange', changed)
    // A sketch may also set its hash without the browser saying so
    for (const name of ['pushState', 'replaceState']) {
      const original = inside.history[name]
      inside.history[name] = function (...given) {
        original.apply(this, given)
        changed()
      }
    }
    inside.addEventListener('keydown', this.onKey, true)
    // A link that leads out of the sketch leads nowhere: come back
    frame.addEventListener('load', () => {
      if (frame !== this.#frame) return
      this.#wanted = null
      this.show(frame.edition)
    })
  }

  #fitAll() {
    for (const frame of this.box.querySelectorAll('iframe.sketch')) this.#fit(frame)
  }

  // A sketch that says <meta name="viewport" content="width=1100"> gets at least that width, and is
  // shown smaller where there is less, as a phone does with a page.
  #fit(frame) {
    const { clientWidth, clientHeight } = this.box
    if (!clientWidth || !clientHeight) return
    let size = this.#size
    let scale
    if (size) {
      scale = Math.min(1, clientWidth / size.width, clientHeight / size.height)
    } else {
      scale = Math.min(1, clientWidth / leastWidth(frame))
      size = { width: Math.round(clientWidth / scale), height: Math.round(clientHeight / scale) }
    }
    placeScaled(frame, this.box, size, scale)
  }
}

function leastWidth(frame) {
  let meta = null
  try {
    meta = frame.contentDocument?.querySelector('meta[name=viewport]')
  } catch { /* on its way to another address */ }
  return Number(/(?:^|[\s,;])width\s*=\s*(\d+)/.exec(meta?.content ?? '')?.[1]) || 1
}

/** Shows `frame` at `size`, scaled, in the middle of `box`. */
export function placeScaled(frame, box, { width, height }, scale) {
  Object.assign(frame.style, {
    width: `${width}px`,
    height: `${height}px`,
    left: `${Math.max(0, (box.clientWidth - width * scale) / 2)}px`,
    top: `${Math.max(0, (box.clientHeight - height * scale) / 2)}px`,
    transform: scale === 1 ? '' : `scale(${scale})`,
  })
}

/** Makes the document `to` look as `from` does: what is scrolled, typed and focused. */
export function carryOver(from, to) {
  const twinOf = (element) => {
    try {
      return to.querySelector(selectorOf(element))
    } catch {
      return null
    }
  }
  for (const field of from.querySelectorAll('input, textarea, select')) {
    const twin = twinOf(field)
    if (twin?.localName !== field.localName || twin.type !== field.type) continue
    if (field.type === 'checkbox' || field.type === 'radio') {
      if (field.checked !== field.defaultChecked) twin.checked = field.checked
    } else if (field.type !== 'file' && field.value !== field.defaultValue) {
      twin.value = field.value
    }
  }
  const focused = from.activeElement
  if (focused && focused !== from.body) {
    const twin = twinOf(focused)
    twin?.focus({ preventScroll: true })
    try {
      twin?.setSelectionRange?.(focused.selectionStart, focused.selectionEnd)
    } catch { /* not a field with a selection */ }
  }
  for (const element of from.querySelectorAll('*')) {
    if (!element.scrollTop && !element.scrollLeft) continue
    const twin = twinOf(element)
    if (!twin) continue
    twin.scrollTo({ left: element.scrollLeft, top: element.scrollTop, behavior: 'instant' })
  }
}
