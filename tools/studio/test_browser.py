"""The managed browser with stand-ins: no test here needs a real one."""
import json
import os
from pathlib import Path
import socket
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import browser

URL = "http://127.0.0.1:1/#desk=DESK_TOKEN&headless=1"


class BrowserTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()

    def program(self, name, text="exec cat <&3"):
        path = self.root/name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("#!/bin/sh\n"+text+"\n")
        path.chmod(0o700)
        return path

    def open(self, text, **options):
        page = browser.Browser(URL, path=str(self.program("chromium", text)), **options)
        self.addCleanup(page.close)
        page.start()
        return page

    def test_media_and_sandbox_flags_are_only_passed_when_a_person_asked(self):
        page = browser.Browser(URL)
        page.profile = self.root
        def flags(name="chromium", **options):
            for key, value in dict(dict(devices=False, sandbox=True), **options).items():
                setattr(page, key, value)
            return page.command(Path(name), self.root/"desk.html")
        plain = flags()
        for flag in ("--no-sandbox", "--use-fake-ui-for-media-stream", "--mute-audio"):
            self.assertNotIn(flag, plain)
        self.assertFalse([flag for flag in plain if flag.startswith("--remote-debugging-port")])
        self.assertIn("--autoplay-policy=no-user-gesture-required", plain)
        self.assertIn("--headless=new", plain)
        self.assertNotIn("--headless=new", flags("chrome-headless-shell"))
        self.assertIn("--no-sandbox", flags(sandbox=False))
        self.assertIn("--use-fake-ui-for-media-stream", flags(devices=True))
        self.assertNotIn("DESK_TOKEN", json.dumps(plain))

    @unittest.skipUnless(os.name == "posix", "The stand-in is a script")
    def test_the_token_is_in_a_private_file_and_the_browser_ends_with_its_pipe(self):
        page = self.open('echo ready >&2; exec cat <&3')
        profile = page.profile
        file = profile/"desk.html"
        self.assertIn(json.dumps(URL), file.read_text())
        self.assertEqual((stat.S_IMODE(file.stat().st_mode), stat.S_IMODE(profile.stat().st_mode)), (0o600, 0o700))
        self.assertNotIn("DESK_TOKEN", json.dumps(page.process.args))
        self.assertTrue(page.alive())
        process, began = page.process, time.monotonic()
        page.close()
        self.assertEqual(process.returncode, 0)
        self.assertLess(time.monotonic()-began, 2)
        self.assertFalse(profile.exists())

    @unittest.skipUnless(os.name == "nt", "Elsewhere a pipe does it")
    def test_a_killed_host_takes_the_browser_and_its_helpers_with_it_on_windows(self):
        sleep = "import time; print('up', flush=True); time.sleep(60)"
        child = f"import subprocess, sys; sys.stdin.read(1); subprocess.run([sys.executable, '-c', {sleep!r}])"
        host = "\n".join((
            "import subprocess, sys, time",
            f"sys.path.insert(0, {str(Path(browser.__file__).parent)!r})",
            "import browser",
            f"process = subprocess.Popen([sys.executable, '-c', {child!r}], stdin=subprocess.PIPE)",
            "job = browser.tie(process)",
            "process.communicate(b'x')"))
        with subprocess.Popen([sys.executable, "-c", host], stdout=subprocess.PIPE) as process:
            self.assertEqual(process.stdout.readline().strip(), b"up")
            began = time.monotonic()
            process.kill()
            # Every one of them holds the other end.
            self.assertEqual(process.stdout.read(), b"")
        self.assertLess(time.monotonic()-began, 30)

    @unittest.skipUnless(os.name == "posix", "The stand-in is a script")
    def test_a_browser_that_ignores_its_pipe_is_killed_with_its_helpers(self):
        page = self.open('sleep 30 & echo $! > "${0%/*}/helper"; wait')
        helper = self.root/"helper"
        while not helper.exists() or not helper.read_text().strip():
            time.sleep(.01)
        process = page.process
        wait = process.wait
        with patch.object(process, "wait", lambda timeout=None: wait(timeout and .1)):
            page.close()
        self.assertEqual(process.returncode, -9)
        state = subprocess.run(["ps", "-o", "stat=", "-p", helper.read_text().strip()],
                               capture_output=True, text=True).stdout
        self.assertIn(state.strip()[:1], ("", "Z"))

    @unittest.skipUnless(os.name == "posix", "The stand-in is a script")
    def test_a_failed_start_says_why(self):
        for text, options, code in (("echo No usable sandbox! >&2; exit 1", {}, "browser_sandbox"),
                                    ("echo No usable sandbox! >&2; exit 1", dict(sandbox=False), "operation_failed"),
                                    ("exit 3", {}, "operation_failed")):
            page = self.open(text, **options)
            page.process.wait(5)
            self.assertFalse(page.alive())
            self.assertEqual(page.error().code, code)
        self.assertIn("status 3", page.error().message)

    @unittest.skipUnless(os.name == "posix", "The stand-in is a script")
    def test_a_sandbox_that_does_not_start_tells_a_client_which_program_needs_the_variable(self):
        page = self.open("echo No usable sandbox! >&2; exit 1")
        page.process.wait(5)
        self.assertRegex(page.error().message, "studio_start, that host needs the variable before it starts")

    def test_only_the_profile_of_a_dead_host_is_removed(self):
        with socket.create_server(("127.0.0.1", 0)) as alive, socket.create_server(("127.0.0.1", 0)) as dead:
            ports = dict(alive=alive.getsockname()[1], dead=dead.getsockname()[1])
        with socket.create_server(("127.0.0.1", ports["alive"])):
            for name in ("alive", "dead", "new", "old"):
                folder = self.root/("soul2d-desk-"+name)
                folder.mkdir()
                if name in ports:
                    (folder/"desk.html").write_text(f'"http://127.0.0.1:{ports[name]}/#desk=x"')
            os.utime(self.root/"soul2d-desk-old", (1, 1))
            (self.root/"other").mkdir()
            with patch.object(browser.tempfile, "gettempdir", return_value=str(self.root)):
                browser.sweep()
        self.assertEqual({path.name for path in self.root.iterdir()}, {"soul2d-desk-alive", "soul2d-desk-new", "other"})

    def test_a_full_disk_is_a_browser_that_cannot_start(self):
        page = browser.Browser(URL, path=sys.executable)
        with patch.object(browser.tempfile, "mkdtemp", side_effect=OSError("full")):
            with self.assertRaises(browser.BrowserError):
                page.start()

    @unittest.skipUnless(os.name == "posix", "The stand-in is a script")
    def test_find_prefers_the_chosen_then_path_then_the_newest_cached_shell(self):
        cache = "cache/ms-playwright/chromium_headless_shell-"
        for number in ("999", "1255"):
            self.program(cache+number+"/linux/chrome-headless-shell")
        on_path, chosen = self.program("bin/google-chrome"), self.program("other/browser")
        env = dict(PATH=str(self.root/"bin"), XDG_CACHE_HOME=str(self.root/"cache"), HOME=str(self.root))
        with patch.dict(os.environ, env, clear=True), patch.object(browser.sys, "platform", "linux"):
            self.assertEqual(browser.find(str(chosen)), chosen)
            self.assertEqual(browser.find(), on_path)
            on_path.unlink()
            self.assertEqual(browser.find(), self.root/(cache+"1255/linux/chrome-headless-shell"))
            os.environ["SOUL2D_STUDIO_BROWSER"] = str(chosen)
            self.assertEqual(browser.find(), chosen)
            chosen.chmod(0o600)
            os.environ["XDG_CACHE_HOME"] = str(self.root)
            for path in (None, "nowhere"):
                with self.assertRaises(browser.BrowserError) as error:
                    browser.find(path)
                self.assertEqual(error.exception.code, "browser_missing")
            del os.environ["SOUL2D_STUDIO_BROWSER"]
            with self.assertRaises(browser.BrowserError):
                browser.find()


class SupervisorTest(unittest.TestCase):
    def setUp(self):
        clock = patch.object(browser, "time")
        self.clock = clock.start()
        self.addCleanup(clock.stop)
        self.clock.monotonic.return_value = 100
        self.contact = (None, None)  # kind and time of the last request
        self.events, self.pages = [], []
        self.lost, self.ready, self.fatal = Mock(), Mock(), Mock()

        def launch():
            page = Mock()
            page.alive.return_value = True
            page.error.return_value = browser.BrowserError("operation_failed", "It ended.")
            self.pages.append(page)
            return page

        def owner():
            kind, at = self.contact
            return kind, None if at is None else self.clock.monotonic()-at
        self.keeper = browser.Supervisor(launch, owner, self.lost, lambda code, text: self.events.append(code),
                                         self.ready, self.fatal)

    def pass_time(self, seconds, contact=None):
        """Run the loop. contact is the kind of page that keeps answering meanwhile."""
        end = self.clock.monotonic.return_value+seconds
        while self.clock.monotonic.return_value < end:
            self.clock.monotonic.return_value += .5
            if contact:
                self.contact = (contact, self.clock.monotonic.return_value)
            self.keeper.step()

    def test_crashes_back_off_and_the_fifth_is_the_last(self):
        self.pass_time(2, "headless")
        self.ready.assert_called_once()
        for wait in (1, 2, 4, 8):
            count = len(self.pages)
            self.pages[-1].alive.return_value = False
            self.pass_time(.5)
            self.pages[-1].close.assert_called_once()
            self.pass_time(wait-.5)
            self.assertEqual(len(self.pages), count, "Too early")
            self.pass_time(.5)
            self.assertEqual(len(self.pages), count+1)
            self.pass_time(1, "headless")
        self.pages[-1].alive.return_value = False
        self.pass_time(120)
        self.assertEqual(len(self.pages), 5)
        self.assertEqual(self.events, ["restarted"]*4+["failed"])
        self.assertEqual((self.keeper.restarts, self.lost.call_count), (4, 5))
        self.ready.assert_called_once()
        self.fatal.assert_not_called()

    def test_the_first_browser_may_take_longer_to_answer(self):
        self.pass_time(browser.FIRST-1)
        self.assertEqual((len(self.pages), self.events), (1, []))
        self.pass_time(2, "headless")
        self.pages[-1].alive.return_value = False
        self.pass_time(2)
        self.contact = (None, None)
        self.pass_time(browser.CONTACT+4)
        self.assertEqual((len(self.pages), self.events), (3, ["restarted"]*2))

    def test_failures_far_apart_do_not_add_up(self):
        self.pass_time(1, "headless")
        for _ in range(8):
            self.pages[-1].alive.return_value = False
            self.pass_time(2)
            self.pass_time(700, "headless")
        self.assertEqual(self.events, ["restarted"]*8)

    def test_a_silent_page_is_replaced_and_its_last_words_do_not_count_for_the_next(self):
        self.pass_time(1, "headless")
        self.pass_time(4.5)
        self.assertEqual(len(self.pages), 1)
        self.pass_time(2)
        self.assertEqual(len(self.pages), 2)
        # The new page may take its time to answer first.
        self.pass_time(15)
        self.assertEqual(len(self.pages), 2)
        self.pass_time(8)
        self.assertEqual(len(self.pages), 3)
        self.assertEqual(self.lost.call_count, 2)

    def test_the_last_request_of_a_killed_page_does_not_hurry_the_next(self):
        self.pass_time(1, "headless")
        self.pages[0].alive.return_value = False
        self.pass_time(15)
        self.assertEqual(len(self.pages), 2)

    def test_a_person_who_performs_closes_the_browser_and_leaving_brings_it_back(self):
        self.pass_time(1, "headless")
        self.pass_time(30, "window")
        self.pages[0].close.assert_called_once()
        self.assertEqual(len(self.pages), 1)
        self.pass_time(6)
        self.assertEqual(len(self.pages), 2)
        self.assertEqual((self.events, self.keeper.restarts), ([], 0))
        self.lost.assert_not_called()
        # A person's visit also clears earlier failures.
        self.pass_time(1, "headless")
        self.pages[1].alive.return_value = False
        self.pass_time(.5)
        self.pass_time(1, "window")
        self.pass_time(6)
        self.assertEqual((len(self.pages), self.events), (3, []))

    def test_a_first_browser_that_fails_is_fatal(self):
        self.pass_time(.5)
        self.pages[0].alive.return_value = False
        self.pass_time(.5)
        self.assertEqual(self.fatal.call_args.args[0].code, "operation_failed")
        self.ready.assert_not_called()

    def test_a_first_browser_without_an_answer_counts_as_started_after_a_while(self):
        self.pass_time(6)
        self.ready.assert_not_called()
        self.pass_time(1)
        self.ready.assert_called_once()

    def test_closing_ends_the_browser(self):
        self.pass_time(1, "headless")
        self.keeper.close()
        self.pages[0].close.assert_called_once()


if __name__ == "__main__":
    unittest.main()
