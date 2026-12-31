// The page: the versions of an idea, marking them up, and what became of each note.

import { Draft } from './draft.js'
import { FrozenScreen } from './frozen-screen.js'
import { LiveSketch, carryOver } from './live-sketch.js'
import { drawNotesPanel, h } from './notes-panel.js'

const $ = (id) => document.getElementById(id)
const [app, ideaName] = location.pathname.split('/').filter(Boolean)
const onPhone = matchMedia('(max-width: 760px)')
const LEAST_WIDTH_BESIDE = 420

let state = null // what the page server told last
let connected = false
let toolFingerprint = null

const remembered = `sketch ${app}/${ideaName ?? ''}`
const here = { // what a reload comes back to
  layout: null, // a version, or 'beside'
  doing: 'using',
  views: {},
  drawnOn: {}, // version -> id of the screen in the draft that covers it
  ...JSON.parse(sessionStorage.getItem(remembered) ?? '{}'),
}
let doing = 'using' // or 'marking' (up), or 'looking' (back at a round)
let tool = localStorage.getItem('sketch tool') ?? 'pen'
let selected = null // the note whose words are open
let sending = false
let lookBack = null

const panes = new Map() // version -> Pane
const seenEditions = JSON.parse(localStorage.getItem(`${remembered} seen`) ?? '{}')
const draft = new Draft(`${app}/${ideaName}`, () => render())

function remember() {
  here.doing = doing === 'looking' ? 'using' : doing
  sessionStorage.setItem(remembered, JSON.stringify(here))
}

// Versions

class Pane {
  constructor(name) {
    this.name = name
    this.frozen = null
    this.edition = null
    this.window = h('div', { class: 'window' })
    this.title = h('span', { class: 'title' })
    this.news = h('span', { class: 'news' }, 'Updated')
    this.problem = h('span', { class: 'problem' })
    this.pick = h('button', { onclick: () => askToPick(name) })
    this.element = h('section', { class: 'pane' },
      h('header', {}, h('b', {}, name === 'current' ? '' : name), this.title, this.news,
        this.problem, ideaName ? this.pick : ''),
      this.window)
    this.live = new LiveSketch(this.window, {
      view: here.views[name] ?? '',
      onKey: onKeyInSketch,
      onViewChange: (view) => {
        here.views[name] = view
        remember()
        renderBars()
      },
    })
    $('stage').append(this.element)
  }

  update(version) {
    this.title.textContent = version.title
    this.problem.textContent = version.problem ?? ''
    const picked = state.picked === this.name
    this.pick.textContent = picked ? 'Picked' : 'Pick this one'
    this.pick.classList.toggle('picked', picked)
    if (version.edition && version.edition !== this.edition) {
      const isFirst = this.edition === null
      this.edition = version.edition
      this.live.show(version.edition).then((shown) => {
        if (!shown) return
        if (!isFirst) this.#announce()
        render()
        document.dispatchEvent(new CustomEvent('sketch-shown'))
      })
    }
  }

  #announce() {
    this.news.textContent = this.frozen ? 'A newer one is behind this' : 'Updated'
    this.news.classList.add('fresh')
    clearTimeout(this.calming)
    this.calming = setTimeout(() => this.news.classList.remove('fresh'), this.frozen ? 1e8 : 1800)
  }

  get isShown() {
    return !this.element.classList.contains('away')
  }

  cover(screen) {
    this.uncover()
    this.frozen = new FrozenScreen(this.window, screen, { pen, onSelect: select })
    here.drawnOn[this.name] = screen.id
  }

  uncover() {
    this.frozen?.remove()
    this.frozen = null
    this.news.classList.remove('fresh')
    delete here.drawnOn[this.name]
  }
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
  if (doing === 'using' && before.length === 1 && layout !== 'beside' && before[0] !== version) {
    // To compare them one looks at the same view of each
    panes.get(version).live.go(panes.get(before[0]).live.view)
  }
  if (doing === 'marking') {
    select(null)
    render()
    coverShown()
  }
  remember()
  render()
}

function shownPanes() {
  return shownVersions().map((name) => panes.get(name))
}

// Marking up

const pen = {
  kind: () => tool,
  edit: (change) => draft.edit(change),
  made: (note, frozen) => {
    if (note.kind === 'pin') select(note, frozen, { type: true })
    else if (note.kind !== 'pen') select(note, frozen, { type: !isTouch() })
  },
}

let frozenOnPress = null

/** Freezes what is on screen now, before the press on a button closes a menu in the sketch. */
function freezeShown() {
  const look = {
    dark: matchMedia('(prefers-color-scheme: dark)').matches,
    touch: isTouch(),
    scrollbars: scrollbarWidth() > 0,
  }
  return new Map(shownPanes().filter((pane) => pane.live.ready && !pane.frozen).map((pane) => {
    const frozen = pane.live.freeze()
    return [pane, {
      ...frozen, ...look, version: pane.name, viewName: viewNameOf(pane.name, frozen.view),
    }]
  }))
}

function startMarking(frozen = freezeShown()) {
  if (doing === 'marking' || !ideaName) return
  if (doing === 'looking') stopLooking()
  doing = 'marking'
  closeMenu()
  $('toast').hidden = true
  for (const [pane, screen] of frozen) pane.cover(draft.add(screen))
  remember()
  render()
}

/** Freezes versions that came into view after marking up began. */
function coverShown() {
  for (const [pane, screen] of freezeShown()) pane.cover(draft.add(screen))
  remember()
}

function stopMarking() {
  if (doing !== 'marking') return
  select(null)
  doing = 'using'
  for (const pane of panes.values()) pane.uncover()
  remember()
  render()
}

/** Goes back to a note that isn't sent yet. */
function showInDraft(screen, note) {
  stopLooking()
  here.layout = shownVersions().includes(screen.version) ? here.layout : screen.version
  doing = 'marking'
  render()
  const pane = panes.get(screen.version)
  if (pane.frozen?.screen !== screen) pane.cover(screen)
  coverShown()
  render()
  if (onPhone.matches) toggleNotes(false)
  select(note, pane.frozen)
}

async function restoreMarking() {
  await draft.load().catch(() => toast('This browser keeps nothing, so a reload would lose your marks.'))
  if (here.doing !== 'marking' || !ideaName) return
  const drawnOn = { ...here.drawnOn }
  doing = 'marking'
  render()
  for (const pane of panes.values()) {
    const screen = draft.screens.find((one) => one.id === drawnOn[pane.name])
    if (screen) pane.cover(screen)
  }
  render()
  // A version without marks is simply frozen again
  const cover = () => { if (doing === 'marking') { coverShown(); render() } }
  document.addEventListener('sketch-shown', cover)
  cover()
}

// The words of a note

function select(note, frozen = null, { type = false } = {}) {
  if (selected && selected.note !== note) {
    const { note: left, frozen: { screen } } = selected
    selected = null
    if (left.kind === 'pin' && !left.text.trim() && screen.notes?.includes(left)) {
      draft.edit(() => { screen.notes = screen.notes.filter((one) => one !== left) })
    }
  }
  selected = note && { note, frozen }
  const editor = $('editor')
  const field = editor.querySelector('textarea')
  // Beside the list, which says the same, the words would only cover the drawing
  const says = note && (doing === 'marking' || note.text || note.answer?.text)
  editor.hidden = !says || (doing === 'looking' && !$('notes').hidden)
  editor.querySelector('p')?.remove()
  if (note) {
    const reading = doing === 'looking'
    editor.classList.toggle('reading', reading)
    if (reading) {
      const { text, answer } = note
      editor.append(h('p', {}, text, text && answer?.text ? h('br') : '',
        answer?.text ? h('span', { style: 'color: var(--soft)' }, answer.text) : ''))
    } else {
      field.value = note.text
      fitField(field)
    }
    placeEditor()
    if (type) field.focus()
  } else if (editor.contains(document.activeElement)) {
    field.blur()
  }
  renderDrawings()
}

function placeEditor() {
  if (!selected) return
  const editor = $('editor')
  const { x, y } = selected.frozen.placeOf(selected.note)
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
  if (!selected || doing !== 'marking') return
  const { note, frozen: { screen } } = selected
  selected = null
  draft.edit(() => { screen.notes = screen.notes.filter((one) => one !== note) })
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
  const screens = draft.marked.map(({ id, notes, ...screen }) => ({
    ...screen,
    notes: notes.map(({ number, ...note }) => note),
  }))
  const feedback = {
    app, idea: ideaName, sendId: draft.sendId, picked, shown, screens, replies: draft.replies,
  }
  try {
    const answer = await fetch('/-/send', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(feedback),
    })
    if (!answer.ok) throw new Error(await answer.text())
    draft.clear()
    stopMarking()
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

class LookBack {
  constructor(round, index) {
    this.round = round
    this.index = index // of the screen; null for a round without a drawing
    this.now = false
    const screen = round.screens[index]
    this.version = screen?.version ?? round.picked
    this.window = h('div', { class: 'window' })
    this.element = h('div', { id: 'look-back' }, this.window)
    $('stage').append(this.element)
    this.live = new LiveSketch(this.window, { view: screen?.view ?? '', onKey: onKeyInSketch })
    if (screen) {
      this.live.setSize(screen)
      this.ready = this.#showScreen(screen)
    } else {
      this.live.show(round.files[round.pickedFiles])
    }
  }

  async #showScreen(screen) {
    const path = [app, ideaName, this.round.number, this.index + 1].join('/')
    const html = await (await fetch(`/-/frozen/${path}`)).text()
    if (!this.element.isConnected) return
    this.frozen = new FrozenScreen(this.window, { ...screen, html }, { onSelect: select })
    renderDrawings()
    await Promise.all([this.frozen.shown, this.update()])
    if (this.live.ready) carryOver(this.frozen.frame.contentDocument, this.live.document)
  }

  /** Follows the newest edition, which "Now" shows. */
  update() {
    if (this.index === null) return
    const edition = state.versions.find(({ name }) => name === this.version)?.edition
    return edition && this.live.show(edition)
  }

  flip(now = !this.now) {
    if (this.index === null) return
    select(null)
    this.now = now
    this.window.classList.toggle('now', now)
    render()
  }

  remove() {
    this.live.remove()
    this.frozen?.remove()
    this.element.remove()
  }
}

async function lookBackAt(round, screenNumber, note = null) {
  stopMarking()
  const index = screenNumber ? screenNumber - 1 : round.screens.length ? 0 : null
  if (index === null && !round.picked) return
  if (lookBack?.round.number !== round.number || lookBack.index !== index) {
    stopLooking()
    lookBack = new LookBack(round, index)
  }
  doing = 'looking'
  lookBack.flip(false)
  if (onPhone.matches) toggleNotes(false)
  render()
  const at = lookBack
  await at.ready
  if (note && lookBack === at) select(at.round.notes.find((one) => one.number === note.number), at.frozen)
}

function stopLooking() {
  if (!lookBack) return
  select(null)
  lookBack.remove()
  lookBack = null
  doing = 'using'
  render()
}

// Showing all that

function render() {
  if (!state) return
  for (const version of state.versions) {
    if (!panes.has(version.name)) panes.set(version.name, new Pane(version.name))
  }
  const shown = shownVersions()
  for (const version of state.versions) {
    const pane = panes.get(version.name)
    pane.element.classList.toggle('away', !shown.includes(version.name))
    pane.update(version)
    if (shown.includes(version.name)) seenEditions[version.name] = version.edition
  }
  localStorage.setItem(`${remembered} seen`, JSON.stringify(seenEditions))
  if (lookBack) {
    lookBack.round = state.rounds.find(({ number }) => number === lookBack.round.number)
    lookBack.update()
  }
  renderBars()
  renderDrawings()
  if (!$('notes').hidden) renderNotes()
}

function renderDrawings() {
  let number = 0
  for (const screen of draft.marked) for (const note of screen.notes) note.number = ++number
  for (const { frozen } of panes.values()) {
    frozen?.draw(frozen.screen.notes, selected?.note)
  }
  lookBack?.frozen?.draw(
    lookBack.round.notes.filter((note) => note.screen === lookBack.index + 1), selected?.note)
}

function renderBars() {
  if (!state) return
  document.body.dataset.doing = doing
  document.body.toggleAttribute('data-only-look', !ideaName)
  document.body.classList.toggle('has-draft', draft.count > 0)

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

  for (const button of $('mode').children) {
    button.ariaPressed = (button.dataset.mode === 'mark-up') === (doing === 'marking')
  }
  for (const button of $('tools').querySelectorAll('[data-tool]')) {
    button.ariaPressed = button.dataset.tool === tool
  }
  $('undo').disabled = !draft.canUndo
  $('send').disabled = !draft.count || sending
  $('send').textContent = sending ? 'Sending…' : draft.count ? `Send ${draft.count}` : 'Send'

  const agent = agentInWords()
  $('agent').dataset.is = agent.is
  $('agent').title = agent.words
  fill($('agent'), [h('i'), h('span', {}, agent.words)])
  const open = state.rounds.flatMap((round) => round.notes)
    .filter((note) => note.answer?.state !== 'done').length
  $('open-notes').lastElementChild.textContent = open || ''

  if (lookBack) {
    const { round, index, version, now } = lookBack
    const view = round.screens[index]?.viewName
    $('flip').firstElementChild.textContent =
      [`Round ${round.number}`, state.versions.length > 1 && version, view].filter(Boolean).join(' · ')
    $('flip').children[1].hidden = index === null
    for (const button of $('flip').querySelectorAll('[data-flip]')) {
      button.ariaPressed = (button.dataset.flip === 'now') === now
    }
  }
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
    looking: lookBack,
    onDraftNote: showInDraft,
    onNote: (round, note) => lookBackAt(round, note.screen, note),
    onReply: (to, text) => {
      const others = draft.replies.filter((reply) => reply.to !== to)
      draft.replies = text.trim() ? [...others, { to, text }] : others
      draft.changed()
    },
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
      for (const pane of shownPanes()) pane.live.go(path)
    },
  }, name, path === now ? icon('check', 'tiny') : '')))
  const { left, top, bottom } = $('views').getBoundingClientRect()
  $('menu').hidden = false
  const height = $('menu').offsetHeight
  $('menu').style.left = `${left}px`
  $('menu').style.top = `${bottom + 6 + height < innerHeight ? bottom + 6 : top - height - 6}px`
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

function icon(name, size = '') {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  svg.setAttribute('class', size)
  svg.innerHTML = `<use href="#icon-${name}"/>`
  return svg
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
  // The one key that has to work with the pointer in the sketch: it keeps a hover on screen
  if (event.altKey && event.code === 'KeyM') {
    event.preventDefault()
    event.stopImmediatePropagation()
    startMarking()
  } else if (lookBack && event.key === 'Escape') stopLooking()
}

function onKey(event) {
  const typing = event.target.closest?.('textarea, input')
  if (event.altKey && event.code === 'KeyM') {
    event.preventDefault()
    if (doing === 'marking') stopMarking()
    else startMarking()
    return
  }
  if ($('pick').open) return
  if (event.key === 'Escape') {
    if (!$('menu').hidden) closeMenu()
    else if (selected) select(null)
    else if (doing === 'looking') stopLooking()
    else if (!$('notes').hidden) toggleNotes(false)
    else stopMarking()
    return
  }
  const command = event.metaKey || event.ctrlKey
  if (command && event.key === 'Enter' && draft.count) {
    event.preventDefault()
    send()
  }
  if (typing) return
  if (doing === 'looking' && event.key === ' ') {
    event.preventDefault()
    lookBack.flip()
  }
  if (doing !== 'marking') return
  if (command && event.key.toLowerCase() === 'z') {
    event.preventDefault()
    select(null)
    if (event.shiftKey) draft.redo()
    else draft.undo()
  } else if (!command && (event.key === 'Backspace' || event.key === 'Delete')) {
    deleteSelected()
  } else if (!command && !event.altKey) {
    const chosen = { p: 'pen', a: 'arrow', b: 'box', c: 'circle', t: 'pin' }[event.key.toLowerCase()]
    if (chosen) chooseTool(chosen)
  }
}

function chooseTool(chosen) {
  tool = chosen
  localStorage.setItem('sketch tool', tool)
  select(null)
  renderBars()
}

function listen() {
  addEventListener('keydown', onKey)
  for (const bar of [$('top'), $('bottom')]) {
    // A press on a button here takes no focus from the sketch, where a menu may close by that
    bar.addEventListener('mousedown', (event) => event.preventDefault())
  }
  const markUp = $('mode').querySelector('[data-mode=mark-up]')
  markUp.addEventListener('pointerdown', () => {
    frozenOnPress = doing === 'using' && state ? freezeShown() : null
  })
  markUp.addEventListener('click', () => {
    startMarking(frozenOnPress ?? undefined)
    frozenOnPress = null
  })
  $('mode').querySelector('[data-mode=use]').addEventListener('click', stopMarking)
  $('stop-marking').addEventListener('click', stopMarking)
  $('tools').addEventListener('click', (event) => {
    const button = event.target.closest('[data-tool]')
    if (button) chooseTool(button.dataset.tool)
  })
  $('undo').addEventListener('click', () => { select(null); draft.undo() })
  $('send').addEventListener('click', () => send())
  $('views').addEventListener('click', () => $('menu').hidden ? openMenu() : closeMenu())
  $('open-notes').addEventListener('click', () => toggleNotes())
  $('agent').addEventListener('click', () => toggleNotes())
  $('close-notes').addEventListener('click', () => toggleNotes(false))
  $('stop-looking').addEventListener('click', stopLooking)
  $('flip').addEventListener('click', (event) => {
    const button = event.target.closest('[data-flip]')
    if (button) lookBack.flip(button.dataset.flip === 'now')
  })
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
  addEventListener('resize', () => { render(); placeEditor() })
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
  const [top, bottom] = [$('top'), $('bottom')]
  const main = ['views', 'stop-marking', 'tools', 'flip', 'mode', 'send']
  if (onPhone.matches) {
    bottom.append(...main.map($))
  } else {
    $('versions').after($('views'), $('stop-marking'), $('tools'), $('flip'))
    top.append($('agent'), $('open-notes'), $('mode'), $('send'))
  }
  render()
}

// The page server

function connect() {
  let events
  let heard = 0
  const open = () => {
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
      setTimeout(() => { if (!connected) renderBars() }, 1500)
    }
  }
  open()
  // A phone that slept has a connection that seems open and isn't
  const check = () => { if (Date.now() - heard > 12000) { connected = false; open(); renderBars() } }
  setInterval(check, 4000)
  document.addEventListener('visibilitychange', () => { if (!document.hidden) check() })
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
    restoreMarking()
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
