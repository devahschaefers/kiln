"""Finding, starting and stopping the page server of this computer. There is one for all apps."""

import contextlib
import fcntl
import hashlib
import http.client
import os
import socket
import subprocess
import sys
import time
import urllib.parse

import page_server
from files import Problem, locked, read_json, write_json
from ideas import made_ideas_folder
from private_address import find_private_address

NOT_ON_TAILSCALE = (
    "Tailscale isn't connected on this computer, so this link works only on the computer itself."
)


def folder():
    # Only this user may look: the key to the page server is in here
    page = made_ideas_folder() / ".page"
    page.mkdir(exist_ok=True, mode=0o700)
    return page


class RunningPage:
    def __init__(self, about):
        self.pid = about["pid"]
        self.port = about["port"]
        self.ip = about["ip"]
        self.fingerprint = about["fingerprint"]
        self._headers = {"X-Sketch-Key": about["key"]}

    def link(self, *path, **query):
        address = "http://%s:%d/%s" % (self.ip or "127.0.0.1", self.port, "/".join(path))
        return address + ("?" + urllib.parse.urlencode(query) if query else "")

    def tell_to_stop(self):
        connection = self._connection(timeout=5)
        connection.request("POST", "/-/stop", headers=self._headers)
        connection.getresponse().read()

    def _connection(self, timeout):
        return http.client.HTTPConnection("127.0.0.1", self.port, timeout=timeout)

    def waiting_lines(self, app, idea, until=None):
        """Connects as a waiting command and gives each line the page server says, until the
        connection ends or the time is `until`."""
        connection = self._connection(timeout=10)
        query = urllib.parse.urlencode({"app": app, "idea": idea})
        connection.request("GET", "/-/wait?" + query, headers=self._headers)
        wire = connection.sock  # the connection itself lets go of it once it has the answer
        with connection.getresponse() as answer:
            if answer.status != 200:
                raise Problem(answer.read().decode("utf-8", "replace"))
            while True:
                # The page server says something every 5 seconds
                left = 20 if until is None else until - time.monotonic()
                if left <= 0:
                    return
                wire.settimeout(min(left, 20))
                try:
                    line = answer.readline()
                except socket.timeout:
                    return
                if not line:
                    return
                yield line


def find():
    """The RunningPage, or None. A page server holds a lock for as long as it lives, so one that
    was killed is never taken for running."""
    with open(str(folder() / "running.lock"), "a") as file:
        try:
            fcntl.flock(file, fcntl.LOCK_SH | fcntl.LOCK_NB)
            return None
        except OSError:
            pass
    about = read_json(folder() / "running.json")
    # It holds the lock a moment before it has written where it is
    return RunningPage(about) if about and about.get("pid") else None


def start(as_this_build=False):
    """The RunningPage, started if there was none. With `as_this_build` one of another build of
    this tool, or at an address this computer no longer has, is replaced."""
    with locked(folder() / "starting.lock") as starting:
        running = find()
        if running and as_this_build:
            address = find_private_address()
            same_address = running.ip == (address.ip if address else None)
            if running.fingerprint != page_server.tool_fingerprint() or not same_address:
                with contextlib.suppress(ProcessLookupError):
                    os.kill(running.pid, 15)
                _until(lambda: not find(), 10)
                running = None
        if running:
            return running
        log = folder() / "log.txt"
        with open(str(log), "ab") as output:
            # The page server holds the lock too until it can be found. If this command is killed
            # before that, another one still sees that a page is starting.
            starting_lock = str(starting.fileno())
            command = [
                sys.executable, str(page_server.TOOL / "sketch"), "serve-page", starting_lock,
            ]
            started = subprocess.Popen(
                command, stdin=subprocess.DEVNULL, stdout=output, stderr=output, cwd="/",
                start_new_session=True, pass_fds=[starting.fileno()],
            )

        def ready():
            # Until it has written where it is, what the one before it wrote is still there
            found = find()
            return found if found and found.pid == started.pid else started.poll() is not None

        running = _until(ready, 15)
        if not isinstance(running, RunningPage):
            started.kill()
            words = log.read_text("utf-8", "replace").strip().splitlines()[-1:]
            raise Problem("The page didn't start. %s has: %s" % (log, " ".join(words)))
        return running


def stop():
    """Stops the page and ends the commands that wait. False if it wasn't running."""
    with locked(folder() / "starting.lock"):
        running = find()
        if not running:
            return False
        try:
            running.tell_to_stop()
        except OSError:
            with contextlib.suppress(ProcessLookupError):
                os.kill(running.pid, 15)
        if not _until(lambda: not find(), 10):
            raise Problem("The page (process %d) doesn't stop." % running.pid)
        return True


def serve(starting_lock):
    """Is the page server, until it is stopped. `starting_lock` is the open file of the lock that
    `start` passed on."""
    lock = open(str(folder() / "running.lock"), "a")
    if not _until(lambda: _taken(lock), 2):  # `find` holds it for a moment too
        raise Problem("The page is running already.")
    known = folder() / "running.json"
    before = (read_json(known) or {}).get("port")
    write_json(known, {"port": before})
    address = find_private_address()
    ports = [port for port in page_server.PORTS if port != before]
    # The same port as last time if possible, so that links given out before go on working
    if before in page_server.PORTS:
        ports.insert(0, before)
    listeners = None
    for addresses in ([address] if address else []) + [None]:
        for port in ports:
            listeners = page_server.listen(
                port,
                ["127.0.0.1"] + ([addresses.ip] if addresses else []),
                lambda port: page_server.PageServer(port, addresses),
            )
            if listeners:
                break
        if listeners:
            break
    if not listeners:
        raise Problem("All ports from %d to %d are taken." % (ports[0], page_server.PORTS[-1]))
    pages = listeners[0].RequestHandlerClass.pages
    pages.start()
    write_json(
        known,
        {
            "pid": os.getpid(),
            "port": pages.port,
            "ip": addresses.ip if addresses else None,
            "key": pages.key,
            "fingerprint": pages.fingerprint,
        },
    )
    os.close(starting_lock)
    page_server.serve(listeners)


def _taken(lock):
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return True
    except OSError:
        return False


def register_checkout(app, checkout):
    """Lets the page show the current sketch of `app` in `checkout`, and returns the name it has
    in the link."""
    name = "%s-%s" % (checkout.name, _short_hash(str(checkout)))
    path = folder() / "checkouts.json"
    with locked(folder() / "checkouts.lock"):
        known = read_json(path, {})
        of_app = known.setdefault(app, {"folders": {}})
        of_app["folders"][name] = str(checkout)
        of_app["last"] = name
        write_json(path, known)
    return name


def _short_hash(words):
    return hashlib.sha256(words.encode("utf-8")).hexdigest()[:4]


def _until(condition, seconds):
    end = time.monotonic() + seconds
    while True:
        value = condition()
        if value or time.monotonic() > end:
            return value
        time.sleep(0.02)
