// The draft: the notes that aren't sent yet. They are kept in the browser, with the frozen screens
// they are on, and survive a reload. Tabs that show the same idea share them, note by note: what
// one tab does to a note leaves the others alone.

import { atMost } from './frozen.js'

const STORES = ['drafts', 'screens']

export class Draft {
  #database = null
  #channel
  #syncing = Promise.resolve()
  #isSyncDue = false
  #shared = new Map() // the items as last read or written, in which all tabs agree
  #stored = new Set() // ids of the screens in the database
  #undone = []
  #done = [] // of each step, the items it changed as they were before: Map of key -> item or null

  /** `onChange` is called after each change, also by another tab. */
  constructor(name, onChange) {
    this.name = name
    this.onChange = onChange
    this.screens = [] // those without notes any more are kept for undo
    this.replies = []
    this.#channel = new BroadcastChannel(`sketch ${name}`)
    this.#channel.onmessage = () => this.#sync()
  }

  get marked() {
    return this.screens.filter((screen) => screen.notes.length)
  }

  get count() {
    return this.marked.reduce((sum, screen) => sum + screen.notes.length, 0) + this.replies.length
  }

  get canUndo() {
    return this.#done.length > 0
  }

  load() {
    return this.#sync()
  }

  has(note) {
    return this.screens.some((screen) => screen.notes.includes(note))
  }

  // Changes

  /** Both to be called in `edit`. */
  addScreen(screen) {
    this.screens.push(Object.assign(screen, { id: newId(), notes: [] }))
    return screen
  }

  addNote(screen, note) {
    screen.notes.push(Object.assign(note, { key: newId(), madeAt: Date.now() }))
  }

  remove(note) {
    this.edit(() => {
      for (const screen of this.screens) screen.notes = screen.notes.filter((one) => one !== note)
    })
  }

  /** Changes notes through `change`, as one step that can be undone. */
  edit(change) {
    const before = this.items()
    change()
    const after = this.items()
    const step = new Map()
    for (const key of new Set([...before.keys(), ...after.keys()])) {
      if (!areAlike(before.get(key), after.get(key))) step.set(key, before.get(key) ?? null)
    }
    this.#done.push(step)
    if (this.#done.length > 200) this.#done.shift()
    this.#undone = []
    this.changed()
  }

  /** Removes a note that came to nothing. If making it was the last step, it never was one. */
  withdraw(note) {
    const made = this.#done.at(-1)
    this.remove(note)
    if (made?.get(note.key) === null) this.#done.splice(-2)
    this.changed()
  }

  setReply(to, text) {
    const known = this.replies.find((reply) => reply.to === to)
    if (!text.trim()) this.replies = this.replies.filter((reply) => reply !== known)
    else if (known) known.text = text
    else this.replies.push({ key: newId(), to, text })
    this.changed()
  }

  /** Undoes the last step, and returns the ids of the screens that it changed. */
  undo() {
    return this.#step(this.#done, this.#undone)
  }

  redo() {
    return this.#step(this.#undone, this.#done)
  }

  #step(from, to) {
    const step = from.pop()
    if (!step) return []
    const now = this.items()
    to.push(new Map([...step.keys()].map((key) => [key, now.get(key) ?? null])))
    const changed = [...step].flatMap(([key, item]) => [item?.screen, now.get(key)?.screen]).filter(Boolean)
    for (const [key, item] of step) {
      if (item) now.set(key, item)
      else now.delete(key)
    }
    this.#take(now)
    this.changed()
    return [...new Set(changed)]
  }

  /** Forgets what was sent, but not what was changed since or came after it. `sent` is `items()`
      of the moment it was sent. */
  forget(sent) {
    const now = this.items()
    const gone = [...sent].filter(([key, item]) => areAlike(now.get(key), item)).map(([key]) => key)
    for (const key of gone) now.delete(key)
    this.#take(now)
    this.#dropFromHistory(gone)
    this.changed()
  }

  /** Without its notes no undo leads back to a screen, so it goes too. */
  #dropFromHistory(keys) {
    for (const history of [this.#done, this.#undone]) {
      for (const step of history) for (const key of keys) step.delete(key)
    }
    this.#done = this.#done.filter((step) => step.size)
    this.#undone = this.#undone.filter((step) => step.size)
    const needed = new Set([...this.#done, ...this.#undone]
      .flatMap((step) => [...step.values()].map((item) => item?.screen)))
    this.screens = this.screens.filter(({ id, notes }) => notes.length || needed.has(id))
  }

  /** To be called after changing the words of a note, which is not a step of its own. */
  changed() {
    this.#sync().catch((error) => console.error('The draft could not be kept', error))
    this.onChange()
  }

  // The draft as items, each of which one tab can change without touching the others

  /** A copy of all notes and replies: Map of key -> note with the id of its screen, or reply. */
  items() {
    return new Map([
      ...this.screens.flatMap(({ id, notes }) =>
        notes.map(({ number, ...note }) => [note.key, structuredClone({ ...note, screen: id })])),
      ...this.replies.map((reply) => [`reply to ${reply.to}`, { ...reply }]),
    ])
  }

  /** Makes the draft hold `items`. A note that was here stays the same object, for it may be open. */
  #take(items) {
    const known = new Map(this.screens.flatMap(({ notes }) => notes.map((note) => [note.key, note])))
    const all = [...items.values()]
    for (const screen of this.screens) {
      screen.notes = all.filter((item) => item.screen === screen.id)
        .sort((one, other) => one.madeAt - other.madeAt)
        .map(({ screen: _, ...note }) => Object.assign(known.get(note.key) ?? {}, note))
    }
    this.replies = all.filter((item) => item.to).map((reply) => ({ ...reply }))
  }

  // Keeping it

  /** Brings this tab and the database together, one time after another. */
  #sync() {
    if (this.#isSyncDue) return this.#syncing
    this.#isSyncDue = true
    this.#syncing = this.#syncing.catch(() => {}).then(() => {
      this.#isSyncDue = false
      return this.#syncNow()
    })
    return this.#syncing
  }

  async #syncNow() {
    this.#database ??= openDatabase()
    const database = await atMost(3000, this.#database)
    if (!database) throw new Error('This browser gives no storage')
    const transaction = database.transaction(STORES, 'readwrite')
    const done = new Promise((resolve, reject) => {
      transaction.oncomplete = resolve
      transaction.onerror = transaction.onabort = () => reject(transaction.error)
    })
    const [drafts, screens] = STORES.map((name) => transaction.objectStore(name))
    const { theirs, isOld } = await this.#read(drafts, screens)

    // From here to the end nothing else can happen in this tab
    const mine = this.items()
    const merged = merge(this.#shared, mine, theirs)
    const gone = [...mine.keys()].filter((key) => !merged.has(key))
    const isNews = !areSame(mine, merged)
    if (isNews) this.#take(merged)
    if (gone.length) this.#dropFromHistory(gone)
    for (const { id, notes, ...about } of this.marked) {
      if (this.#stored.has(id)) continue
      screens.put(about, id)
      this.#stored.add(id)
    }
    const needed = new Set([...merged.values()].map((item) => item.screen))
    for (const [, { screen }] of theirs) {
      if (screen && !needed.has(screen) && !this.screens.some(({ id }) => id === screen)) screens.delete(screen)
    }
    this.#shared = merged
    const isWritten = isOld || !areSame(theirs, merged)
    if (isWritten) drafts.put({ items: merged }, this.name)
    await done
    if (isWritten) this.#channel.postMessage('changed')
    if (isNews) this.onChange()
  }

  /** The items in the database. Screens that another tab made are taken in here. */
  async #read(drafts, screens) {
    const stored = await resultOf(drafts.get(this.name))
    const isOld = Array.isArray(stored?.screens)
    const theirs = isOld ? itemsOfOld(stored) : stored?.items ?? new Map()
    const about = new Map(isOld ? stored.screens.map(({ notes, ...screen }) => [screen.id, screen]) : [])
    for (const [key, { screen: id }] of theirs) {
      if (!id || this.screens.some((screen) => screen.id === id)) continue
      const found = await resultOf(screens.get(id))
      if (!found) theirs.delete(key)
      else if (typeof found === 'string') this.screens.push({ ...about.get(id), html: found, notes: [] })
      else {
        this.screens.push({ ...found, id, notes: [] })
        this.#stored.add(id)
      }
    }
    return { theirs, isOld }
  }

  saved() {
    return this.#syncing.catch(() => {})
  }
}

/** What two tabs have made of what they `shared`: each item as the one that changed it has it. */
function merge(shared, mine, theirs) {
  const merged = new Map()
  for (const key of new Set([...theirs.keys(), ...mine.keys()])) {
    const isMine = !areAlike(shared.get(key), mine.get(key))
    const item = isMine ? mine.get(key) : theirs.get(key)
    if (item) merged.set(key, item)
  }
  return merged
}

function areAlike(one, other) {
  const inWords = (item) => item && JSON.stringify(Object.entries(item).sort(([a], [b]) => a < b ? -1 : 1))
  return inWords(one) === inWords(other)
}

function areSame(items, others) {
  return items.size === others.size && [...items].every(([key, item]) => areAlike(item, others.get(key)))
}

/** The items of a draft that an earlier build of this page kept. */
function itemsOfOld({ screens, replies }) {
  return new Map([
    ...screens.flatMap(({ id, notes }) => notes.map(({ number, ...note }, index) => {
      const key = newId()
      return [key, { ...note, key, madeAt: index, screen: id }]
    })),
    ...replies.map((reply) => [`reply to ${reply.to}`, { ...reply, key: newId() }]),
  ])
}

function openDatabase() {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open('sketch', 1)
    request.onupgradeneeded = () => {
      for (const store of STORES) request.result.createObjectStore(store)
    }
    request.onsuccess = () => resolve(request.result)
    request.onerror = () => reject(request.error)
  })
}

function resultOf(request) {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result)
    request.onerror = () => reject(request.error)
  })
}

// crypto.randomUUID is only there over https
export function newId() {
  const bytes = crypto.getRandomValues(new Uint8Array(12))
  return [...bytes].map((byte) => byte.toString(16).padStart(2, '0')).join('')
}
