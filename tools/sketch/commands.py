"""The `sketch` command."""

import argparse
import http.client
import os
import re
import signal
import sys
import time

import running_page
from feedback import NOTE, in_words, text
from files import Problem, locked, read_json
from ideas import (
    ANSWERS,
    CHECKOUT,
    Idea,
    all_ideas,
    existing_current_sketch,
    set_delivery_state,
)

TIMED_OUT = 3
STOPPED = 4

# A page server that was killed between storing feedback and drawing it leaves no word about the
# pictures. After this long the feedback is given without.
PICTURES_TAKE_AT_MOST = 45


def main(arguments):
    options = parser().parse_args(arguments)
    try:
        return options.run(options) or 0
    except Problem as problem:
        print("sketch: %s" % problem, file=sys.stderr)
        return 1
    except OSError as error:
        print("sketch: %s" % error, file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 130


def parser():
    top = argparse.ArgumentParser(
        prog="sketch",
        description="Clickable HTML sketches of the Kiln apps that the owner can draw on.",
        epilog="How an agent works with it, step by step: tools/sketch/README.md",
    )
    commands = top.add_subparsers(metavar="COMMAND", required=True, dest="command")

    def command(name, run, words):
        added = commands.add_parser(name, help=words, description=words)
        added.set_defaults(run=run)
        return added

    def about_an_idea(added, required=True):
        added.add_argument("app", help="flint, markify or folio")
        added.add_argument("--idea", required=required, metavar="NAME", help="which idea")
        return added

    about_an_idea(
        command(
            "open",
            open_page,
            "Start the page if it isn't running, and print the link to an app's current sketch, "
            "or to an idea. A new idea starts with version A, a copy of the current sketch.",
        ),
        required=False,
    )
    add = about_an_idea(
        command("add-version", add_version, "Add a version to an idea; prints the folder to edit.")
    )
    add.add_argument(
        "--from", dest="source", default="current", metavar="VERSION",
        help="the version to copy, such as A (default: the app's current sketch)",
    )
    add.add_argument("--title", default="", help="a few words the owner sees beside its letter")
    waiting = about_an_idea(
        command(
            "wait",
            wait,
            "Wait until the owner sends feedback on an idea, and print it. Harmless to kill and "
            "start again. Exits with 0: feedback; %d: --timeout is over; %d: the page was stopped."
            % (TIMED_OUT, STOPPED),
        )
    )
    waiting.add_argument(
        "--timeout", type=duration, metavar="TIME", help="give up after this long: 90s, 45m, 2h"
    )
    again = about_an_idea(
        command("feedback", print_again, "Print a round of feedback again, by default the last one.")
    )
    again.add_argument("--round", type=int, metavar="NUMBER", help="which round (default: the last)")
    answering = about_an_idea(
        command("answer", answer, "Tell the owner how it goes with their notes.")
    )
    answering.add_argument("notes", help="the notes' numbers: 2.1 or 2.1,2.3 or all of round 2: 2")
    answering.add_argument("state", choices=ANSWERS)
    answering.add_argument("text", nargs="?", default="", help="a few words shown on the note")
    command("list", list_ideas, "List the ideas on this computer, and whether the page is running.")
    command("stop", stop, "Stop the page. Ideas and feedback stay where they are.")
    serving = commands.add_parser("serve-page")  # what `start` runs, not listed in the help
    serving.add_argument("starting_lock", type=int)
    serving.set_defaults(run=lambda options: running_page.serve(options.starting_lock))
    return top


def duration(words):
    match = re.match(r"(\d+(?:\.\d+)?)(s|m|h|)\Z", words)
    if not match:
        raise argparse.ArgumentTypeError("%r isn't a time like 90s, 45m or 2h" % words)
    return float(match.group(1)) * {"": 1, "s": 1, "m": 60, "h": 3600}[match.group(2)]


def existing_idea(options):
    idea = Idea(options.app, options.idea)
    if not idea.exists():
        raise Problem("There is no idea %s. `sketch open %s --idea %s` makes it."
                      % (idea, idea.app, idea.name))
    return idea


def open_page(options):
    if options.idea:
        idea = Idea(options.app, options.idea)
        made = idea.make()
        running = running_page.start(as_this_build=True)
        print("%s: %s" % ("New idea" if made else "Idea", idea))
        print("Link for the owner: %s" % running.link(idea.app, idea.name))
        for version in idea.versions():
            print("Version %s, folder to edit: %s" % (version, idea.version_folder(version)))
        rounds = len(idea.rounds())
        if rounds:
            print("%d %s of feedback so far. To read the last again: sketch feedback %s --idea %s"
                  % (rounds, "round" if rounds == 1 else "rounds", idea.app, idea.name))
        print("Then wait for feedback: sketch wait %s --idea %s" % (idea.app, idea.name))
    else:
        folder = existing_current_sketch(options.app)
        checkout = running_page.register_checkout(options.app, CHECKOUT)
        running = running_page.start(as_this_build=True)
        print("The current sketch of %s: %s" % (options.app, folder))
        print("Link for the owner: %s" % running.link(options.app, checkout=checkout))
        print("It is only to look at. To have it drawn on, start an idea with --idea.")
    if not running.ip:
        print("NOTE: " + running_page.NOT_ON_TAILSCALE)


def add_version(options):
    idea = existing_idea(options)
    version = idea.add_version(options.source, text(options.title, 200))
    print("Version %s of %s" % (version, idea))
    print("Folder to edit: %s" % idea.version_folder(version))


def answer(options):
    idea = existing_idea(options)
    if options.state == "question" and not options.text:
        raise Problem("Say what the question is.")
    numbers = []
    for part in options.notes.split(","):
        note = NOTE.match(part)
        if note:
            numbers.append((int(note.group(1)), int(note.group(2))))
        elif part.isdigit() and int(part) in idea.rounds():
            feedback = read_json(idea.round_folder(int(part)) / "feedback.json")
            if not feedback["notes"]:
                raise Problem("Round %s has no notes to answer: it only picks version %s."
                              % (part, feedback["picked"]))
            numbers += [(int(part), n) for n in range(1, len(feedback["notes"]) + 1)]
        else:
            raise Problem("%s has no note %r. Notes are numbered like 2.1." % (idea, part))
    idea.answer(numbers, options.state, text(options.text))


def print_again(options):
    idea = existing_idea(options)
    rounds = idea.rounds()
    if not rounds:
        raise Problem("There is no feedback on %s yet." % idea)
    number = options.round or rounds[-1]
    if number not in rounds:
        raise Problem("%s has no round %d. The last one is %d." % (idea, number, rounds[-1]))
    print(in_words(idea, number))


def list_ideas(_):
    running = running_page.find()
    if running:
        print("The page is running: %s" % running.link())
        if not running.ip:
            print("NOTE: " + running_page.NOT_ON_TAILSCALE)
    else:
        print("The page isn't running.")
    for idea in all_ideas():
        unread = len(idea.undelivered_rounds())
        rounds = [read_json(idea.round_folder(n) / "feedback.json") for n in idea.rounds()]
        picked = [r["picked"] for r in rounds if r["picked"]]
        print(
            "%-32s versions %s, %d %s%s%s"
            % (
                "%s --idea %s" % (idea.app, idea.name),
                " ".join(idea.versions()),
                len(rounds),
                "round" if len(rounds) == 1 else "rounds",
                ", %s picked" % picked[-1] if picked else "",
                ", %d UNREAD: sketch wait %s --idea %s" % (unread, idea.app, idea.name)
                if unread
                else "",
            )
        )


def stop(_):
    print("The page is stopped." if running_page.stop() else "The page wasn't running.")


def wait(options):
    idea = existing_idea(options)
    until = time.monotonic() + options.timeout if options.timeout is not None else None
    failures = 0
    while True:
        # Feedback that is there already needs no page
        if give_feedback(idea):
            return 0
        try:
            # A page that was replaced or died is found again, or started
            lines = running_page.start().waiting_lines(idea.app, idea.name, until)
            for line in lines:
                failures = 0
                if give_feedback(idea):
                    return 0
                if line == b"stopped\n":
                    print("STOPPED: the page was stopped (`sketch stop`), so no feedback can "
                          "come. Nothing is lost. `sketch open` starts it again.")
                    return STOPPED
        except (OSError, http.client.HTTPException):
            failures += 1
            if failures > 20:
                raise Problem("The page doesn't answer. Its log: %s"
                              % (running_page.folder() / "log.txt"))
        if until is not None and time.monotonic() >= until:
            print("NO FEEDBACK YET on %s. This is not an error and nothing is lost: run the same "
                  "command again to go on waiting." % idea)
            return TIMED_OUT
        time.sleep(min(0.1 * failures, 1))


def give_feedback(idea):
    """Prints the feedback no agent has been given yet and marks it delivered. False if there is
    none.

    One command at a time does this, so two that wait never both get the same. A command can be
    killed at any point of it. It is marked only after all of it is written, so nothing is lost. An
    ordinary kill is held off for the moment between writing and marking, so nothing comes twice.
    That leaves `kill -9` or a power cut in that moment: then it does come again, and says so.
    """
    with locked(idea.folder / ".giving-feedback"):
        rounds = []
        for number in idea.undelivered_rounds():
            if not _pictures_finished(idea.round_folder(number)):
                break
            rounds.append(number)
        if not rounds:
            return False
        held_off = {signal.SIGTERM, signal.SIGINT, signal.SIGHUP}
        words = "\n\n".join([in_words(idea, number) for number in rounds] + [_next_steps(idea)])
        signal.pthread_sigmask(signal.SIG_BLOCK, held_off)
        try:
            for number in rounds:
                set_delivery_state(idea.round_folder(number), "started")
            _write_out(words + "\n")
            for number in rounds:
                set_delivery_state(idea.round_folder(number), "delivered")
        finally:
            signal.pthread_sigmask(signal.SIG_UNBLOCK, held_off)
    return True


def _pictures_finished(round_folder):
    if (round_folder / "pictures.json").exists():
        return True
    sent_at = read_json(round_folder / "feedback.json")["sentAt"]
    return not 0 <= time.time() - sent_at < PICTURES_TAKE_AT_MOST


def _next_steps(idea):
    command = "sketch answer %s --idea %s" % (idea.app, idea.name)
    return "\n".join(
        [
            "Say how it goes on each note, the owner sees it at once:",
            "  %s <note> working" % command,
            '  %s <note> done "what you changed"' % command,
            '  %s <note> question "what you need to know"' % command,
            "Then wait for more: sketch wait %s --idea %s" % (idea.app, idea.name),
        ]
    )


def _write_out(words):
    """Writes all of it to standard output, or fails, as when nobody reads it any more."""
    unwritten = memoryview(words.encode("utf-8"))
    try:
        while unwritten:
            unwritten = unwritten[os.write(1, unwritten):]
    except OSError as error:
        raise Problem("Nobody reads this output any more, so the feedback stays unread.") from error
