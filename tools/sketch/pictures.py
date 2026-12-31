"""Pictures of what the owner had on screen, with their drawing on it.

The owner's browser can't be relied on to make them (Safari on an iPhone least of all). So it sends
the frozen screen and the drawing, and a Chrome on this computer shows both with the page's own
code, at the same size, and takes the picture.
"""

import base64
import json

from chrome import Chrome, ChromeProblem, find_chrome
from files import read_json, write_json, write_whole

NO_CHROME = (
    "there is no Chrome or Chromium on this computer to draw it with. Go by the elements named "
    "below, or install one"
)


def draw_pictures(round_folder, page, workplace):
    """Draws the pictures of a round and notes in pictures.json how that went. `page` is the
    address of the page server, `workplace` a folder that Chrome may write in."""
    if (round_folder / "pictures.json").exists():
        return
    feedback = read_json(round_folder / "feedback.json")
    drawn = {"pictures": {}}
    if feedback["screens"]:
        path = find_chrome()
        if path is None:
            drawn["problem"] = NO_CHROME
        else:
            try:
                return _draw_all(round_folder, feedback, page, workplace, path, drawn)
            except (ChromeProblem, OSError) as problem:
                drawn["problem"] = "Chrome (%s) failed: %s" % (path, problem)
    write_json(round_folder / "pictures.json", drawn)


def _draw_all(round_folder, feedback, page, workplace, path, drawn):
    scrollbars = any(screen["scrollbars"] for screen in feedback["screens"])
    options = [] if scrollbars else ["--hide-scrollbars"]
    with Chrome(path, *options, within=str(workplace)) as chrome:
        for index, screen in enumerate(feedback["screens"], 1):
            tab = chrome.open_tab()
            width, height = screen["width"], screen["height"]
            scale = 2 if width <= 1000 else 1
            tab.show_as(width, height, scale, touch=screen["touch"], dark=screen["dark"])
            tab.go_to(page + "/-/picture")
            html = (round_folder / "frozen" / ("%d.html" % index)).read_text("utf-8")
            notes = [
                dict(note, number=number)
                for number, note in enumerate(feedback["notes"], 1)
                if note.get("screen") == index
            ]
            shown = dict(screen, html=html, notes=notes)
            shifted = tab.run("showForPicture(%s)" % json.dumps(shown), timeout=20)
            picture = tab.call("Page.captureScreenshot", format="png", timeout=20)["data"]
            name = "pictures/%d.png" % index
            write_whole(round_folder / name, base64.b64decode(picture))
            drawn["pictures"][str(index)] = {"file": name, "shifted": shifted or 0}
        # Not after Chrome has ended, which takes a second that the agent would wait
        write_json(round_folder / "pictures.json", drawn)
