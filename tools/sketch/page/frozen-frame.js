// A sketch as it was at one moment, on show in a box: a still of the live one, or a screen of a round.

import { frozenFrameAddress, showFrozen } from './frozen.js'
import { placeScaled } from './live-sketch.js'

export class FrozenFrame {
  /** Puts `screen` into `box`, scaled down to fit. It can be seen once `ready`. */
  constructor(box, screen) {
    this.box = box
    this.screen = screen
    this.isShown = false
    this.element = document.createElement('iframe')
    this.element.className = 'frozen arriving'
    this.element.title = 'Sketch'
    this.element.sandbox = 'allow-same-origin' // no scripts
    this.element.tabIndex = -1
    box.append(this.element)
    this.resizing = new ResizeObserver(() => this.#fit())
    this.resizing.observe(box)
    this.#fit()
    this.ready = this.#show()
  }

  get document() {
    return this.element.contentDocument
  }

  async #show() {
    this.element.src = frozenFrameAddress(this.screen.edition, this.screen.view)
    await new Promise((loaded) => { this.element.onload = loaded })
    if (!this.element.isConnected) return
    await showFrozen(this.element, this.screen.html).catch((error) => {
      if (this.element.isConnected) throw error // or it isn't needed any more
    })
  }

  reveal() {
    this.isShown = true
    this.element.classList.remove('arriving')
  }

  #fit() {
    const { clientWidth, clientHeight } = this.box
    if (!clientWidth || !clientHeight) return
    const { width, height } = this.screen
    const scale = Math.min(1, clientWidth / width, clientHeight / height)
    placeScaled(this.element, this.box, this.screen, scale)
  }

  remove() {
    this.resizing.disconnect()
    this.element.remove()
  }
}
