// Shows one screen of a round as the owner had it, for the program that takes the picture.

import { frozenFrameAddress, showFrozen } from './frozen.js'
import { drawNotes } from './marks.js'

/** Resolves once the screen is there, with how many pixels the marked elements lie elsewhere than
    on the owner's screen. */
window.showForPicture = async ({ edition, view, width, height, dark, html, notes }) => {
  const frame = document.createElement('iframe')
  frame.sandbox = 'allow-same-origin'
  frame.width = width
  frame.height = height
  frame.src = frozenFrameAddress(edition, view)
  await new Promise((loaded) => {
    frame.onload = loaded
    document.body.append(frame)
  })
  await showFrozen(frame, html)
  const drawing = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  drawing.setAttribute('width', width)
  drawing.setAttribute('height', height)
  document.body.append(drawing)
  drawNotes(drawing, notes, { width, height, dark })
  await new Promise((painted) => requestAnimationFrame(() => requestAnimationFrame(painted)))
  return shiftOf(frame.contentDocument, notes)
}

function shiftOf(doc, notes) {
  let most = 0
  for (const { place, selector } of notes.flatMap((note) => note.elements)) {
    const box = place && doc.querySelector(selector)?.getBoundingClientRect()
    if (box) most = Math.max(most, Math.abs(box.x - place.x), Math.abs(box.y - place.y))
  }
  return Math.round(most)
}
