"""The page in a real browser, from looking at a sketch to seeing it changed."""

import json
import re
import time
import unittest
from base64 import b64encode

from visitor import PageTest

SKETCH = ".pane iframe.sketch"
FROZEN = ".pane iframe.frozen"
STYLE = "sketch.getComputedStyle(sketch.document.querySelector('header')).backgroundColor"
GREEN = "\nheader { background: rgb(0, 128, 0) }\n"


class RoundTest(PageTest):
    """Draw, send, wake the agent, change a file, see it."""

    def test_with_a_mouse(self):
        self.sketch("add-version", "post", "--idea", "bigger", "--title", "Roomier")
        waiting = self.start("wait", "post", "--idea", "bigger")
        visitor = self.visit(1440, 900)
        visitor.wait_for("document.getElementById('agent').textContent == 'The agent is listening'")
        visitor.shot("1-use")

        # An open menu, and what is hovered, are on the frozen screen although pressing the button
        # moves the pointer away, and would take the focus
        visitor.press_in_sketch("#more")
        visitor.wait_for("%s.contentDocument.querySelector('.menu')" % visitor.frame())
        visitor.wait_for("%s.contentDocument.getAnimations().every((one) => one.playState == 'finished')"
                         % visitor.frame())
        visitor.key("m", modifiers=1)
        visitor.wait_for(visitor.frame(kind="frozen"))
        self.assertTrue(visitor.run(
            "%s.contentDocument.querySelector('#more').matches('[data-frozen-hover]')" % visitor.frame(kind="frozen")))
        visitor.press("[data-tool=box]")
        visitor.draw_around(".menu", FROZEN)
        visitor.type("Quieter, please")
        visitor.shot("2-marking")
        visitor.key("Enter")
        visitor.press("[data-tool=arrow]")
        visitor.draw((300, 420), (240, 380), (180, 300))
        visitor.key("Escape")
        visitor.press("[data-tool=pen]")
        for x in (420, 470, 520):  # handwriting is one note
            visitor.draw((x, 600), (x + 15, 640), (x + 30, 600), (x + 40, 640))
        self.assertEqual(visitor.run("document.getElementById('send').textContent"), "Send 3")
        box = visitor.run("(() => { const { x, y, width, height } = document.querySelector('.drawing')"
                          ".getBoundingClientRect(); return { x, y, width, height } })()")
        visitor.run("document.querySelector('.window').style.borderRadius = 0")
        on_screen = visitor.picture(box)

        started = time.monotonic()
        visitor.press("#send")
        words = waiting.communicate(timeout=20)[0]
        print("from Send until `sketch wait` returned: %.2f s" % (time.monotonic() - started))
        self.assertEqual(waiting.returncode, 0, words)
        for part in ("Quieter, please", '"More menu"', "1.3", 'starts at "Letter row"', "view Inbox"):
            self.assertIn(part, words)
        self.assertEqual(words.count("Picture, with"), 1)
        picture = re.search(r"Picture.*: (/.*\.png)", words).group(1)
        with open(picture, "rb") as file:
            drawn = file.read()
        visitor.keep("6-on-screen", on_screen)
        visitor.keep("7-picture-for-the-agent", drawn)
        difference = self.difference(visitor, on_screen, drawn)
        print("from the screen to the agent's picture %.3f %% differs" % (100 * difference))
        self.assertLess(difference, 0.0005)

        # Back in use, clean, and the notes know where they are
        visitor.wait_for("document.body.dataset.doing == 'using' && !document.querySelector('.frozen')")
        visitor.press("#open-notes")
        self.sketch("answer", "post", "--idea", "bigger", "1.1", "done", "Softer shadow, less text")
        self.sketch("answer", "post", "--idea", "bigger", "1.2", "question", "Every row, or only this one?")
        self.sketch("answer", "post", "--idea", "bigger", "1.3", "working")
        visitor.wait_for("document.getElementById('notes').textContent.includes('Working on it')")
        visitor.shot("3-notes")
        self.assertIn("Every row", visitor.run("document.getElementById('notes').textContent"))
        visitor.press(".reply")
        visitor.type("Every row")
        visitor.press("#send")
        self.assertIn("note 1.2: “Every row”", self.wait_for_feedback())

        # Looking back: as it was with the drawing, and as it is now
        self.make_green()
        visitor.wait_for("(() => { const sketch = %s.contentWindow; return %s })() == 'rgb(0, 128, 0)'"
                         % (visitor.frame(), STYLE))
        visitor.press(".row:has(+ .row)")
        visitor.wait_for("document.querySelector('#look-back .drawing .badge')")
        visitor.shot("4-before")
        self.assertIn("Round 1", visitor.run("document.getElementById('flip').textContent"))
        visitor.wait_for("document.querySelector('#look-back iframe.sketch:not(.arriving)')")
        visitor.key(" ", "Space")
        visitor.shot("5-now")
        self.assertEqual(visitor.run("getComputedStyle(document.querySelector('#look-back iframe.sketch')"
                                     ".contentDocument.querySelector('header')).backgroundColor"), "rgb(0, 128, 0)")
        visitor.key("Escape")
        visitor.wait_for("!document.getElementById('look-back')")

    @staticmethod
    def difference(visitor, one, other):
        """The part of two pictures that clearly differs, from 0 to 1."""
        return visitor.run("""(async () => {
          const [one, other] = await Promise.all(%s.map(async (data) => {
            const image = new Image()
            image.src = 'data:image/png;base64,' + data
            await image.decode()
            // Small, as the edges of letters are smoothed in more ways than one
            const [width, height] = [Math.floor(image.width / 4), Math.floor(image.height / 4)]
            const canvas = new OffscreenCanvas(width, height).getContext('2d')
            canvas.imageSmoothingQuality = 'high'
            canvas.drawImage(image, 0, 0, width, height)
            return { width, height, data: canvas.getImageData(0, 0, width, height).data }
          }))
          if (one.width !== other.width || one.height !== other.height) return 1
          let differ = 0
          one.data.forEach((value, at) => { if (Math.abs(value - other.data[at]) > 40) differ++ })
          return differ / one.data.length
        })()""" % json.dumps([b64encode(picture).decode() for picture in (one, other)]))

    def test_with_a_finger(self):
        self.sketch("add-version", "post", "--idea", "bigger", "--title", "Roomier")
        visitor = self.visit(390, 844, touch=True)
        visitor.shot("phone-1-use")
        visitor.press_in_sketch("li:nth-child(3)")
        visitor.wait_for("%s.contentWindow.location.hash == '#/letter/2'" % visitor.frame())
        # The other version comes up at the same view
        visitor.press("#versions button:nth-child(2)")
        visitor.wait_for("%s.contentWindow.location.hash == '#/letter/2'" % visitor.frame("B"))
        visitor.press("#views")
        visitor.shot("phone-2-views")
        visitor.press("#menu button")
        visitor.wait_for("%s.contentWindow.location.hash == '#/inbox'" % visitor.frame("B"))

        visitor.in_sketch("sketch.document.querySelector('.letters').scrollTop = 200", "B")
        started = time.monotonic()
        visitor.press("[data-mode=mark-up]")
        visitor.wait_for(visitor.frame("B", "frozen"))
        self.assertLess(time.monotonic() - started, 1)
        visitor.press("[data-tool=circle]")
        visitor.draw((60, 200), (200, 260), (330, 300))
        self.assertEqual(visitor.run("scrollY + visualViewport.offsetTop + visualViewport.scale"), 1)
        visitor.shot("phone-3-circle")
        visitor.press("[data-tool=pin]")
        visitor.draw((200, 500))
        self.assertEqual(visitor.run("document.activeElement.localName"), "textarea")
        visitor.type("More air between these")
        visitor.shot("phone-4-text")
        visitor.press("#close-editor")
        visitor.press("#send")
        visitor.wait_for("!document.getElementById('toast').hidden")
        self.assertEqual(visitor.run("document.getElementById('toast').textContent"),
                         "Saved, but no agent is listening.")
        visitor.press("#open-notes")
        visitor.shot("phone-5-notes")
        words = self.wait_for_feedback()
        for part in ("Version B", "window 390×", "touch screen", "More air between these", '"Letter row"'):
            self.assertIn(part, words)
        self.assertIn("/pictures/1.png", words)
        visitor.press(".row")
        visitor.wait_for("document.querySelector('#look-back .frozen:not(.arriving)')")
        self.assertEqual(visitor.run("document.querySelector('#look-back .frozen').contentDocument"
                                     ".querySelector('.letters').scrollTop"), 200)
        visitor.shot("phone-6-before")

    def test_dark(self):
        visitor = self.visit(1280, 800, dark=True)
        visitor.press("[data-mode=mark-up]")
        visitor.press("[data-tool=circle]")
        visitor.draw((300, 200), (420, 260), (520, 330))
        visitor.type("Too loud")
        visitor.shot("dark")
        visitor.key("Enter", modifiers=4)
        self.assertIn("dark", self.wait_for_feedback())


class FreezeTest(PageTest):
    def test_what_html_alone_doesnt_say(self):
        """What is typed, checked, drawn, open on top, or styled by a script is on the frozen screen
        and in the picture, and nothing in it runs."""
        (self.version / "index.html").write_text("""<!doctype html><title>x</title>
          <style>body { margin: 0; height: 100vh } canvas { display: block }
            dialog { inset: 0 auto auto 200px; margin: 0; padding: 0; border: 0; width: 100px; height: 100px;
              background: rgb(0, 0, 255) } ::backdrop { background: none }
            [popover] { inset: 0 auto auto 400px; margin: 0; padding: 0; border: 0; width: 100px;
              height: 100px; background: rgb(255, 0, 255) }
            @keyframes in { from { opacity: 0 } to { opacity: 1 } }
            #late { opacity: 0; animation: in .01s forwards; position: absolute; left: 600px; top: 0;
              width: 100px; height: 100px; background: rgb(0, 255, 255) }
            #icon { position: absolute; left: 800px; top: 0; width: 100px; height: 100px;
              background: rgb(0, 128, 0); mask: url(icon.svg) }</style><div id=icon></div>
          <canvas width=100 height=100></canvas><input id=text><input id=check type=checkbox>
          <select><option>one<option>two</select><textarea></textarea><p id=scripted>x</p><div id=late></div>
          <dialog></dialog><div popover></div>
          <script>
            const paint = document.querySelector('canvas').getContext('2d')
            paint.fillStyle = 'rgb(255, 128, 0)'; paint.fillRect(0, 0, 100, 100)
            document.querySelector('#text').value = 'typed'; document.querySelector('#check').checked = true
            document.querySelector('select').value = 'two'; document.querySelector('textarea').value = 'long'
            const sheet = new CSSStyleSheet(); sheet.replaceSync('#scripted { color: rgb(1, 2, 3) }')
            document.adoptedStyleSheets = [sheet]
            document.querySelector('dialog').showModal(); document.querySelector('[popover]').showPopover()
          </script>""")
        (self.version / "icon.svg").write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><path d="M0 0h1v1H0z"/></svg>')
        visitor = self.visit()
        visitor.wait_for("%s.contentDocument.getElementById('icon')" % visitor.frame())
        visitor.press("[data-mode=mark-up]")
        visitor.wait_for(visitor.frame(kind="frozen"))
        seen = visitor.run("""(() => { const frozen = %s.contentDocument, one = (s) => frozen.querySelector(s)
          return [one('#text').value, one('#check').checked, one('select').value, one('textarea').value,
            frozen.defaultView.getComputedStyle(one('#scripted')).color, one('dialog').matches(':modal'),
            one('[popover]').matches(':popover-open'), frozen.scripts.length] })()""" % visitor.frame(kind="frozen"))
        self.assertEqual(seen, ["typed", True, "two", "long", "rgb(1, 2, 3)", True, True, 0])
        visitor.press("[data-tool=pin]")
        visitor.draw((800, 500))
        visitor.type("All there?")
        visitor.press("#send")
        picture = re.search(r"Picture.*: (/.*\.png)", self.wait_for_feedback()).group(1)
        with open(picture, "rb") as file:
            data = b64encode(file.read()).decode()
        colours = visitor.run("""(async () => { const image = new Image()
          image.src = 'data:image/png;base64,%s'; await image.decode()
          const canvas = new OffscreenCanvas(image.width, image.height).getContext('2d')
          canvas.drawImage(image, 0, 0); const scale = image.width / document.querySelector('.window').clientWidth
          return [50, 250, 450, 650, 850].map((x) =>
            [...canvas.getImageData(x * scale, 50 * scale, 1, 1).data].slice(0, 3)) })()""" % data)
        self.assertEqual(colours, [[255, 128, 0], [0, 0, 255], [255, 0, 255], [0, 255, 255], [0, 128, 0]])

    def test_a_sketch_wider_than_the_phone(self):
        page = self.version / "index.html"
        page.write_text(page.read_text().replace("width=device-width", "width=1000"))
        visitor = self.visit(390, 844, touch=True)
        self.assertEqual(visitor.in_sketch("sketch.innerWidth"), 1000)
        visitor.press("[data-mode=mark-up]")
        visitor.wait_for(visitor.frame(kind="frozen"))
        visitor.press("[data-tool=circle]")
        x, y = visitor.middle_of("[data-name='Write button']", FROZEN)
        visitor.draw((x - 16, y - 9), (x, y), (x + 16, y + 9))
        visitor.shot("phone-wide-sketch")
        visitor.press("#send")
        words = self.wait_for_feedback()
        self.assertIn('around "Write button"', words)
        self.assertIn("window 1000×", words)


class UpdateTest(PageTest):
    def test_a_change_shows_in_place(self):
        visitor = self.visit()
        visitor.in_sketch("sketch.document.querySelector('.letters').scrollTop = 300")
        # Notes each frame in which no finished sketch is on screen
        visitor.run("""(() => { window.blank = 0; const look = () => {
          const frame = document.querySelector('iframe.sketch:not(.arriving)')
          if (!frame?.contentDocument?.querySelector('.letters li')) blank++
          requestAnimationFrame(look) }; look() })()""")
        times = []
        for color in range(1, 6):
            css = (self.current / "style.css").read_text() + "header { background: rgb(%d, 0, 0) }" % color
            started = time.monotonic()
            (self.version / "style.css").write_text(css)
            visitor.wait_for("(() => { const sketch = %s.contentWindow; return %s })() == 'rgb(%d, 0, 0)'"
                             % (visitor.frame(), STYLE, color))
            times.append(time.monotonic() - started)
        print("from saving a file until the page showed it: %s s" % ", ".join("%.2f" % t for t in times))
        self.assertLess(max(times), 1.5)
        self.assertEqual(visitor.in_sketch("sketch.document.querySelector('.letters').scrollTop"), 300)
        self.assertEqual(visitor.run("blank"), 0)
        self.assertEqual(visitor.run("document.querySelectorAll('iframe').length"), 1)

        visitor.in_sketch("sketch.location.hash = '#/write'")
        visitor.wait_for("%s.contentDocument.querySelector('input')" % visitor.frame())
        visitor.press_in_sketch("input")
        visitor.type("Half a sub")
        (self.version / "style.css").write_text(css + GREEN)
        visitor.wait_for("(() => { const sketch = %s.contentWindow; return %s })() == 'rgb(0, 128, 0)'"
                         % (visitor.frame(), STYLE))
        visitor.type("ject")
        self.assertEqual(visitor.in_sketch("sketch.document.querySelector('input').value"), "Half a subject")
        self.assertEqual(visitor.in_sketch("sketch.location.hash"), "#/write")

    def test_a_file_missing_for_a_moment_shows_nothing_broken(self):
        visitor = self.visit()
        (self.version / "index.html").rename(self.version / "away.html")
        visitor.wait_for("document.querySelector('.problem').textContent.includes('no index.html')")
        self.assertIn("Ada", visitor.in_sketch("sketch.document.body.textContent"))
        (self.version / "away.html").rename(self.version / "index.html")
        visitor.wait_for("!document.querySelector('.problem').textContent")

    def test_marks_stay_on_what_they_were_drawn_on(self):
        visitor = self.visit()
        visitor.press("[data-mode=mark-up]")
        visitor.press("[data-tool=pin]")
        visitor.draw((400, 300))
        visitor.type("This one")
        self.make_green()
        visitor.wait_for("document.querySelector('.news.fresh')")
        frozen = "%s.contentDocument.defaultView.getComputedStyle(" \
                 "%s.contentDocument.querySelector('header')).backgroundColor" % ((visitor.frame(kind="frozen"),) * 2)
        self.assertNotEqual(visitor.run(frozen), "rgb(0, 128, 0)")
        self.assertEqual(visitor.run("document.querySelector('#editor textarea').value"), "This one")
        visitor.type(" here")

        visitor.reload()
        visitor.wait_for("document.querySelector('.drawing .badge')")
        visitor.wait_for(visitor.frame(kind="frozen"))
        self.assertNotEqual(visitor.run(frozen), "rgb(0, 128, 0)")
        visitor.press("#send")
        visitor.wait_for("document.body.dataset.doing == 'using'")
        self.assertEqual(visitor.in_sketch(STYLE), "rgb(0, 128, 0)")
        self.assertIn("This one here", self.wait_for_feedback())
        kept = self.ideas / "post/bigger/rounds/1/files/A/style.css"
        self.assertNotIn("128", kept.read_text())


class MarkingTest(PageTest):
    def count(self, visitor):
        return visitor.run("document.querySelectorAll('.drawing .badge').length")

    def test_undo_and_delete(self):
        visitor = self.visit()
        visitor.press("[data-mode=mark-up]")
        visitor.press("[data-tool=arrow]")
        visitor.draw((300, 300), (400, 400), (500, 420))
        visitor.key("Escape")
        visitor.draw((600, 300), (610, 400), (620, 420))
        visitor.key("Escape")
        self.assertEqual(self.count(visitor), 2)
        visitor.press("#undo")
        self.assertEqual(self.count(visitor), 1)
        visitor.key("z", modifiers=2 | 8)
        self.assertEqual(self.count(visitor), 2)
        visitor.press(".drawing [data-note='0'] .badge")
        visitor.press("#delete-note")
        self.assertEqual(self.count(visitor), 1)
        visitor.key("z", modifiers=2)
        self.assertEqual(self.count(visitor), 2)
        # A pin without words is no note, and a slip of the pointer no box
        visitor.press("[data-tool=pin]")
        visitor.draw((300, 600))
        visitor.key("Escape")
        visitor.press("[data-tool=box]")
        visitor.draw((300, 600), (302, 601))
        self.assertEqual(self.count(visitor), 2)

    def test_several_views_are_sent_together(self):
        visitor = self.visit()
        for view in ("#/inbox", "#/write"):
            visitor.in_sketch("sketch.location.hash = '%s'" % view)
            visitor.wait_for("%s.contentWindow.location.hash == '%s'" % (visitor.frame(), view))
            visitor.run("new Promise((done) => setTimeout(done, 100))")
            visitor.press("[data-mode=mark-up]")
            visitor.press("[data-tool=pin]")
            visitor.draw((400, 160))
            visitor.type("On " + view)
            visitor.key("Enter")
            visitor.press("[data-mode=use]")
        self.assertEqual(visitor.run("document.getElementById('send').textContent"), "Send 2")
        visitor.press("#open-notes")
        visitor.press(".row")
        visitor.wait_for("document.querySelector('.frozen')?.contentDocument.querySelector('.letters')")
        self.assertEqual(visitor.run("document.querySelector('#editor textarea').value"), "On #/inbox")
        visitor.press("#send")
        words = self.wait_for_feedback()
        self.assertEqual(words.count("Picture, with"), 2)
        self.assertIn("view Write (#/write)", words)

    def test_two_tabs_share_what_isnt_sent(self):
        one = self.visit()
        other = self.visit(beside=one)
        one.press("[data-mode=mark-up]")
        one.press("[data-tool=pin]")
        one.draw((400, 300))
        one.type("From one")
        one.key("Enter")
        other.wait_for("document.getElementById('send').textContent == 'Send 1'")
        other.press("#open-notes")
        other.wait_for("document.getElementById('notes').textContent.includes('From one')")
        other.press("#send")
        one.wait_for("!document.querySelector('.drawing .badge')")
        self.assertEqual(self.wait_for_feedback().count("From one"), 1)

    def test_what_didnt_arrive_is_kept(self):
        visitor = self.visit()
        visitor.press("[data-mode=mark-up]")
        visitor.press("[data-tool=pin]")
        visitor.draw((400, 300))
        visitor.type("Still here")
        visitor.key("Enter")
        self.sketch("stop")
        visitor.press("#send")
        visitor.wait_for("document.getElementById('toast').textContent.includes('try again')")
        visitor.wait_for("document.getElementById('agent').title == 'Reconnecting…'")
        self.sketch("open", "post", "--idea", "bigger")
        visitor.wait_for("document.getElementById('agent').title == 'No agent is listening'", 20)
        visitor.press("#send")
        self.assertIn("Still here", self.wait_for_feedback())

    def test_picking(self):
        self.sketch("add-version", "post", "--idea", "bigger")
        waiting = self.start("wait", "post", "--idea", "bigger")
        visitor = self.visit(1440)
        visitor.press(".pane:nth-of-type(2) > header button")
        visitor.shot("picking")
        visitor.press("#pick .primary")
        self.assertIn("PICKED: version B", waiting.communicate(timeout=15)[0])
        visitor.wait_for("document.querySelector('.picked').textContent == 'Picked'")


if __name__ == "__main__":
    unittest.main()
