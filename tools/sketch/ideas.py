"""What is on disk: the current sketches in the repo, and the ideas being worked on outside it.

    ~/.local/share/kiln-sketch/<app>/<idea>/
        idea.json               what each version was copied from, and its title
        versions/A/ B/ ...      the folders an agent edits
        rounds/1/ 2/ ...        one for each time the owner pressed Send:
            feedback.json           what they sent; never changed afterwards
            files/A/ ...            the versions as they were on screen
            frozen/1.html ...       what was on screen, one for each screen drawn on
            pictures/1.png ...      the same with the drawing on it
            pictures.json           whether the pictures are there, or why not
            delivery.json           whether an agent has been given it
            answers.json            what the agent answered to each note

Nothing here is ever deleted by this tool.
"""

import os
import re
import shutil
import tempfile
import time
from pathlib import Path

from files import Problem, appear, copy_sketch, locked, read_json, write_json

NAME = re.compile(r"[a-z0-9][a-z0-9-]{0,59}\Z")
VERSION = re.compile(r"[A-Z]\Z")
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
            # Another agent made it in the meantime
            shutil.rmtree(str(unfinished), ignore_errors=True)
            return False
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

    def add_version(self, source, title):
        """Adds a version copied from `source` ("current" or a version) and returns its letter."""
        if source == "current":
            folder = existing_current_sketch(self.app)
        elif source in self.versions():
            folder = self.version_folder(source)
        else:
            raise Problem("%s has no version %s to copy from." % (self, source))
        with self.lock():
            last = self.versions()[-1]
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
        try:
            names = os.listdir(str(self.folder / "rounds"))
        except FileNotFoundError:
            return []
        return sorted(int(name) for name in names if name.isdigit())

    def add_round(self, feedback, frozen, editions):
        """Stores what the owner sent as a new round and returns its number. `frozen` holds the
        HTML of each screen. What was sent before under the same `sendId` is not stored again: a
        page whose connection broke sends once more, since it can't know whether it arrived."""
        with self.lock():
            rounds = self.rounds()
            for number in reversed(rounds):
                known = read_json(self.round_folder(number) / "feedback.json")
                if known["sendId"] == feedback["sendId"]:
                    return number
            number = rounds[-1] + 1 if rounds else 1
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


def delivery_state(round_folder, read=read_json):
    """None, "started" (an agent may have been given it, or not) or "delivered"."""
    return (read(round_folder / "delivery.json") or {}).get("state")


def set_delivery_state(round_folder, state):
    write_json(round_folder / "delivery.json", {"state": state, "at": time.time()})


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
    return {"from": source, "title": title, "madeAt": time.time()}


def _made(folder):
    folder.mkdir(parents=True, exist_ok=True)
    return folder
