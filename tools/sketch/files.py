"""Files as this tool reads and writes them: whole or not at all, and never through a link."""

import contextlib
import fcntl
import json
import os
import shutil
import tempfile
from pathlib import Path

LARGEST_FILE = 16 * 1024 * 1024
LARGEST_SKETCH = 64 * 1024 * 1024
MOST_FILES = 2000


class Problem(Exception):
    """Something the person or agent at the other end has to be told, in words for them."""


def write_whole(path, content):
    """Puts `content` (bytes or text) at `path` so that nobody ever sees half of it."""
    if isinstance(content, str):
        content = content.encode("utf-8")
    handle, unfinished = tempfile.mkstemp(prefix=".unfinished-", dir=str(path.parent))
    try:
        with os.fdopen(handle, "wb") as file:
            file.write(content)
            file.flush()
            os.fsync(file.fileno())
        os.replace(unfinished, str(path))
    except BaseException:
        with contextlib.suppress(FileNotFoundError):
            os.unlink(unfinished)
        raise


def write_json(path, value):
    write_whole(path, json.dumps(value, ensure_ascii=False, indent=1) + "\n")


def read_json(path, default=None):
    """The JSON at `path`, or `default` when there is no such file."""
    try:
        return json.loads(path.read_text("utf-8"))
    except FileNotFoundError:
        return default
    except ValueError as error:
        raise Problem("%s is broken: %s" % (path, error)) from error


class JsonCache:
    """`read_json`, reading a file again only once it has changed. For what is looked at all the
    time. What it returns is shared: don't change it."""

    def __init__(self):
        self._known = {}

    def read(self, path, default=None):
        try:
            found = os.stat(str(path))
        except FileNotFoundError:
            self._known.pop(path, None)
            return default
        stamp = (found.st_ino, found.st_size, found.st_mtime_ns)
        known = self._known.get(path)
        if known is None or known[0] != stamp:
            known = (stamp, read_json(path, default))
            self._known[path] = known
        return known[1]


@contextlib.contextmanager
def locked(path):
    """Holds the lock at `path`. The system lets go of it when the process ends, however it ends."""
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(str(path), "a") as file:
        fcntl.flock(file, fcntl.LOCK_EX)
        yield file


def sketch_files(folder):
    """The files of a sketch as `{relative path: stat}`. Hidden files and links are not part of a
    sketch: a link could lead to any file of this computer."""
    if os.path.islink(str(folder)):
        raise Problem("%s is a link, which a sketch folder can't be." % folder)
    found = {}
    size = 0
    folders = [("", str(folder))]
    while folders:
        prefix, path = folders.pop()
        try:
            entries = list(os.scandir(path))
        except FileNotFoundError:
            if not prefix:
                raise Problem("The folder %s is gone." % folder)
            continue
        for entry in entries:
            if entry.name.startswith(".") or entry.is_symlink():
                continue
            relative = prefix + entry.name
            if entry.is_dir(follow_symlinks=False):
                folders.append((relative + "/", entry.path))
            elif entry.is_file(follow_symlinks=False):
                try:
                    stat = os.stat(entry.path, follow_symlinks=False)
                except FileNotFoundError:
                    continue
                size += stat.st_size
                if stat.st_size > LARGEST_FILE:
                    raise Problem("%s is too large for a sketch (over 16 MB)." % relative)
                found[relative] = stat
        if len(found) > MOST_FILES or size > LARGEST_SKETCH:
            raise Problem("This sketch is too large (at most 2000 files and 64 MB).")
    return found


def read_sketch_file(folder, relative):
    handle = os.open(os.path.join(str(folder), relative), os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(handle, "rb") as file:
        return file.read()


def copy_sketch(source, target):
    """Copies the files of the sketch in `source` to the folder `target`, which must not exist yet.
    It appears there complete."""
    target.parent.mkdir(parents=True, exist_ok=True)
    unfinished = Path(tempfile.mkdtemp(prefix=".unfinished-", dir=str(target.parent)))
    try:
        for relative in sketch_files(source):
            copy = unfinished / relative
            copy.parent.mkdir(parents=True, exist_ok=True)
            copy.write_bytes(read_sketch_file(source, relative))
        appear(unfinished, target)
    except BaseException:
        shutil.rmtree(str(unfinished), ignore_errors=True)
        raise


def appear(unfinished, target):
    """Moves a finished folder to its place. Fails with FileExistsError rather than replace one."""
    os.chmod(str(unfinished), 0o755)
    if target.exists():
        raise FileExistsError(str(target))
    try:
        os.rename(str(unfinished), str(target))
    except OSError as error:
        if target.exists():
            raise FileExistsError(str(target)) from error
        raise
