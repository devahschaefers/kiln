// The sketch as it works, to click around in. When its files change, the new edition is made ready behind the
// one on screen and takes its place only once it looks the same: same view, scrolled as far, with
// the same things typed.

import { atMost, contentLoaded, freeze } from './frozen.js'
import { selectorOf } from './elements.js'
import { scrolledIn } from './fitting.js'

const LEAVING = ['blur', 'focusout', 'pointerout', 'pointerleave', 'mouseout', 'mouseleave']

export class LiveSketch {
  #frame = null
  #wanted = null
  #view
  #size = null

  /** While false, the sketch isn't told that the pointer or the focus left it, by which it might
      close a menu. */
  tellsOfLeaving = true

  /** Fills `box` with the sketch. `onViewChange` is told the hash each time it changes, and `onLook`
      that it may look different: `{ isChanged }`, or else it is only scrolled or of another size. */
  constructor(box, { view = '', onViewChange = () => {}, onKey = () => {}, onLook = () => {} } = {}) {
    this.box = box
    this.#view = view
    this.onViewChange = onViewChange
    this.onKey = onKey
    this.onLook = onLook
    this.resizing = new ResizeObserver(() => {
      this.#fitAll()
      this.onLook({ isChanged: false })
    })
    this.resizing.observe(box)
  }

  get view() {
    return this.#frame ? this.#hashOf(this.#frame) : this.#view
  }

  /** Whether the sketch is there. A link in it can lead elsewhere for a moment. */
  get ready() {
    return this.#frame !== null && isSketch(this.#frame)
  }

  get edition() {
    return this.#frame?.edition ?? null
  }

  get document() {
    return this.#frame.contentDocument
  }

  get frame() {
    return this.#frame
  }

  get hasFocus() {
    return this.#frame !== null && document.activeElement === this.#frame
  }

  /** Goes to a view of the sketch, given as its hash. Resolves once the sketch knows. */
  async go(view) {
    this.#view = view
    if (this.#frame) this.#frame.contentWindow.location.hash = view
    await new Promise((handled) => setTimeout(handled))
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
    if (before && isSketch(before)) {
      // They may have gone on clicking in the meantime
      if (this.#hashOf(before) !== this.#hashOf(frame)) {
        frame.contentWindow.location.hash = this.#hashOf(before)
        await new Promise((handled) => setTimeout(handled))
      }
      const focused = document.activeElement
      carryOver(before.contentDocument, frame.contentDocument)
      if (focused !== before) focused?.focus?.({ preventScroll: true })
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
    this.onLook({ isChanged: true })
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
    return isSketch(frame) ? frame.contentWindow.location.hash : this.#view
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
    for (const name of LEAVING) {
      inside.addEventListener(name, (event) => {
        if (!this.tellsOfLeaving) event.stopImmediatePropagation()
      }, true)
    }
    inside.addEventListener('scroll', () => this.onLook({ isChanged: false }), true)
    new MutationObserver(() => this.onLook({ isChanged: true })).observe(frame.contentDocument, {
      subtree: true, childList: true, attributes: true, characterData: true,
    })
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

function isSketch(frame) {
  try {
    return frame.contentWindow.location.pathname === `/-/edition/${frame.edition}/index.html`
  } catch {
    return false // another site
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
  scrollAs(to, scrolledIn(from))
}

/** Scrolls `doc` as `scrolled` says: `[selector, left, top]` of each element. */
export function scrollAs(doc, scrolled) {
  for (const [selector, left, top] of scrolled) {
    doc.querySelector(selector)?.scrollTo({ left, top, behavior: 'instant' })
  }
}

/** Scrolls what lies at a point of `doc`: the innermost element that can go further that way.
    Returns it, or null if there is none. */
export function scrollAt(doc, [x, y], across, down) {
  const isDown = Math.abs(down) >= Math.abs(across)
  const canGo = (element) => {
    const root = element === doc.scrollingElement
    const style = doc.defaultView.getComputedStyle(element)
    const overflow = isDown ? style.overflowY : style.overflowX
    if (!(root ? overflow !== 'hidden' : overflow === 'auto' || overflow === 'scroll')) return false
    const [at, most] = isDown ? [element.scrollTop, element.scrollHeight - element.clientHeight]
      : [element.scrollLeft, element.scrollWidth - element.clientWidth]
    return (isDown ? down : across) < 0 ? at > 0 : at < most - 1
  }
  for (let element = doc.elementFromPoint(x, y); element; element = element.parentElement) {
    if (!canGo(element)) continue
    element.scrollBy({ left: across, top: down, behavior: 'instant' })
    return element
  }
  return null
}
