"""Drawing the pictures when something is wrong with the disk or with Chrome."""

import sys
import time
import unittest
from unittest import mock

from sandbox import CHROME, SandboxTest, chrome

import ideas
import page_server


class DrawingTest(SandboxTest):
    def setUp(self):
        super().setUp()
        patch = mock.patch.dict("os.environ", HOME=str(self.home))
        patch.start()
        self.addCleanup(patch.stop)

    def test_a_full_disk_doesnt_end_the_drawing(self):
        pages = page_server.PageServer(1, None)
        drawn = []

        def draw(round_folder, page, workplace):
            drawn.append(round_folder.name)
            if len(drawn) == 1:
                raise OSError("No space left on device")
            raise SystemExit  # ends the thread

        full = mock.Mock(write=mock.Mock(side_effect=OSError("No space left on device")))
        for number in (1, 2):
            pages._undrawn.put((ideas.Idea("post", "bigger"), number))
        with mock.patch.object(page_server, "draw_pictures", draw), mock.patch.object(sys, "stderr", full):
            with self.assertRaises(SystemExit):
                pages._keep_drawing()
        self.assertEqual(drawn, ["1", "2"])

    @unittest.skipUnless(CHROME, "There is no Chrome here")
    def test_the_page_takes_its_chrome_along_when_it_stops(self):
        self.environment["SKETCH_CHROME"] = CHROME
        self.sketch("open", "post", "--idea", "bigger")
        self.send(self.feedback())
        for _ in range(200):
            if list(self.ideas.glob(".page/sketch-chrome-*")):
                break
            time.sleep(0.02)
        else:
            self.fail("No picture is being drawn")
        self.sketch("stop")
        time.sleep(1)
        self.assertEqual(list(self.ideas.glob(".page/sketch-chrome-*")), [])

    def test_what_a_killed_chrome_left_is_removed(self):
        self.sketch("open", "post", "--idea", "bigger")
        self.sketch("stop")
        left = self.ideas / ".page/sketch-chrome-left/Default"
        left.mkdir(parents=True)
        self.sketch("open", "post", "--idea", "bigger")
        for _ in range(100):
            if not left.parent.exists():
                break
            self.state()
        self.assertFalse(left.parent.exists())

    @unittest.skipUnless(CHROME, "There is no Chrome here")
    def test_each_chrome_is_tried_with_its_sandbox_first(self):
        options = []
        start = chrome.Chrome._start

        def failing(browser, path, given):
            options.append("--no-sandbox" in given)
            if not options[-1]:
                raise chrome.ChromeProblem("Chrome didn't start")
            start(browser, path, given)

        with mock.patch.object(chrome.Chrome, "_start", failing):
            for _ in range(2):
                with chrome.Chrome(CHROME, within=str(self.root)) as browser:
                    self.assertTrue(browser._folder.startswith(str(self.root)))
        self.assertEqual(options, [False, True] * 2)


if __name__ == "__main__":
    unittest.main()
