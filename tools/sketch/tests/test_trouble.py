"""What must not lose or spoil a note: a broken connection, two tabs, another address, odd sketches."""

import re
import unittest
from base64 import b64encode

from visitor import PageTest

SEND = "document.getElementById('send').textContent"


class TroubleTest(PageTest):
    def pin(self, visitor, at, words):
        visitor.choose("pin")
        visitor.draw(at)
        visitor.type(words)
        visitor.key("Enter")

    def notes(self):
        return [[note["text"] for note in r["notes"]] for r in self.state()["rounds"]]

    def colours(self, visitor, points, picture=None):
        """The colours at points of a picture, or of the page."""
        data = b64encode(picture or visitor.picture()).decode()
        return visitor.run("""(async () => { const image = new Image()
          image.src = 'data:image/png;base64,%s'; await image.decode()
          const canvas = new OffscreenCanvas(image.width, image.height).getContext('2d')
          canvas.drawImage(image, 0, 0)
          return %s.map(([x, y]) => [...canvas.getImageData(x, y, 1, 1).data].slice(0, 3)) })()"""
                           % (data, [list(point) for point in points]))

    def test_icons_show_whichever_address_the_page_was_opened_by(self):
        """A script of the sketch may give its icons full addresses, with the host in them."""
        (self.version / "icon.svg").write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><path d="M0 0h1v1H0z" fill="#00f"/></svg>')
        (self.version / "index.html").write_text("""<!doctype html><title>x</title><style>
          body { margin: 0 } body * { position: absolute; top: 0; width: 100px; height: 100px }</style>
          <img id=one><div id=two style="left: 100px"></div><div id=three style="left: 200px"></div>
          <div id=four style="left: 300px"></div><script>
            const icon = new URL('icon.svg', document.baseURI).href
            one.src = icon
            two.style.background = `url("${icon}")`
            document.head.append(Object.assign(document.createElement('style'),
              { textContent: `#three { background: url(${icon}) }` }))
            const sheet = new CSSStyleSheet(); sheet.replaceSync(`#four { background: url("${icon}") }`)
            document.adoptedStyleSheets = [sheet]
          </script>""")
        elsewhere = self.address.replace("127.0.0.1", "localhost")
        visitor = self.visit(address=elsewhere)
        visitor.wait_for("%s.contentDocument.getElementById('one')" % visitor.frame())
        self.pin(visitor, (700, 400), "Icons?")
        visitor.press("#send")
        words = self.wait_for_feedback()
        frozen = (self.ideas / "post/bigger/rounds/1/frozen/1.html").read_text()
        self.assertNotIn("localhost", frozen)
        with open(re.search(r"Picture.*: (/.*\.png)", words).group(1), "rb") as file:
            drawn = file.read()
        scale = 1 if "window 12" in words else 2
        points = [(x * scale, 50 * scale) for x in (50, 150, 250, 350)]
        self.assertEqual(self.colours(visitor, points, drawn), [[0, 0, 255]] * 4)
        # And looked back at by yet another address
        visitor = self.visit()
        visitor.press("#open-notes")
        visitor.press("#notes-list .row")
        visitor.wait_for("document.querySelector('#look-back iframe.frozen:not(.arriving)')")
        loaded = """(() => { const frozen = document.querySelector('#look-back iframe.frozen').contentDocument
          return frozen.getElementById('one').naturalWidth > 0 &&
            !frozen.documentElement.outerHTML.includes('localhost') })()"""
        self.assertTrue(visitor.run(loaded))

    def lose_the_answer(self, visitor):
        visitor.run("""(() => { const send = window.fetch
          window.fetch = async (...given) => { await send(...given); window.fetch = send
            throw new TypeError('Failed to fetch') } })()""")

    def test_what_is_added_after_a_lost_answer_arrives_too(self):
        visitor = self.visit()
        self.pin(visitor, (400, 300), "First")
        self.lose_the_answer(visitor)
        visitor.press("#send")
        visitor.wait_for("document.getElementById('toast').textContent.includes('try again')")
        self.assertEqual(visitor.run(SEND), "Send 1")
        self.pin(visitor, (400, 500), "Second")
        visitor.press("#send")
        visitor.wait_for(SEND + " == 'Send'")
        self.assertEqual(self.notes(), [["First"], ["Second"]])

    def test_a_pick_after_a_lost_answer_arrives_too(self):
        self.sketch("add-version", "post", "--idea", "bigger")
        visitor = self.visit(1440)
        self.pin(visitor, (400, 300), "First")
        self.lose_the_answer(visitor)
        visitor.press("#send")
        visitor.wait_for("document.getElementById('toast').textContent.includes('try again')")
        visitor.press(".pane:nth-of-type(2) > header button")
        visitor.press("#pick .primary")
        visitor.wait_for(SEND + " == 'Send'")
        self.assertEqual(self.notes(), [["First"], []])
        self.assertEqual(self.state()["picked"], "B")

    def test_what_is_drawn_while_sending_is_kept(self):
        one = self.visit()
        other = self.visit(beside=one)
        self.pin(one, (400, 300), "First")
        other.wait_for(SEND + " == 'Send 1'")
        one.run("""(() => { const send = window.fetch; window.fetch = async (...given) => {
          const answer = await send(...given); await new Promise((go) => { window.arrive = go })
          window.fetch = send; return answer } })()""")
        one.press("#send")
        one.wait_for("window.arrive")
        self.pin(one, (400, 500), "Meanwhile")
        self.pin(other, (600, 500), "In the other tab")
        one.wait_for("document.querySelectorAll('.drawing .badge').length == 3")
        one.run("arrive()")
        for visitor in (one, other):
            visitor.wait_for(SEND + " == 'Send 2'")
        one.press("#send")
        for visitor in (one, other):
            visitor.wait_for(SEND + " == 'Send'")
        self.assertEqual([sorted(notes) for notes in self.notes()], [["First"], ["In the other tab", "Meanwhile"]])

    def test_two_tabs_leave_each_others_notes_alone(self):
        one = self.visit()
        other = self.visit(beside=one)
        one.choose("pin")
        one.draw((400, 300))
        one.type("Make this")
        other.wait_for(SEND + " == 'Send 1'")
        self.pin(other, (400, 500), "Other")
        one.wait_for(SEND + " == 'Send 2'")
        one.type(" much bigger")
        one.key("Enter")
        # Undo takes back what one did oneself
        other.press("#undo")
        for visitor in (one, other):
            visitor.wait_for(SEND + " == 'Send 1'")
        one.reload()
        one.press("#send")
        one.wait_for(SEND + " == 'Send'")
        self.assertEqual(self.notes(), [["Make this much bigger"]])

    def test_many_tabs_leave_room_to_send(self):
        first = self.visit()
        self.pin(first, (400, 300), "Out of many")
        # A tab in the background, which a browser without a window has none of
        hidden = """(() => { Object.defineProperty(document, 'hidden', { get: () => window.isAway })
          window.isAway = %s; document.dispatchEvent(new Event('visibilitychange')) })()"""
        first.run(hidden % "true")
        for _ in range(6):
            self.visit(beside=first).run(hidden % "true")
        first.run("window.isAway = false; document.dispatchEvent(new Event('visibilitychange'))")
        first.press("#send")
        first.wait_for(SEND + " == 'Send'")
        self.assertEqual(self.notes(), [["Out of many"]])
        self.make_green()
        first.wait_for("document.querySelector('.news.fresh')")

    def test_a_link_out_of_the_sketch_leads_back_to_it(self):
        (self.version / "other.html").write_text("<!doctype html><title>Other</title>Somewhere else")
        page = self.version / "index.html"
        page.write_text(page.read_text().replace("</html>", """
          <a id=out href="https://example.com/">out</a> <a id=other href="other.html">other</a>
          <a id=missing href="nothing.html">missing</a></html>"""))
        visitor = self.visit()
        visitor.wait_for("%s.contentDocument?.getElementById('out')" % visitor.frame())
        visitor.in_sketch("sketch.location.hash = '#/letter/3'")
        for link in ("out", "other", "missing"):
            visitor.in_sketch("sketch.document.getElementById('%s').click()" % link)
            visitor.run("new Promise((done) => setTimeout(done, 300))")
            visitor.wait_for("%s?.contentDocument?.querySelector('article')" % visitor.frame())
            self.assertEqual(visitor.in_sketch("sketch.location.hash"), "#/letter/3")
        self.pin(visitor, (400, 300), "Still works")
        self.assertEqual(visitor.run(SEND), "Send 1")

    def test_beside_an_open_menu_one_marks_the_page(self):
        """Not the layer that is there to catch a click beside the menu."""
        page = self.version / "index.html"
        page.write_text(page.read_text().replace("</html>", """<div data-name="Menu backdrop"
          style="position: fixed; inset: 0; background: rgb(0 0 0 / .1)"></div></html>"""))
        visitor = self.visit()
        visitor.wait_for("%s.contentDocument.querySelector('[data-name^=Menu]')" % visitor.frame())
        self.pin(visitor, (400, 300), "This row")
        visitor.choose("mouse")
        self.assertEqual(visitor.run("document.querySelectorAll('.drawing .badge').length"), 1)
        visitor.press("#send")
        words = self.wait_for_feedback()
        self.assertIn('on "Letter row"', words)
        self.assertNotIn("backdrop", words)

    def test_marks_on_a_version_that_is_gone_can_be_seen_and_sent(self):
        self.sketch("add-version", "post", "--idea", "bigger")
        visitor = self.visit(1440)
        self.pin(visitor, (400, 300), "On A")
        self.pin(visitor, (1000, 300), "On B")
        (self.ideas / "post/bigger/versions/B").rename(self.root / "B")
        visitor.wait_for("!document.querySelector('#versions button')")
        visitor.reload()
        visitor.press("#open-notes")
        visitor.press("#notes-list .row:nth-of-type(2)")
        visitor.wait_for("document.querySelector('#look-back .drawing .badge')")
        visitor.press("#stop-looking")
        visitor.press("#send")
        visitor.wait_for(SEND + " == 'Send'")
        self.assertEqual(self.notes(), [["On A", "On B"]])


if __name__ == "__main__":
    unittest.main()
