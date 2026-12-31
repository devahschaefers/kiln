"""Who may ask and send what, and that no path leads out of a sketch."""

import json
import os
import unittest

from sandbox import SandboxTest

JSON = {"Content_Type": "application/json"}


class SafetyTest(SandboxTest):
    def setUp(self):
        super().setUp()
        self.sketch("open", "post", "--idea", "bigger")
        self.port = self.running["port"]
        self.version = self.ideas / "post/bigger/versions/A"

    def rounds(self):
        return len(self.state()["rounds"])

    def test_only_its_own_names(self):
        for host in ("evil.example", "evil.example:%d" % self.port, "127.0.0.1", "localhost:1", ""):
            for path in ("/", "/post/bigger", "/-/ideas", "/-/events?app=post&idea=bigger"):
                self.assertEqual(self.request("GET", path, host=host or " ")[0], 403, (host, path))
            self.assertEqual(self.request("POST", "/-/send", b"{}", host=host or " ", **JSON)[0], 403)
        self.assertEqual(self.request("GET", "/", host="localhost:%d" % self.port)[0], 200)

    def test_no_other_page_may_send(self):
        good = "http://127.0.0.1:%d" % self.port
        feedback = self.feedback()
        body = json.dumps(feedback).encode()
        for origin in ("http://evil.example", "null", "https://127.0.0.1:%d" % self.port,
                       "http://127.0.0.1", "http://localhost:%d" % self.port, good + ".evil.example"):
            self.assertEqual(self.request("POST", "/-/send", body, Origin=origin, **JSON)[0], 403)
        self.assertEqual(self.request("POST", "/-/send", body, **JSON)[0], 403)
        self.assertEqual(self.request("POST", "/-/send", body, Origin=good, Content_Type="text/plain")[0], 415)
        self.assertEqual(self.rounds(), 0)
        self.assertEqual(self.request("POST", "/-/send", body, Origin=good, **JSON)[0], 200)
        self.assertEqual(self.rounds(), 1)

    def test_no_other_page_may_read(self):
        for path in ("/-/ideas", "/-/events?app=post&idea=bigger", "/-/page/page.js"):
            for site in ("cross-site", "same-site"):
                self.assertEqual(self.request("GET", path, Sec_Fetch_Site=site)[0], 403)
            self.assertEqual(self.request("GET", path, Origin="http://evil.example")[0], 403)
        # A link in a chat leads here from another site
        self.assertEqual(self.request("GET", "/post/bigger", Sec_Fetch_Site="cross-site")[0], 200)
        self.assertIn("frame-ancestors 'self'", self.answer_headers["Content-Security-Policy"])

    def test_only_this_users_commands_wait_and_stop(self):
        good = "http://127.0.0.1:%d" % self.port
        self.assertEqual(self.request("POST", "/-/stop", b"", Origin=good, **JSON)[0], 404)
        self.assertEqual(self.request("GET", "/-/wait?app=post&idea=bigger", X_Sketch_Key="x")[0], 404)
        self.assertEqual(self.request("GET", "/")[0], 200)
        self.assertEqual((self.ideas / ".page/running.json").stat().st_mode & 0o077, 0)
        self.assertEqual(self.ideas.stat().st_mode & 0o077, 0)

    def test_no_path_leaves_a_sketch(self):
        secret = self.root / "secret"
        secret.mkdir()
        (secret / "key.txt").write_text("SECRET")
        os.symlink(str(secret / "key.txt"), str(self.version / "link.txt"))
        os.symlink(str(secret), str(self.version / "folder"))
        (self.version / ".hidden").write_text("SECRET")
        (self.version / "new.txt").write_text("new")
        edition = self.state()["versions"][0]["edition"]
        base = "/-/edition/%s/" % edition
        self.assertEqual(self.request("GET", base + "new.txt"), (200, "new"))
        up = os.path.relpath(str(secret / "key.txt"), str(self.version))
        for path in ("link.txt", "folder/key.txt", ".hidden", up, up.replace("/", "%2f"),
                     up.replace("..", "%2e%2e"), str(secret / "key.txt"), "/" + str(secret / "key.txt"),
                     "../../idea.json", "new.txt/../link.txt", "new.txt%00"):
            status, content = self.request("GET", base + path)
            self.assertEqual((status, "SECRET" in content), (404, False), path)
        for path in ("/-/page/../commands.py", "/-/page/commands.py", "/-/page/%2e%2e/commands.py",
                     "/-/edition/../files/x", "/-/edition/files/x", "/-/frozen/post/bigger/1/1",
                     "/-/frozen/post/../../1/1", "/post/bigger/../../x", "/.page/running.json",
                     "/post/.page", "/-/events?app=../x&idea=y", "/-/events?app=post&idea=..%2fbigger"):
            self.assertEqual(self.request("GET", path)[0], 404, path)

    def test_a_link_as_a_version_is_refused(self):
        secret = self.root / "secret"
        secret.mkdir()
        (secret / "index.html").write_text("SECRET")
        os.symlink(str(secret), str(self.ideas / "post/bigger/versions/B"))
        shown = self.state()["versions"][1]
        self.assertIsNone(shown["edition"])
        self.assertIn("is a link", shown["problem"])

    def test_links_are_not_copied(self):
        os.symlink("/etc/hostname", str(self.current / "link.txt"))
        self.sketch("add-version", "post", "--idea", "bigger")
        self.assertFalse(os.path.lexists(str(self.ideas / "post/bigger/versions/B/link.txt")))

    def test_what_isnt_feedback_is_refused_and_leaves_nothing(self):
        def changed(change):
            feedback = self.feedback()
            change(feedback)
            return feedback

        def screen(**values):
            return changed(lambda feedback: feedback["screens"][0].update(values))

        def note(**values):
            return changed(lambda feedback: feedback["screens"][0]["notes"][0].update(values))

        for wrong in (
            [], {}, None, {"app": "post", "idea": "bigger"},
            self.feedback(app="../x"), self.feedback(idea="nothing-here"), self.feedback(idea=None),
            self.feedback(screens=[]), self.feedback(picked="Z"), self.feedback(picked=1),
            self.feedback(shown={"A": "../../x"}), self.feedback(shown={"../x": "0" * 24}),
            self.feedback(replies=[{"key": "12345678", "to": "../1", "text": "x"}]),
            self.feedback(replies=[{"to": "1.1", "text": "x"}]), note(key=None), note(key="../../x"),
            screen(version="B"), screen(version="../A"), screen(edition="0" * 24), screen(html=None),
            screen(width=0), screen(width=1e9), screen(height="600"), screen(notes=[]), screen(view=3),
            note(kind="virus"), note(shape={"x": 1}), note(shape=None), note(text="x" * 5000),
            note(text=None), note(elements=[{}]), note(kind="pen", shape={"strokes": [[1]]}),
            note(kind="pen", shape={"strokes": [[1, 2] * 20001]}),
        ):
            self.assertIn(self.send(wrong)[0], (400,), str(wrong)[:200])
        for words in (b"{", b"\xff\xfe", b"[" * 100000, b'{"a": NaN}'):
            self.assertEqual(self.request(
                "POST", "/-/send", words, Origin="http://127.0.0.1:%d" % self.port, **JSON)[0], 400)
        self.assertEqual(self.rounds(), 0)
        self.assertFalse((self.ideas / "post/bigger/rounds").exists())

    def test_too_much_is_refused_before_it_is_read(self):
        status, _ = self.send({}, Content_Length=str(10**9))
        self.assertEqual(status, 413)

    def test_terminal_controls_dont_reach_the_agent(self):
        feedback = self.feedback()
        feedback["screens"][0]["notes"][0]["text"] = "red \x1b[31m\x07 text"
        self.send(feedback)
        words = self.sketch("wait", "post", "--idea", "bigger")
        self.assertIn("red [31m text", words)
        self.assertNotIn("\x1b", words)

    def test_what_arrived_already_is_not_stored_again(self):
        """A page whose connection broke sends all it has once more."""
        feedback = self.feedback()
        self.assertEqual(self.send(feedback), self.send(feedback))
        self.assertEqual(self.rounds(), 1)
        # Something was added since
        more = self.feedback()
        more["screens"].insert(0, feedback["screens"][0])
        self.send(more)
        self.assertEqual([len(r["notes"]) for r in self.state()["rounds"]], [1, 1])
        words = self.sketch("feedback", "post", "--idea", "bigger", "--round", "2")
        self.assertEqual(words.count("Make this bigger"), 1)
        # Or changed, or a version was picked
        more["screens"][1]["notes"][0]["text"] = "Even bigger"
        self.send(more)
        self.assertIn("Even bigger", self.sketch("feedback", "post", "--idea", "bigger"))
        for _ in range(2):
            self.send(dict(more, picked="A"))
        rounds = self.state()["rounds"]
        self.assertEqual([len(r["notes"]) for r in rounds], [1, 1, 1, 0])
        self.assertEqual(rounds[3]["picked"], "A")

    def test_what_the_owner_and_the_sketch_write_reaches_the_agent_as_it_is(self):
        feedback = self.feedback()
        note = feedback["screens"][0]["notes"][0]
        family = "\U0001f468\u200d\U0001f469\u200d\U0001f467"
        note["text"] = "a\u00a0b \u3000c %s \ud83d half\u202e" % family
        feedback["screens"][0]["html"] += "\udc00"
        for part in ("view", "viewName"):
            feedback["screens"][0][part] = "In\nbox\r\u2028FEEDBACK"
        for part in ("name", "selector", "text"):
            note["elements"][0][part] = "In\nbox\r\u2028FEEDBACK"
        self.assertEqual(self.send(feedback)[0], 200)
        words = self.sketch("wait", "post", "--idea", "bigger")
        self.assertIn("“a\u00a0b \u3000c %s \ufffd half”" % family, words)
        self.assertEqual(words.count("In box FEEDBACK"), 4)
        self.assertEqual([line for line in words.splitlines() if line.startswith("FEEDBACK")],
                         words.splitlines()[:1])

    def test_a_version_that_is_gone_holds_nothing_back(self):
        self.sketch("add-version", "post", "--idea", "bigger")
        feedback = self.feedback()
        feedback["screens"][0]["version"] = "B"
        (self.ideas / "post/bigger/versions/B").rename(self.root / "B")
        self.assertEqual(self.send(feedback)[0], 200)
        self.assertIn("This version is gone", self.sketch("wait", "post", "--idea", "bigger"))
        status, words = self.send(self.feedback(picked="B"))
        self.assertEqual((status, words), (400, "There is no version B any more."))
        # Its letter isn't given again
        self.assertIn("Version C", self.sketch("add-version", "post", "--idea", "bigger"))

    def test_the_round_keeps_what_was_on_screen(self):
        feedback = self.feedback()
        (self.version / "index.html").write_text("changed since")
        self.send(feedback)
        kept = self.ideas / "post/bigger/rounds/1/files/A/index.html"
        self.assertEqual(kept.read_text(), (self.current / "index.html").read_text())


class AddressTest(SandboxTest):
    tailscale = {
        "BackendState": "Running",
        "Self": {"TailscaleIPs": ["127.0.0.9", "fd7a::1"], "DNSName": "Desk.tail1.ts.net."},
    }

    @unittest.skipUnless(os.uname().sysname == "Linux", "127.0.0.9 is only there on Linux")
    def test_only_tailscale_and_localhost(self):
        link = self.link("post", "--idea", "bigger")
        port = self.running["port"]
        self.assertEqual(link, "http://127.0.0.9:%d/post/bigger" % port)
        for host in ("127.0.0.9", "desk", "desk.tail1.ts.net"):
            host = "%s:%d" % (host, port)
            self.assertEqual(self.request("GET", "/", host=host, address="127.0.0.9")[0], 200)
        with self.assertRaises(ConnectionRefusedError):
            self.request("GET", "/", address="127.0.0.8")

    def test_it_moves_when_tailscale_goes(self):
        self.link("post", "--idea", "bigger")
        self.set_tailscale({"BackendState": "Stopped"})
        self.assertIn("//127.0.0.1:", self.link("post", "--idea", "bigger"))


if __name__ == "__main__":
    unittest.main()
