#!/usr/bin/env python3
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location("capacity", Path(__file__).with_name("measure-authoring-capacity.py"))
CAPACITY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CAPACITY)


class MeasurementTests(unittest.TestCase):
    def test_incomplete_builds_and_non_test_binaries_are_refused(self):
        artifact = dict(reason="compiler-artifact", executable=sys.executable, target=dict(name="core"),
                        profile=dict(test=True, opt_level="3", debug_assertions=False))
        end = dict(reason="build-finished", success=True)
        for rows in ([artifact], [artifact, dict(end, success=False)],
                     [dict(artifact, target=dict(name="other")), end],
                     [dict(artifact, profile=dict(artifact["profile"], test=False)), end]):
            with self.subTest(rows=rows), tempfile.TemporaryDirectory() as tmp:
                receipt = Path(tmp) / "cargo.jsonl"
                receipt.write_text("\n".join(map(json.dumps, rows)), encoding="utf-8")
                run = subprocess.run([sys.executable, "-I", CAPACITY.__file__, "--executable", sys.executable,
                                      "--build-receipt", str(receipt), "--out", str(Path(tmp) / "out")],
                                     capture_output=True)
                self.assertNotEqual(run.returncode, 0)
                self.assertIn(b"optimized release Cargo artifact", run.stderr)

    def test_peak_is_per_child_and_failed_processes_remain_failed(self):
        with tempfile.TemporaryDirectory() as directory:
            large = CAPACITY.measure([sys.executable, "-c", "data=bytearray(64*1024*1024);print(sum(data))"],
                                     Path(directory) / "large.log")
            small = CAPACITY.measure([sys.executable, "-c", "print('small')"], Path(directory) / "small.log")
            failed = CAPACITY.measure([sys.executable, "-c", "raise SystemExit(7)"], Path(directory) / "failed.log")
            timeout = CAPACITY.measure([sys.executable, "-c", "import time;time.sleep(10)"],
                                       Path(directory) / "timeout.log", timeout=0.2)
            self.assertEqual(large["exitCode"], 0)
            self.assertEqual(small["exitCode"], 0)
            self.assertGreater(large["peakResidentBytes"], small["peakResidentBytes"] + 32 * 1024 * 1024)
            if sys.platform == "linux":
                self.assertGreater(large["linuxDriverPeakBeforeLaunchBytes"], 0)
                self.assertGreater(large["peakResidentBytes"], large["linuxDriverPeakBeforeLaunchBytes"])
            self.assertEqual(failed["exitCode"], 7)
            self.assertTrue(timeout["timedOut"])
            self.assertNotEqual(timeout["exitCode"], 0)


if __name__ == "__main__":
    unittest.main()
