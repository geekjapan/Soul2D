import contextlib
import io
import json
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import wave

sys.path.insert(0, str(Path(__file__).resolve().parent))
import takes
import verify_take


CORE = """
import json, sys
from pathlib import Path
for line in sys.stdin:
    request = json.loads(line)
    op = request.pop("op")
    result = {}
    if op in ("open", "import.iki"):
        assert (op == "import.iki") == (Path(request["path"]).suffix.lower() == ".iki")
        model = json.loads(Path(request["path"]).read_bytes())
        result["model"] = model
    elif op == "bounds":
        result["bounds"] = [0, 0, 400, 600]
    elif op == "node.create":
        node = dict(uuid=4, type=request["className"], name=request["name"], lockToRoot=False)
        model["nodes"]["children"].append(node)
        result["created"] = [node]
    elif op in ("node.transform", "node.property.set"):
        node = next(n for n in model["nodes"]["children"] if n["uuid"] == request["id"])
        if op == "node.transform":
            node["transform"] = request
        else:
            node[request["property"]] = request["value"]
    elif op == "animation.take.import":
        if model.get("reject"):
            print(json.dumps(dict(succeeded=False, message="private path")), flush=True)
            continue
        assert request["name"] not in model["animations"]
        model["animations"][request["name"]] = request
    elif op == "animation.audio.add":
        model["animations"][request["name"]]["audio"] = [request]
    elif op == "save":
        with Path(request["path"]).open("x") as output:
            json.dump(model, output)
    elif op == "export.iki":
        assert request["preferKeys"] is True
        if model.get("rejectIki"):
            print(json.dumps(dict(succeeded=False, message="private path")), flush=True)
            continue
        with Path(request["path"]).open("x") as output:
            json.dump(dict(version=1), output)
        result = dict(motions=1, preferredKeys=["Sway"], path=request["path"])
        if model.get("skip"):
            result["skippedAnimations"] = [dict(name=model["skip"], reason="no lanes")]
    else:
        raise AssertionError(op)
    print(json.dumps(dict(succeeded=True, result=result)), flush=True)
"""


def actor(values=None, effect=""):
    return dict(values=values or {}, zoom=1, offset=0, effect=effect)


class TestExportProgress(unittest.TestCase):
    def wait(self, frames):
        def status(_, job):
            done = next(samples)
            return dict(state="finished" if done==3 else "running", framesDone=done, framesTotal=3)

        samples = iter(frames)
        clock = patch.object(verify_take.time, "monotonic", side_effect=[0, 120, 250, 370])
        with patch.object(verify_take.time, "sleep"), clock:
            return verify_take.wait_for_video(status, 1)

    def test_export_can_advance_beyond_four_minutes(self):
        self.assertEqual(self.wait([1, 2, 3]), 3)

    def test_export_without_progress_still_times_out(self):
        with self.assertRaisesRegex(AssertionError, "Encoder timeout"):
            self.wait([1, 1, 1])


class TestTakes(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name).resolve()
        self.models = [self.folder / "first.inx"]
        camera = dict(uuid=4, type="Camera", name="Authored", lockToRoot=False)
        self.model = dict(nodes={"children": [camera]}, param=[dict(groupUUID=3, children=[
            dict(uuid=1, defaults=[0.25, 0]), dict(uuid=2, defaults=[0, -0.5], is_vec2=True),
        ])], animations={"Studio Take": {"length": 7}})
        self.models[0].write_text(json.dumps(self.model))
        (self.folder / "program.webm").write_bytes(b"placeholder")
        spawn = takes.process

        def process(command, label, interactive=False):
            if interactive:
                command = [sys.executable, "-I", "-c", CORE]
            return spawn(command, label, interactive)

        mock = patch.object(takes, "process", process)
        mock.start()
        self.addCleanup(mock.stop)

    def recording(self, duration, rows, audio=False, **overrides):
        models = [dict(name=p.name, sha256=takes.digest(p)) for p in self.models]
        info = dict(version=1, fps=30, frames=len(rows), durationMs=duration, width=960, height=540,
                    audio=audio, models=models)
        (self.folder / "session.json").write_text(json.dumps(info | overrides))
        with (self.folder / "poses.jsonl").open("w") as output:
            for ms, *actors in rows:
                print(json.dumps(dict(ms=ms, actors=actors)), file=output)

    def export(self, **options):
        result = takes.export_take(Path("mock-core"), self.models, self.folder, **options)
        files = [Path(p) for p in result["files"]]
        for p in files:
            self.assertTrue(p.is_absolute() and p.is_file())
            self.assertEqual(p.parent, Path(result["directory"]))
        return files

    def test_only_new_program_camera_is_locked_to_the_original_root(self):
        other = self.folder / "second.inx"
        other.write_text(json.dumps(self.model | {"nodes": {"children": []}}))
        self.models.append(other)
        self.recording(100, [(0, actor(), actor())])
        authored, generated = self.export()
        self.assertEqual(json.loads(authored.read_bytes())["nodes"], self.model["nodes"])
        camera, = json.loads(generated.read_bytes())["nodes"]["children"]
        self.assertEqual(camera["type"], "Camera")
        self.assertIs(camera["lockToRoot"], True)

    def test_iki_sources_are_imported_for_both_the_rig_and_the_take(self):
        other = self.folder / "second.IKI"
        original = json.dumps(self.model)
        other.write_text(original)
        self.models.append(other)
        self.recording(100, [(0, actor(), actor({"1": [0.8, 0]}))])
        _, take = self.export()
        self.assertEqual(take.suffix, ".inx")
        self.assertEqual(json.loads(take.read_bytes())["animations"]["Studio Take 2"]["samples"][0]["values"]["1"], [0.8, 0])
        self.assertEqual(other.read_text(), original)

    def test_last_pose_wins_and_each_actor_keeps_its_clips_and_defaults(self):
        other = self.folder / "second.inp"
        other.write_text(json.dumps(self.model | {"animations": {}}))
        self.models.append(other)
        original = [p.read_bytes() for p in self.models]
        second = actor({"2": [0.5, 0.6]})
        self.recording(200, [(0, actor({"1": [0.2, 0]}), second),
                             (9, actor({"1": [0.3, 0]}), second),
                             (50, actor({"1": [0.4, 0]}), second),
                             (100, actor({"1": [1, 0]}, "away"), second),
                             (200, actor(), actor())])
        first, other = self.export()
        clips = json.loads(first.read_bytes())["animations"]
        self.assertEqual(clips["Studio Take"], {"length": 7})
        samples = clips["Studio Take 2"]["samples"]
        self.assertEqual([s["ms"] for s in samples], [0, 33, 67, 100, 133, 167])
        self.assertEqual([s["values"]["1"][0] for s in samples], [0.3, 0.3, 0.4, 0.25, 0.25, 0.25])
        self.assertEqual(other.suffix, ".inx")
        samples = json.loads(other.read_bytes())["animations"]["Studio Take"]["samples"]
        self.assertEqual(samples[3]["values"], second["values"])
        self.assertEqual(samples[-1]["values"], {"2": [0, -0.5]})
        again = self.export()
        self.assertNotEqual(again[0].parent, first.parent)
        self.assertEqual(first.read_bytes(), again[0].read_bytes())
        self.assertEqual(original, [p.read_bytes() for p in self.models])
        self.assertFalse(list(self.folder.rglob("*.wav")))

    def test_iki_takes_keep_audio_projects_and_relative_reports_for_each_actor_and_segment(self):
        other = self.folder / "other.iki"
        other.write_text(json.dumps(self.model | {"animations": {}, "skip": "Other clip"}))
        self.models.append(other)
        pose = actor({"1": [0.8, 0]})
        self.recording(60100, [(0, pose, pose)], audio=True)
        audio = contextlib.nullcontext(SimpleNamespace(stdout=io.BytesIO(bytes(60100 * 96))))
        with patch.object(takes, "audio_reader", return_value=audio):
            paths = self.export(iki=True)
        self.assertEqual([p.name for p in paths], [f"take-{n:04d}-actor-{i}.iki" for n in (1, 2) for i in (1, 2)])
        for i, path in enumerate(paths):
            report = json.loads(path.with_suffix(".iki.report.json").read_bytes())
            self.assertEqual(report["path"], path.name)
            self.assertEqual(report["preferredKeys"], ["Sway"])
            self.assertEqual(report["motion"], "Studio Take" if i % 2 else "Studio Take 2")
            project = json.loads((path.parent / report["project"]).read_bytes())
            track, = project["animations"][report["motion"]]["audio"]
            self.assertEqual(Path(track["path"]), path.with_suffix(".wav"))
            self.assertTrue(Path(track["path"]).is_file())
            if i % 2:
                self.assertEqual(report["skippedAnimations"][0]["name"], "Other clip")

    def test_failed_or_skipped_second_iki_actor_removes_only_the_new_export(self):
        other = self.folder / "second.iki"
        self.models.append(other)
        for bad in ({"skip": "Studio Take 2"}, {"rejectIki": True}):
            other.write_text(json.dumps(self.model | bad))
            pose = actor({"1": [0.9, 0]})
            self.recording(100, [(0, pose, pose)])
            previous = self.export()
            before = set(self.folder.iterdir())
            with self.assertRaises(takes.TakeError) as failure:
                self.export(iki=True)
            self.assertIn("editable INX", str(failure.exception))
            self.assertNotIn("private path", str(failure.exception))
            self.assertEqual(before, set(self.folder.iterdir()))
            self.assertTrue(all(p.exists() for p in previous))

    def test_minute_split_holds_the_last_pose_and_accepts_static_segments(self):
        self.recording(120001, [(0, actor({"1": [0.4, 0]})), (120001, actor(effect="away"))])
        clips = [json.loads(p.read_bytes())["animations"]["Studio Take 2"] for p in self.export()]
        self.assertEqual([clip["durationMs"] for clip in clips], [60000, 60000, 1])
        self.assertEqual([len(clip["samples"]) for clip in clips], [1800, 1800, 1])
        self.assertEqual(clips[1]["samples"][0], dict(ms=0, values={"1": [0.4, 0]}))
        self.assertEqual(clips[2]["samples"], [dict(ms=0, values={})])

    @patch.object(takes, "MAX_KEYS", 9)
    def test_axis_budget_splits_on_whole_frames_and_exact_audio_samples(self):
        self.recording(234, [(0, actor({"1": [0.8, 0], "2": [0.2, -0.1]}))], audio=True)
        chunks = [b"\x01\x00" * 4800, b"\x02\x00" * 4800, b"\x03\x00" * 1632]
        audio = contextlib.nullcontext(SimpleNamespace(stdout=io.BytesIO(b"".join(chunks))))
        with patch.object(takes, "audio_reader", return_value=audio):
            paths = self.export()
        self.assertEqual(len(paths), 3)
        for project, chunk, duration in zip(paths, chunks, [100, 100, 34]):
            clip = json.loads(project.read_bytes())["animations"]["Studio Take 2"]
            self.assertEqual(clip["durationMs"], duration)
            self.assertLessEqual(3 * len(clip["samples"]), 9)
            track = clip["audio"][0]
            self.assertEqual(track["frame"], 0)
            self.assertEqual(Path(track["path"]), project.with_suffix(".wav"))
            with wave.open(track["path"]) as audio:
                self.assertEqual(audio.getframerate(), 48000)
                self.assertEqual(audio.readframes(audio.getnframes()), chunk)

    @patch.object(takes, "MAX_KEYS", 9)
    def test_two_actors_cut_together_only_when_active_axes_need_it(self):
        self.models.append(self.models[0])
        scalar = actor({"1": [0.9, 0.2]})
        self.recording(300, [(0, scalar, actor()), (200, scalar, actor({"2": [0.1, 0.8]}))])
        paths = self.export()
        clips = [json.loads(p.read_bytes())["animations"]["Studio Take 2"] for p in paths]
        self.assertEqual([clip["durationMs"] for clip in clips], [200, 200, 100, 100])
        self.assertEqual(clips[0]["samples"][0]["values"], {"1": [0.9, 0]})
        self.assertEqual(clips[1]["samples"][0]["values"], {})
        self.assertEqual(clips[3]["samples"][0]["values"], {"2": [0.1, 0.8]})

    def test_damaged_input_and_failed_core_leave_no_export_or_private_error(self):
        self.recording(30, [(0, actor())])
        self.models[0].write_bytes(b"changed")
        with self.assertRaisesRegex(takes.TakeError, "Source model changed"):
            self.export()
        self.models[0].write_text(json.dumps(self.model))
        for rows, options in [([(0, actor())], {"version": 2}), ([(12, actor()), (11, actor())], {}),
                              ([(101, actor())], {}), ([(0, actor())], {"frames": 2}),
                              ([(0, actor({"1": [float("nan"), 0]}))], {})]:
            self.recording(100, rows, **options)
            with self.assertRaises(takes.TakeError):
                self.export()
        self.models[0].write_text(json.dumps(self.model | {"reject": True}))
        self.recording(100, [(0, actor())], audio=True)
        audio = contextlib.nullcontext(SimpleNamespace(stdout=io.BytesIO(bytes(9600))))
        with patch.object(takes, "audio_reader", return_value=audio), self.assertRaises(takes.TakeError) as error:
            self.export()
        self.assertNotIn("private path", str(error.exception))
        self.assertFalse(list(self.folder.glob("takes-*")))

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is optional for silent takes")
    def test_take_wav_uses_the_program_clock_including_a_delayed_start(self):
        self.recording(400, [(0, actor())], audio=True)
        for delay in (0, 120):
            with self.subTest(delay_ms=delay):
                subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i",
                                "sine=frequency=440:sample_rate=48000:duration=0.2",
                                "-af", f"asetpts=PTS+{delay}/1000/TB", "-c:a", "libopus",
                                str(self.folder / "program.webm")], check=True)
                project, = self.export()
                with wave.open(str(project.with_suffix(".wav"))) as audio:
                    self.assertEqual(audio.getnframes(), 19200)
                    pcm = audio.readframes(19200)
                onset = next(i for i, (sample,) in enumerate(struct.iter_unpack("<h", pcm)) if abs(sample) > 160)
                # Allow for the millisecond timestamps of the WebM container.
                self.assertAlmostEqual(onset / 48, delay, delta=2)

    @unittest.skipUnless(shutil.which("ffmpeg"), "FFmpeg is optional for silent takes")
    def test_decode_webm_audio_and_reject_an_invalid_stream(self):
        self.recording(200, [(0, actor())], audio=True)
        with self.assertRaises(takes.TakeError):
            self.export()
        self.assertFalse(list(self.folder.glob("takes-*")))
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i",
                        "sine=frequency=440:sample_rate=48000:duration=0.2", "-c:a", "libopus",
                        str(self.folder / "program.webm")], check=True)
        project, = self.export()
        with wave.open(str(project.with_suffix(".wav"))) as audio:
            self.assertEqual(audio.getnframes(), 9600)
            self.assertTrue(any(audio.readframes(9600)))


if __name__ == "__main__":
    unittest.main()
