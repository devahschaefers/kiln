// Freezing what is on screen: a sketch's document as it is at this moment, as HTML without scripts,
// with what HTML doesn't say (what is hovered, typed, scrolled, open or halfway an animation) kept
// in attributes. `showFrozen` puts it back, in the page and in the program that takes the picture.

const MOMENTARY = ['hover', 'focus-visible', 'focus-within', 'focus', 'active']
const MOMENTARY_IN_CSS = /:(hover|focus-visible|focus-within|focus|active)(?![\w-])/g

export function freeze(doc) {
  const root = doc.documentElement
  const copy = root.cloneNode(true)
  const originals = [root, ...root.querySelectorAll('*')]
  const copies = [copy, ...copy.querySelectorAll('*')]
  const copyOf = new Map(originals.map((original, index) => [original, copies[index]]))

  for (const name of MOMENTARY) {
    for (const element of doc.querySelectorAll(`:${name}`)) {
      copyOf.get(element)?.setAttribute(`data-frozen-${name}`, '')
    }
  }
  const stills = freezeAnimations(doc, copyOf)
  for (const [original, twin] of copyOf) freezeElement(original, twin)
  for (const twin of copies) removeWhatActs(twin)

  const style = doc.createElement('style')
  style.textContent = [
    ...[...(doc.adoptedStyleSheets ?? [])].map(cssOf),
    '*, *::before, *::after { animation: none !important; transition: none !important; ' +
      'caret-color: transparent !important; scroll-behavior: auto !important }',
    ...stills,
  ].join('\n').replace(MOMENTARY_IN_CSS, '[data-frozen-$1]')
  ;(copy.querySelector('head') ?? copy).append(style)
  return withoutHost(copy.outerHTML)
}

/** Addresses of a sketch's files without the host. The program that takes the picture opens them by
    another one than the owner, who may look back by a third. */
function withoutHost(html) {
  return html.replace(/https?:\/\/[^/\s"'()<>]+(?=\/-\/edition\/)/g, '')
}

function freezeElement(original, twin) {
  if (original.scrollTop || original.scrollLeft) {
    twin.setAttribute('data-frozen-scroll', `${original.scrollLeft} ${original.scrollTop}`)
  }
  switch (original.localName) {
    case 'input':
      if (original.type === 'checkbox' || original.type === 'radio') {
        twin.toggleAttribute('checked', original.checked)
        if (original.indeterminate) twin.setAttribute('data-frozen-indeterminate', '')
      } else if (original.type !== 'file') {
        twin.setAttribute('value', original.value)
      }
      break
    case 'textarea':
      twin.textContent = original.value
      break
    case 'option':
      twin.toggleAttribute('selected', original.selected)
      break
    case 'canvas': {
      const image = original.ownerDocument.createElement('img')
      for (const { name, value } of original.attributes) image.setAttribute(name, value)
      try {
        image.src = original.toDataURL()
      } catch {
        return
      }
      twin.replaceWith(image)
      break
    }
    case 'style':
      // Rules a script added are not in the text
      if (!original.textContent.trim() && original.sheet) twin.textContent = cssOf(original.sheet)
      twin.textContent = twin.textContent.replace(MOMENTARY_IN_CSS, '[data-frozen-$1]')
      break
    case 'link':
      if (original.rel !== 'stylesheet') break
      if (original.disabled) twin.remove()
      else {
        const href = original.getAttribute('href')
        twin.setAttribute('href', href + (href.includes('?') ? '&' : '?') + 'frozen')
      }
      break
    case 'dialog':
      if (matches(original, ':modal')) twin.setAttribute('data-frozen-modal', '')
      break
  }
  if (original.hasAttribute('popover') && matches(original, ':popover-open')) {
    twin.setAttribute('data-frozen-popover', '')
  }
}

// An animation would start again in the copy, and one that has ended may be all that shows an
// element. So what each animates is written down as it is now.
function freezeAnimations(doc, copyOf) {
  const rules = []
  for (const animation of doc.getAnimations?.() ?? []) {
    const { target, pseudoElement } = animation.effect ?? {}
    const twin = copyOf.get(target)
    if (!twin) continue
    const now = target.ownerDocument.defaultView.getComputedStyle(target, pseudoElement)
    const names = new Set()
    for (const keyframe of animation.effect.getKeyframes()) {
      for (const name of Object.keys(keyframe)) {
        if (!['offset', 'computedOffset', 'easing', 'composite'].includes(name)) names.add(name)
      }
    }
    const values = [...names].map((name) => {
      const inCss = name === 'cssFloat' ? 'float'
        : name.startsWith('--') ? name
        : name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`)
      return `${inCss}: ${now.getPropertyValue(inCss)} !important`
    })
    if (!twin.hasAttribute('data-frozen-still')) {
      twin.setAttribute('data-frozen-still', String(rules.length))
    }
    const number = twin.getAttribute('data-frozen-still')
    rules.push(`[data-frozen-still="${number}"]${pseudoElement ?? ''} { ${values.join('; ')} }`)
  }
  return rules
}

function removeWhatActs(twin) {
  if (['script', 'noscript', 'base'].includes(twin.localName) ||
      (twin.localName === 'meta' && twin.httpEquiv)) {
    twin.remove()
    return
  }
  for (const name of twin.getAttributeNames()) {
    if (name.startsWith('on') || name === 'autofocus' || name === 'loading') {
      twin.removeAttribute(name)
    }
  }
}

function cssOf(sheet) {
  return [...sheet.cssRules].map((rule) => rule.cssText).join('\n')
}

function matches(element, selector) {
  try {
    return element.matches(selector)
  } catch {
    return false // a browser that doesn't know the selector doesn't have the thing either
  }
}

/** Shows frozen HTML in `frame`, whose address is `frozenFrameAddress`. Resolves once it is all there. */
export async function showFrozen(frame, html) {
  const doc = frame.contentDocument
  const root = doc.adoptNode(new DOMParser().parseFromString(withoutHost(html), 'text/html').documentElement)
  doc.replaceChild(root, doc.documentElement)
  // Looked at rather than listened for: Safari tells nobody of a load in a document without scripts
  const links = [...doc.querySelectorAll('link[rel=stylesheet]')]
  await until(() => links.every((link) => link.sheet), 2500)
  await contentLoaded(doc)
  for (const element of doc.querySelectorAll('[data-frozen-modal]')) {
    element.removeAttribute('open')
    element.showModal()
  }
  for (const element of doc.querySelectorAll('[data-frozen-popover]')) element.showPopover()
  for (const element of doc.querySelectorAll('[data-frozen-indeterminate]')) element.indeterminate = true
  for (const element of doc.querySelectorAll('[data-frozen-scroll]')) {
    const [left, top] = element.getAttribute('data-frozen-scroll').split(' ').map(Number)
    element.scrollLeft = left
    element.scrollTop = top
  }
}

/** Frozen HTML, scrolled as `scrolled` says: `[selector, left, top]` of each element that is. */
export function withScroll(html, scrolled) {
  const doc = new DOMParser().parseFromString(html, 'text/html')
  for (const element of doc.querySelectorAll('[data-frozen-scroll]')) {
    element.removeAttribute('data-frozen-scroll')
  }
  for (const [selector, left, top] of scrolled) {
    doc.querySelector(selector)?.setAttribute('data-frozen-scroll', `${left} ${top}`)
  }
  return doc.documentElement.outerHTML
}

export function frozenFrameAddress(edition, view) {
  return `/-/edition/${edition}/.frozen${view}`
}

/** Resolves once fonts and pictures are there, or after a moment without them. */
export async function contentLoaded(doc) {
  const inCss = [...picturesInCss(doc)].map((address) => {
    const image = new Image()
    image.src = address
    return image
  })
  await until(() => [...doc.images, ...inCss].every((image) => image.complete), 2500)
  await until(() => doc.fonts?.status !== 'loading', 2500)
}

const PICTURED = ['background-image', 'mask-image', '-webkit-mask-image', 'border-image-source',
  'list-style-image', 'content']

/** The addresses of icons and other pictures that only the style names. */
function picturesInCss(doc) {
  const found = new Set()
  for (const element of doc.querySelectorAll('body, body *')) {
    for (const part of [null, '::before', '::after']) {
      const style = doc.defaultView.getComputedStyle(element, part)
      for (const name of PICTURED) {
        const value = style.getPropertyValue(name)
        if (!value.includes('url(')) continue
        for (const [, address] of value.matchAll(/url\("([^"]+)"\)/g)) {
          if (!address.startsWith('data:')) found.add(address)
        }
      }
    }
  }
  return found
}

async function until(condition, milliseconds) {
  const end = performance.now() + milliseconds
  while (!condition() && performance.now() < end) await new Promise((later) => setTimeout(later, 8))
}

export function atMost(milliseconds, promise) {
  return Promise.race([promise, new Promise((done) => setTimeout(done, milliseconds))])
}
