"""Exercise the sampler against synthetic process evidence."""
from pathlib import Path
import signal
import tempfile
import unittest
from unittest.mock import MagicMock, patch

import verify_media_pss as pss
import verify_media_process as processes


def samples(value):
    return [{"minute": minute, "elapsed_s": minute * 60, "Pss": value(minute), "Pss_Anon": value(minute)}
            for minute in range(1, 61)]


class SamplerTest(unittest.TestCase):
    @unittest.skipUnless(pss.sys.platform == "linux", "Linux process groups")
    def test_output_failure_and_interruption_stop_launched_command(self):
        child = MagicMock(pid=42, returncode=None, stdout=None)

        def sample_once(_child, publish):
            if failure is SystemExit:
                signal.getsignal(signal.SIGINT)(signal.SIGINT, None)
            else:
                publish({"status": "running"})

        original = signal.getsignal(signal.SIGINT)
        for failure in (OSError, SystemExit):
            child.reset_mock()
            with (self.subTest(failure=failure), tempfile.TemporaryDirectory() as folder,
                  patch.object(pss.sys, "argv", ["sampler", "--output", f"{folder}/pss.json", "--", "fixture"]),
                  patch.object(pss, "collect", side_effect=sample_once),
                  patch.object(pss.tempfile, "NamedTemporaryFile", side_effect=OSError("checkpoint failed")),
                  patch.object(pss.subprocess, "Popen", return_value=child) as spawn,
                  patch.object(processes.os, "waitid"), patch.object(processes.os, "killpg") as kill,
                  patch.object(processes.time, "monotonic", side_effect=(0, 61))):
                with self.assertRaises(failure) as stopped:
                    pss.main()
                if failure is SystemExit:
                    self.assertEqual(stopped.exception.code, 128 + signal.SIGINT)
                else:
                    self.assertEqual(str(stopped.exception), "checkpoint failed")
                self.assertTrue(spawn.call_args.kwargs["start_new_session"])
                self.assertEqual([entry.args[0] for entry in kill.call_args_list], [42, 42])
                child.wait.assert_called_once_with(timeout=5)
                self.assertIs(signal.getsignal(signal.SIGINT), original)

    def test_follows_owned_links_and_rejects_a_stale_parent_link(self):
        def put(root, pid, name, parent, children):
            task = root / str(pid) / "task" / str(pid)
            task.mkdir(parents=True)
            (task / "children").write_text(children)
            stat = ["S", str(parent), *(["0"] * 17), str(pid * 10)]
            (root / str(pid) / "stat").write_text(f"{pid} ({name}) " + " ".join(stat))

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            put(root, 1, "python", 0, "2 3 4")
            put(root, 2, "chrome", 1, "5")
            put(root, 3, "chrome", 99, "")
            put(root, 4, "ffmpeg", 1, "")
            put(root, 5, "chrome-headless", 2, "")
            put(root, 6, "chrome", 10, "")
            with patch.object(pss, "Path", side_effect=lambda name: root / Path(name).relative_to("/proc")) as paths:
                self.assertEqual(pss.chromium_tree(1), {2: 20, 5: 50})
            self.assertNotIn("/proc/6/stat", [call.args[0] for call in paths.call_args_list])

    def test_window_peak_observes_a_rise_even_if_it_recovers(self):
        rows = samples(lambda minute: 200 if 10 <= minute <= 20 else 50)
        result = pss.verdict(rows, 0, {})
        self.assertEqual(result["status"], "fail")
        self.assertEqual(result["metrics"]["Pss"]["maximum_rise_mib"], 150)
        rows = samples(lambda minute: 50 if 12 <= minute <= 18 else 200)
        self.assertEqual(pss.verdict(rows, 0, {})["metrics"]["Pss"]["maximum_rise_mib"], 150)

    def test_warmup_and_late_slope(self):
        rows = samples(lambda minute: 500 if minute <= 5 else 100 + minute)
        self.assertEqual(pss.verdict(rows, 0, {})["status"], "pass")
        for row in rows[30:]:
            row["Pss_Anon"] += (row["minute"] - 30) * 0.5
        self.assertEqual(pss.verdict(rows, 0, {})["status"], "fail")

    def test_short_or_missing_data_cannot_pass(self):
        rows = samples(lambda _: 42)
        self.assertEqual(pss.verdict(rows[:-1], 0, {})["status"], "inconclusive")
        self.assertEqual(pss.verdict(rows, 0, {17: "missing_smaps"})["status"], "inconclusive")
        self.assertEqual(pss.verdict(rows, 1, {})["status"], "fail")
        child, publish = MagicMock(), MagicMock()
        child.poll.return_value = child.wait.return_value = 0
        self.assertEqual(pss.collect(child, publish), 2)
        self.assertEqual(publish.call_args.args[0]["problems"], {1: "verify_media_ended_early"})

    def test_collects_both_fields_and_rechecks_identity(self):
        with patch.object(pss, "chromium_tree", return_value={7: 8}), \
                patch.object(pss.Path, "read_text", return_value="Pss: 2048 kB\nPss_Anon: 1024 kB\n"), \
                patch.object(pss, "process", return_value=("chrome", "S", 1, 8)) as identity:
            self.assertEqual(pss.sample(1, {7: 8}), ({7: 8}, {"Pss": 2, "Pss_Anon": 1}))
            for cohort in ({7: 9}, {6: 8}):
                with self.assertRaisesRegex(pss.EvidenceError, "cohort_changed"):
                    pss.sample(1, cohort)
            identity.return_value = ("chrome", "S", 1, 9)
            with self.assertRaisesRegex(pss.EvidenceError, "identity_changed"):
                pss.sample(1, {7: 8})

    def test_missing_anon_is_not_zero(self):
        with patch.object(pss, "chromium_tree", return_value={7: 8}), \
                patch.object(pss.Path, "read_text", return_value="Pss: 2048 kB\n"):
            with self.assertRaisesRegex(pss.EvidenceError, "missing_smaps"):
                pss.sample(1, None)
