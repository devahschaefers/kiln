"""A Chrome of our own without a window, driven over a pipe. No port, no packages."""

import json
import os
import select
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

COMMANDS = ("google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "chrome",
            "microsoft-edge", "brave-browser")
MAC_APPS = (
    "Google Chrome.app/Contents/MacOS/Google Chrome",
    "Chromium.app/Contents/MacOS/Chromium",
    "Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    "Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
    "Brave Browser.app/Contents/MacOS/Brave Browser",
    "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
)
# Where Playwright, which many projects have used here already, keeps its own
PLAYWRIGHT = (".cache/ms-playwright", "Library/Caches/ms-playwright")
PLAYWRIGHT_CHROMES = (
    "chromium_headless_shell-*/chrome-headless-shell-*/chrome-headless-shell",
    "chromium_headless_shell-*/chrome-*/headless_shell",
    "chromium-*/chrome-linux*/chrome",
    "chromium-*/chrome-mac*/*.app/Contents/MacOS/*",
)

FOLDER_PREFIX = "sketch-chrome-"

# Chrome reads commands from file 3 and writes answers to file 4. A small program in between puts
# our pipe there, as Python can only do that itself while no other threads run.
PLACE_PIPE = """
import fcntl, os, sys
commands, answers = (fcntl.fcntl(int(fd), fcntl.F_DUPFD, 10) for fd in sys.argv[1:3])
os.dup2(commands, 3); os.dup2(answers, 4)
os.closerange(5, 256)
os.execv(sys.argv[3], sys.argv[3:])
"""


class ChromeProblem(Exception):
    pass


def find_chrome():
    """The path of a Chrome or a browser built on it, or None. SKETCH_CHROME overrides it; an empty
    one means none."""
    if "SKETCH_CHROME" in os.environ:
        return os.environ["SKETCH_CHROME"] or None
    for command in COMMANDS:
        path = shutil.which(command)
        if path:
            return path
    for apps in (Path("/Applications"), Path.home() / "Applications"):
        for app in MAC_APPS:
            if (apps / app).is_file():
                return str(apps / app)
    for cache in PLAYWRIGHT:
        for pattern in PLAYWRIGHT_CHROMES:
            found = sorted((Path.home() / cache).glob(pattern))
            if found:
                return str(found[-1])
    return None


def remove_leftovers(folder):
    """Removes what browsers left in `folder` that were killed together with who started them."""
    for left in Path(folder).glob(FOLDER_PREFIX + "*"):
        shutil.rmtree(str(left), ignore_errors=True)


def end_browsers():
    """Ends at once all that run in this process, before it ends itself: they would go on writing
    for a second or two."""
    for chrome in list(Chrome.running):
        chrome.end_at_once()


class Chrome:
    """Use it in a `with`: that ends the browser and removes what it wrote. It writes to a new
    folder in `within`, or in the system's folder for temporary files."""

    running = set()

    def __init__(self, path, *options, within=None):
        self._within = within
        try:
            self._start(path, options)
        except ChromeProblem:
            # Some Linux systems don't let a browser that wasn't installed as a package shut its
            # pages in, which it finds out in a fifth of a second. Ours only ever opens this tool's
            # own page.
            self._start(path, (*options, "--no-sandbox"))

    def _start(self, path, options):
        self._folder = tempfile.mkdtemp(prefix=FOLDER_PREFIX, dir=self._within)
        commands, self._commands = os.pipe()
        self._answers, answers = os.pipe()
        arguments = [
            path,
            "--headless",
            "--remote-debugging-pipe",
            "--user-data-dir=" + self._folder,
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-extensions",
            "--disable-sync",
            "--mute-audio",
            "--password-store=basic",
            "--use-mock-keychain",
            # Nothing but this computer's own page can be reached
            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
            # Without a mouse on this computer, `@media (hover: hover)` would be false
            "--blink-settings=primaryHoverType=2,availableHoverTypes=2,"
            "primaryPointerType=4,availablePointerTypes=4",
            *options,
            "about:blank",
        ]
        self._process = subprocess.Popen(
            [sys.executable, "-c", PLACE_PIPE, str(commands), str(answers), *arguments],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            pass_fds=(commands, answers),
        )
        Chrome.running.add(self)
        os.close(commands)
        os.close(answers)
        self._last = 0
        self._unread = b""
        self.events = []
        try:
            self.call("Browser.getVersion", timeout=20)
        except ChromeProblem:
            self.close()
            raise

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        for end in (self._commands, self._answers):
            os.close(end)
        self._process.terminate()
        try:
            self._process.wait(5)
        except subprocess.TimeoutExpired:
            self._process.kill()
            self._process.wait()
        self._remove_folder()
        Chrome.running.discard(self)

    def end_at_once(self):
        """For when another thread may be using it."""
        self._process.kill()
        self._process.wait()
        self._remove_folder()

    def _remove_folder(self):
        # The browser's helper processes may write for a moment longer
        for _ in range(20):
            shutil.rmtree(self._folder, ignore_errors=True)
            if not os.path.exists(self._folder):
                break
            time.sleep(0.05)

    def call(self, method, session=None, timeout=15, **parameters):
        """Gives a command of the DevTools protocol and returns its result."""
        self._last += 1
        number = self._last
        command = {"id": number, "method": method, "params": parameters}
        if session:
            command["sessionId"] = session
        try:
            unsent = memoryview(json.dumps(command).encode("utf-8") + b"\0")
            while unsent:
                unsent = unsent[os.write(self._commands, unsent):]
        except OSError as error:
            raise ChromeProblem("Chrome didn't start or has stopped") from error
        until = time.monotonic() + timeout
        while True:
            answer = self._read(until, method)
            if answer.get("id") == number:
                if "error" in answer:
                    raise ChromeProblem("%s: %s" % (method, answer["error"].get("message")))
                return answer["result"]
            if "method" in answer:
                self.events.append(answer)

    def _read(self, until, waiting_for):
        while b"\0" not in self._unread:
            left = until - time.monotonic()
            if left <= 0 or not select.select([self._answers], [], [], left)[0]:
                raise ChromeProblem("Chrome didn't answer in time (%s)" % waiting_for)
            some = os.read(self._answers, 1 << 20)
            if not some:
                raise ChromeProblem("Chrome didn't start or has stopped")
            self._unread += some
        answer, self._unread = self._unread.split(b"\0", 1)
        return json.loads(answer)

    def open_tab(self, beside=None):
        """A Tab that shares no storage with others, or that of the tab `beside`."""
        # Such a context is also a second quicker: Chrome's first request in the ordinary one waits
        # for something it reads from its folder
        context = beside.context if beside else self.call("Target.createBrowserContext")["browserContextId"]
        target = self.call("Target.createTarget", url="about:blank", browserContextId=context)
        session = self.call("Target.attachToTarget", targetId=target["targetId"], flatten=True)
        return Tab(self, session["sessionId"], context)


class Tab:
    def __init__(self, chrome, session, context):
        self.context = context
        self._chrome = chrome
        self._session = session
        self.call("Page.enable")

    def call(self, method, timeout=15, **parameters):
        return self._chrome.call(method, self._session, timeout, **parameters)

    def show_as(self, width, height, scale=1, touch=False, dark=False):
        """Makes the tab look like a window or phone of that size."""
        self.call(
            "Emulation.setDeviceMetricsOverride",
            width=width, height=height, deviceScaleFactor=scale, mobile=touch,
        )
        if touch:  # saying False would take the mouse away too
            self.call("Emulation.setTouchEmulationEnabled", enabled=True, maxTouchPoints=5)
        scheme = {"name": "prefers-color-scheme", "value": "dark" if dark else "light"}
        self.call("Emulation.setEmulatedMedia", features=[scheme])

    def go_to(self, address):
        self.call("Page.navigate", url=address)
        self.wait_for("document.readyState == 'complete' && location.href != 'about:blank'")

    def run(self, script, timeout=15):
        """The value of a JavaScript expression, once it is there if it is a promise."""
        done = self.call(
            "Runtime.evaluate", timeout=timeout,
            expression=script, awaitPromise=True, returnByValue=True, userGesture=True,
        )
        if "exceptionDetails" in done:
            thrown = done["exceptionDetails"]
            raise ChromeProblem(
                (thrown.get("exception") or {}).get("description") or thrown.get("text")
            )
        return done["result"].get("value")

    def wait_for(self, condition, timeout=10):
        until = time.monotonic() + timeout
        while True:
            try:
                value = self.run("Boolean(%s)" % condition)
            except ChromeProblem as problem:
                # Between two pages there is nothing to ask
                value = None
                if "context" not in str(problem) and time.monotonic() > until:
                    raise
            if value:
                return value
            if time.monotonic() > until:
                raise ChromeProblem("This didn't become true in time: " + condition)
            time.sleep(0.01)
