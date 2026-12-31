// Where a note belongs on a sketch as it is now. A note is about elements, and goes where they are:
// along with them when they scroll, and nowhere when they are gone, covered or no longer the same.

import { boundsOf, seenAtPoint, selectorOf, textOf } from './elements.js'
import { moved } from './marks.js'

const ALMOST = 2 // pixels that text may be laid out differently
const SMALL = 1500 // square pixels: a dot that says "unread" makes no other state, a menu does
const NOWHERE = { x: 0, y: 0 }

/** What a sketch looks like: which elements can be seen, and how far each is scrolled. */
export function stateOf(doc) {
  const visible = {} // path -> [how many, area of the largest]
  for (const element of doc.body?.querySelectorAll('*') ?? []) {
    const { width, height } = element.getBoundingClientRect()
    if (!width || !height) continue
    if (element.checkVisibility?.({ checkOpacity: true, checkVisibilityCSS: true }) === false) continue
    const path = pathOf(element)
    const [count, area] = visible[path] ?? [0, 0]
    visible[path] = [count + 1, Math.max(area, Math.round(width * height))]
  }
  return { visible, scrolled: scrolledIn(doc) }
}

function pathOf(element) {
  const steps = []
  for (let one = element; one?.parentElement; one = one.parentElement) {
    steps.unshift(one.localName + (one.dataset?.name ? `[${one.dataset.name}]` : ''))
  }
  return steps.join('>')
}

/** How far the elements that are scrolled are: `[selector, left, top]` of each. */
export function scrolledIn(doc) {
  return [...doc.querySelectorAll('*')]
    .filter((element) => element.scrollLeft || element.scrollTop)
    .map((element) => [selectorOf(element), element.scrollLeft, element.scrollTop])
}

function looksTheSame(one, other) {
  return [...new Set([...Object.keys(one), ...Object.keys(other)])].every((path) => {
    const [count, area] = one[path] ?? [0, 0]
    const [otherCount, otherArea] = other[path] ?? [0, 0]
    return count === otherCount || Math.max(area, otherArea) < SMALL
  })
}

/** What is scrolled in `doc` otherwise than `scrolled` says, and by how much. */
function scrolledApart(doc, scrolled) {
  const were = new Map(scrolled.map(([selector, left, top]) => [doc.querySelector(selector), { left, top }]))
  const all = new Set([...were.keys(),
    ...[...doc.querySelectorAll('*')].filter((element) => element.scrollLeft || element.scrollTop)])
  all.delete(null)
  return [...all].map((element) => {
    const { left, top } = were.get(element) ?? { left: 0, top: 0 }
    return { element, x: element.scrollLeft - left, y: element.scrollTop - top }
  }).filter(({ x, y }) => Math.abs(x) >= 1 || Math.abs(y) >= 1)
}

/** `note` of `screen` as it is to be drawn on `doc`, or null if it doesn't belong there. */
export function fitted(note, screen, doc) {
  if (!screen.state) return null
  const apart = scrolledApart(doc, screen.state.scrolled)
  if (!note.elements.length) {
    const { innerWidth, innerHeight } = doc.defaultView
    const isSameSize = Math.abs(innerWidth - screen.width) < ALMOST && Math.abs(innerHeight - screen.height) < ALMOST
    return isSameSize && !apart.length && isBare(doc, boundsOf(note)) ? note : null
  }
  let shift = null
  for (const about of note.elements) {
    const element = doc.querySelector(about.selector)
    if (!element || !about.seenAt || !isStill(element, about)) return null
    const { x, y } = element.getBoundingClientRect()
    const by = { x: x - about.place.x, y: y - about.place.y }
    shift ??= by
    if (!isNear(by, shift)) return null
    const top = seenAtPoint(doc, about.seenAt.x + by.x, about.seenAt.y + by.y)
    if (!top || !(element.contains(top) || top.contains(element))) return null
    if (scrolledUnder(element, boundsOf(moved(note, by)), apart)) return null
  }
  return isNear(shift, NOWHERE, 0.5) ? note : moved(note, shift)
}

function isNear(one, other, almost = ALMOST) {
  return Math.abs(one.x - other.x) <= almost && Math.abs(one.y - other.y) <= almost
}

/** Whether `element` is the one that the note is about, not another in its place. */
function isStill(element, { selector, text, place }) {
  const { width, height } = element.getBoundingClientRect()
  if (Math.abs(width - place.w) > ALMOST || Math.abs(height - place.h) > ALMOST) return false
  // A place in a list says nothing about what is there now; a name does
  return !selector.includes(':nth-of-type(') || textOf(element) === text
}

/** Whether something in `element` was scrolled away from under `area`, while `element` stayed. */
function scrolledUnder(element, area, apart) {
  return apart.some((scroller) => element.contains(scroller.element) &&
    overlap(area, scroller.element.getBoundingClientRect()))
}

function overlap(area, box) {
  return area.x <= box.right && area.x + area.w >= box.left && area.y <= box.bottom && area.y + area.h >= box.top
}

function isBare(doc, { x, y, w, h }) {
  const top = seenAtPoint(doc, x + w / 2, y + h / 2)
  return !top || top === doc.body || top === doc.documentElement
}

/** `note`, just made on `doc`, as it is to be drawn on `earlier`, or null if it needs a screen of
    its own. Notes on one state of a sketch are on one screen, so that the agent gets them in one
    picture, also when it was scrolled between them. `now` is the screen that `doc` shows. */
export function fittedOntoEarlier(note, doc, now, earlier) {
  const isAlike = ['version', 'edition', 'view', 'width', 'height', 'dark', 'touch']
    .every((name) => now[name] === earlier[name])
  if (!isAlike || !earlier.state || !looksTheSame(now.state.visible, earlier.state.visible)) return null
  const apart = scrolledApart(doc, earlier.state.scrolled)
  if (!apart.length) return note
  if (!note.elements.length) return null
  let shift = null
  for (const about of note.elements) {
    const element = doc.querySelector(about.selector)
    if (!element || scrolledUnder(element, boundsOf(note), apart)) return null
    const around = apart.filter((scroller) => scroller.element.contains(element))
    const by = around.reduce((sum, { x, y }) => ({ x: sum.x + x, y: sum.y + y }), NOWHERE)
    shift ??= by
    if (!isNear(by, shift)) return null
    const area = boundsOf(moved(note, by))
    const seen = [{ left: 0, top: 0, right: now.width, bottom: now.height },
      ...around.filter(({ element: { parentElement } }) => parentElement)
        .map((scroller) => scroller.element.getBoundingClientRect())]
    if (!seen.every((box) => area.x >= box.left && area.x + area.w <= box.right &&
      area.y >= box.top && area.y + area.h <= box.bottom)) return null
  }
  return moved(note, shift)
}
