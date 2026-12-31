// The list of notes: those not sent yet, and those of each round with what the agent answered.

const KINDS = { pen: 'Drawing', arrow: 'Arrow', box: 'Box', circle: 'Circle', pin: 'Note' }
const SVG = 'http://www.w3.org/2000/svg'

export function drawNotesPanel(list, shown) {
  // What is being typed here stays
  const typing = list.contains(document.activeElement) && document.activeElement.matches('textarea')
  if (typing) return
  const { scrollTop } = list
  const { state, draft } = shown
  list.replaceChildren(...[
    draftNotes(shown),
    ...[...state.rounds].reverse().map((round) => roundNotes(round, shown)),
    state.rounds.length || draft.count ? ''
      : h('p', { class: 'nothing', style: 'padding: 24px 20px' },
        'Press “Mark up” to draw on the sketch. Your notes and what becomes of them show here.'),
    shown.onPick ? h('button', { class: 'wide quiet', onclick: shown.onPick },
      state.picked === shown.versionShown ? `Version ${shown.versionShown} is picked`
        : `Pick version ${shown.versionShown}`) : '',
  ].flat())
  list.scrollTop = scrollTop
}

function draftNotes({ state, draft, sending, onDraftNote, onSend }) {
  if (!draft.count) return []
  const notes = draft.marked.flatMap((screen) => screen.notes.map((note) =>
    row(note, { place: placeOf(screen, state), onclick: () => onDraftNote(screen, note) })))
  return [
    h('h2', {}, 'Not sent yet'),
    ...notes,
    h('button', { class: 'primary', onclick: onSend, disabled: sending },
      `Send ${draft.count}`),
  ]
}

function roundNotes(round, shown) {
  const { state, draft, isAnswered, onNote, onReply } = shown
  const heading = h('h2', {}, `Round ${round.number}`, h('span', {}, when(round.sentAt)))
  const picked = round.picked &&
    row({ number: '✓', text: `Picked version ${round.picked}`, elements: [] }, {
      state: stateOf({}, round), done: true, onclick: () => onNote(round, {}),
    })
  const notes = round.notes.flatMap((note) => {
    const screen = round.screens[note.screen - 1]
    const drawn = row(note, {
      place: screen ? placeOf(screen, state) : `Reply to ${note.to}`,
      state: stateOf(note, round),
      done: note.answer?.state === 'done',
      onclick: screen ? () => onNote(round, note) : null,
    })
    if (note.answer?.state !== 'question') return [drawn]
    const reply = draft.replies.find((one) => one.to === note.id)
    if (!reply && isAnswered(note)) return [drawn]
    const field = h('textarea', {
      class: 'reply', rows: 1, placeholder: 'Reply, then press Send', 'aria-label': 'Reply',
    })
    field.value = reply?.text ?? ''
    field.addEventListener('input', () => onReply(note.id, field.value))
    return [drawn, field]
  })
  return [heading, picked || '', ...notes]
}

function row(note, { place = '', state = '', done = false, onclick }) {
  const about = note.elements?.find((element) => element.name)?.name
  const kind = KINDS[note.kind]
  return h(onclick ? 'button' : 'div', { class: 'row', onclick },
    h('span', { class: `number${done ? ' done' : ''}` }, note.number),
    h('div', {},
      h('div', {}, note.text || (about ? `${kind} on ${about}` : kind ?? '')),
      place ? h('div', { class: 'about' }, [place, note.text && about].filter(Boolean).join(' · ')) : '',
      state))
}

function stateOf({ answer }, round) {
  if (answer?.state === 'question') return h('div', { class: 'question' }, answer.text)
  if (answer?.state === 'done') {
    return h('div', { class: 'state' }, check(), answer.text || 'Done')
  }
  if (answer?.state === 'working') return h('div', { class: 'state' }, answer.text || 'Working on it')
  return h('div', { class: 'state' }, round.delivered ? 'Sent, the agent has it' : 'Sent, not read yet')
}

function placeOf(screen, { versions }) {
  return [versions.length > 1 && screen.version, screen.viewName].filter(Boolean).join(' · ')
}

function when(at) {
  const date = new Date(at * 1000)
  const isToday = date.toDateString() === new Date().toDateString()
  return isToday
    ? date.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
    : date.toLocaleDateString([], { day: 'numeric', month: 'short' })
}

function check() {
  const svg = document.createElementNS(SVG, 'svg')
  svg.setAttribute('class', 'tiny')
  svg.innerHTML = '<use href="#icon-check"/>'
  return svg
}

/** Makes an element. Text is only ever added as text. */
export function h(name, attributes = {}, ...children) {
  const element = document.createElement(name)
  for (const [key, value] of Object.entries(attributes)) {
    if (key === 'onclick') element.onclick = value
    else if (typeof value === 'boolean' && !key.startsWith('aria-')) element.toggleAttribute(key, value)
    else if (value !== undefined && value !== null && value !== '') element.setAttribute(key, value)
  }
  element.append(...children.filter((child) => child !== ''))
  return element
}
