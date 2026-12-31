"""Somebody who uses the page, in a real browser, with a mouse or a finger."""

import base64
import json
import os
import time
from pathlib import Path

from sandbox import CHROME, SandboxTest, chrome

# SKETCH_SHOTS=<folder> keeps what the tests saw, to look at
SHOTS = os.environ.get("SKETCH_SHOTS")

MIDDLE = """(() => {
  const frame = %s && document.querySelector(%s)
  const element = (frame ? frame.contentDocument : document).querySelector(%s)
  if (!element) return null
  element.scrollIntoViewIfNeeded?.()
  const box = element.getBoundingClientRect()
  const around = frame ? frame.getBoundingClientRect() : { x: 0, y: 0, width: 1 }
  const scale = frame ? around.width / frame.offsetWidth : 1
  if (!frame) {
    const hit = document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2)
    if (!hit || !element.contains(hit)) return null
  }
  return [around.x + (box.x + box.width / 2) * scale, around.y + (box.y + box.height / 2) * scale]
})()"""


class Visitor:
    def __init__(self, browser, address, width, height, touch=False, dark=False, beside=None):
        self.tab = browser.open_tab(beside and beside.tab)
        self.touch = touch
        self.tab.show_as(width, height, 2, touch, dark)
        self.tab.call("Runtime.enable")
        self.tab.go_to(address)
        self.see_sketch()

    def see_sketch(self):
        """Waits until each version on screen shows its sketch: they come one by one."""
        self.tab.wait_for("""(() => { const panes = [...document.querySelectorAll('.pane:not(.away)')]
          return panes.length && panes.every((pane) => pane.querySelector('iframe.sketch:not(.arriving)')) })()""")

    def run(self, script):
        return self.tab.run(script)

    def wait_for(self, condition, timeout=5):
        return self.tab.wait_for(condition, timeout)

    def in_sketch(self, script, version="A"):
        """The value of `script`, in which `sketch` is the window of the version on screen."""
        return self.run("(() => { const sketch = %s.contentWindow; return %s })()" % (self.frame(version), script))

    def frame(self, version="A", kind="sketch"):
        return "[...document.querySelectorAll('.pane')][%d].querySelector('iframe.%s:not(.arriving)')" % (
            ord(version) - ord("A"), kind)

    # With the mouse or a finger

    def middle_of(self, selector, inside=None):
        found = self.run(MIDDLE % ("true" if inside else "false", json.dumps(inside or ""), json.dumps(selector)))
        assert found, "There is no %s that can be pressed" % selector
        return found

    def press(self, selector, inside=None):
        self.draw(self.middle_of(selector, inside))

    def press_in_sketch(self, selector, version="A"):
        self.press(selector, ".pane:nth-of-type(%d) iframe.sketch" % (ord(version) - ord("A") + 1))

    def draw(self, *points):
        if self.touch:
            def at(x, y):
                return [{"x": x, "y": y}]

            self.tab.call("Input.dispatchTouchEvent", type="touchStart", touchPoints=at(*points[0]))
            for point in points[1:]:
                self.tab.call("Input.dispatchTouchEvent", type="touchMove", touchPoints=at(*point))
            self.tab.call("Input.dispatchTouchEvent", type="touchEnd", touchPoints=[])
        else:
            def mouse(what, x, y, **more):
                self.tab.call("Input.dispatchMouseEvent", type=what, x=x, y=y, clickCount=1, **more)

            mouse("mouseMoved", *points[0])
            mouse("mousePressed", *points[0], button="left", buttons=1)
            for point in points[1:]:
                mouse("mouseMoved", *point, button="left", buttons=1)
            mouse("mouseReleased", *points[-1], button="left")
        self.run("new Promise((done) => setTimeout(done, 30))")

    def scroll(self, x, y, down):
        """With the wheel, or two fingers."""
        if not self.touch:
            self.tab.call("Input.dispatchMouseEvent", type="mouseWheel", x=x, y=y, deltaX=0, deltaY=down)
        else:
            def fingers(moved):
                return [{"x": x + aside, "y": y - moved, "id": aside} for aside in (0, 60)]

            self.tab.call("Input.dispatchTouchEvent", type="touchStart", touchPoints=fingers(0)[:1])
            self.tab.call("Input.dispatchTouchEvent", type="touchStart", touchPoints=fingers(0))
            for step in range(1, 6):
                self.tab.call("Input.dispatchTouchEvent", type="touchMove", touchPoints=fingers(down * step / 5))
            self.run("new Promise((done) => setTimeout(done, 120))")  # at rest, so that it doesn't glide
            self.tab.call("Input.dispatchTouchEvent", type="touchEnd", touchPoints=[])
        self.run("new Promise((done) => setTimeout(done, 200))")

    def draw_around(self, selector, inside, margin=6):
        x, y, w, h = self.run("""(() => {
          const box = document.querySelector(%s).contentDocument.querySelector(%s).getBoundingClientRect()
          const at = document.querySelector(%s).getBoundingClientRect()
          return [at.x + box.x, at.y + box.y, box.width, box.height] })()""" % (
            json.dumps(inside), json.dumps(selector), json.dumps(inside)))
        self.draw((x - margin, y - margin), (x + w / 2, y + h / 2), (x + w + margin, y + h + margin))

    def type(self, words):
        self.tab.call("Input.insertText", text=words)

    def key(self, key, code=None, **more):
        codes = {"Enter": 13, "Escape": 27, "Backspace": 8, " ": 32}
        number = codes.get(key, ord(key.upper()[0]))
        for kind in ("rawKeyDown", "keyUp"):
            self.tab.call("Input.dispatchKeyEvent", type=kind, key=key, code=code or "Key" + key.upper(),
                          windowsVirtualKeyCode=number, **more)

    def choose(self, tool):
        self.press("[data-tool=%s]" % tool)
        if tool != "mouse":
            self.wait_for(self.frame(kind="frozen"))

    def reload(self):
        self.tab.call("Page.reload")
        time.sleep(0.2)
        self.see_sketch()

    # Seeing

    def picture(self, clip=None):
        more = {"clip": dict(clip, scale=1)} if clip else {}
        return base64.b64decode(self.tab.call("Page.captureScreenshot", format="png", **more)["data"])

    def shot(self, name):
        if SHOTS:
            time.sleep(0.25)
            self.keep(name, self.picture())

    def keep(self, name, picture):
        if SHOTS:
            Path(SHOTS).mkdir(parents=True, exist_ok=True)
            (Path(SHOTS) / (name + ".png")).write_bytes(picture)


class PageTest(SandboxTest):
    def setUp(self):
        if not CHROME:
            self.skipTest("There is no Chrome here")
        super().setUp()
        self.environment["SKETCH_CHROME"] = CHROME
        self.address = self.link("post", "--idea", "bigger")
        self.version = self.ideas / "post/bigger/versions/A"
        self.browser = chrome.Chrome(
            CHROME, "--hide-scrollbars",
            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1, EXCLUDE localhost")
        self.addCleanup(self.browser.close)
        self.addCleanup(self.no_errors)

    def make_green(self):
        style = self.version / "style.css"
        style.write_text(style.read_text() + "\nheader { background: rgb(0, 128, 0) }\n")

    def no_errors(self):
        thrown = [event["params"] for event in self.browser.events
                  if event["method"] == "Runtime.exceptionThrown"
                  or event["method"] == "Runtime.consoleAPICalled" and event["params"]["type"] == "error"]
        self.assertEqual(thrown, [])
        self.assertEqual((self.ideas / ".page/log.txt").read_text(), "")

    def visit(self, width=1280, height=800, address=None, **more):
        return Visitor(self.browser, address or self.address, width, height, **more)

    def wait_for_feedback(self):
        return self.sketch("wait", "post", "--idea", "bigger", "--timeout", "15")
