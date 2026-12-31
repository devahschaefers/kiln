"""Marks belong to what they were drawn on, whichever tool is chosen: with a mouse on a desktop, and
with a finger on a phone."""

import unittest

from visitor import PageTest

SKETCH = ".pane iframe.sketch"
MARKS = "document.querySelectorAll('.pane:not(.away) .drawing .badge').length"
ELSEWHERE = "document.getElementById('out-of-view').hidden ? 0 : " \
            "Number(document.querySelector('#out-of-view i').textContent)"
LETTERS = "sketch.document.querySelector('.letters')"


class Marks:
    """The tests; the size is up to the classes below."""

    size = None

    def arrive(self, **more):
        return self.visit(*self.size, touch=self.touch, **more)

    def row(self, visitor, number, inside=SKETCH):
        """The middle of a row, near its name, which is there at any width."""
        x, y = visitor.middle_of("li:nth-child(%d) b" % number, inside)
        return x, y

    def mark_row(self, visitor, number, words):
        x, y = self.row(visitor, number)
        visitor.choose("box")
        visitor.draw((x - 40, y - 15), (x, y), (x + 60, y + 15))
        visitor.press("#editor textarea")
        visitor.type(words)
        visitor.press("#close-editor")

    def place_of_mark(self, visitor, number=0):
        return visitor.run("""(() => { const { x, y, width, height } =
          document.querySelectorAll('.pane:not(.away) .drawing .badge .rim')[%d].getBoundingClientRect()
          return [x + width / 2, y + height / 2] })()""" % number)

    def is_beside(self, visitor, row, number=0):
        """Whether the mark is where `mark_row` drew it, seen from the row."""
        x, y = visitor.run("""(() => { const frame = document.querySelector('%s')
          const box = frame.contentDocument.querySelector('li:nth-child(%d) b').getBoundingClientRect()
          const { x, y } = frame.getBoundingClientRect()
          return [x + box.x + box.width / 2 + 60, y + box.y + box.height / 2 - 15] })()""" % (SKETCH, row))
        at = self.place_of_mark(visitor, number)
        self.assertLess(abs(at[0] - x) + abs(at[1] - y), 4, (at, (x, y)))

    def go(self, visitor, view):
        visitor.press("#views")
        visitor.press("#menu button:nth-child(%d)" % (["Inbox", "Letter", "Write"].index(view) + 1))
        visitor.wait_for("document.querySelector('#views span').textContent == '%s'" % view)

    def test_they_are_there_again_when_one_comes_back(self):
        visitor = self.arrive()
        self.mark_row(visitor, 4, "Bigger")
        visitor.choose("mouse")
        visitor.shot(self.name + "marked")
        self.assertEqual(visitor.run(MARKS), 1)
        visitor.press_in_sketch("li:nth-child(4)")  # beside the number, the press is the sketch's
        visitor.wait_for("%s.contentWindow.location.hash == '#/letter/3'" % visitor.frame())
        visitor.wait_for(MARKS + " == 0")
        self.assertEqual(visitor.run(ELSEWHERE), 1)
        visitor.press("#views")
        self.assertEqual(visitor.run("document.querySelector('#menu .unsent').parentElement.textContent"), "Inbox1")
        visitor.shot(self.name + "elsewhere")
        visitor.press("#menu button")
        visitor.wait_for(MARKS + " == 1")
        self.assertEqual(visitor.run(ELSEWHERE), 0)
        self.is_beside(visitor, 4)
        # And go on with it
        visitor.draw(self.place_of_mark(visitor))
        self.assertEqual(visitor.run("document.querySelector('#editor textarea').value"), "Bigger")
        visitor.press("#editor textarea")
        visitor.type(" still")
        visitor.press("#close-editor")
        visitor.draw(self.place_of_mark(visitor))
        visitor.press("#delete-note")
        self.assertEqual(visitor.run(MARKS), 0)
        visitor.press("#undo")
        self.assertEqual(visitor.run(MARKS), 1)
        visitor.press("#send")
        self.assertRegex(self.wait_for_feedback(), "(still Bigger|Bigger still)")

    def test_the_list_leads_to_them(self):
        visitor = self.arrive()
        visitor.in_sketch(LETTERS + ".scrollTop = 700")
        self.mark_row(visitor, 25, "This")
        visitor.choose("mouse")
        self.go(visitor, "Write")
        visitor.wait_for("document.getElementById('out-of-view').offsetWidth")
        visitor.press("#out-of-view")
        visitor.shot(self.name + "list")
        visitor.press("#notes-list .row")
        visitor.wait_for("!document.getElementById('editor').hidden")
        self.assertEqual(visitor.in_sketch(LETTERS + ".scrollTop"), 700)
        self.is_beside(visitor, 25)

    def test_they_scroll_along_and_never_point_at_something_else(self):
        visitor = self.arrive()
        self.mark_row(visitor, 5, "One")
        visitor.choose("mouse")
        visitor.in_sketch(LETTERS + ".scrollTop = 70")
        visitor.run("new Promise((done) => setTimeout(done, 100))")
        self.is_beside(visitor, 5)
        visitor.in_sketch(LETTERS + ".scrollTop = 500")
        visitor.wait_for(MARKS + " == 0")
        visitor.in_sketch(LETTERS + ".scrollTop = 0")
        visitor.wait_for(MARKS + " == 1")
        # Another letter in its place, as after one above it was archived
        visitor.in_sketch("sketch.document.querySelector('li').remove()")
        visitor.wait_for(MARKS + " == 0")
        self.go(visitor, "Write")
        self.go(visitor, "Inbox")
        visitor.wait_for(MARKS + " == 1")
        self.is_beside(visitor, 5)

    def test_one_scrolls_while_drawing(self):
        visitor = self.arrive()
        self.mark_row(visitor, 6, "First")
        visitor.scroll(150, 400, 80)
        scrolled = visitor.in_sketch(LETTERS + ".scrollTop")
        self.assertGreater(scrolled, 30)
        self.assertEqual(visitor.run(MARKS), 1)
        self.is_beside(visitor, 6)
        x, y = self.row(visitor, 9)
        visitor.choose("circle")
        visitor.draw((x - 40, y - 15), (x, y), (x + 60, y + 15))
        visitor.press("#editor textarea")
        visitor.type("Second")
        visitor.press("#close-editor")
        visitor.shot(self.name + "scrolled")
        visitor.choose("mouse")
        self.assertEqual(visitor.run(MARKS), 2)
        self.assertEqual(visitor.in_sketch(LETTERS + ".scrollTop"), scrolled)
        visitor.press("#send")
        words = self.wait_for_feedback()
        # Of one state of the page there is one picture, also when it was scrolled in between
        self.assertEqual(words.count("Picture, with"), 1)
        self.assertNotIn("differently", words)
        self.assertIn('text "Radia Letter 6 ', words)
        self.assertIn('text "Ada Letter 9 ', words)

    def test_a_name_with_a_line_break(self):
        visitor = self.arrive()
        visitor.in_sketch("sketch.document.querySelector('li:nth-child(5)').dataset.name = 'Sale\\n banner'")
        self.mark_row(visitor, 5, "Louder")
        self.assertEqual(visitor.run(MARKS), 1)
        visitor.press("#send")
        self.assertIn("Sale banner", self.wait_for_feedback())

    def test_what_is_scrolled_far_apart_gets_pictures_of_its_own(self):
        visitor = self.arrive()
        self.mark_row(visitor, 2, "Top")
        visitor.scroll(150, 400, 600)
        self.assertEqual(visitor.run(MARKS), 0)
        self.mark_row(visitor, 20, "Further down")
        visitor.press("#send")
        words = self.wait_for_feedback()
        self.assertEqual(words.count("Picture, with"), 2)
        self.assertIn('text "Barbara Letter 20 ', words)

    def test_what_is_open_stays_open(self):
        visitor = self.arrive()
        self.mark_row(visitor, 7, "On the page")
        visitor.choose("mouse")
        visitor.press_in_sketch("#more")
        visitor.wait_for("%s.contentDocument.querySelector('.menu')" % visitor.frame())
        visitor.choose("box")
        self.assertTrue(visitor.run("Boolean(%s.contentDocument.querySelector('.menu'))" % visitor.frame(kind="frozen")))
        visitor.draw_around(".menu", ".pane iframe.frozen")
        visitor.press("#editor textarea")
        visitor.type("Quieter")
        visitor.press("#close-editor")
        self.assertEqual(visitor.run(MARKS), 2)
        # The mouse finds the sketch as it was, with the menu open and marked
        visitor.choose("mouse")
        self.assertFalse(visitor.run("Boolean(document.querySelector('.frozen'))"))
        self.assertTrue(visitor.in_sketch("Boolean(sketch.document.querySelector('.menu'))"))
        self.assertEqual(visitor.run(MARKS), 2)
        visitor.shot(self.name + "menu")
        # Its mark goes with it, but isn't lost: the list shows it as it was
        visitor.in_sketch("sketch.document.querySelector('.menu').remove()")
        visitor.wait_for(MARKS + " == 1")
        self.assertEqual(visitor.run(ELSEWHERE), 1)
        visitor.press("#out-of-view")
        visitor.press("#notes-list .row:nth-of-type(2)")
        visitor.wait_for("document.querySelector('#look-back .drawing .badge')")
        visitor.wait_for("!document.getElementById('editor').hidden")
        visitor.shot(self.name + "as-it-was")
        visitor.press("#editor textarea")
        visitor.type(", please ")
        visitor.press("#stop-looking")
        visitor.press("#send")
        words = self.wait_for_feedback()
        self.assertEqual(words.count("Picture, with"), 2)
        self.assertIn("please", words)
        self.assertIn('"More menu"', words)

    def test_they_are_there_after_the_tab_was_closed_and_sent_once(self):
        visitor = self.arrive()
        self.mark_row(visitor, 3, "Kept")
        # On the way, drawing tools without a mark, which leave nothing to send
        visitor.choose("mouse")
        self.go(visitor, "Letter")
        visitor.choose("pen")
        visitor.choose("mouse")
        visitor.run("new Promise((done) => setTimeout(done, 200))")
        again = self.arrive(beside=visitor)
        visitor.tab.call("Page.close")
        again.wait_for(MARKS + " == 1")
        self.is_beside(again, 3)
        self.assertEqual(again.run("document.getElementById('send').textContent"), "Send 1")
        again.press("#send")
        words = self.wait_for_feedback()
        self.assertEqual(words.count("Picture, with"), 1)
        again.wait_for("document.getElementById('send').textContent == 'Send'")
        self.assertEqual(again.run(MARKS), 0)
        again.reload()
        self.assertEqual(again.run("document.getElementById('send').textContent"), "Send")

    def test_a_newer_edition(self):
        visitor = self.arrive()
        self.mark_row(visitor, 3, "Before it")
        visitor.choose("mouse")
        self.make_green()
        visitor.wait_for("document.querySelector('.news.fresh')")
        self.assertEqual(visitor.run(MARKS), 1)  # what it is about is still the same
        self.mark_row(visitor, 5, "After it")
        style = self.version / "style.css"
        style.write_text(style.read_text() + "\n.letters li:nth-child(3) { padding: 30px }\n")
        visitor.choose("mouse")
        visitor.wait_for(ELSEWHERE.join("()") + " == 1")
        visitor.press("#send")
        words = self.wait_for_feedback()
        self.assertEqual(words.count("Picture, with"), 2)
        rounds = self.ideas / "post/bigger/rounds/1/files"
        self.assertNotIn("128", (rounds / "A/style.css").read_text())
        self.assertIn("128", (rounds / "A.2/style.css").read_text())

    def test_choosing_a_tool_changes_nothing_on_screen(self):
        from test_page import RoundTest
        visitor = self.arrive()
        self.mark_row(visitor, 3, "Here")
        visitor.choose("mouse")
        box = visitor.run("""(() => { const { x, y, width, height } =
          document.querySelector('.window').getBoundingClientRect(); return { x, y, width, height } })()""")
        shots = [visitor.picture(box)]
        for tool in ("arrow", "mouse"):
            visitor.choose(tool)
            visitor.run("new Promise((done) => setTimeout(done, 100))")
            shots.append(visitor.picture(box))
        self.assertEqual(RoundTest.difference(visitor, shots[0], shots[1]), 0)
        self.assertEqual(RoundTest.difference(visitor, shots[0], shots[2]), 0)


class MarksWithAMouseTest(Marks, PageTest):
    size = 1280, 800
    touch = False
    name = "mouse-"

    def test_keys_are_the_sketchs_while_the_mouse_is_chosen(self):
        chosen = "document.querySelector('#tools [aria-pressed=true]').dataset.tool"
        visitor = self.arrive()
        visitor.in_sketch("sketch.location.hash = '#/write'")
        visitor.press_in_sketch("input")
        visitor.key("p")
        visitor.type("pab")
        self.assertEqual(visitor.run(chosen), "mouse")
        visitor.key("m", modifiers=1)
        self.assertEqual(visitor.run(chosen), "pen")
        for key, tool in (("b", "box"), ("t", "pin"), ("v", "mouse")):
            visitor.key(key)
            self.assertEqual(visitor.run(chosen), tool)
        # The sketch goes on where one was
        visitor.type("c")
        self.assertRegex(visitor.in_sketch("sketch.document.querySelector('input').value"), "pabc$")


class MarksWithAFingerTest(Marks, PageTest):
    size = 390, 844
    touch = True
    name = "finger-"


if __name__ == "__main__":
    unittest.main()
