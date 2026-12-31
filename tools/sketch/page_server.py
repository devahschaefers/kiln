"""The program behind the page: shows ideas in a browser, follows changes on disk, takes feedback.

It keeps nothing in memory that matters. All it knows is on disk (ideas.py), so it can be stopped,
or replaced by a newer one, at any time.
"""

import hashlib
import json
import mimetypes
import os
import queue
import re
import secrets
import select
import socket
import socketserver
import sys
import threading
import time
import traceback
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, unquote, urlsplit

import feedback as feedbacks
from chrome import end_browsers, remove_leftovers
from editions import Editions, WatchedSketch
from files import JsonCache, Problem
from ideas import Idea, all_ideas, current_sketch, delivery_state, ideas_folder
from pictures import draw_pictures

TOOL = Path(__file__).resolve().parent
FIRST_PORT = int(os.environ.get("SKETCH_PORT", 7538))  # "sket" on the keys of a phone
PORTS = range(FIRST_PORT, FIRST_PORT + 20)

LOOK_EVERY = 0.05  # seconds, while a page is open
LOOK_EVERY_FOR_AGENTS = 0.5

mimetypes.add_type("text/javascript", ".js")
mimetypes.add_type("text/javascript", ".mjs")
mimetypes.add_type("font/woff2", ".woff2")
mimetypes.add_type("font/ttf", ".ttf")
mimetypes.add_type("image/webp", ".webp")
mimetypes.add_type("image/avif", ".avif")

# A sketch uses no network, and no other page may show ours in a frame and have it clicked.
SKETCH_POLICY = (
    "default-src 'self' 'unsafe-inline' data: blob:; form-action 'none'; frame-ancestors 'self'"
)
FROZEN_POLICY = SKETCH_POLICY + "; script-src 'none'"
PAGE_POLICY = (
    "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; "
    "base-uri 'none'; form-action 'none'; frame-ancestors 'self'"
)

# What a frozen screen is put into. It has the address of a file of the sketch, so that the
# sketch's relative links work in it.
FROZEN_FRAME = b"<!doctype html><title></title>"

# What a live sketch gets before its own scripts
IN_SKETCH = b'<script src="/-/page/in-sketch.js"></script>'
BEFORE_THE_SCRIPTS = re.compile(rb"(?:\xef\xbb\xbf)?(?:\s*(?:<!--.*?-->\s*)*<!doctype[^>]*>)?", re.I | re.S)

# On a frozen screen nothing is hovered or focused any more, so what was carries an attribute.
MOMENTARY = re.compile(r":(hover|focus-visible|focus-within|focus|active)(?![\w-])")


def tool_files():
    return sorted(TOOL.glob("*.py")) + sorted((TOOL / "page").iterdir())


def tool_fingerprint():
    """Names the tool as it is on disk now, to see whether a running page is of another build."""
    digest = hashlib.sha256()
    for path in tool_files():
        digest.update(path.name.encode() + b"\0" + path.read_bytes() + b"\0")
    return digest.hexdigest()[:16]


_logged = set()


def log_once(words):
    """Writes to the log. What goes wrong at each look at a folder is in it once, and a full disk,
    which may be what went wrong, stops nothing."""
    if words in _logged or len(_logged) > 1000:
        return
    _logged.add(words)
    try:
        print(words, file=sys.stderr, flush=True)
    except OSError:
        pass


class ShownIdea:
    """An idea as the pages and agents connected to it see it."""

    def __init__(self, idea, editions):
        self.idea = idea
        self.pages = 0
        self.waiting = 0  # `sketch wait` commands connected right now
        self.state = None
        self.changes = 0
        self._editions = editions
        self._json = JsonCache()
        self._sketches = {}
        self._views = {}
        self._known_rounds = set()
        self._looking = threading.Lock()

    def look(self):
        """Reads again what has changed on disk. True if that changed the state."""
        with self._looking:
            state = self._read()
            if state == self.state:
                return False
            self.state = state
            self.changes += 1
            return True

    def _read(self):
        idea = self.idea
        try:
            about = self._json.read(idea.folder / "idea.json", {}).get("versions", {})
        except Problem:
            about = {}  # The titles, which one can do without. The agent hears of it from `sketch`
        versions = []
        for name in idea.versions():
            origin = about.get(name, {})
            shown = self._version(name, idea.version_folder(name))
            shown.update({"title": origin.get("title", ""), "from": origin.get("from", "")})
            versions.append(shown)
        rounds = [self._round(number) for number in idea.rounds()]
        picked = [r["picked"] for r in rounds if r["picked"]]
        return {
            "app": idea.app,
            "idea": idea.name,
            "versions": versions,
            "rounds": rounds,
            "picked": picked[-1] if picked else None,
            "agentWaiting": self.waiting > 0,
        }

    def _version(self, name, folder):
        sketch = self._sketches.get(name)
        if sketch is None:
            sketch = self._sketches[name] = WatchedSketch(folder, self._editions)
        sketch.look()
        return {
            "name": name,
            "edition": sketch.edition,
            "problem": sketch.problem,
            "views": self._views_of(sketch.edition),
        }

    def _views_of(self, edition):
        if edition is None:
            return []
        if edition not in self._views:
            views = []
            try:
                for view in json.loads(self._editions.read(edition, "views.json") or b"[]"):
                    name, path = view["name"], view["path"]
                    if isinstance(name, str) and isinstance(path, str) and path.startswith("#"):
                        views.append({"name": name, "path": path})
            except (ValueError, TypeError, KeyError):
                pass  # The page then has no list of views, which the agent sees soon enough
            self._views[edition] = views
        return self._views[edition]

    def _round(self, number):
        folder = self.idea.round_folder(number)
        sent = self._json.read(folder / "feedback.json")
        if number not in self._known_rounds:
            for name, edition in sent["files"].items():
                if not self._editions.has(edition):
                    self._editions.keep(folder / "files" / name)
            self._known_rounds.add(number)
        answers = self._json.read(folder / "answers.json", {})
        return {
            "number": number,
            "sentAt": sent["sentAt"],
            "picked": sent["picked"],
            "pickedFiles": sent["pickedFiles"],
            "files": sent["files"],
            "screens": sent["screens"],
            "picturesFinished": (folder / "pictures.json").exists(),
            "delivered": delivery_state(folder, self._json.read) == "delivered",
            "deliveredAt": (self._json.read(folder / "delivery.json") or {}).get("at"),
            "notes": [
                dict(note, answer=answers.get(str(n))) for n, note in enumerate(sent["notes"], 1)
            ],
        }


class ShownCurrentSketch(ShownIdea):
    """The current sketch of an app, in one checkout of the repo. Only to look at."""

    def __init__(self, app, checkout, editions):
        super().__init__(None, editions)
        self.app = app
        self.checkout = checkout

    def _read(self):
        shown = self._version("current", current_sketch(self.app, self.checkout))
        shown.update({"title": "", "from": ""})
        return {
            "app": self.app,
            "idea": None,
            "versions": [shown],
            "rounds": [],
            "picked": None,
            "agentWaiting": False,
        }


class PageServer:
    """What all connections share."""

    def __init__(self, port, private_address):
        self.port = port
        self.key = secrets.token_hex(24)
        self.fingerprint = tool_fingerprint()
        self.files = {
            path.name: path.read_bytes() for path in tool_files() if path.parent.name == "page"
        }
        hosts = ["127.0.0.1", "localhost"]
        if private_address:
            hosts += [private_address.ip, *private_address.names]
        self.hosts = {"%s:%d" % (host, port) for host in hosts}
        self.editions = Editions(ideas_folder() / ".editions")
        self.changed = threading.Condition()
        self.stopping = False
        self._shown = {}
        self._own_folder = ideas_folder() / ".page"
        self._checkouts = self._own_folder / "checkouts.json"
        self._json = JsonCache()
        self._look = threading.Event()
        self._undrawn = queue.Queue()

    def start(self):
        for work in (self._keep_looking, self._keep_drawing):
            threading.Thread(target=work, daemon=True).start()

    # What is shown

    def shown(self, query):
        """The ShownIdea that a request is about."""
        app = query.get("app", "")
        if "idea" in query:
            idea = Idea(app, query["idea"])
            if not idea.exists():
                raise Problem("There is no idea %s." % idea)
            name = (app, idea.name)

            def make():
                return ShownIdea(idea, self.editions)

        else:
            checkout = self.checkout(app, query.get("checkout"))
            name = (app, None, checkout)

            def make():
                return ShownCurrentSketch(app, checkout, self.editions)

        with self.changed:
            if name not in self._shown:
                self._shown[name] = make()
            return self._shown[name]

    def checkout(self, app, name):
        """The folder of a checkout that `sketch open` was run in, by default the last."""
        known = self._json.read(self._checkouts, {}).get(app, {})
        folder = known.get("folders", {}).get(name or known.get("last"))
        if folder is None:
            raise Problem("No current sketch of %r was opened here." % app)
        return folder

    def connect(self, shown, pages=0, waiting=0):
        with self.changed:
            shown.pages += pages
            shown.waiting += waiting
        self._look.set()

    def look_now(self):
        self._look.set()

    def _keep_looking(self):
        while True:
            with self.changed:
                seen = [s for s in self._shown.values() if s.pages or s.waiting]
            busy = any(s.pages for s in seen)
            self._look.wait((LOOK_EVERY if busy else LOOK_EVERY_FOR_AGENTS) if seen else None)
            self._look.clear()
            for shown in seen:
                try:
                    changed = shown.look()
                except Exception:
                    log_once(traceback.format_exc())
                    time.sleep(0.5)
                    continue
                if changed:
                    with self.changed:
                        self.changed.notify_all()

    # Feedback

    def take(self, sent):
        """Stores what a page sent and returns the number of its round."""
        feedbacks.expect(isinstance(sent, dict))
        app, name = sent.get("app"), sent.get("idea")
        feedbacks.expect(isinstance(app, str) and isinstance(name, str))
        idea = Idea(app, name)
        if not idea.exists():
            raise Problem("There is no idea %s." % idea)
        checked, frozen = feedbacks.checked(sent, idea, self.editions)
        number = idea.add_round(checked, frozen, self.editions)
        self._undrawn.put((idea, number))
        self.look_now()
        return number

    def _keep_drawing(self):
        """Draws the pictures of each round, those an earlier page server was stopped in first."""
        remove_leftovers(self._own_folder)
        for idea in all_ideas():
            try:
                for number in idea.undelivered_rounds():
                    self._undrawn.put((idea, number))
            except Problem as problem:
                log_once(str(problem))
        while True:
            idea, number = self._undrawn.get()
            try:
                page = "http://127.0.0.1:%d" % self.port
                draw_pictures(idea.round_folder(number), page, self._own_folder)
            except Exception:
                log_once(traceback.format_exc())
            self.look_now()


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "sketch"
    sys_version = ""
    timeout = 60
    pages = None  # the PageServer

    def do_GET(self):
        self._respond(self._get)

    def do_POST(self):
        self._respond(self._post)

    def _respond(self, respond):
        try:
            if self.headers.get("Host", "").lower() not in self.pages.hosts:
                self._refuse(403, "This page isn't served under that name.")
            else:
                respond()
        except Problem as problem:
            self._refuse(404 if self.command == "GET" else 400, str(problem))
        except (ConnectionError, socket.timeout):
            self.close_connection = True
        except Exception:
            log_once(traceback.format_exc())
            self._refuse(500, "This went wrong in the sketch tool. Its log says how.")

    # Reading

    def _get(self):
        address = urlsplit(self.path)
        path = unquote(address.path)
        query = {k: v[0] for k, v in parse_qs(address.query, keep_blank_values=True).items()}
        parts = path.split("/")[1:]
        if parts[0] != "-":
            return self._page(parts)
        if self._from_elsewhere():
            return self._refuse(403, "Only the sketch page itself may ask for this.")
        what, rest = parts[1] if len(parts) > 1 else "", parts[2:]
        if what == "page" and len(rest) == 1 and rest[0] in self.pages.files:
            return self._tool_file(rest[0])
        if what == "picture" and not rest:
            return self._tool_file("picture.html")
        if what == "edition" and len(rest) >= 2:
            return self._edition_file(rest[0], "/".join(rest[1:]), query)
        if what == "frozen" and len(rest) == 4 and rest[2].isdigit() and rest[3].isdigit():
            idea = Idea(rest[0], rest[1])
            page = idea.round_folder(int(rest[2])) / "frozen" / ("%d.html" % int(rest[3]))
            if page.is_file():
                return self._send(200, page.read_bytes(), "text/plain; charset=utf-8")
        if what == "ideas" and not rest:
            return self._json(200, self._ideas())
        if what == "events" and not rest:
            return self._events(self.pages.shown(query))
        if what == "wait" and not rest and self._has_key():
            return self._wait(self.pages.shown(query))
        self._refuse(404, "There is nothing here.")

    def _page(self, parts):
        parts = [part for part in parts if part]
        if parts:
            query = dict(zip(("app", "idea"), parts))
            checkout = parse_qs(urlsplit(self.path).query).get("checkout")
            if checkout and "idea" not in query:
                query["checkout"] = checkout[0]
            if len(parts) > 2:
                raise Problem("There is nothing here.")
            self.pages.shown(query)
        self._tool_file("index.html")

    def _tool_file(self, name):
        kind = mimetypes.guess_type(name)[0]
        self._send(200, self.pages.files[name], kind + "; charset=utf-8", policy=PAGE_POLICY)

    def _edition_file(self, edition, path, query):
        if path == ".frozen":
            if not self.pages.editions.has(edition):
                raise Problem("There is no such edition.")
            content, kind, policy = FROZEN_FRAME, "text/html", FROZEN_POLICY
        else:
            path = path or "index.html"
            content = self.pages.editions.read(edition, path)
            if content is None:
                raise Problem("This sketch has no file %r." % path)
            kind = mimetypes.guess_type(path)[0] or "application/octet-stream"
            policy = SKETCH_POLICY
            if "live" in query and kind == "text/html":
                before = BEFORE_THE_SCRIPTS.match(content).end()
                content = content[:before] + IN_SKETCH + content[before:]
            if "frozen" in query and kind == "text/css":
                css = content.decode("utf-8", "replace")
                content = MOMENTARY.sub(r"[data-frozen-\1]", css).encode("utf-8")
        if kind.startswith("text/") or kind in ("application/json", "image/svg+xml"):
            kind += "; charset=utf-8"
        self._send(200, content, kind, policy=policy, keep="private, max-age=31536000, immutable")

    def _ideas(self):
        return [
            {"app": i.app, "idea": i.name, "versions": i.versions(), "rounds": len(i.rounds())}
            for i in all_ideas()
        ]

    # Staying connected

    def _events(self, shown):
        """Tells a page the state, and again each time it changes."""
        self._start_stream("text/event-stream")
        self._tell("event: tool\ndata: %s\n\n" % json.dumps(self.pages.fingerprint))
        self.pages.connect(shown, pages=1)
        try:
            shown.look()  # Nobody may have looked since the last page left
            told = 0
            quiet_since = time.monotonic()
            while not self.pages.stopping and not self._gone():
                with self.pages.changed:
                    if shown.changes == told:
                        self.pages.changed.wait(1)
                    state, changes = shown.state, shown.changes
                if changes != told:
                    told = changes
                    self._tell("data: %s\n\n" % json.dumps(state, ensure_ascii=False))
                    quiet_since = time.monotonic()
                elif time.monotonic() - quiet_since > 5:
                    self._tell("event: beat\ndata:\n\n")
                    quiet_since = time.monotonic()
        finally:
            self.pages.connect(shown, pages=-1)

    def _wait(self, shown):
        """Stays connected to a `sketch wait` and tells it when to look for feedback on disk."""
        self._start_stream("text/plain")
        self.pages.connect(shown, waiting=1)
        try:
            told = -1
            while not self._gone(0.05):
                if self.pages.stopping:
                    return self._tell("stopped\n")
                beat = (shown.changes, int(time.monotonic() / 5))
                if beat != told:
                    told = beat
                    self._tell("look\n")
        finally:
            self.pages.connect(shown, waiting=-1)

    def _start_stream(self, kind):
        self.close_connection = True
        self.send_response(200)
        self.send_header("Content-Type", kind + "; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Connection", "close")
        self.end_headers()

    def _tell(self, words):
        self.wfile.write(words.encode("utf-8"))
        self.wfile.flush()

    def _gone(self, patience=0):
        """Whether the other end has closed the connection."""
        readable, _, _ = select.select([self.connection], [], [], patience)
        return bool(readable) and self.connection.recv(1, socket.MSG_PEEK) == b""

    # Changing

    def _post(self):
        path = urlsplit(self.path).path
        if path == "/-/stop" and self._has_key():
            self.pages.stopping = True
            with self.pages.changed:
                self.pages.changed.notify_all()
            self._json(200, {})
            return threading.Thread(target=self.server.stop_all).start()
        if self.headers.get("Origin", "").lower() != "http://" + self.headers["Host"].lower():
            return self._refuse(403, "Only the sketch page itself may send this.")
        if self.headers.get("Content-Type", "").split(";")[0].strip() != "application/json":
            return self._refuse(415, "Feedback is sent as JSON.")
        if path != "/-/send":
            return self._refuse(404, "There is nothing here.")
        length = self.headers.get("Content-Length", "")
        if not length.isdigit():
            return self._refuse(411, "How long the feedback is wasn't said.")
        if int(length) > feedbacks.LARGEST_FEEDBACK:
            return self._refuse(413, "This is too much to send at once.")
        body = self.rfile.read(int(length))
        if len(body) < int(length):
            return self._refuse(400, "Only part of the feedback arrived.")
        try:
            sent = json.loads(body)
        except (ValueError, RecursionError):
            return self._refuse(400, "This isn't JSON.")
        self._json(200, {"round": self.pages.take(sent)})

    # Who asks

    def _from_elsewhere(self):
        """Whether the request comes from another web page. Browsers say so themselves."""
        origin = self.headers.get("Origin")
        if origin and origin.lower() != "http://" + self.headers["Host"].lower():
            return True
        return self.headers.get("Sec-Fetch-Site", "none") not in ("none", "same-origin")

    def _has_key(self):
        """Whether it is a `sketch` command of this user, who alone can read the key."""
        given = self.headers.get("X-Sketch-Key", "")
        return secrets.compare_digest(given.encode("latin-1"), self.pages.key.encode())

    # Answering

    def _send(self, status, content, kind, policy=PAGE_POLICY, keep="no-store"):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(content)))
        self.send_header("Cache-Control", keep)
        self.send_header("Content-Security-Policy", policy)
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.end_headers()
        self.wfile.write(content)

    def _json(self, status, value):
        content = json.dumps(value, ensure_ascii=False).encode("utf-8")
        self._send(status, content, "application/json; charset=utf-8")

    def _refuse(self, status, why):
        self.close_connection = True
        try:
            self._send(status, why.encode("utf-8"), "text/plain; charset=utf-8")
        except OSError:
            pass

    def log_message(self, *_):
        pass


class Listener(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 64

    def __init__(self, address, handler):
        super().__init__(address, handler)
        self.stop_all = lambda: None

    def server_bind(self):
        # Not HTTPServer's, which looks up this computer's name on the network
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]

    def handle_error(self, request, client_address):
        if not isinstance(sys.exc_info()[1], (ConnectionError, socket.timeout)):
            log_once(traceback.format_exc())


def listen(port, addresses, pages_of):
    """Listeners on `port` of all `addresses`, or None if it is taken on one of them."""
    handler = type("PageHandler", (Handler,), {})
    listeners = []
    try:
        for address in addresses:
            # A program that listens on all addresses doesn't stop us from binding one of them on
            # every system, but it would no longer be reached there
            with socket.socket() as trial:
                trial.settimeout(0.3)
                if trial.connect_ex((address, port)) == 0:
                    raise OSError("taken")
            listeners.append(Listener((address, port), handler))
    except OSError:
        for listener in listeners:
            listener.server_close()
        return None
    handler.pages = pages_of(port)
    return listeners


def serve(listeners):
    """Serves until stopped through the page itself."""
    done = threading.Event()

    def stop_all():
        time.sleep(0.3)  # for the answer, and for telling the waiting commands
        done.set()

    for listener in listeners:
        listener.stop_all = stop_all
        threading.Thread(target=listener.serve_forever, daemon=True).start()
    done.wait()
    end_browsers()
