"""`sketch wait`: nothing is lost, nothing is given twice, and the page knows who listens."""

import json
import re
import signal
import time
import unittest
from unittest import mock

from sandbox import SandboxTest


class WaitTest(SandboxTest):
    def setUp(self):
        super().setUp()
        self.sketch("open", "post", "--idea", "bigger")
        self.waiting = ("wait", "post", "--idea", "bigger")

    def until(self, condition, seconds=10):
        end = time.monotonic() + seconds
        while not condition():
            self.assertLess(time.monotonic(), end, "This took too long")
            time.sleep(0.02)

    def start_waiting(self, *more):
        process = self.start(*self.waiting, *more)
        self.until(lambda: self.state()["agentWaiting"])
        return process

    def rounds_in(self, words):
        return [int(number) for number in re.findall(r"^FEEDBACK on .*round (\d+)", words, re.M)]

    def test_feedback_wakes_the_agent_that_waits(self):
        process = self.start_waiting()
        started = time.monotonic()
        self.assertEqual(self.send(self.feedback())[0], 200)
        words = process.communicate(timeout=10)[0]
        self.assertLess(time.monotonic() - started, 3)
        self.assertEqual(process.returncode, 0)
        self.assertEqual(self.rounds_in(words), [1])
        for part in ("post / bigger", "Version A", "#/inbox", "800×600", "Make this bigger", "1.1",
                     "Write button", str(self.ideas / "post/bigger/versions/A"),
                     str(self.ideas / "post/bigger/rounds/1/files/A"), "NO PICTURE: there is no Chrome"):
            self.assertIn(part, words)
        self.until(lambda: not self.state()["agentWaiting"])
        self.assertTrue(self.state()["rounds"][0]["delivered"])

    def test_feedback_sent_while_nobody_waited_is_given_at_once_and_once(self):
        for _ in range(3):
            self.send(self.feedback())
        self.assertFalse(self.state()["rounds"][0]["delivered"])
        self.until(lambda: all(one["picturesFinished"] for one in self.state()["rounds"]))
        self.assertIn("3 UNREAD", self.sketch("list"))
        self.sketch("stop")
        self.assertEqual(self.rounds_in(self.sketch(*self.waiting)), [1, 2, 3])
        self.assertIn("NO FEEDBACK YET", self.sketch(*self.waiting, "--timeout", "0.5", expect=3))

    def test_the_chat_is_kept_with_what_it_made_and_was_given(self):
        idea = self.ideas / "post/bigger"
        self.environment.update(T3CODE_THREAD_ID="the one that adds B", CLAUDE_CODE_SESSION_ID="session 1")
        self.sketch("add-version", "post", "--idea", "bigger")
        made = json.loads((idea / "idea.json").read_text())["versions"]["B"]["chat"]
        self.assertEqual((made["t3Thread"], made["claudeSession"]), ("the one that adds B", "session 1"))
        self.assertTrue(made["computer"])
        self.environment["T3CODE_THREAD_ID"] = "the one that waits"
        del self.environment["CLAUDE_CODE_SESSION_ID"]
        self.send(self.feedback())
        self.sketch(*self.waiting)
        given = json.loads((idea / "rounds/1/delivery.json").read_text())["chat"]
        self.assertEqual(given["t3Thread"], "the one that waits")
        self.assertNotIn("claudeSession", given)

    def test_a_killed_wait_loses_nothing(self):
        for how in (signal.SIGTERM, signal.SIGKILL):
            process = self.start_waiting()
            process.send_signal(how)
            process.wait(5)
            self.until(lambda: not self.state()["agentWaiting"], 2)
        self.send(self.feedback())
        words = self.sketch(*self.waiting)
        self.assertEqual(self.rounds_in(words), [1])
        self.assertNotIn("have this already", words)

    def test_two_that_wait_never_get_the_same(self):
        both = [self.start_waiting(), self.start(*self.waiting)]
        time.sleep(0.3)
        self.send(self.feedback())
        self.until(lambda: any(process.poll() is not None for process in both))
        time.sleep(0.3)
        self.assertEqual(sum(process.poll() is None for process in both), 1)
        self.send(self.feedback())
        given = [self.rounds_in(process.communicate(timeout=10)[0]) for process in both]
        self.assertEqual(sorted(given), [[1], [2]])

    def test_output_nobody_reads_leaves_the_feedback_unread(self):
        process = self.start_waiting()
        process.stdout.close()
        self.send(self.feedback())
        self.assertNotEqual(process.wait(10), 0)
        self.assertFalse(self.state()["rounds"][0]["delivered"])
        words = self.sketch(*self.waiting)
        self.assertEqual(self.rounds_in(words), [1])
        self.assertIn("You may have this already", words)

    def test_a_kill_between_writing_and_marking(self):
        """`kill -9` right there is the one case that can't be told from being given: it comes
        again, and says so. An ordinary kill is held off until it is marked."""
        import commands
        import ideas

        self.send(self.feedback())
        with mock.patch.dict("os.environ", HOME=str(self.home)):
            idea = ideas.Idea("post", "bigger")
            self.until(lambda: commands._pictures_finished(idea.round_folder(1)))
            held_off = []

            def killed(words):
                held_off.extend(signal.pthread_sigmask(signal.SIG_BLOCK, []))
                raise SystemExit

            with mock.patch.object(commands, "_write_out", killed), self.assertRaises(SystemExit):
                commands.give_feedback(idea)
            self.assertIn(signal.SIGTERM, held_off)
            self.assertNotIn(signal.SIGTERM, signal.pthread_sigmask(signal.SIG_BLOCK, []))
        words = self.sketch(*self.waiting)
        self.assertEqual(self.rounds_in(words), [1])
        self.assertIn("You may have this already", words)
        self.sketch(*self.waiting, "--timeout", "0.3", expect=3)

    def test_waiting_goes_on_when_the_page_is_replaced(self):
        process = self.start_waiting()
        with open(str(self.checkout / "tools/sketch/page/page.css"), "a") as css:
            css.write("\n")
        self.sketch("open", "post", "--idea", "bigger")
        self.until(lambda: self.state()["agentWaiting"])
        self.assertIsNone(process.poll())
        self.send(self.feedback())
        self.assertEqual(self.rounds_in(process.communicate(timeout=10)[0]), [1])

    def test_a_kill_while_the_page_starts_leaves_none_that_stop_doesnt_see(self):
        self.sketch("stop")
        asked = self.root / "asked"
        program = self.root / "bin/tailscale"
        program.write_text("#!/bin/sh\ntouch '%s'\nsleep 0.5\n" % asked)
        process = self.start(*self.waiting)
        self.until(asked.exists)
        process.kill()
        self.assertIn("is stopped", self.sketch("stop"))

    def test_a_round_that_another_agent_took_can_be_read_again(self):
        self.assertIn("no feedback", self.sketch("feedback", "post", "--idea", "bigger", expect=1))
        self.send(self.feedback())
        taken = self.sketch(*self.waiting)
        self.assertIn("1 round of feedback so far", self.sketch("open", "post", "--idea", "bigger"))
        again = self.sketch("feedback", "post", "--idea", "bigger")
        self.assertIn(again.strip(), taken)
        self.assertEqual(self.rounds_in(again), [1])
        self.assertIn("no round 7", self.sketch("feedback", "post", "--idea", "bigger", "--round", "7", expect=1))

    def test_stop_and_timeout_say_what_they_are(self):
        process = self.start_waiting()
        self.sketch("stop")
        words = process.communicate(timeout=10)[0]
        self.assertEqual(process.returncode, 4)
        self.assertIn("STOPPED", words)
        started = time.monotonic()
        self.assertIn("run the same command again", self.sketch(*self.waiting, "--timeout", "1s", expect=3))
        self.assertLess(time.monotonic() - started, 4)

    def test_only_a_connected_command_counts_as_listening(self):
        self.assertFalse(self.state()["agentWaiting"])
        self.assertEqual(self.request("GET", "/-/wait?app=post&idea=bigger")[0], 404)
        self.start_waiting()
        self.assertTrue(self.state()["agentWaiting"])

    def test_a_pick_wakes_the_agent(self):
        process = self.start_waiting()
        self.send(self.feedback(picked="A", screens=[]))
        words = process.communicate(timeout=10)[0]
        self.assertIn("PICKED: version A", words)
        self.assertIn(str(self.ideas / "post/bigger/rounds/1/files/A"), words)
        self.assertEqual(self.state()["picked"], "A")

    def test_replies_name_the_question(self):
        self.send(self.feedback())
        self.sketch(*self.waiting)
        self.sketch("answer", "post", "--idea", "bigger", "1.1", "question", "How big?")
        self.send(self.feedback(screens=[], replies=[{"key": "12345678", "to": "1.1", "text": "Huge"}]))
        self.assertRegex(self.sketch(*self.waiting), r"note 1\.1: “Huge”")


if __name__ == "__main__":
    unittest.main()
