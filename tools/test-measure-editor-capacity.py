#!/usr/bin/env python3
import importlib.util
from dataclasses import replace
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

SPEC = importlib.util.spec_from_file_location("editor_capacity", Path(__file__).with_name("measure-editor-capacity.py"))
M = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(M)


def samples():
    refused = {"stale": "staleRevisionRefused", "invalidAttachment": "entryCountRefused"}
    return [M.Run(case, i, 1, (0, 0, 0), 1024, 1, .1,
                  [M.Phase(name, .1, .1, .5, 1, refused.get(name, "applied")) for name in names])
            for i in range(5) for case, names in M.CASES.items()]


class MeasurementTests(unittest.TestCase):
    def test_reference_hardware_requires_four_host_cpus_and_four_available_cpus(self):
        host = dict(logicalCpus=4, availableCpus=4, physicalMemoryBytes=15 * 1024**3)
        self.assertTrue(M.reference_hardware(host))
        self.assertFalse(M.reference_hardware(dict(host, logicalCpus=8)))
        self.assertFalse(M.reference_hardware(dict(host, availableCpus=2)))
        self.assertFalse(M.reference_hardware(dict(host, physicalMemoryBytes=15 * 1024**3 - 1)))

    def test_failed_setup_identifies_the_workload_and_phase(self):
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory)
            with patch.object(M, "capture", return_value=b"occupied"), self.assertRaises(AssertionError):
                M.measure(Path("missing"), out, "playback", 3)
            report = json.loads((out / "3-playback/result.json").read_text())
            self.assertEqual(report["status"], "FAIL")
            self.assertEqual((report["case"], report["repeat"], report["phase"]), ("playback", 3, "setup"))
            self.assertIn("empty Xvfb screen", report["error"])
            self.assertNotIn("pid", report)

    def test_preflight_failure_keeps_a_receipt_without_launching_the_editor(self):
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory) / "report"
            failed = subprocess.run([sys.executable, "-I", M.__file__, "--editor", "missing", "--example", "missing",
                                     "--build-receipt", "missing", "--out", str(out)], capture_output=True)
            self.assertNotEqual(failed.returncode, 0)
            report = json.loads((out / "result.json").read_text())
            self.assertFalse(report["passed"])
            self.assertTrue(report["error"])
            self.assertEqual(report["runs"], [])
            self.assertFalse(list(out.glob("*/editor.log")))

    def test_summary_requires_complete_alternating_rounds_and_real_counters(self):
        good = samples()
        summary, failures = M.summarize(good)
        self.assertEqual(failures, [])
        self.assertEqual(summary["edit"]["phases"]["pan"]["presentedSeconds"], dict(min=.5, median=.5, max=.5))
        for rows in [good[:-1], good[::-1], [replace(good[0], peakResidentBytes=0), *good[1:]],
                     [replace(good[0], phases=good[0].phases[:-1]), *good[1:]]]:
            with self.assertRaises(AssertionError):
                M.summarize(rows)
        for invalid in (dict(captures=0), dict(replySeconds=0), dict(presentedSeconds=.15),
                        dict(captureSeconds=float("nan")), dict(outcome="staleRevisionRefused")):
            rows = samples()
            rows[0].phases[1] = replace(rows[0].phases[1], **invalid)
            with self.assertRaises(AssertionError):
                M.summarize(rows)

    def test_each_budget_applies_to_its_own_phase(self):
        rows = samples()
        rows[1] = replace(rows[1], peakResidentBytes=2 * 1024**3 + 1)
        rows[0].phases[0] = M.Phase("open", .5, .1, 10.001, 1, "applied")
        rows[1].phases[2] = M.Phase("seekLast", .5, .1, 3.001, 1, "applied")
        for r in rows[::2][:3]:
            r.phases[2] = M.Phase("opacity", .5, .1, 1.001, 1, "applied")
        for r in rows[1::2][:3]:
            r.phases[1] = M.Phase("attachAndSeek", .5, .1, 5.001, 1, "applied")
        self.assertCountEqual(M.summarize(rows)[1], ["playback peak RSS", "edit open max", "playback seekLast max",
                                                     "edit opacity median", "playback attachAndSeek median"])

    def test_debug_test_and_ambiguous_artifacts_are_refused(self):
        path = Path(__file__).resolve()
        row = dict(reason="compiler-artifact", executable=str(path), target=dict(name="soul2d-editor"),
                   profile=dict(opt_level="3", debug_assertions=False, test=False), features=["gui"])
        self.assertEqual(M.release([row], path, "soul2d-editor")["profile"], row["profile"])
        for bad in ([], [row, row], [dict(row, features=[])], [dict(row, executable=str(path.parent))],
                    [dict(row, profile=dict(row["profile"], debug_assertions=True))],
                    [dict(row, profile=dict(row["profile"], test=True))],
                    [dict(row, profile=dict(row["profile"], opt_level="0"))]):
            with self.assertRaises(AssertionError):
                M.release(bad, path, "soul2d-editor")

    def test_animation_contains_the_full_opacity_curve(self):
        _, xml = M.KEY.CAFF.decode(M.animation())
        root = ET.fromstring(xml)
        self.assertEqual([el.text for el in root.findall(".//i[@xs.n='duration']")], ["20000", "20000"])
        curve = root.find("./shared/CMvAttrF[@xs.id='opacity']/CMutableSequence")
        keys = curve.findall("./array/CBezierPt/CSeqPt")
        self.assertEqual(len(keys), 20_000)
        self.assertEqual([int(k.find("i").text) for k in keys], list(range(20_000)))
        self.assertEqual([float(k.find("d").text) for k in keys], [.5, 1] * 10_000)
        self.assertEqual([k.get("v") for k in curve.findall("./carray_list/CCurveType")], ["LINEAR"] * 20_000)

    @unittest.skipUnless(sys.platform == "linux", "wait4 platform")
    def test_only_the_owned_child_sets_its_peak_and_exit_code(self):
        def child(size, result=0):
            program = f"data=bytearray({size}); print('ready',flush=True); input(); raise SystemExit({result})"
            with subprocess.Popen([sys.executable, "-c", program], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
                self.assertEqual(proc.stdout.readline(), b"ready\n")
                peak = M.editor_peak_bytes(proc.pid)
                proc.stdin.write(b"\n")
                proc.stdin.flush()
                M.wait_for_editor(proc)
                return peak
        large = child(64 * 1024**2)
        self.assertGreater(large, child(0) + 32 * 1024**2)
        with self.assertRaises(AssertionError):
            child(0, 17)


if __name__ == "__main__":
    unittest.main()
