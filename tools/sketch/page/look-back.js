// A sheet over the sketches with a screen as it was: one of a round, beside how it is now, or one
// that isn't sent yet and can't be had back by going there.

import { carryOver, LiveSketch } from './live-sketch.js'
import { FrozenFrame } from './frozen-frame.js'
import { MarksLayer } from './marks-layer.js'
import { h, icon } from './notes-panel.js'

export class LookBack {
  isNow = false

  /** `screen` is what to show, if there is one, and `notes()` the notes on it. `edition()` is the
      newest of that version, for "Now"; without it there is no "Now". */
  constructor({ title, screen, notes, edition = null, onTap, onKey, onClose, onFlip }) {
    this.screen = screen
    this.notes = notes
    this.edition = edition
    this.window = h('div', { class: 'window' })
    this.flipper = h('div', { class: 'switch', role: 'group', 'aria-label': 'Before or now', title: 'Space flips' },
      h('button', { 'data-flip': 'before', onclick: () => onFlip(false) }, 'Before'),
      h('button', { 'data-flip': 'now', onclick: () => onFlip(true) }, 'Now'))
    this.flipper.hidden = !(screen && edition)
    this.element = h('div', { id: 'look-back' },
      h('section', { class: 'card', role: 'dialog', 'aria-label': title },
        h('header', {}, h('span', {}, title), this.flipper,
          h('button', { id: 'stop-looking', class: 'quiet', title: 'Close (Esc)', 'aria-label': 'Close', onclick: onClose },
            icon('close'))),
        this.window))
    this.element.addEventListener('click', (event) => { if (event.target === this.element) onClose() })
    this.live = edition && new LiveSketch(this.window, { view: screen?.view ?? '', onKey })
    if (screen) {
      this.live?.setSize(screen)
      this.frozen = new FrozenFrame(this.window, screen)
      this.layer = new MarksLayer(this.window, { onTap })
      this.resizing = new ResizeObserver(() => this.layer.cover(this.frozen.element, screen.dark))
      this.resizing.observe(this.window)
    }
  }

  /** Resolves once all is there; it has to be on the page by then. */
  async show() {
    await Promise.all([this.frozen?.ready, this.update()])
    this.frozen?.reveal()
    if (this.frozen && this.live?.ready) carryOver(this.frozen.document, this.live.document)
  }

  /** Follows the newest edition, which "Now" shows. */
  update() {
    const edition = this.edition?.()
    return edition && this.live.show(edition)
  }

  draw(selected) {
    this.layer?.show(this.notes().map((note) => ({ note, at: note })), { selected })
  }

  flip(isNow) {
    if (this.flipper.hidden) return
    this.isNow = isNow
    this.window.classList.toggle('now', isNow)
    for (const button of this.flipper.children) {
      button.ariaPressed = (button.dataset.flip === 'now') === isNow
    }
  }

  remove() {
    this.live?.remove()
    this.frozen?.remove()
    this.resizing?.disconnect()
    this.element.remove()
  }
}
