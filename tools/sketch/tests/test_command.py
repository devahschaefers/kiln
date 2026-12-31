"""The command: ideas and versions on disk, the page's life, and what goes wrong in words."""

import os
import threading
import unittest

from sandbox import SandboxTest


class OpenTest(SandboxTest):
    def test_a_new_idea_is_a_copy_of_the_current_sketch(self):
        words = self.sketch("open", "post", "--idea", "bigger")
        version = self.ideas / "post/bigger/versions/A"
        self.assertIn(str(version), words)
        self.assertIn("/post/bigger", words)
        self.assertIn("Tailscale isn't connected", words)
        self.assertEqual(sorted(p.name for p in version.iterdir()),
                         sorted(p.name for p in self.current.iterdir()))
        (version / "index.html").write_text("changed")
        self.assertIn("Idea: post / bigger", self.sketch("open", "post", "--idea", "bigger"))
        self.assertEqual((version / "index.html").read_text(), "changed")
        self.assertNotEqual((self.current / "index.html").read_text(), "changed")

    def test_the_page_is_started_once_and_keeps_its_port(self):
        links = []
        threads = [
            threading.Thread(target=lambda: links.append(self.link("post", "--idea", "bigger")))
            for _ in range(5)
        ]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        self.assertEqual(len(links), 5)
        self.assertEqual(len(set(links)), 1)
        pid = self.running["pid"]
        self.assertEqual(self.link("post", "--idea", "bigger"), links[0])
        self.assertEqual(self.running["pid"], pid)
        self.assertIn("is stopped", self.sketch("stop"))
        self.assertIn("wasn't running", self.sketch("stop"))
        self.assertIn("isn't running", self.sketch("list"))
        self.assertEqual(self.link("post", "--idea", "bigger"), links[0])
        self.assertNotEqual(self.running["pid"], pid)

    def test_a_killed_page_is_noticed(self):
        self.link("post", "--idea", "bigger")
        os.kill(self.running["pid"], 9)
        self.assertIn("isn't running", self.sketch("list"))
        self.link("post", "--idea", "bigger")
        self.assertEqual(self.request("GET", "/post/bigger")[0], 200)

    def test_another_build_of_the_tool_replaces_the_page(self):
        self.link("post", "--idea", "bigger")
        pid = self.running["pid"]
        with open(str(self.checkout / "tools/sketch/page/page.css"), "a") as css:
            css.write("\n")
        self.link("post", "--idea", "bigger")
        self.assertNotEqual(self.running["pid"], pid)

    def test_the_current_sketch_is_only_shown(self):
        link = self.link("post")
        path = link.split("/", 3)[3]
        self.assertEqual(self.request("GET", "/" + path)[0], 200)
        state = self.state("app=post&" + path.split("?")[1])
        self.assertIsNone(state["idea"])
        self.assertEqual(state["versions"][0]["views"][0], {"name": "Inbox", "path": "#/inbox"})
        self.assertEqual(self.sketch("list").count("post"), 0)

    def test_names_and_missing_sketches(self):
        self.assertIn("no current sketch of flint", self.sketch("open", "flint", expect=1))
        for name in ("../up", "a/b", "Big", ".page", "-x", ""):
            self.sketch("open", "post", "--idea=" + name, expect=None)
            self.sketch("open", name, "--idea", "bigger", expect=None)
        self.assertFalse(self.ideas.exists() and [p for p in self.ideas.iterdir() if p.name != ".page"])


class VersionTest(SandboxTest):
    def test_versions_are_copied_from_the_current_sketch_or_another(self):
        self.sketch("open", "post", "--idea", "bigger")
        versions = self.ideas / "post/bigger/versions"
        (versions / "A/index.html").write_text("changed in A")
        self.assertIn(str(versions / "B"), self.sketch("add-version", "post", "--idea", "bigger"))
        self.sketch("add-version", "post", "--idea", "bigger", "--from", "A", "--title", "Calmer")
        self.assertNotEqual((versions / "B/index.html").read_text(), "changed in A")
        self.assertEqual((versions / "C/index.html").read_text(), "changed in A")
        shown = self.state()["versions"]
        self.assertEqual([v["name"] for v in shown], ["A", "B", "C"])
        self.assertEqual((shown[2]["title"], shown[2]["from"]), ("Calmer", "A"))
        self.assertIn("no version X", self.sketch(
            "add-version", "post", "--idea", "bigger", "--from", "X", expect=1))

    def test_agents_adding_versions_at_once_each_get_their_own(self):
        self.sketch("open", "post", "--idea", "bigger")
        adding = [self.start("add-version", "post", "--idea", "bigger") for _ in range(6)]
        folders = {process.communicate()[0].strip().splitlines()[-1] for process in adding}
        self.assertEqual(len(folders), 6)
        self.assertEqual(len(self.state()["versions"]), 7)
        self.assertTrue(all(version["edition"] for version in self.state()["versions"]))


    def test_a_folder_that_an_agent_broke_is_told_in_words(self):
        self.sketch("open", "post", "--idea", "bigger")
        idea = self.ideas / "post/bigger"
        (idea / "rounds/2").mkdir(parents=True)
        self.assertIn("0 rounds", self.sketch("list"))
        self.assertEqual(self.send(self.feedback())[0], 200)
        self.assertEqual([r["number"] for r in self.state()["rounds"]], [3])
        (idea / "versions/A").rename(self.root / "A")
        self.assertIn("Version B", self.sketch("add-version", "post", "--idea", "bigger"))
        (idea / "idea.json").write_text("{")
        words = self.sketch("add-version", "post", "--idea", "bigger", expect=1)
        self.assertRegex(words, r"\Asketch: .*idea.json is broken: .*\n\Z")
        self.assertEqual([v["name"] for v in self.state()["versions"]], ["B"])
        (idea / "idea.json").unlink()
        self.assertIn("isn't an idea", self.sketch("open", "post", "--idea", "bigger", expect=1))


class AnswerTest(SandboxTest):
    def test_what_cant_be_answered_is_said(self):
        self.sketch("open", "post", "--idea", "bigger")
        self.send(self.feedback(screens=[], picked="A"))
        self.assertIn("no notes to answer", self.sketch(
            "answer", "post", "--idea", "bigger", "1", "done", expect=1))
        self.send(self.feedback())
        self.assertIn("4000 is the most", self.sketch(
            "answer", "post", "--idea", "bigger", "2.1", "done", "x" * 4001, expect=1))

    def test_answers_show_on_the_notes(self):
        self.sketch("open", "post", "--idea", "bigger")
        self.assertEqual(self.send(self.feedback())[0], 200)
        self.sketch("answer", "post", "--idea", "bigger", "1.1", "working")
        self.assertEqual(self.state()["rounds"][0]["notes"][0]["answer"]["state"], "working")
        self.sketch("answer", "post", "--idea", "bigger", "1", "done", "Twice as big")
        answer = self.state()["rounds"][0]["notes"][0]["answer"]
        self.assertEqual((answer["state"], answer["text"]), ("done", "Twice as big"))
        for notes in ("1.2", "2.1", "2", "x", "1.1,9.9"):
            self.assertIn("has no note", self.sketch(
                "answer", "post", "--idea", "bigger", notes, "done", expect=1))
        self.assertIn("what the question is", self.sketch(
            "answer", "post", "--idea", "bigger", "1.1", "question", expect=1))


if __name__ == "__main__":
    unittest.main()
