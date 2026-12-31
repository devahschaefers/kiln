// The draft: what is marked up and not sent yet. It is kept in the browser, frozen screens and all,
// so that it survives a reload. Tabs that show the same idea share it.

import { atMost } from './frozen.js'

const STORES = ['drafts', 'screens']

export class Draft {
  #database = null
  #channel
  #saving = Promise.resolve()
  #loading = Promise.resolve()
  #undone = []
  #done = []
  #html = new Set() // screens whose HTML is stored

  /** `onChange` is called after each change, also by another tab. */
  constructor(name, onChange) {
    this.name = name
    this.onChange = onChange
    this.screens = [] // all there are; one without notes is not sent
    this.replies = []
    this.sendId = newId()
    this.#channel = new BroadcastChannel(`sketch ${name}`)
    this.#channel.onmessage = () => this.load().then(onChange)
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

  /** Reads what is stored, one time after another. */
  load() {
    this.#loading = this.#loading.catch(() => {}).then(() => this.#read())
    return this.#loading
  }

  async #read() {
    await this.#saving
    const stored = await this.#store('drafts', 'readonly', (drafts) => drafts.get(this.name))
    const known = new Map(this.screens.map((screen) => [screen.id, screen]))
    const screens = []
    for (const screen of stored?.screens ?? []) {
      const html = known.get(screen.id)?.html ??
        await this.#store('screens', 'readonly', (all) => all.get(screen.id))
      if (!html) continue
      this.#html.add(screen.id)
      // The same object as before, which what is on screen holds on to
      screens.push(Object.assign(known.get(screen.id) ?? {}, screen, { html }))
      known.delete(screen.id)
    }
    for (const screen of known.values()) screen.notes = []
    this.screens = [...screens, ...known.values()]
    this.replies = stored?.replies ?? []
    this.sendId = stored?.sendId ?? newId()
  }

  add(screen) {
    this.screens.push(Object.assign(screen, { id: newId(), notes: [] }))
    return screen
  }

  /** Changes notes or replies through `change`, as one step that can be undone. */
  edit(change) {
    this.#done.push(this.#snapshot())
    if (this.#done.length > 200) this.#done.shift()
    this.#undone = []
    change()
    this.changed()
  }

  undo() {
    this.#step(this.#done, this.#undone)
  }

  redo() {
    this.#step(this.#undone, this.#done)
  }

  #step(from, to) {
    if (!from.length) return
    to.push(this.#snapshot())
    const { notes, replies } = from.pop()
    for (const screen of this.screens) screen.notes = notes.get(screen.id) ?? []
    this.replies = replies
    this.changed()
  }

  #snapshot() {
    return structuredClone({
      notes: new Map(this.screens.map(({ id, notes }) => [id, notes])),
      replies: this.replies,
    })
  }

  /** To be called after changing the words of a note, which is not a step of its own. */
  changed() {
    const screens = this.marked.map(({ html, ...screen }) => screen)
    const draft = structuredClone({ screens, replies: this.replies, sendId: this.sendId })
    const unstored = this.marked.filter(({ id }) => !this.#html.has(id))
    for (const { id } of unstored) this.#html.add(id)
    this.#saving = this.#saving.then(async () => {
      for (const { id, html } of unstored) {
        await this.#store('screens', 'readwrite', (all) => all.put(html, id))
      }
      await this.#store('drafts', 'readwrite', (drafts) => drafts.put(draft, this.name))
      this.#channel.postMessage('changed')
    }).catch((error) => console.error('The draft could not be kept', error))
    this.onChange()
  }

  /** Forgets all of it, after it was sent. */
  clear() {
    const stored = [...this.#html]
    this.screens = []
    this.replies = []
    this.sendId = newId()
    this.#done = []
    this.#undone = []
    this.#html.clear()
    this.changed()
    this.#saving = this.#saving.then(async () => {
      for (const id of stored) await this.#store('screens', 'readwrite', (all) => all.delete(id))
    }).catch(() => {})
  }

  saved() {
    return this.#saving
  }

  async #store(name, mode, use) {
    this.#database ??= openDatabase()
    const database = await atMost(3000, this.#database)
    if (!database) throw new Error('This browser gives no storage')
    return new Promise((resolve, reject) => {
      const transaction = database.transaction(name, mode)
      const request = use(transaction.objectStore(name))
      transaction.oncomplete = () => resolve(request.result)
      transaction.onerror = transaction.onabort = () => reject(transaction.error)
    })
  }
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

// crypto.randomUUID is only there over https
export function newId() {
  const bytes = crypto.getRandomValues(new Uint8Array(12))
  return [...bytes].map((byte) => byte.toString(16).padStart(2, '0')).join('')
}
