"""Exercise inspection protocol and UI calls without starting a browser."""
from contextlib import contextmanager
import json
import os
import tempfile
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import MagicMock, patch

import verify_media
from verify_media_pipe import Context, LIMIT, Page, Pipe, PipeError, launch, launch_settings


@contextmanager
def fake_pipe(respond):
    incoming, reply = os.pipe()
    request, outgoing = os.pipe()

    def serve():
        with os.fdopen(request, "rb") as requests, os.fdopen(reply, "wb", buffering=0) as replies:
            frame = bytearray()
            try:
                while chunk := requests.read1(65536):
                    frame.extend(chunk)
                    while (end := frame.find(0)) >= 0:
                        command = json.loads(frame[:end])
                        del frame[:end + 1]
                        messages = respond(command)
                        if messages is None:
                            return
                        for message in messages:
                            replies.write(json.dumps(message).encode() + b"\0")
            except BrokenPipeError:
                pass

    thread = threading.Thread(target=serve, daemon=True)
    thread.start()
    try:
        yield Pipe(incoming, outgoing)
    finally:
        os.close(outgoing)
        os.close(incoming)
        thread.join(2)
        if thread.is_alive():
            raise AssertionError("Fake Chromium pipe did not stop")


def response(command, **result):
    reply = {"id": command["id"], "result": result}
    if "sessionId" in command:
        reply["sessionId"] = command["sessionId"]
    return reply


def event(method, session=None, **params):
    return {"method": method, "sessionId": session, "params": params}


class PipeTest(unittest.TestCase):
    def test_route_is_linux_embedded_both_and_does_not_fall_back(self):
        for platform, embedded, both in (("linux", False, True), ("linux", True, False),
                                         ("darwin", True, True), ("linux", True, True)):
            with self.subTest(platform=platform, embedded=embedded, both=both):
                verify = MagicMock()
                args = SimpleNamespace(embedded=embedded, both=both)
                with patch.object(verify_media.sys, "platform", platform), \
                        patch("verify_media_pipe.launch", side_effect=PipeError("inspection failed")) as pipe_launch:
                    if platform == "linux" and embedded and both:
                        with self.assertRaisesRegex(PipeError, "inspection failed"):
                            with verify_media.inspection_browser(args, verify, ["media"], "owned"):
                                self.fail("Unexpected browser")
                        pipe_launch.assert_called_once_with(["media"], "owned", executable=None)
                        verify.sync_playwright.assert_not_called()
                    else:
                        with verify_media.inspection_browser(args, verify, ["media"], "owned"):
                            verify.sync_playwright.assert_called_once()
                        pipe_launch.assert_not_called()

    def test_explicit_executable_is_forwarded_only_into_the_pipe(self):
        verify = MagicMock()
        args = SimpleNamespace(embedded=True, both=True)
        with patch.object(verify_media.sys, "platform", "linux"), patch("verify_media_pipe.launch") as pipe_launch:
            with verify_media.inspection_browser(args, verify, [], "owned", executable="/fixture/chrome"):
                pass
            pipe_launch.assert_called_once_with([], "owned", executable="/fixture/chrome")
        with patch.object(verify_media.sys, "platform", "darwin"):
            with self.assertRaisesRegex(ValueError, "requires Linux"):
                with verify_media.inspection_browser(args, verify, [], "owned", executable="/fixture/chrome"):
                    self.fail("Unexpected browser")
        verify.sync_playwright.assert_not_called()

    def test_launch_settings_validates_identity_and_pipe_flags(self):
        with tempfile.TemporaryDirectory() as folder, patch.dict(os.environ, {"PWDEBUG": "", "SELENIUM_REMOTE_URL": ""}):
            executable = os.path.join(folder, "chrome")
            fd = os.open(executable, os.O_CREAT | os.O_WRONLY, 0o700)
            os.close(fd)
            flags = ["--headless", "--no-sandbox", f"--user-data-dir={folder}", "--remote-debugging-pipe",
                     "--no-startup-window"]
            with patch("verify_media_pipe.files"), patch("verify_media_pipe.subprocess.run") as run:
                run.return_value.stdout = json.dumps([executable, *flags])
                self.assertEqual(launch_settings(folder, [], executable), [executable, *flags])
                self.assertEqual(json.loads(run.call_args.kwargs["input"]), [folder, [], executable])
                for settings in (["/another/chrome", *flags], [executable, "--remote-debugging-port=0", *flags],
                                 [executable, *flags[:-1]]):
                    run.return_value.stdout = json.dumps(settings)
                    with self.assertRaisesRegex(PipeError, "Unexpected"):
                        launch_settings(folder, [], executable)
                with self.assertRaisesRegex(PipeError, "absolute path"):
                    launch_settings(folder, [], "chrome")

    def test_discards_processed_events_and_nonpending_replies(self):
        def respond(command):
            return [event("Runtime.consoleAPICalled", "desk", discarded="x" * 1800),
                    {"id": -1, "result": "ignored"}, response(command, sequence=command["id"])]

        with fake_pipe(respond) as pipe:
            for n in range(1, 6001):
                self.assertEqual(pipe.call("Runtime.evaluate", session="desk")["sequence"], n)
                self.assertEqual(pipe.pending, {})
                self.assertLess(len(pipe.buffer), 65536)

    def test_nested_work_drains_replies_for_the_outer_call(self):
        def respond(command):
            reply = response(command, value=command["method"])
            return [event("attach"), reply] if command["method"] == "outer" else [reply]

        with fake_pipe(respond) as pipe:
            pipe.event = lambda _: self.assertEqual(pipe.call("inner")["value"], "inner")
            self.assertEqual(pipe.call("outer")["value"], "outer")
            self.assertFalse(pipe.pending)

    def test_paused_target_can_reply_to_setup_after_resume_is_sent(self):
        seen = []

        def respond(command):
            seen.append(command)
            if command["method"] == "Runtime.runIfWaitingForDebugger":
                return [response(pending, method=pending["method"]) for pending in reversed(seen)]
            return []

        with fake_pipe(respond) as pipe:
            commands = [("Runtime.enable", {}), ("Target.setAutoAttach", {}), ("Runtime.runIfWaitingForDebugger", {})]
            replies = pipe.batch(commands, "owned-worker", timeout=2)
            self.assertEqual([reply["method"] for reply in replies], [method for method, _ in commands])
            self.assertFalse(pipe.pending)

    def test_timeout_disconnect_and_oversize(self):
        for reply, message in (([], "response timed out"), (None, "closed its inspection pipe")):
            with self.subTest(message=message), fake_pipe(lambda _: reply) as pipe:
                with self.assertRaisesRegex(PipeError, message):
                    pipe.call("Runtime.evaluate", timeout=0.03)
                self.assertFalse(pipe.pending)
        with fake_pipe(lambda _: [{"value": "x" * LIMIT}]) as pipe:
            with self.assertRaisesRegex(PipeError, "frame exceeded"):
                pipe.call("Runtime.evaluate")

    def test_cdp_error_and_wrong_session_reject_pending_reply(self):
        def protocol_error(command):
            return dict(response(command), error={"code": -32000, "message": "private details"})

        def wrong_session(command):
            return dict(response(command), sessionId="other")

        for invalid in (protocol_error, wrong_session):
            with self.subTest(invalid=invalid.__name__), fake_pipe(
                    lambda cmd: [invalid(cmd) if cmd["id"] == 1 else response(cmd, ok=True)]) as pipe:
                with self.assertRaisesRegex(PipeError, r"^Chromium command failed \(Runtime.evaluate\)$"):
                    pipe.call("Runtime.evaluate", session="owned")
                self.assertFalse(pipe.pending)
                self.assertEqual(pipe.call("Runtime.evaluate", session="owned"), {"ok": True})

    def test_bad_exit_after_browser_close_kills_owned_group(self):
        cases = ((SimpleNamespace(si_code=os.CLD_EXITED, si_status=1), "exited abnormally"),
                 (None, "did not exit"))
        for status, message in cases:
            with self.subTest(message=message), tempfile.TemporaryDirectory() as folder:
                process = MagicMock(pid=123)
                process.__enter__.return_value = process
                with patch("verify_media_pipe.launch_settings", return_value=["fake-chromium"]), \
                        patch("verify_media_pipe.subprocess.Popen", return_value=process), \
                        patch("verify_media_pipe.Pipe") as pipe, \
                        patch("verify_media_pipe.os.waitid", return_value=status), \
                        patch("verify_media_pipe.os.killpg") as kill, \
                        patch("verify_media_pipe.time.monotonic", side_effect=(10, 16)):
                    with self.assertRaisesRegex(PipeError, message):
                        with launch([], folder):
                            pass
                    pipe.return_value.call.assert_any_call("Browser.close", timeout=5)
                    self.assertEqual(kill.call_args.args[0], process.pid)
                    process.wait.assert_called_once_with(timeout=5)
                    self.assertFalse(os.listdir(folder))

    def test_launch_failure_kills_owned_group_and_removes_profile(self):
        with tempfile.TemporaryDirectory() as folder, fake_pipe(lambda _: None) as pipe:
            process = MagicMock(pid=123)
            process.__enter__.return_value = process
            process.stdout.fileno.return_value = pipe.incoming
            process.stdin.fileno.return_value = pipe.outgoing
            with patch("verify_media_pipe.launch_settings", return_value=["fake-chromium"]), \
                    patch("verify_media_pipe.subprocess.Popen", return_value=process) as popen, \
                    patch("verify_media_pipe.os.killpg") as kill:
                with self.assertRaisesRegex(PipeError, "closed its inspection pipe"):
                    with launch([], folder) as browser:
                        browser.pipe.call("Runtime.evaluate")
                self.assertTrue(popen.call_args.kwargs["start_new_session"])
                self.assertFalse(os.path.exists(popen.call_args.kwargs["env"]["TMPDIR"]))
                self.assertEqual(kill.call_args.args[0], process.pid)
                process.wait.assert_called_once_with(timeout=5)
                self.assertEqual(os.listdir(folder), [])


class TargetTest(unittest.TestCase):
    def setUp(self):
        self.commands = []
        self.pipe = MagicMock()
        self.pipe.call.side_effect = self.reply
        self.pipe.batch.side_effect = lambda commands, session: [self.reply(m, p, session) for m, p in commands]
        self.context = Context(self.pipe, {"width": 1440, "height": 1080})
        self.attach("desk", "page")
        self.desk = self.context.sessions["desk"]

    def reply(self, method, params, session=None, **kwargs):
        self.commands.append((method, params, session))
        if method == "Target.createBrowserContext":
            return {"browserContextId": "owned"}
        if method == "Page.getFrameTree":
            return {"frameTree": {"frame": {"url": "http://local/", "urlFragment": "#view=fixture"}}}
        if method == "Runtime.evaluate":
            expression = params["expression"]
            value = dict(x=10, y=20) if "elementFromPoint" in expression else True
            if "el.value" in expression and "el.options" not in expression:
                value = "fixture"
            return {"result": {"value": value}}
        return {}

    def attach(self, session, kind, parent=None, **info):
        self.context.event(event("Target.attachedToTarget", parent, sessionId=session,
                                 targetInfo=dict(type=kind, targetId=session, browserContextId="owned", **info)))

    def test_trusted_click_and_key_input_and_select(self):
        self.desk.click("#output")
        self.desk.fill("#server", "fixture")
        self.desk.select_option("#fps", "60")
        mouse = [p for m, p, s in self.commands if m == "Input.dispatchMouseEvent" and s == "desk"]
        self.assertEqual([p["type"] for p in mouse], ["mouseMoved", "mousePressed", "mouseReleased"])
        self.assertTrue(all(p["x"] == 10 and p["y"] == 20 for p in mouse))
        keys = [p for m, p, _ in self.commands if m == "Input.dispatchKeyEvent"]
        self.assertEqual([(p["type"], p["modifiers"]) for p in keys], [("rawKeyDown", 2), ("keyUp", 2)])
        self.assertIn(("Input.insertText", {"text": "fixture"}, "desk"), self.commands)

    def test_evaluate_exception_is_an_inspection_failure(self):
        self.pipe.call.side_effect = None
        self.pipe.call.return_value = {"exceptionDetails": {"text": "private"}, "result": {"value": True}}
        with self.assertRaisesRegex(PipeError, "^Inspection page evaluation failed$"):
            self.desk.evaluate("fixture")
        self.assertEqual(self.pipe.call.call_args.args[2], "desk")

    def test_navigation_failure_does_not_wait_for_load(self):
        self.pipe.call.side_effect = None
        for result in ({"errorText": "private", "loaderId": "loader"}, {"frameId": "desk"}):
            with self.subTest(result=result):
                self.pipe.call.return_value = result
                with self.assertRaisesRegex(PipeError, "^Inspection navigation failed$"):
                    self.desk.goto("http://local/")
        self.pipe.wait.assert_not_called()

    def test_popup_requires_desk_event_and_matches_noopener_target(self):
        with self.desk.expect_popup() as popup:
            self.context.event(event("Page.windowOpen", "desk", userGesture=True, url="http://local/#view=fixture"))
            self.attach("viewer", "page")
        self.assertIs(popup.value, self.context.sessions["viewer"])
        with patch.object(Page, "wait_until", side_effect=lambda predicate, _: predicate()):
            with self.desk.expect_popup() as popup:
                self.context.event(event("Page.windowOpen", "desk", userGesture=True, url="http://local/#view=fixture"))
                self.attach("unrelated", "page", openerId="viewer")
            self.assertIsNone(popup.value)

    def test_every_owned_page_and_worker_fails_on_uncaught_exception(self):
        self.attach("viewer", "page")
        self.attach("face", "worker", "desk")
        self.attach("body", "worker", "desk")
        callback = MagicMock()
        self.context.on("weberror", callback)
        for session in ("desk", "viewer", "face", "body"):
            with self.subTest(session=session):
                setup = [method for method, _, sid in self.commands if session == sid]
                self.assertLess(setup.index("Runtime.enable"), setup.index("Runtime.runIfWaitingForDebugger"))
                self.assertFalse(any(method.startswith(("Network.", "Fetch.", "Debugger.")) for method in setup))
                with self.assertRaisesRegex(PipeError, "^Uncaught exception in inspection"):
                    self.context.event(event("Runtime.exceptionThrown", session, exceptionDetails={"text": "private"}))
        self.assertEqual(callback.call_count, 4)

    def test_crash_and_unexpected_detach_fail(self):
        with self.assertRaisesRegex(PipeError, "target crashed"):
            self.context.event(event("Inspector.targetCrashed", "desk"))
        with self.assertRaisesRegex(PipeError, "page detached"):
            self.context.event(event("Target.detachedFromTarget", sessionId="desk"))
