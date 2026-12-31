"""Feedback: what the owner sends with one press of Send. Checked on its way in, and put in words
for the agent on its way out."""

import math
import re
import time
import unicodedata

from editions import EDITION
from files import Problem, read_json
from ideas import VERSION, delivery_state

LARGEST_FEEDBACK = 24 * 1024 * 1024
LARGEST_SCREEN = 8 * 1024 * 1024
MOST_SCREENS = 60
MOST_NOTES = 200
MOST_POINTS = 40000
LONGEST_TEXT = 4000
KEY = re.compile(r"[0-9a-z-]{8,64}\Z")
HIDDEN = re.compile("[\u202a-\u202e\u2066-\u2069\U000e0000-\U000e007f]")
NOTE = re.compile(r"([1-9][0-9]{0,5})\.([1-9][0-9]{0,5})\Z")
RELATIONS = {
    "around": "around",
    "under": "drawn over",
    "target": "points at",
    "start": "starts at",
    "at": "on",
}
KINDS = {"pen": "drawing", "arrow": "arrow", "box": "box", "circle": "circle", "pin": "pin"}


# On its way in


def checked(sent, idea, editions):
    """`(feedback, frozen screens)` from what a page sent. Raises Problem unless every part of it
    is as the page makes it."""
    expect(isinstance(sent, dict))
    versions = idea.versions()
    versions_ever = idea.versions_ever()
    picked = sent.get("picked")
    expect(picked is None or isinstance(picked, str))
    if picked is not None and picked not in versions:
        raise Problem("There is no version %s any more." % text(picked, 20))

    files = {}  # name in the round's files/ -> edition

    def files_of(version, edition):
        # Its folder may be gone by now. The edition isn't, and that is what was drawn on
        expect(isinstance(version, str) and VERSION.match(version) and version in versions_ever)
        expect(isinstance(edition, str) and EDITION.match(edition) and editions.has(edition))
        name, copy = version, 1
        while files.get(name, edition) != edition:
            copy += 1
            name = "%s.%d" % (version, copy)
        files[name] = edition
        return name

    screens, frozen, notes = [], [], []
    points = [0]
    for screen in some(sent.get("screens"), MOST_SCREENS):
        expect(isinstance(screen, dict))
        html = screen.get("html")
        expect(isinstance(html, str) and len(html) <= LARGEST_SCREEN)
        frozen.append(well_formed(html))
        screens.append(
            {
                "version": screen.get("version"),
                "edition": screen.get("edition"),
                "files": files_of(screen.get("version"), screen.get("edition")),
                "view": one_line(screen.get("view"), 2000),
                "viewName": one_line(screen.get("viewName"), 200),
                "width": size(screen.get("width")),
                "height": size(screen.get("height")),
                "dark": screen.get("dark") is True,
                "touch": screen.get("touch") is True,
                "scrollbars": screen.get("scrollbars") is True,
            }
        )
        drawn = some(screen.get("notes"), MOST_NOTES)
        expect(drawn)
        for note in drawn:
            expect(isinstance(note, dict) and note.get("kind") in KINDS)
            notes.append(
                {
                    "key": key(note),
                    "kind": note["kind"],
                    "screen": len(screens),
                    "text": text(note.get("text")),
                    "shape": shape(note["kind"], note.get("shape"), points),
                    "elements": [element(e) for e in some(note.get("elements"), 40)],
                }
            )
    # Those not drawn on too, for they were on screen beside the others
    shown = sent.get("shown")
    expect(isinstance(shown, dict) and len(shown) <= 26 and (picked is None or picked in shown))
    shown = {version: files_of(version, edition) for version, edition in sorted(shown.items())}

    for reply in some(sent.get("replies"), MOST_NOTES):
        expect(isinstance(reply, dict))
        to = reply.get("to")
        expect(isinstance(to, str) and NOTE.match(to) and text(reply.get("text")))
        notes.append({"key": key(reply), "kind": "reply", "to": to, "text": text(reply["text"])})

    expect(len(notes) <= MOST_NOTES)
    expect(notes or picked)
    feedback = {
        "picked": picked,
        "pickedFiles": shown.get(picked),
        "files": files,
        "screens": screens,
        "notes": notes,
    }
    return feedback, frozen


def key(note):
    value = note.get("key")
    expect(isinstance(value, str) and KEY.match(value))
    return value


def expect(as_expected):
    if not as_expected:
        raise Problem("What was sent isn't feedback as this page makes it.")


def some(value, most):
    value = [] if value is None else value
    expect(isinstance(value, list) and len(value) <= most)
    return value


def text(value, longest=LONGEST_TEXT):
    expect(isinstance(value, str))
    if len(value) > longest:
        raise Problem("A text has %d characters, and %d is the most." % (len(value), longest))
    # This ends up in an agent's terminal
    lines = re.sub("\r\n|[\r\x85\u2028\u2029]", "\n", well_formed(value))
    return "".join(c for c in lines if c in "\n\t" or not _is_hidden(c)).strip()


def one_line(value, longest):
    """For what the page found, which nobody could make shorter."""
    expect(isinstance(value, str))
    return " ".join(text(value[:longest], longest).split())


def _is_hidden(character):
    """Whether it does something to a terminal, or to the order of what is read, unseen. What joins
    emoji does not."""
    return unicodedata.category(character) == "Cc" or bool(HIDDEN.match(character))


def well_formed(value):
    """Without halves of characters, which JavaScript can have in a text and a file can't."""
    return value.encode("utf-16", "surrogatepass").decode("utf-16", "replace")


def number(value):
    expect(isinstance(value, (int, float)) and not isinstance(value, bool))
    expect(math.isfinite(value) and abs(value) < 1e6)
    return round(value, 1)


def size(value):
    value = number(value)
    expect(1 <= value <= 8000)
    return int(value)


def shape(kind, value, points):
    expect(isinstance(value, dict))
    if kind == "pen":
        strokes = [[number(n) for n in some(s, MOST_POINTS)] for s in some(value.get("strokes"), 500)]
        points[0] += sum(len(stroke) for stroke in strokes)
        expect(strokes and points[0] <= MOST_POINTS)
        expect(all(len(stroke) >= 2 and len(stroke) % 2 == 0 for stroke in strokes))
        return {"strokes": strokes}
    names = {"arrow": ("x1", "y1", "x2", "y2"), "pin": ("x", "y")}.get(kind, ("x", "y", "w", "h"))
    return {name: number(value.get(name)) for name in names}


def element(value):
    expect(isinstance(value, dict) and value.get("relation") in RELATIONS)
    place = value.get("place")
    expect(isinstance(place, dict))
    return {
        "relation": value["relation"],
        "name": one_line(value.get("name"), 1000),
        "selector": one_line(value.get("selector"), 4000),
        "text": one_line(value.get("text"), 1000),
        "place": {"x": number(place.get("x")), "y": number(place.get("y"))},
    }


# On its way out


def in_words(idea, number, read=read_json):
    """Round `number` of `idea` for the agent that has to act on it."""
    folder = idea.round_folder(number)
    feedback = read(folder / "feedback.json")
    pictures = read(folder / "pictures.json") or {}
    sent_at = time.strftime("%Y-%m-%d %H:%M", time.localtime(feedback["sentAt"]))
    lines = ["FEEDBACK on %s, round %d (sent %s)" % (idea, number, sent_at)]
    if delivery_state(folder) == "started":
        lines.append(
            "You may have this already: an earlier `sketch wait` was killed while giving it."
        )
    if feedback["picked"]:
        version = feedback["picked"]
        lines += [
            "",
            "PICKED: version %s. This is the one the owner wants." % version,
            "  Its files as they were when it was picked: %s" % (folder / "files" / feedback["pickedFiles"]),
        ]
    for index, screen in enumerate(feedback["screens"], 1):
        lines += ["", *_screen_in_words(idea, folder, screen, pictures, index)]
        for position, note in enumerate(feedback["notes"], 1):
            if note.get("screen") == index:
                lines += _note_in_words("%d.%d" % (number, position), note)
    replies = [(n, note) for n, note in enumerate(feedback["notes"], 1) if note["kind"] == "reply"]
    if replies:
        lines += ["", "Replies to your questions"]
        for position, note in replies:
            lines.append("  %d.%d  on your question at note %s: %s"
                         % (number, position, note["to"], _quoted(note["text"])))
    return "\n".join(lines)


def _screen_in_words(idea, folder, screen, pictures, index):
    view = screen["view"]
    if screen["viewName"]:
        view = "%s (%s)" % (screen["viewName"], view) if view else screen["viewName"]
    lines = [
        "Version %s, view %s, window %d×%d, %s%s"
        % (
            screen["version"],
            view or "at the start",
            screen["width"],
            screen["height"],
            "dark" if screen["dark"] else "light",
            ", touch screen" if screen["touch"] else "",
        )
    ]
    picture = (pictures.get("pictures") or {}).get(str(index))
    if picture:
        lines.append("  Picture, with the drawing on it: %s" % (folder / picture["file"]))
        if picture.get("shifted", 0) >= 4:
            lines.append(
                "    (Drawn on this computer, where the text is laid out up to %d px differently "
                "than on the owner's. Go by the elements named below.)" % picture["shifted"]
            )
    else:
        problem = pictures.get("problem") or "it wasn't finished in time"
        lines.append("  NO PICTURE: %s" % problem)
    folder_to_edit = idea.version_folder(screen["version"])
    if folder_to_edit.is_dir():
        lines.append("  Folder to edit: %s" % folder_to_edit)
    else:
        lines.append("  This version is gone: there is no folder %s any more" % folder_to_edit)
    lines.append("  Files as they were on screen: %s" % (folder / "files" / screen["files"]))
    return lines


def _note_in_words(number, note):
    lines = ["  %s  %s: %s" % (number, KINDS[note["kind"]], _quoted(note["text"]))]
    for found in note["elements"]:
        words = '"%s"' % found["name"] if found["name"] else "an unnamed element"
        inside = found["text"]
        lines.append(
            "       %s %s  [%s]%s"
            % (
                RELATIONS[found["relation"]],
                words,
                found["selector"],
                ' text "%s"' % inside if inside and inside != found["name"] else "",
            )
        )
    return lines


def _quoted(words):
    return "“%s”" % words.replace("\n", "\n         ") if words else "(no words, see the drawing)"
