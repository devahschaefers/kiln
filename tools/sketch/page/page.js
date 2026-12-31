// The page: the versions of an idea, drawing on them, and what became of each note.

import { Draft } from './draft.js'
import { fittedOntoEarlier } from './fitting.js'
import { elementsOfMark } from './elements.js'
import { scrollAs } from './live-sketch.js'
import { LookBack } from './look-back.js'
import { moved } from './marks.js'
import { drawNotesPanel, h, icon, whereIs } from './notes-panel.js'
import { Pane } from './pane.js'

const $ = (id) => document.getElementById(id)
const [app, ideaName] = location.pathname.split('/').filter(Boolean)
const onPhone = matchMedia('(max-width: 760px)')
const LEAST_WIDTH_BESIDE = 420
const TOOL_KEYS = { v: 'mouse', p: 'pen', a: 'arrow', b: 'box', c: 'circle', t: 'pin' }

let state = null // what the page server told last
let connected = false
let toolFingerprint = null

const remembered = `sketch ${app}/${ideaName ?? ''}`
const here = { // what a reload comes back to
  layout: null, // a version, or 'beside'
  tool: 'mouse',
  views: {},
  ...JSON.parse(sessionStorage.getItem(remembered) ?? '{}'),
}
let lastDrawingTool = 'pen'
let selected = null // the note whose words are open, and the layer it is drawn on
let sending = false
let lookBack = null
let paneWithFocus = null // whose sketch gets it back

const panes = new Map() // version -> Pane
const seenEditions = JSON.parse(localStorage.getItem(`${remembered} seen`) ?? '{}')
const draft = new Draft(`${app}/${ideaName}`, () => render())

function remember() {
  sessionStorage.setItem(remembered, JSON.stringify(here))
}

// Versions

function makePane(name) {
  const pane = new Pane({
    name,
    view: here.views[name] ?? '',
    pick: ideaName ? h('button', { onclick: () => askToPick(name) }) : '',
    tool: () => here.tool,
    isBusy: () => pane.layer.isDrawing || selected !== null,
    onDrawn: addNote,
    onTap: (mark, layer) => select(mark?.note ?? null, layer, { type: !isTouch() }),
    onLook: () => {
      drawMarks(pane)
      renderOutOfView()
      placeEditor()
    },
    onViewChange: (view) => {
      here.views[name] = view
      remember()
      renderBars()
    },
    onKey: onKeyInSketch,
  })
  $('stage').append(pane.element)
  return pane
}

function updatePane(pane, { title, problem, edition }) {
  pane.title.textContent = title
  pane.problem.textContent = problem ?? ''
  if (pane.pick) {
    const isPicked = state.picked === pane.name
    pane.pick.textContent = isPicked ? 'Picked' : 'Pick this one'
    pane.pick.classList.toggle('picked', isPicked)
  }
  pane.show(edition).then((isShown) => { if (isShown) render() })
}

function shownVersions() {
  const names = state.versions.map((version) => version.name)
  if (here.layout === 'beside' && fitsBeside()) return names
  return names.includes(here.layout) ? [here.layout] : names.slice(0, 1)
}

function fitsBeside() {
  const { length } = state.versions
  return length > 1 && !onPhone.matches && innerWidth >= length * LEAST_WIDTH_BESIDE
}

function showLayout(layout) {
  const before = shownVersions()
  here.layout = layout
  const [version] = shownVersions()
  if (before.length === 1 && layout !== 'beside' && before[0] !== version) {
    // To compare them one looks at the same view of each
    panes.get(version).live.go(panes.get(before[0]).live.view)
  }
  select(null)
  remember()
  render()
}

function shownPanes() {
  return shownVersions().map((name) => panes.get(name))
}

// Tools

function chooseTool(tool) {
  if (!ideaName) return
  stopLooking()
  select(null)
  closeMenu()
  $('toast').hidden = true
  here.tool = tool
  if (tool !== 'mouse') {
    lastDrawingTool = tool
    holdSketches()
    takeFocus()
  }
  remember()
  render()
  if (tool === 'mouse') giveFocusBack()
}

/** While one draws, a still of each sketch is on top of it, so that what is open in it stays open. */
function holdSketches() {
  const shown = new Set(shownPanes())
  for (const pane of panes.values()) {
    if (here.tool !== 'mouse' && shown.has(pane)) pane.hold()
    else pane.release()
  }
  tellOfLeaving()
}

function tellOfLeaving() {
  for (const pane of panes.values()) {
    pane.live.tellsOfLeaving = here.tool === 'mouse' && !selected
  }
}

function takeFocus() {
  const pane = [...panes.values()].find(({ live }) => live.hasFocus)
  if (!pane) return
  paneWithFocus = pane
  pane.live.tellsOfLeaving = false
  pane.live.frame.blur()
}

function giveFocusBack() {
  if (here.tool === 'mouse' && !selected) paneWithFocus?.live.frame?.focus({ preventScroll: true })
  if (here.tool === 'mouse') paneWithFocus = null
}

// Notes

/** Keeps a note that was just drawn on `pane`, or a mark that got another stroke. Returns what to do
    once the finger is off the glass. */
function addNote(pane, note, joins) {
  const { document: doc } = pane
  const drawn = { ...note, elements: elementsOfMark(note, doc) }
  if (joins) {
    const back = moved(drawn, {
      x: joins.note.shape.strokes[0][0] - joins.at.shape.strokes[0][0],
      y: joins.note.shape.strokes[0][1] - joins.at.shape.strokes[0][1],
    })
    draft.edit(() => Object.assign(joins.note, { shape: back.shape, elements: back.elements }))
    return null
  }
  const now = pane.screenNow()
  Object.assign(now.screen, {
    viewName: viewNameOf(pane.name, now.screen.view),
    dark: isDark(), touch: isTouch(), scrollbars: scrollbarWidth() > 0,
  })
  let kept = null
  draft.edit(() => {
    for (const earlier of draft.screens.toReversed()) {
      kept = fittedOntoEarlier(drawn, doc, now.screen, earlier)
      if (!kept) continue
      draft.addNote(earlier, kept)
      return
    }
    kept = drawn
    draft.addNote(draft.addScreen({ ...now.screen, html: now.html() }), kept)
  })
  if (kept.kind === 'pen') return null
  return () => select(kept, pane.layer, { type: kept.kind === 'pin' || !isTouch() })
}

/** Goes to a note that isn't sent yet: to where it is on the sketch, or if that can't be had back,
    to the screen as it was. */
async function goToNote(screen, note) {
  stopLooking()
  select(null)
  if (onPhone.matches) toggleNotes(false)
  if (!state.versions.some(({ name }) => name === screen.version)) { // its folder is gone
    lookBackAtDraft(screen, note)
    return
  }
  if (!shownVersions().includes(screen.version)) here.layout = screen.version
  render()
  const pane = panes.get(screen.version)
  const isThere = () => {
    drawMarks(pane)
    return pane.layer.has(note)
  }
  if (!isThere() && screen.state) {
    if (here.tool !== 'mouse') chooseTool('mouse')
    if (pane.live.view !== screen.view) await pane.live.go(screen.view)
    if (!isThere()) {
      const { document: doc } = pane.live
      const unscrolled = [...doc.querySelectorAll('*')].filter((element) => element.scrollTop || element.scrollLeft)
      for (const element of unscrolled) element.scrollTo({ left: 0, top: 0, behavior: 'instant' })
      scrollAs(doc, screen.state.scrolled)
    }
  }
  if (isThere()) select(note, pane.layer)
  else lookBackAtDraft(screen, note)
  render()
}

function undo() {
  select(null)
  sayWhereChanged(draft.undo(), 'Undone')
}

function redo() {
  select(null)
  sayWhereChanged(draft.redo(), 'Done again')
}

/** Undoing something that isn't on screen would go unseen. */
function sayWhereChanged([id], what) {
  const screen = draft.screens.find((one) => one.id === id)
  if (!screen) return
  const { version, view } = screen
  const isOnScreen = shownVersions().includes(version) && isSamePage(version, panes.get(version).view, view)
  if (!isOnScreen) toast(`${what} on ${whereIs(screen, state)}`)
}

// The words of a note

function select(note, layer = null, { type = false } = {}) {
  if (selected && selected.note !== note) {
    const { note: left } = selected
    selected = null
    if (left.kind === 'pin' && !left.text.trim() && draft.has(left)) draft.withdraw(left)
  }
  if (note) takeFocus()
  selected = note && { note, layer }
  tellOfLeaving()
  const editor = $('editor')
  const field = editor.querySelector('textarea')
  const isSent = Boolean(note?.id)
  // Beside the list, which says the same, the words would only cover the drawing
  const says = note && (!isSent || note.text || note.answer?.text)
  editor.hidden = !says || (isSent && !$('notes').hidden)
  editor.querySelector('p')?.remove()
  if (note) {
    editor.classList.toggle('reading', isSent)
    if (isSent) {
      const { text, answer } = note
      editor.append(h('p', {}, text, text && answer?.text ? h('br') : '',
        answer?.text ? h('span', { style: 'color: var(--soft)' }, answer.text) : ''))
    } else {
      field.value = note.text
      fitField(field)
    }
    if (type && !isSent) field.focus()
  } else {
    if (editor.contains(document.activeElement)) field.blur()
    giveFocusBack()
  }
  renderDrawings()
  placeEditor()
}

function placeEditor() {
  if (!selected) return
  const place = selected.layer.placeOf(selected.note)
  if (!place) { // scrolled away, or what it is about is gone
    select(null)
    return
  }
  const editor = $('editor')
  const { x, y } = place
  const { offsetWidth: width, offsetHeight: height } = editor
  const edge = innerWidth - ($('notes').hidden || onPhone.matches ? 8 : $('notes').offsetWidth + 18)
  const left = x + 18 + width < edge ? x + 18 : x - 18 - width
  editor.style.left = `${Math.max(8, Math.min(innerWidth - width - 8, left))}px`
  editor.style.top = `${Math.max(8, Math.min(innerHeight - height - 8, y - 15))}px`
}

function fitField(field) {
  field.style.height = ''
  field.style.height = `${field.scrollHeight}px`
}

function deleteSelected() {
  if (!selected || selected.note.id) return
  const { note } = selected
  selected = null
  draft.remove(note)
  select(null)
}

// Sending

async function send(picked = null) {
  if (sending) return
  select(null)
  sending = true
  render()
  const shown = {}
  for (const [name, pane] of panes) if (pane.live.edition) shown[name] = pane.live.edition
  // More may be drawn while this is on its way
  const sent = draft.items()
  const screens = draft.marked.map(({ id, notes, state, ...screen }) => ({
    ...screen,
    notes: notes.map(({ number, ...note }) => note),
  }))
  const feedback = { app, idea: ideaName, picked, shown, screens, replies: draft.replies }
  try {
    const answer = await fetch('/-/send', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(feedback),
    })
    if (!answer.ok) throw new Error(await answer.text())
    draft.forget(sent)
    if (!draft.count) chooseTool('mouse')
    toast(state.agentWaiting ? 'Sent to the agent' : 'Saved, but no agent is listening.')
  } catch (error) {
    toast(error instanceof TypeError
      ? 'That didn’t get through. Your marks are kept here, try again.'
      : `Not sent: ${error.message}`)
  }
  sending = false
  render()
}

async function askToPick(version) {
  if (state.picked === version && !draft.count) return
  const dialog = $('pick')
  dialog.querySelector('b').textContent = `Pick version ${version}?`
  dialog.querySelector('p').textContent = 'The agent is told that this is the one.' +
    (draft.count ? ` Your ${counted(draft.count, 'unsent note')} will go along.` : '')
  dialog.returnValue = ''
  dialog.showModal()
  await new Promise((closed) => dialog.addEventListener('close', closed, { once: true }))
  if (dialog.returnValue === 'pick') send(version)
}

// Looking back at a round

function lookBackAt(round, screenNumber, note = null) {
  const index = screenNumber ? screenNumber - 1 : round.screens.length ? 0 : null
  if (index === null && !round.picked) return
  const { number } = round
  const screen = round.screens[index]
  const version = screen?.version ?? round.picked
  const current = () => state.rounds.find((one) => one.number === number)
  const notes = () => current().notes.filter((one) => one.screen === index + 1)
  openLookBack({
    title: [`Round ${number}`, whereIs({ view: '', ...screen, version }, state)].join(' · '),
    screen, notes,
    edition: screen ? () => state.versions.find(({ name }) => name === version)?.edition
      : () => round.files[round.pickedFiles],
    html: screen && (() => fetch(`/-/frozen/${[app, ideaName, number, index + 1].join('/')}`)
      .then((answer) => answer.text())),
  }, () => note && notes().find((one) => one.number === note.number))
}

function lookBackAtDraft(screen, note) {
  openLookBack({
    title: `${whereIs(screen, state)}, as you drew on it`,
    screen, notes: () => screen.notes, html: () => screen.html,
  }, () => note)
}

async function openLookBack({ html, screen, ...rest }, noteToSelect) {
  stopLooking()
  select(null)
  if (onPhone.matches) toggleNotes(false)
  $('toast').hidden = true
  const opening = openLookBack.last = {}
  const shown = screen && { ...screen, html: await html() }
  if (openLookBack.last !== opening) return
  lookBack = new LookBack({
    ...rest,
    screen: shown,
    onTap: (mark, layer) => select(mark?.note ?? null, layer),
    onFlip: (isNow) => { select(null); lookBack.flip(isNow) },
    onKey: onKeyInSketch,
    onClose: stopLooking,
  })
  const at = lookBack
  $('stage').append(at.element)
  at.flip(false)
  await at.show()
  if (lookBack !== at) return
  render()
  const note = noteToSelect()
  if (note) select(note, at.layer)
}

function stopLooking() {
  openLookBack.last = null
  if (!lookBack) return
  const at = lookBack
  select(null)
  lookBack = null
  at.remove()
  render()
}

// Showing all that

function render() {
  if (!state) return
  for (const { name } of state.versions) if (!panes.has(name)) panes.set(name, makePane(name))
  const shown = shownVersions()
  for (const version of state.versions) {
    const pane = panes.get(version.name)
    pane.element.classList.toggle('away', !shown.includes(version.name))
    updatePane(pane, version)
    if (shown.includes(version.name)) seenEditions[version.name] = version.edition
  }
  localStorage.setItem(`${remembered} seen`, JSON.stringify(seenEditions))
  holdSketches()
  lookBack?.update()
  renderDrawings()
  renderBars()
  if (!$('notes').hidden) renderNotes()
}

function renderDrawings() {
  let number = 0
  for (const screen of draft.marked) for (const note of screen.notes) note.number = ++number
  for (const pane of shownPanes()) drawMarks(pane)
  lookBack?.draw(selected?.note)
}

function countOfMarks() {
  return draft.marked.reduce((sum, { notes }) => sum + notes.length, 0)
}

function drawMarks(pane) {
  const screens = draft.marked.filter(({ version, view }) =>
    version === pane.name && pane.live.ready && isSamePage(version, view, pane.view))
  pane.drawMarks(screens, { selected: selected?.note, nextNumber: countOfMarks() + 1, dark: isDark() })
}

/** Whether two views are of one page. What follows a "?" are its options, such as the page one came
    from; if those make it look otherwise, the marks that don't fit are left out by themselves. */
function isSamePage(version, one, other) {
  const pageOf = (view) => (view || firstView(version)).split('?')[0]
  return pageOf(one) === pageOf(other)
}

function firstView(version) {
  return state.versions.find(({ name }) => name === version)?.views[0]?.path ?? ''
}

/** Says that there are more unsent marks than those one sees. */
function renderOutOfView() {
  const seen = shownPanes().reduce((sum, pane) => sum + pane.marks.length, 0)
  const unseen = countOfMarks() - seen
  const button = $('out-of-view')
  button.hidden = unseen <= 0
  button.title = `${counted(unseen, 'note')} that you haven’t sent ${unseen === 1 ? 'is' : 'are'} not on screen`
  button.firstElementChild.textContent = `+${unseen}`
}

function renderBars() {
  if (!state) return
  document.body.toggleAttribute('data-only-look', !ideaName)

  const shown = shownVersions()
  const beside = here.layout === 'beside' && fitsBeside()
  fill($('versions'), state.versions.length < 2 ? [] : [
    ...state.versions.map(({ name, edition, title }) => h('button', {
      'aria-pressed': !beside && shown.includes(name),
      class: !shown.includes(name) && seenEditions[name] !== edition ? 'news' : '',
      title,
      onclick: () => showLayout(name),
    }, name)),
    fitsBeside() ? h('button', {
      'aria-pressed': beside, title: 'Side by side', 'aria-label': 'Side by side',
      onclick: () => showLayout('beside'),
    }, icon('beside')) : '',
  ])
  $('versions').hidden = state.versions.length < 2

  const first = panes.get(shown[0])
  const views = state.versions.find(({ name }) => name === shown[0])?.views ?? []
  $('views').hidden = !views.length
  $('views').firstElementChild.textContent =
    viewNameOf(shown[0], first?.live.view ?? '') || 'Views'

  for (const button of $('tools').querySelectorAll('[data-tool]')) {
    button.ariaPressed = button.dataset.tool === here.tool
  }
  $('undo').disabled = !draft.canUndo
  $('send').disabled = !draft.count || sending
  $('send').textContent = sending ? 'Sending…' : draft.count ? `Send ${draft.count}` : 'Send'
  renderOutOfView()

  const agent = agentInWords()
  $('agent').dataset.is = agent.is
  $('agent').title = agent.words
  fill($('agent'), [h('i'), h('span', {}, agent.words)])
  const open = state.rounds.flatMap((round) => round.notes)
    .filter((note) => note.answer?.state !== 'done').length
  $('open-notes').lastElementChild.textContent = open || ''
}

/** What is known about the agent, and no more than that. */
function agentInWords() {
  if (!connected) return { is: 'unknown', words: 'Reconnecting…' }
  const notes = state.rounds.flatMap((round) => round.notes)
  const questions = notes.filter((note) => note.answer?.state === 'question' && !isAnswered(note))
  const working = notes.filter((note) => note.answer?.state === 'working')
  const last = state.rounds.at(-1)
  if (state.rounds.some((round) => !round.delivered)) {
    return state.agentWaiting
      ? { is: 'busy', words: 'Giving it to the agent…' }
      : { is: 'none', words: 'Saved, but no agent is listening' }
  }
  if (questions.length) {
    return { is: 'question', words: `The agent has ${counted(questions.length, 'question')}` }
  }
  if (working.length) {
    const since = Math.min(...working.map((note) => note.answer.at))
    return { is: 'busy', words: `Working on ${counted(working.length, 'note')}, ${ago(since)}` }
  }
  if (state.agentWaiting) return { is: 'listening', words: 'The agent is listening' }
  if (last && (last.picked || last.notes.some((note) => !note.answer))) {
    return { is: 'has', words: `The agent got this ${ago(last.deliveredAt)}` }
  }
  return { is: 'none', words: 'No agent is listening' }
}

function isAnswered(question) {
  const replies = state.rounds.flatMap((round) => round.notes).concat(draft.replies)
  return replies.some((note) => note.to === question.id)
}

function renderNotes() {
  drawNotesPanel($('notes-list'), {
    state, draft, sending, isAnswered,
    onDraftNote: goToNote,
    onNote: (round, note) => lookBackAt(round, note.screen, note),
    onReply: (to, text) => draft.setReply(to, text),
    onSend: () => send(),
    onPick: onPhone.matches ? () => askToPick(shownVersions()[0]) : null,
    versionShown: shownVersions()[0],
  })
  $('notes').querySelector('header span').textContent = onPhone.matches ? agentInWords().words : ''
}

function toggleNotes(open = $('notes').hidden) {
  $('notes').hidden = !open
  document.body.classList.toggle('notes-open', open)
  if (open) renderNotes()
}

function viewNameOf(version, view) {
  const views = state.versions.find(({ name }) => name === version)?.views ?? []
  return views.find(({ path }) => path === view)?.name ?? (view ? '' : views[0]?.name ?? '')
}

function openMenu() {
  const [version] = shownVersions()
  const { views } = state.versions.find(({ name }) => name === version)
  const now = panes.get(version).live.view
  fill($('menu'), views.map(({ name, path }) => h('button', {
    role: 'menuitem',
    onclick: () => {
      closeMenu()
      stopLooking()
      for (const pane of shownPanes()) pane.live.go(path)
    },
  }, h('span', {}, name), unsentOn(path), path === now ? icon('check', 'tiny') : '')))
  const { left, top, bottom } = $('views').getBoundingClientRect()
  $('menu').hidden = false
  const { offsetWidth: width, offsetHeight: height } = $('menu')
  $('menu').style.left = `${Math.max(8, Math.min(innerWidth - width - 8, left))}px`
  $('menu').style.top = `${bottom + 6 + height < innerHeight ? bottom + 6 : top - height - 6}px`
}

/** How many unsent notes there are on a view, in the versions on screen. */
function unsentOn(path) {
  const shown = shownVersions()
  const count = draft.marked.filter(({ version, view }) =>
    shown.includes(version) && (view || firstView(version)) === path)
    .reduce((sum, { notes }) => sum + notes.length, 0)
  return count ? h('i', { class: 'unsent', title: `${counted(count, 'note')} not sent yet` }, count) : ''
}

function closeMenu() {
  $('menu').hidden = true
}

function toast(words) {
  const element = $('toast')
  element.textContent = words
  element.hidden = true
  void element.offsetWidth // so that it rises again
  element.hidden = false
  clearTimeout(toast.timer)
  toast.timer = setTimeout(() => { element.hidden = true }, 2500 + 45 * words.length)
}

// Small things

function isDark() {
  return matchMedia('(prefers-color-scheme: dark)').matches
}

function isTouch() {
  return matchMedia('(pointer: coarse)').matches
}

function scrollbarWidth() {
  const box = h('div', { style: 'position:absolute;overflow:scroll;width:50px;height:50px' })
  document.body.append(box)
  const width = box.offsetWidth - box.clientWidth
  box.remove()
  return width
}

/** Replaces what is in `element`, unless it is the same already: a button that is replaced while
    it is pressed never gets its click. */
function fill(element, children) {
  const next = h('div', {}, ...children)
  if (next.innerHTML === element.innerHTML) return
  element.replaceChildren(...next.childNodes)
}

function counted(number, noun) {
  return `${number} ${noun}${number === 1 ? '' : 's'}`
}

function ago(at) {
  const minutes = Math.round((Date.now() / 1000 - at) / 60)
  if (minutes < 1) return 'just now'
  if (minutes < 60) return `${minutes} min ago`
  const hours = Math.round(minutes / 60)
  return hours < 24 ? `${hours} h ago` : `${counted(Math.round(hours / 24), 'day')} ago`
}

// Keys and presses

function onKeyInSketch(event) {
  // The one key that is taken from the sketch. It keeps on screen what is hovered
  if (isToolSwitch(event)) {
    event.preventDefault()
    event.stopImmediatePropagation()
    switchTool()
  } else if (lookBack && event.key === 'Escape') stopLooking()
}

function isToolSwitch(event) {
  return event.altKey && event.code === 'KeyM'
}

/** From the mouse to the tool one drew with last, and back. */
function switchTool() {
  chooseTool(here.tool === 'mouse' ? lastDrawingTool : 'mouse')
}

function onKey(event) {
  const typing = event.target.closest?.('textarea, input')
  if (isToolSwitch(event)) {
    event.preventDefault()
    switchTool()
    return
  }
  if ($('pick').open) return
  if (event.key === 'Escape') {
    if (!$('menu').hidden) closeMenu()
    else if (selected) select(null)
    else if (lookBack) stopLooking()
    else if (!$('notes').hidden) toggleNotes(false)
    else if (here.tool !== 'mouse') chooseTool('mouse')
    return
  }
  const command = event.metaKey || event.ctrlKey
  if (command && event.key === 'Enter' && draft.count) {
    event.preventDefault()
    send()
  }
  if (typing) return
  if (lookBack && event.key === ' ') {
    event.preventDefault()
    select(null)
    lookBack.flip(!lookBack.isNow)
  }
  if (command && event.key.toLowerCase() === 'z') {
    event.preventDefault()
    if (event.shiftKey) redo()
    else undo()
  } else if (!command && (event.key === 'Backspace' || event.key === 'Delete')) {
    deleteSelected()
  } else if (!command && !event.altKey && here.tool !== 'mouse') {
    const chosen = TOOL_KEYS[event.key.toLowerCase()]
    if (chosen) chooseTool(chosen)
  }
}

function listen() {
  addEventListener('keydown', onKey)
  for (const bar of [$('top'), $('bottom')]) {
    // A press on a button here takes no focus from the sketch, where a menu may close by that
    bar.addEventListener('mousedown', (event) => event.preventDefault())
  }
  // At the press and not after it, before anything in the sketch can close because of it
  for (const name of ['pointerdown', 'click']) {
    $('tools').addEventListener(name, (event) => {
      const tool = event.target.closest('[data-tool]')?.dataset.tool
      if (tool && tool !== here.tool) chooseTool(tool)
    })
  }
  $('undo').addEventListener('click', undo)
  $('send').addEventListener('click', () => send())
  $('views').addEventListener('click', () => $('menu').hidden ? openMenu() : closeMenu())
  $('open-notes').addEventListener('click', () => toggleNotes())
  $('out-of-view').addEventListener('click', () => toggleNotes(true))
  $('agent').addEventListener('click', () => toggleNotes())
  $('close-notes').addEventListener('click', () => toggleNotes(false))
  $('delete-note').addEventListener('click', deleteSelected)
  $('close-editor').addEventListener('click', () => select(null))

  const field = $('editor').querySelector('textarea')
  field.addEventListener('input', () => {
    selected.note.text = field.value
    fitField(field)
    draft.changed()
  })
  field.addEventListener('keydown', (event) => {
    if (event.key === 'Enter' && !event.shiftKey && !event.metaKey && !event.ctrlKey) {
      event.preventDefault()
      select(null)
    }
  })

  addEventListener('pointerdown', (event) => {
    if (!event.target.closest('#menu, #views')) closeMenu()
  })
  addEventListener('blur', closeMenu) // a press in the sketch
  addEventListener('resize', render)
  new ResizeObserver(placeEditor).observe($('stage'))
  onPhone.addEventListener('change', arrangeBars)
  // The keyboard of a phone covers the page without the page being told
  visualViewport?.addEventListener('resize', aboveKeyboard)
  visualViewport?.addEventListener('scroll', aboveKeyboard)
}

function aboveKeyboard() {
  const covered = innerHeight - visualViewport.height - visualViewport.offsetTop
  document.body.style.setProperty('--keyboard', `${Math.max(0, covered) + 8}px`)
}

function arrangeBars() {
  if (onPhone.matches) $('bottom').append($('tools'), $('send'))
  else {
    $('top').firstElementChild.after($('tools'))
    $('top').lastElementChild.append($('send'))
  }
  render()
}

// The page server

function connect() {
  let events
  let heard = 0
  const open = () => {
    if (document.hidden) return
    events?.close()
    heard = Date.now()
    const query = new URLSearchParams({ app, ...(ideaName && { idea: ideaName }) })
    const checkout = new URLSearchParams(location.search).get('checkout')
    if (checkout) query.set('checkout', checkout)
    events = new EventSource(`/-/events?${query}`)
    events.onmessage = ({ data }) => {
      heard = Date.now()
      connected = true
      receive(JSON.parse(data))
    }
    events.addEventListener('beat', () => {
      heard = Date.now()
      if (!connected) { connected = true; render() }
    })
    events.addEventListener('tool', ({ data }) => {
      heard = Date.now()
      if (toolFingerprint && toolFingerprint !== data) reloadSoon()
      toolFingerprint ??= data
    })
    events.onerror = () => {
      connected = false
      setTimeout(() => { if (!connected && !document.hidden) renderBars() }, 1500)
    }
  }
  open()
  // A phone that slept has a connection that seems open and isn't
  const check = () => { if (!document.hidden && Date.now() - heard > 12000) { connected = false; open(); renderBars() } }
  setInterval(check, 4000)
  // A browser opens no more than six connections at once for all tabs together, and Send needs one.
  // So only tabs that are looked at stay connected.
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) events?.close()
    else open()
  })
}

/** Gets the new build of this page, but not while somebody is drawing or typing. */
function reloadSoon() {
  const busy = document.activeElement?.matches('textarea') || document.querySelector('.drawing:active')
  if (busy) setTimeout(reloadSoon, 1000)
  else draft.saved().then(() => location.reload())
}

function receive(next) {
  const before = state
  state = next
  for (const round of state.rounds) {
    round.notes.forEach((note, index) => {
      note.number = index + 1
      note.id = `${round.number}.${note.number}`
    })
  }
  if (!before) {
    here.layout ??= fitsBeside() ? 'beside' : state.versions[0].name
    render()
    draft.load().then(render, () => toast('This browser keeps nothing, so a reload would lose your marks.'))
    return
  }
  render()
  const answersBefore = new Map(before.rounds.flatMap(({ notes }) => notes.map((n) => [n.id, n.answer?.at])))
  const news = state.rounds.flatMap(({ notes }) => notes)
    .filter((note) => note.answer && note.answer.at !== answersBefore.get(note.id))
  const said = news.findLast((note) => note.answer.state !== 'working')
  if (said && $('notes').hidden) {
    toast(`Note ${said.number}: ${said.answer.text || 'done'}`)
  }
}

async function showIdeas() {
  const ideas = await (await fetch('/-/ideas')).json()
  document.body.replaceChildren(h('main', { id: 'ideas' }, h('h1', {}, 'Ideas'),
    ...ideas.map(({ app, idea, versions }) => h('a', { href: `/${app}/${idea}` },
      idea, h('span', {}, `${app} · ${versions.join(' ')}`))),
    ideas.length ? '' : h('p', {}, 'There are none yet.')))
}

if (!app) {
  showIdeas()
} else {
  document.title = ideaName ? `${ideaName} · ${app}` : `${app} sketch`
  $('where').firstElementChild.textContent = ideaName ?? app
  $('where').lastElementChild.textContent = ideaName ? app : 'current sketch'
  listen()
  arrangeBars()
  connect()
  setInterval(renderBars, 30000) // "3 min ago"
}
