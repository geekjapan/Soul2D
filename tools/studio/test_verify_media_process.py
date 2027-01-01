"""Check signal handling and ownership without signaling operating-system processes."""
from contextlib import contextmanager
import os
import signal
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import MagicMock, call, patch

import verify_media
import verify_media_pipe
import verify_media_process as processes


@unittest.skipUnless(verify_media.sys.platform == "linux", "Linux process groups")
class InspectionProcessTest(unittest.TestCase):
    def setUp(self):
        self.old = {signal.SIGTERM: signal.SIG_DFL, signal.SIGHUP: signal.SIG_DFL,
                    signal.SIGINT: signal.default_int_handler}
        self.handlers = self.old.copy()

        def install(number, handler):
            previous = self.handlers[number]
            self.handlers[number] = handler
            return previous

        stub = patch.object(processes.signal, "signal", side_effect=install)
        stub.start()
        self.addCleanup(stub.stop)
        lookup = patch.object(processes.signal, "getsignal", side_effect=self.handlers.__getitem__)
        lookup.start()
        self.addCleanup(lookup.stop)

    def deliver(self, number):
        self.handlers[number](number, None)

    def test_handlers_are_restored_on_success_and_an_ordinary_error(self):
        with processes.interruptions():
            self.assertIs(self.handlers[signal.SIGINT], self.old[signal.SIGINT])
        self.assertEqual(self.handlers, self.old)
        with self.assertRaisesRegex(ValueError, "fixture"):
            with processes.interruptions():
                raise ValueError("fixture")
        self.assertEqual(self.handlers, self.old)

    def test_inherited_ignored_sighup_stays_ignored(self):
        self.handlers[signal.SIGHUP] = signal.SIG_IGN
        self.handlers[signal.SIGTERM] = signal.SIG_IGN
        previous = self.handlers.copy()
        for include_sigint in (False, True):
            with self.subTest(include_sigint=include_sigint):
                with processes.interruptions(include_sigint=include_sigint):
                    self.assertIs(self.handlers[signal.SIGHUP], signal.SIG_IGN)
                    self.assertIsNot(self.handlers[signal.SIGTERM], previous[signal.SIGTERM])
                self.assertEqual(self.handlers, previous)

    def test_custom_sighup_handler_is_restored_after_interruption(self):
        custom = MagicMock()
        self.handlers[signal.SIGHUP] = custom
        with self.assertRaises(SystemExit) as stopped:
            with processes.interruptions():
                self.deliver(signal.SIGHUP)
        self.assertEqual(stopped.exception.code, 128 + signal.SIGHUP)
        self.assertIs(self.handlers[signal.SIGHUP], custom)
        custom.assert_not_called()

    def test_unrestorable_native_handler_leaves_all_handlers_intact(self):
        self.handlers[signal.SIGHUP] = None
        previous = self.handlers.copy()
        with self.assertRaisesRegex(RuntimeError, "cannot restore"):
            with processes.interruptions():
                self.fail("Inspection must not start")
        self.assertEqual(self.handlers, previous)

    def test_interrupt_during_acquisition_cleans_inner_and_outer_resources(self):
        for number in (signal.SIGTERM, signal.SIGHUP):
            with self.subTest(number=number):
                cleaned = []

                @contextmanager
                def resource(name):
                    if name == "child":
                        self.deliver(number)
                    try:
                        yield
                    finally:
                        self.deliver(signal.SIGTERM)
                        cleaned.append(name)

                with self.assertRaises(SystemExit) as stopped:
                    with processes.interruptions() as protect, protect(resource("profile")), protect(resource("child")):
                        self.fail("Cancellation must propagate before capture")
                self.assertEqual(stopped.exception.code, 128 + number)
                self.assertEqual(cleaned, ["child", "profile"])
                self.assertEqual(self.handlers, self.old)

    def test_signal_during_normal_cleanup_prevents_success(self):
        @contextmanager
        def resource():
            yield
            self.deliver(signal.SIGHUP)

        with self.assertRaises(SystemExit) as stopped:
            with processes.interruptions() as protect, protect(resource()):
                pass
        self.assertEqual(stopped.exception.code, 128 + signal.SIGHUP)
        self.assertEqual(self.handlers, self.old)

    def test_only_linux_embedded_both_installs_inspection_handlers(self):
        for platform, embedded, both in (("linux", True, True), ("linux", True, False), ("darwin", True, True)):
            args = SimpleNamespace(embedded=embedded, both=both)

            def run(*_):
                active = self.handlers[signal.SIGTERM] is not self.old[signal.SIGTERM]
                self.assertEqual(active, platform == "linux" and embedded and both)

            with self.subTest(platform=platform, both=both), patch.dict("sys.modules", {"verify": MagicMock()}), \
                    patch.object(verify_media.sys, "platform", platform), \
                    patch.object(verify_media, "parse_args", return_value=args), \
                    patch.object(verify_media, "run", side_effect=run):
                verify_media.main()
            self.assertEqual(self.handlers, self.old)

    def test_browser_group_and_profile_are_recovered_on_signal(self):
        args = SimpleNamespace(embedded=True, both=True)
        child = MagicMock(pid=42)
        child.__enter__.return_value = child
        with (tempfile.TemporaryDirectory() as folder,
              patch.object(verify_media_pipe, "launch_settings", return_value=["fixture"]) as settings,
              patch.object(verify_media_pipe, "Pipe"),
              patch.object(verify_media_pipe.subprocess, "Popen", return_value=child) as spawn,
              patch.object(verify_media_pipe.os, "killpg") as kill):
            with self.assertRaises(SystemExit) as stopped:
                with (processes.interruptions() as protect,
                      protect(verify_media.inspection_browser(args, None, [], folder))):
                    self.deliver(signal.SIGHUP)
            self.assertEqual(stopped.exception.code, 128 + signal.SIGHUP)
            kill.assert_called_once_with(42, signal.SIGKILL)
            child.wait.assert_called_once_with(timeout=5)
            self.assertFalse(os.path.exists(settings.call_args.args[0]))
            self.assertFalse(os.path.exists(spawn.call_args.kwargs["env"]["TMPDIR"]))
        self.assertEqual(self.handlers, self.old)

    def test_terminate_owned_group_before_reaping_on_error(self):
        child = MagicMock(pid=42, returncode=None, stdout=None)
        order = []
        child.wait.side_effect = lambda **_: order.append("wait")
        with patch.object(processes.subprocess, "Popen", return_value=child) as spawn, \
                patch.object(processes.os, "waitid", return_value=object()) as wait, \
                patch.object(processes.os, "killpg", side_effect=lambda _, num: order.append(num)) as kill:
            with self.assertRaisesRegex(OSError, "write failed"):
                with processes.owned_process(["fixture"]):
                    raise OSError("write failed")
        spawn.assert_called_once_with(["fixture"], start_new_session=True)
        self.assertEqual(kill.call_args_list, [call(42, signal.SIGTERM), call(42, signal.SIGKILL)])
        self.assertEqual(order, [signal.SIGTERM, signal.SIGKILL, "wait"])
        wait.assert_called_with(os.P_PID, 42, os.WEXITED | os.WNOHANG | os.WNOWAIT)

    def test_does_not_signal_a_reaped_leader(self):
        for status in (0, None):
            child = MagicMock(pid=42, returncode=status, stdout=None)
            with patch.object(processes.subprocess, "Popen", return_value=child), \
                    patch.object(processes.os, "waitid", side_effect=ChildProcessError), \
                    patch.object(processes.os, "killpg") as kill:
                with processes.owned_process(["fixture"]):
                    pass
            kill.assert_not_called()
