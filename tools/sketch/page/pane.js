// A version on the page: its live sketch, the still that covers it while one draws, and the marks.

import { withScroll } from './frozen.js'
import { FrozenFrame } from './frozen-frame.js'
import { fitted, scrolledIn, stateOf } from './fitting.js'
import { selectorOf } from './elements.js'
import { LiveSketch, scrollAs, scrollAt } from './live-sketch.js'
import { MarksLayer } from './marks-layer.js'
import { h } from './notes-panel.js'

const CHANGED_BY_SCROLL_WITHIN = 300 // ms

export class Pane {
  edition = null
  marks = [] // on show: { note, at, screen }
  #still = null
  #nextStill = null
  #isHeld = false
  #scrolledAt = 0
  #following = 0
  #renewing = 0

  /** `tool`, `onDrawn` and `onTap` are those of MarksLayer; `isBusy()` is whether the page mustn't
      change now under the pen or beside the words being written; `onLook()` is told when marks may
      have to be drawn elsewhere. */
  constructor({ name, view, pick, tool, isBusy, onDrawn, onTap, onLook, onViewChange, onKey }) {
    this.name = name
    this.isBusy = isBusy
    this.onLook = onLook
    this.window = h('div', { class: 'window' })
    this.title = h('span', { class: 'title' })
    this.news = h('span', { class: 'news' }, 'Updated')
    this.problem = h('span', { class: 'problem' })
    this.pick = pick
    this.element = h('section', { class: 'pane' },
      h('header', {}, h('b', {}, name === 'current' ? '' : name), this.title, this.news,
        this.problem, pick),
      this.window)
    this.live = new LiveSketch(this.window, {
      view,
      onKey,
      onViewChange: (now) => {
        if (this.#isHeld) this.#renewStill()
        onViewChange(now)
      },
      onLook: ({ isChanged }) => {
        this.#follow()
        // A sketch may show more as it is scrolled, which its still can't
        const isByScroll = isChanged && performance.now() - this.#scrolledAt < CHANGED_BY_SCROLL_WITHIN
        if (this.#isHeld && (isByScroll || this.#hasOtherSize())) this.#renewStill()
      },
    })
    this.layer = new MarksLayer(this.window, {
      tool, onTap, onDrawn: (note, joins) => onDrawn(this, note, joins),
      onScroll: (...how) => this.#scroll(...how),
    })
  }

  get isShown() {
    return !this.element.classList.contains('away')
  }

  /** Shows an edition; resolves with whether it came to that, and it was another before. */
  async show(edition) {
    if (!edition || edition === this.edition) return false
    const isFirst = this.edition === null
    this.edition = edition
    if (!await this.live.show(edition)) return false
    if (this.#isHeld) this.#renewStill()
    if (!isFirst) {
      this.news.classList.add('fresh')
      clearTimeout(this.calming)
      this.calming = setTimeout(() => this.news.classList.remove('fresh'), 1800)
    }
    return true
  }

  // The still. A drawing tool takes the pointer and the focus off the sketch, which would close what
  // is open or hovered in it. So a still of it is on top while such a tool is chosen, and nobody
  // sees the difference.

  /** Keeps what is on screen as it is, to be drawn on. */
  hold() {
    if (this.#isHeld || !this.live.ready) return
    this.#isHeld = true
    this.#takeStill()
  }

  /** Lets go of it: the sketch works again. */
  release() {
    this.#isHeld = false
    clearTimeout(this.#renewing)
    this.#still?.remove()
    this.#nextStill?.remove()
    this.#still = this.#nextStill = null
  }

  #takeStill() {
    this.#nextStill?.remove()
    const next = this.#nextStill = new FrozenFrame(this.window, this.live.freeze())
    next.takenAt = performance.now()
    next.ready.then(() => {
      if (this.#nextStill !== next) return
      if (this.#scrolledAt > next.takenAt) scrollAs(next.document, scrolledIn(this.live.document))
      this.#nextStill = null
      next.reveal()
      this.#still?.remove()
      this.#still = next
      this.onLook()
    })
  }

  #renewStill() {
    clearTimeout(this.#renewing)
    this.#renewing = setTimeout(() => {
      if (!this.#isHeld) return
      if (this.isBusy()) this.#renewStill()
      else this.#takeStill()
    }, 120)
  }

  #hasOtherSize() {
    const { offsetWidth, offsetHeight } = this.live.frame ?? {}
    const { width, height } = (this.#nextStill ?? this.#still)?.screen ?? {}
    return offsetWidth !== width || offsetHeight !== height
  }

  /** The document that is on screen. */
  get document() {
    return this.#still?.document ?? this.live.document
  }

  /** The view that is on screen. */
  get view() {
    return this.#still?.screen.view ?? this.live.view
  }

  /** What is on screen, for a note that was just drawn on it. `html()` is for a new screen. */
  screenNow() {
    const { screen, takenAt } = this.#still ?? this.#nextStill
    const { html, ...about } = screen
    const state = stateOf(this.document)
    return {
      screen: { ...about, version: this.name, state },
      html: () => this.#scrolledAt > takenAt ? withScroll(html, state.scrolled) : html,
    }
  }

  #scroll(x, y, across, down) {
    if (!this.live.ready) return
    const scale = this.layer.scale
    const scroller = scrollAt(this.document, this.layer.pointAt(x, y), across / scale, down / scale)
    if (!scroller) return
    this.#scrolledAt = performance.now()
    if (this.#still) {
      scrollAs(this.live.document, [[selectorOf(scroller), scroller.scrollLeft, scroller.scrollTop]])
    }
    this.onLook()
  }

  /** Has the marks drawn again before the next frame, and for as long as something moves. */
  #follow() {
    if (this.#following) return
    this.#following = requestAnimationFrame(() => {
      this.#following = 0
      if (this.#still || !this.live.ready) return
      this.onLook()
      const moves = this.live.document.getAnimations?.().some((animation) =>
        animation.playState === 'running' && animation.effect?.getComputedTiming().endTime !== Infinity)
      if (moves) this.#follow()
    })
  }

  /** Puts the notes of `screens` where they belong on what is on screen, and leaves out the rest. */
  drawMarks(screens, { selected, nextNumber, dark }) {
    if (!this.live.ready) return
    const doc = this.document
    this.marks = screens.flatMap((screen) => screen.notes
      .map((note) => ({ note, screen, at: fitted(note, screen, doc) }))
      .filter(({ at }) => at))
    this.layer.cover((this.#still?.element ?? this.live.frame), dark)
    this.layer.show(this.marks, { selected, nextNumber })
  }
}
