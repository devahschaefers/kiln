const names = ['Ada', 'Grace', 'Edsger', 'Barbara', 'Donald', 'Radia', 'Alan', 'Margaret']
const letters = Array.from({ length: 40 }, (_, i) => ({
  from: names[i % names.length], text: `Letter ${i + 1} about nothing in particular, made up for a test`,
}))
const app = document.getElementById('app')

function show() {
  const [, view = 'inbox', number] = location.hash.split('/')
  const bar = (title) => `<header data-name="Toolbar"><h1>${title}</h1>
    <button data-name="Write button" onclick="location.hash = '#/write'">Write</button>
    <button data-name="More button" id="more">More</button></header>`
  if (view === 'letter') {
    const { from, text } = letters[number]
    app.innerHTML = bar(from) + `<article data-name="Letter"><p>${text}</p>
      <button data-name="Archive button" onclick="location.hash = '#/inbox'">Archive</button></article>`
  } else if (view === 'write') {
    app.innerHTML = bar('Write') + `<form data-name="Letter form">
      <input data-name="Subject field" placeholder="Subject">
      <textarea data-name="Body field" rows="6" placeholder="Dear…"></textarea></form>`
  } else {
    app.innerHTML = bar('Inbox') + `<ul class="letters" data-name="Letter list">${letters.map((l, i) =>
      `<li data-name="Letter row" onclick="location.hash = '#/letter/${i}'"><b>${l.from}</b><span>${l.text}</span></li>`).join('')}</ul>`
  }
  document.getElementById('more').onclick = () => {
    const menu = document.createElement('div')
    menu.className = 'menu'
    menu.dataset.name = 'More menu'
    menu.innerHTML = '<button>Mark all as read</button><button>Settings</button>'
    app.append(menu)
  }
}
// As many menus do, this one closes when the window loses the focus
addEventListener('blur', () => document.querySelector('.menu')?.remove())
addEventListener('hashchange', show)
show()
