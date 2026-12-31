"""What is on disk: the current sketches in the repo, and the ideas being worked on outside it.

    ~/.local/share/kiln-sketch/<app>/<idea>/
        idea.json               what each version was copied from, its title, and which chat made it
        versions/A/ B/ ...      the folders an agent edits
        rounds/1/ 2/ ...        one for each time the owner pressed Send:
            feedback.json           what they sent; never changed afterwards
            files/A/ ...            the versions as they were on screen
            frozen/1.html ...       what was on screen, one for each screen drawn on
            pictures/1.png ...      the same with the drawing on it
            pictures.json           whether the pictures are there, or why not
            delivery.json           whether an agent has been given it, and in which chat
            answers.json            what the agent answered to each note

Nothing here is ever deleted by this tool. A round needs only its own folder, so whole rounds and
whole ideas can be deleted by hand. Its pictures can be drawn again from the rest of it.
"""

import json
import os
import platform
import re
import shutil
import tempfile
import time
from pathlib import Path

from files import Problem, appear, copy_sketch, locked, read_json, write_json

NAME = re.compile(r"[a-z0-9][a-z0-9-]{0,59}\Z")
VERSION = re.compile(r"[A-Z]\Z")
ROUND = re.compile(r"[1-9][0-9]{0,5}\Z")
CHECKOUT = Path(__file__).resolve().parents[2]
ANSWERS = ("working", "done", "question")


def ideas_folder():
    return Path.home() / ".local/share/kiln-sketch"


def made_ideas_folder():
    """The same, there for sure. Ideas are private, so only this user may look."""
    ideas_folder().mkdir(parents=True, exist_ok=True, mode=0o700)
    return ideas_folder()


def checked_name(name, what):
    if not NAME.match(name):
        raise Problem(
            "%r can't be the name of an %s: use small letters, digits and dashes." % (name, what)
        )
    return name


def current_sketch(app, checkout=CHECKOUT):
    return Path(checkout) / "sketches" / checked_name(app, "app")


def existing_current_sketch(app, checkout=CHECKOUT):
    folder = current_sketch(app, checkout)
    if not (folder / "index.html").is_file():
        raise Problem(
            "There is no current sketch of %s in this checkout: %s/index.html doesn't exist. "
            "tools/sketch/README.md says what a sketch folder is." % (app, folder)
        )
    return folder


class Idea:
    def __init__(self, app, name):
        self.app = checked_name(app, "app")
        self.name = checked_name(name, "idea")
        self.folder = ideas_folder() / app / name

    def __str__(self):
        return "%s / %s" % (self.app, self.name)

    def exists(self):
        return (self.folder / "idea.json").is_file()

    def make(self):
        """Makes the idea with version A, a copy of the current sketch. False if it was there."""
        if self.exists():
            return False
        source = existing_current_sketch(self.app)
        (made_ideas_folder() / self.app).mkdir(exist_ok=True)
        unfinished = Path(tempfile.mkdtemp(prefix=".unfinished-", dir=str(self.folder.parent)))
        try:
            copy_sketch(source, unfinished / "versions" / "A")
            write_json(unfinished / "idea.json", {"versions": {"A": _origin("current", "")}})
            appear(unfinished, self.folder)
        except FileExistsError:
            shutil.rmtree(str(unfinished), ignore_errors=True)
            if not self.exists():
                raise Problem("%s is there but isn't an idea: it has no idea.json." % self.folder)
            return False  # another agent made it in the meantime
        except BaseException:
            shutil.rmtree(str(unfinished), ignore_errors=True)
            raise
        return True

    def lock(self):
        return locked(self.folder / ".changing")

    # Versions

    def version_folder(self, version):
        return self.folder / "versions" / version

    def versions(self):
        try:
            names = os.listdir(str(self.folder / "versions"))
        except FileNotFoundError:
            return []
        return sorted(name for name in names if VERSION.match(name))

    def versions_ever(self):
        """Those whose folder is gone too: an agent removed or renamed it."""
        about = read_json(self.folder / "idea.json")
        return sorted({*self.versions(), *about["versions"]})

    def add_version(self, source, title):
        """Adds a version copied from `source` ("current" or a version) and returns its letter."""
        if source == "current":
            folder = existing_current_sketch(self.app)
        elif source in self.versions():
            folder = self.version_folder(source)
        else:
            raise Problem("%s has no version %s to copy from." % (self, source))
        with self.lock():
            # Not the letter of one that is gone, for there are rounds about that
            last = max(self.versions_ever(), default="@")
            if last == "Z":
                raise Problem("%s already has a version Z. Start another idea." % self)
            version = chr(ord(last) + 1)
            about = read_json(self.folder / "idea.json")
            about["versions"][version] = _origin(source, title)
            write_json(self.folder / "idea.json", about)
            copy_sketch(folder, self.version_folder(version))
        return version

    # Rounds

    def round_folder(self, number):
        return self.folder / "rounds" / str(number)

    def rounds(self):
        return [n for n in self._round_numbers() if (self.round_folder(n) / "feedback.json").is_file()]

    def _round_numbers(self):
        try:
            names = os.listdir(str(self.folder / "rounds"))
        except FileNotFoundError:
            return []
        return sorted(int(name) for name in names if ROUND.match(name))

    def add_round(self, feedback, frozen, editions):
        """Stores what the owner sent as a new round and returns its number. `frozen` holds the
        HTML of each screen. Notes that are in a round already are left out; if nothing is left,
        it is the number of the last round."""
        with self.lock():
            rounds = self.rounds()
            known = [read_json(self.round_folder(number) / "feedback.json") for number in rounds]
            news = without_known(feedback, frozen, known)
            if news is None:
                return rounds[-1]
            feedback, frozen = news
            number = max(self._round_numbers(), default=0) + 1
            parent = self.folder / "rounds"
            parent.mkdir(exist_ok=True)
            unfinished = Path(tempfile.mkdtemp(prefix=".unfinished-", dir=str(parent)))
            try:
                for name, edition in feedback["files"].items():
                    editions.write_out(edition, _made(unfinished / "files" / name))
                _made(unfinished / "pictures")
                for index, html in enumerate(frozen, 1):
                    page = _made(unfinished / "frozen") / ("%d.html" % index)
                    page.write_text(html, "utf-8")
                write_json(unfinished / "feedback.json", dict(feedback, sentAt=time.time()))
                appear(unfinished, self.round_folder(number))
            except BaseException:
                shutil.rmtree(str(unfinished), ignore_errors=True)
                raise
            return number

    def undelivered_rounds(self):
        return [n for n in self.rounds() if delivery_state(self.round_folder(n)) != "delivered"]

    def answer(self, numbers, state, text):
        """Stores the agent's answer to the notes `numbers`, each a (round, note)."""
        with self.lock():
            for number, note in numbers:
                feedback = read_json(self.round_folder(number) / "feedback.json")
                if feedback is None or not 1 <= note <= len(feedback["notes"]):
                    raise Problem("%s has no note %d.%d." % (self, number, note))
            for number, note in numbers:
                path = self.round_folder(number) / "answers.json"
                answers = read_json(path, {})
                answers[str(note)] = {"state": state, "text": text, "at": time.time()}
                write_json(path, answers)


def without_known(feedback, frozen, rounds):
    """The same `(feedback, frozen screens)` without the notes that are in one of `rounds`, or None
    if there is nothing new in it. A page whose connection broke sends once more what may have
    arrived, for it can't know."""
    known = {_essence(note) for earlier in rounds for note in earlier["notes"] if "key" in note}
    notes = [note for note in feedback["notes"] if _essence(note) not in known]
    picks = [earlier["picked"] for earlier in rounds if earlier["picked"]]
    if not notes and (not feedback["picked"] or picks[-1:] == [feedback["picked"]]):
        return None
    kept = sorted({note["screen"] for note in notes if "screen" in note})
    renumbered = {old: new for new, old in enumerate(kept, 1)}
    notes = [
        dict(note, screen=renumbered[note["screen"]]) if "screen" in note else note for note in notes
    ]
    screens = [feedback["screens"][number - 1] for number in kept]
    return dict(feedback, notes=notes, screens=screens), [frozen[number - 1] for number in kept]


def _essence(note):
    """What makes it another note when it changes: the owner may have gone on writing in it."""
    return json.dumps([note["key"], note["text"], note.get("shape")], sort_keys=True)


def delivery_state(round_folder, read=read_json):
    """None, "started" (an agent may have been given it, or not) or "delivered"."""
    return (read(round_folder / "delivery.json") or {}).get("state")


def set_delivery_state(round_folder, state):
    write_json(round_folder / "delivery.json", {"state": state, "at": time.time(), "chat": this_chat()})


def all_ideas():
    found = []
    for app in _names_in(ideas_folder()):
        for name in _names_in(ideas_folder() / app):
            idea = Idea(app, name)
            if idea.exists():
                found.append(idea)
    return found


def _names_in(folder):
    try:
        return sorted(name for name in os.listdir(str(folder)) if NAME.match(name))
    except (FileNotFoundError, NotADirectoryError):
        return []


def _origin(source, title):
    return {"from": source, "title": title, "madeAt": time.time(), "chat": this_chat()}


def this_chat():
    """Where the agent that runs this command can be found again, as far as its surroundings say."""
    known = {
        "computer": platform.node(),
        "t3Thread": os.environ.get("T3CODE_THREAD_ID"),
        "claudeSession": os.environ.get("CLAUDE_CODE_SESSION_ID"),
    }
    return {name: value for name, value in known.items() if value}


def _made(folder):
    folder.mkdir(parents=True, exist_ok=True)
    return folder
