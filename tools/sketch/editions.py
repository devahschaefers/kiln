"""Editions: a sketch's files exactly as they were at one moment.

The page never shows the folder an agent is editing, but an edition of it. So a sketch can't change
under a drawing, no half-saved change is ever seen, and a round keeps what was really on screen.
Editions are named after their content, and files they have in common are stored once.
"""

import hashlib
import json
import re
import threading

from files import Problem, read_json, read_sketch_file, sketch_files, write_json, write_whole

EDITION = re.compile(r"[0-9a-f]{24}\Z")


class Editions:
    def __init__(self, folder):
        self.folder = folder
        self._paths = {}
        self._lock = threading.Lock()

    def keep(self, sketch):
        """Keeps the files now in the folder `sketch` and returns the edition's name."""
        hashes = {}
        for relative in sketch_files(sketch):
            content = read_sketch_file(sketch, relative)
            name = hashlib.sha256(content).hexdigest()
            stored = self.folder / "files" / name
            if not stored.exists():
                stored.parent.mkdir(parents=True, exist_ok=True)
                write_whole(stored, content)
            hashes[relative] = name
        if "index.html" not in hashes:
            raise Problem("There is no index.html in %s." % sketch)
        listing = json.dumps(hashes, sort_keys=True)
        edition = hashlib.sha256(listing.encode("utf-8")).hexdigest()[:24]
        if not self.has(edition):
            write_json(self.folder / (edition + ".json"), hashes)
        return edition

    def paths(self, edition):
        """`{relative path: name of the stored file}`, or None if there is no such edition."""
        if not EDITION.match(edition):
            return None
        with self._lock:
            if edition not in self._paths:
                found = read_json(self.folder / (edition + ".json"))
                if found is None:
                    return None
                self._paths[edition] = found
            return self._paths[edition]

    def has(self, edition):
        return self.paths(edition) is not None

    def read(self, edition, relative):
        """A file's content, or None. Only names listed in the edition lead anywhere, so no
        spelling of a path gets out of it."""
        name = (self.paths(edition) or {}).get(relative)
        return None if name is None else (self.folder / "files" / name).read_bytes()

    def write_out(self, edition, folder):
        """Writes the edition's files into the empty folder `folder`."""
        for relative in self.paths(edition):
            path = folder / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(self.read(edition, relative))


class WatchedSketch:
    """The newest edition of a folder that is being edited."""

    def __init__(self, folder, editions):
        self.folder = folder
        self.edition = None
        self.problem = None
        self._editions = editions
        self._seen = None
        self._kept = None

    def look(self):
        """Looks at the folder again. A change counts once two looks in a row saw the same, so that
        an agent's save of several files shows as one change."""
        now = None
        try:
            now = self._stamps()
            settled = now == self._seen or self.edition is None
            self._seen = now
            if now == self._kept or not settled:
                return
            edition = self._editions.keep(self.folder)
            if self._stamps() == now:
                self._kept, self.edition, self.problem = now, edition, None
        except Problem as problem:
            self._kept, self.problem = now, str(problem)
        except OSError as problem:
            self.problem = str(problem)

    def _stamps(self):
        return {
            relative: (stat.st_ino, stat.st_size, stat.st_mtime_ns)
            for relative, stat in sketch_files(self.folder).items()
        }
