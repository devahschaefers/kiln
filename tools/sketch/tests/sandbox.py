"""A made-up computer for the tests: a home and a checkout of their own, and no Tailscale."""

import http.client
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

TOOL = Path(__file__).resolve().parents[1]
sys.dont_write_bytecode = True
sys.path.insert(0, str(TOOL))

import chrome  # noqa: E402

CHROME = chrome.find_chrome()  # looked for before HOME is another


def free_ports():
    """The first of some ports nobody uses, far from the tool's own."""
    for first in range(12000 + os.getpid() % 500 * 40, 32000, 40):
        with socket.socket() as trial:
            if trial.connect_ex(("127.0.0.1", first)) != 0:
                return first


class SandboxTest(unittest.TestCase):
    tailscale = {"BackendState": "Stopped"}

    def setUp(self):
        self.root = Path(os.path.realpath(tempfile.mkdtemp(prefix="sketch-test-")))
        self.addCleanup(shutil.rmtree, str(self.root), ignore_errors=True)
        self.home = self.root / "home"
        self.home.mkdir()
        self.checkout = self.root / "checkout"
        shutil.copytree(
            str(TOOL), str(self.checkout / "tools/sketch"), ignore=shutil.ignore_patterns("tests", "__pycache__")
        )
        self.current = self.checkout / "sketches/post"
        shutil.copytree(str(TOOL / "tests/example"), str(self.current))
        programs = self.root / "bin"
        programs.mkdir()
        self.set_tailscale(self.tailscale)
        self.environment = dict(
            os.environ,
            HOME=str(self.home),
            PATH="%s:%s" % (programs, os.environ["PATH"]),
            SKETCH_PORT=str(free_ports()),
            SKETCH_CHROME="",
        )
        self.ideas = self.home / ".local/share/kiln-sketch"
        self.started = []
        self.addCleanup(self.end)

    def set_tailscale(self, status):
        program = self.root / "bin/tailscale"
        program.write_text("#!/bin/sh\ncat <<'END'\n%s\nEND\n" % json.dumps(status))
        program.chmod(0o755)

    def end(self):
        for process in self.started:
            if process.poll() is None:
                process.kill()
            process.wait()
            process.stdout.close()
        self.sketch("stop", expect=None)

    def command(self, *arguments):
        return [sys.executable, str(self.checkout / "tools/sketch/sketch"), *arguments]

    def sketch(self, *arguments, expect=0):
        """Runs the command and returns what it printed."""
        done = subprocess.run(
            self.command(*arguments), env=self.environment, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, universal_newlines=True, timeout=60,
        )
        if expect is not None:
            self.assertEqual(done.returncode, expect, done.stdout)
        return done.stdout

    def start(self, *arguments):
        process = subprocess.Popen(
            self.command(*arguments), env=self.environment, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, universal_newlines=True,
        )
        self.started.append(process)
        return process

    def link(self, *arguments):
        words = self.sketch("open", *arguments)
        return next(line for line in words.splitlines() if "Link" in line).split(": ")[1]

    @property
    def running(self):
        return json.loads((self.ideas / ".page/running.json").read_text())

    def request(self, method, path, body=None, host=None, address="127.0.0.1", **headers):
        """(status, content) for a request with exactly these headers."""
        port = self.running["port"]
        connection = http.client.HTTPConnection(address, port, timeout=10)
        connection.putrequest(method, path, skip_host=True, skip_accept_encoding=True)
        connection.putheader("Host", host or "127.0.0.1:%d" % port)
        for name, value in headers.items():
            connection.putheader(name.replace("_", "-"), value)
        if body is not None and "Content_Length" not in headers:
            connection.putheader("Content-Length", str(len(body)))
        connection.endheaders(body)
        answer = connection.getresponse()
        content = answer.read()
        self.answer_headers = answer.headers
        connection.close()
        return answer.status, content.decode("utf-8", "replace")

    def state(self, path="app=post&idea=bigger"):
        """What the page server tells a page that connects."""
        port = self.running["port"]
        connection = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
        connection.request("GET", "/-/events?" + path)
        with connection.getresponse() as answer:
            for line in answer:
                if line.startswith(b"data: {"):
                    return json.loads(line[6:])

    def feedback(self, **changes):
        """Feedback as the page sends it, on version A."""
        edition = self.state()["versions"][0]["edition"]
        note = {
            "kind": "box", "text": "Make this bigger", "shape": {"x": 10, "y": 10, "w": 90, "h": 40},
            "elements": [{
                "relation": "around", "name": "Write button", "selector": '[data-name="Write button"]',
                "text": "Write", "place": {"x": 12, "y": 14},
            }],
        }
        screen = {
            "version": "A", "edition": edition, "view": "#/inbox", "viewName": "Inbox",
            "width": 800, "height": 600, "dark": False, "touch": False, "scrollbars": False,
            "html": "<html><head></head><body><button data-name='Write button'>Write</button></body></html>",
            "notes": [note],
        }
        sent = {
            "app": "post", "idea": "bigger", "sendId": os.urandom(8).hex(), "picked": None,
            "shown": {"A": edition}, "screens": [screen], "replies": [],
        }
        sent.update(changes)
        return sent

    def send(self, feedback, **headers):
        port = self.running["port"]
        headers = {
            "Origin": "http://127.0.0.1:%d" % port, "Content_Type": "application/json", **headers,
        }
        return self.request("POST", "/-/send", json.dumps(feedback).encode(), **headers)
