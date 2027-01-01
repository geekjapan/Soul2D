from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import MagicMock, Mock, call, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import verify_media


class BinaryDirectoryTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.output = Path(folder.name)/"test output"
        # Check argument handling before any browser or Studio process starts.
        for stub in [patch.dict(sys.modules, {"playwright.sync_api": Mock()}),
                     patch.object(sys, "path", sys.path.copy())]:
            stub.start()
            self.addCleanup(stub.stop)

    def test_wardrobe_uses_local_core_for_dot(self):
        import verify_wardrobe
        argv = ["verify_wardrobe.py", "--bin", ".", "--output", str(self.output), __file__]
        with patch.object(sys, "argv", argv), patch.object(verify_wardrobe, "attachment_fade",
                side_effect=InterruptedError) as check, self.assertRaises(InterruptedError):
            verify_wardrobe.main()
        check.assert_called_once_with(Path.cwd()/"soul2d-core", Path(__file__))

    def test_benchmark_uses_the_selected_candidate_and_baseline(self):
        import benchmark
        for candidate, baseline in [(".", "old build"), (str(self.output), ".")]:
            with self.subTest(candidate=candidate, baseline=baseline):
                argv = ["benchmark.py", "--embedded", "--bin", candidate, "--baseline-bin", baseline,
                        "--output", str(self.output), __file__]
                with patch.object(sys, "argv", argv), patch.object(benchmark.verify, "digest") as digest, \
                        patch.object(benchmark.verify, "sync_playwright", side_effect=InterruptedError), \
                        self.assertRaises(InterruptedError):
                    benchmark.main()
                paths = [call.args[0] for call in digest.call_args_list]
                self.assertEqual([p.parent for p in paths[:4]],
                                 [Path.cwd()/baseline]*2 + [Path.cwd()/candidate]*2)


    def test_body_requires_virtual_camera_input(self):
        argv = ["verify_media.py", "--body", "--output", str(self.output), __file__]
        with patch.object(sys, "argv", argv), redirect_stderr(StringIO()) as error, self.assertRaises(SystemExit):
            verify_media.main()
        self.assertIn("--body requires --inputs", error.getvalue())
        self.assertFalse(self.output.exists())


    def test_body_is_exact_and_legacy_prefixes_keep_their_meaning(self):
        required = ["--out", str(self.output), __file__]
        parse = verify_media.parse_args
        default = parse(required)
        self.assertEqual((default.seconds, default.body, default.both, default.broadcast), (12, False, False, False))
        self.assertTrue(parse([*required, "--bo"]).both)
        self.assertTrue(parse([*required, "--bro"]).broadcast)
        args = parse([*required, "--bo", "--body", "--inputs", ".", "--assets", ".", "--seconds", "61"])
        self.assertTrue(args.both and args.body)
        with redirect_stderr(StringIO()) as error, self.assertRaises(SystemExit):
            parse([*required, "--bod"])
        self.assertIn("unrecognized arguments: --bod", error.getvalue())

    def test_camera_controls_and_body_probe_are_wired_before_start(self):
        import verify
        required = ["--output", str(self.output), __file__]
        for flags, body in ((["--inputs", ".", "--assets", "."], False),
                            (["--inputs", ".", "--assets", ".", "--body"], True)):
            with self.subTest(body=body):
                args = verify_media.parse_args([*required, *flags])
                browser = MagicMock()
                desk = browser.new_context.return_value.__enter__.return_value.new_page.return_value
                with patch.object(verify, "until", side_effect=[None, InterruptedError]), self.assertRaises(InterruptedError):
                    verify_media.capture(args, browser, "http://127.0.0.1:1")
                expected = [call.evaluate(verify_media.TRACKING, False), call.check("#webcam")]
                if body:
                    expected += [call.check("#body"), call.evaluate(verify_media.BODY_TRACKING)]
                expected += [call.click("#start")]
                self.assertEqual([entry for entry in desk.method_calls if entry[0] in ("check", "evaluate", "click")][1:],
                                 expected)


class MeasurementWindowTest(unittest.TestCase):
    def test_tail_borrows_only_when_body_needs_it(self):
        for seconds, plain, body in (
            (6, [6], [6]), (60, [60], [60]), (61, [60, 1], [55, 6]),
            (65, [60, 5], [59, 6]), (66, [60, 6], [60, 6]),
            (121, [60, 60, 1], [60, 55, 6]), (600, [60]*10, [60]*10),
        ):
            with self.subTest(seconds=seconds):
                self.assertEqual(verify_media.measurement_windows(seconds, False), plain)
                self.assertEqual(verify_media.measurement_windows(seconds, True), body)
                self.assertEqual(sum(body), seconds)


class BodyWiringTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.output = Path(folder.name) / "output"
        # These tests stub browser operations, including the optional import.
        for stub in [patch.dict(sys.modules, {"playwright.sync_api": Mock()}),
                     patch.object(sys, "path", sys.path.copy())]:
            stub.start()
            self.addCleanup(stub.stop)
        self.argv = ["--body", "--inputs", ".", "--assets", ".", "--seconds", "61",
                     "--output", str(self.output), __file__]

    def test_capture_times_each_window_and_preserves_its_body_observation(self):
        import benchmark
        import verify

        args = verify_media.parse_args(self.argv)
        browser = MagicMock()
        desk = browser.new_context.return_value.__enter__.return_value.new_page.return_value
        desk.inner_text.return_value = "Stop recording"
        observations = [{"shoulder": {"sample_ms": 100}}, {"hand": {"sample_ms": 55100}}]
        read_body = Mock(side_effect=observations)

        def evaluate(expression, *args):
            if expression == "fixture.bodyTracking()":
                return read_body()

        desk.evaluate.side_effect = evaluate
        with patch.object(verify_media, "ViewerTimeline") as timeline, \
                patch.object(verify_media, "capture_timing"), patch.object(benchmark, "resources", return_value=None), \
                patch.object(verify, "until"), patch.object(verify, "quit_studio"), redirect_stdout(StringIO()):
            window = timeline.return_value.window
            window.side_effect = lambda viewer, ms: (ms, [0, 33])
            result = verify_media.capture(args, browser, "http://127.0.0.1:1")

        self.assertEqual([entry.args[1] for entry in window.call_args_list], [55000, 6000],
                         "capture must request 55 s then 6 s")
        self.assertEqual([row.get("body_tracking") for row in result["runs"]], observations,
                         "capture must keep each window's body observation")

    def test_main_rejects_a_final_window_without_a_hand(self):
        import verify

        def sample(ms):
            return dict(sample_ms=ms, used_ms=ms+1, values={"x": 0}, motion={"x": 0})

        face = dict(used=1, max_gap_pictures=1, max_gap_ms=1)
        rows = [dict(tracking=face, body_tracking=dict(shoulder=sample(10), hand=sample(20))),
                dict(tracking=face, body_tracking=dict(shoulder=sample(55010), hand=None))]

        def capture(args, *unused):
            take = args.output / "take"
            take.mkdir()
            (take / "program.webm").touch()
            return dict(runs=rows)

        host = MagicMock()
        app = host.__enter__.return_value
        app.stdout.readline.return_value = "http://127.0.0.1:1/fixture"
        app.wait.return_value = 0
        app.poll.return_value = 0
        with patch.object(sys, "argv", ["verify_media.py", *self.argv]), \
                patch.object(verify, "digest", return_value="fixed"), patch.object(verify, "media", return_value=[]), \
                patch.object(verify, "sync_playwright", return_value=MagicMock()), \
                patch.object(verify_media.subprocess, "Popen", return_value=host), \
                patch.object(verify_media, "capture", side_effect=capture), \
                patch.object(verify_media, "analyze", return_value=dict(streams=[], audio_minus_video_ms=[])), \
                patch.object(verify_media, "check"), redirect_stdout(StringIO()):
            with self.assertRaisesRegex(AssertionError, "No fresh hand used by desk motion in window 2"):
                verify_media.main()


class BodyTrackingTest(unittest.TestCase):
    @unittest.skipUnless(shutil.which("node"), "Needs Node for the desk probe")
    def test_only_novel_valid_values_seen_by_motion_are_recorded(self):
        probe = verify_media.BODY_TRACKING.replace("await import('/camera.js')", "{Capture:TestCapture}")
        probe = probe.replace("await import('/motion.js')", "{Motion:TestMotion}")
        fixture = """
import assert from 'node:assert/strict'
const fixture={start:100}
let clock=140
Object.defineProperty(globalThis,'performance',{value:{now:()=>clock}})
class TestCapture {
    body={stamp:99}
    read(){return {...this.raw}}
}
class TestMotion {
    sample(t,raw){return Object.fromEntries(Object.entries(raw).map(([key,value])=>[key,value/2]))}
}
await (PROBE)()
const camera=new TestCapture(), motion=new TestMotion()
const shoulder={shoulderL:.8}
const hand={handRVisible:1,handRX:.2,handRY:-.4}
const use=(raw,stamp)=>{
    Object.assign(camera,{raw})
    camera.body.stamp=stamp
    return motion.sample(0,camera.read(),{})
}
fixture.start=0
use(shoulder,110)
fixture.start=100
use(shoulder,99)
use({shoulderL:1.01},109)
motion.sample(0,{...shoulder},{})
assert.deepEqual(fixture.bodyTracking(),{shoulder:null,hand:null})
assert.deepEqual(use(shoulder,110),{shoulderL:.4})
camera.raw=hand
camera.read()
assert.equal(fixture.bodyTracking().hand,null)
use({...hand,handRY:null},115)
use({...hand,handRVisible:0},116)
use({...hand,handRX:Infinity},117)
use({...hand,handRX:-1.01},118)
assert.equal(fixture.bodyTracking().hand,null)
clock=150
use(hand,125)
use({shoulderL:.9},110)
use({shoulderL:.9},105)
use({},135)
use(shoulder,151)
assert.deepEqual(fixture.bodyTracking(),{
    shoulder:{sample_ms:10,used_ms:40,values:shoulder,motion:{shoulderL:.4},count:1},
    hand:{sample_ms:25,used_ms:50,values:hand,motion:{handRVisible:.5,handRX:.1,handRY:-.2},count:1}
})
use({...shoulder,...hand},149)
assert.equal(fixture.bodyTracking().shoulder.count,2)
assert.equal(fixture.bodyTracking().hand.count,2)
"""
        subprocess.run(["node", "--input-type=module", "-e", fixture.replace("PROBE", probe)],
                       check=True, timeout=10, capture_output=True)

    def test_each_window_requires_separate_new_shoulder_and_hand(self):
        def row(shoulder, hand):
            return {"body_tracking": {
                key: (dict(sample_ms=stamp, used_ms=stamp+2, values={"x": 0}, motion={"x": 0})
                      if stamp is not None else None)
                for key, stamp in (("shoulder", shoulder), ("hand", hand))
            }}
        verify_media.check_body_tracking([row(10, 12), row(61, 63)])
        with self.assertRaisesRegex(AssertionError, "No body tracking measurement windows"):
            verify_media.check_body_tracking([])
        empty = row(61, 63)
        empty["body_tracking"]["hand"]["values"] = {}
        backwards = row(61, 63)
        backwards["body_tracking"]["shoulder"]["used_ms"] = 60
        for later in (row(10, 63), row(61, 12), row(61, None), row(-1, 63), empty, backwards):
            with self.subTest(later=later), self.assertRaisesRegex(AssertionError, "window 2"):
                verify_media.check_body_tracking([row(10, 12), later])


class MarkerScheduleTest(unittest.TestCase):
    def test_default_keeps_the_halfway_marker_on_long_takes(self):
        self.assertEqual(verify_media.schedule(3600,3), [1000,1800000,3598600])

    def test_repeated_markers_give_the_viewer_time_to_turn_dark_between_tones(self):
        ticks = verify_media.schedule(20,16)
        self.assertEqual((ticks[0],ticks[-1],len(ticks)), (1000,18600,16))
        self.assertTrue(all(b-a>=1000 for a,b in zip(ticks,ticks[1:])))
        for count in [2,19]:
            with self.assertRaises(ValueError):
                verify_media.schedule(20,count)


class ReceiverClockTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.progress = Path(folder.name)/"progress"
        self.page = Mock()

    def test_last_complete_timestamp_in_a_growing_progress_file(self):
        self.assertIsNone(verify_media.receiver_position(self.progress))
        self.progress.write_bytes(b"out_time_us=N/A\r\nout_time_us=819")
        self.assertIsNone(verify_media.receiver_position(self.progress))
        self.progress.write_bytes(b"frame=123\n"*500 + b"out_time_us=990000\nout_time_us=181521999\r\n"
                                  b"out_time_ms=181521999\r\nout_time_us=183000000")
        self.assertEqual(verify_media.receiver_position(self.progress), 181521)

    def test_stop_waits_until_the_local_receiver_passes_the_marker(self):
        self.progress.write_bytes(b"out_time_us=181521000\n")
        def advance(delay):
            self.assertEqual(delay, 100)
            with self.progress.open("ab") as stream:
                stream.write(b"out_time_us=182180000\n")
        self.page.wait_for_timeout.side_effect = advance
        receipt = verify_media.wait_for_receiver(self.page, self.progress, 182180)
        self.page.wait_for_timeout.assert_called_once_with(100)
        self.assertEqual(receipt["first_ms"], 181521)
        self.assertEqual(receipt["position_ms"], receipt["target_ms"])
        self.page.wait_for_timeout.reset_mock()
        verify_media.wait_for_receiver(self.page, self.progress, 182160)
        self.page.wait_for_timeout.assert_not_called()

    def test_stalled_receiver_times_out_with_last_known_position(self):
        self.progress.write_bytes(b"out_time_us=1540000\n")
        with patch.object(verify_media.time, "monotonic", side_effect=[0, 0, 12]):
            with self.assertRaisesRegex(AssertionError, "1800 ms.*1540 ms"):
                verify_media.wait_for_receiver(self.page, self.progress, 1800)
        self.page.wait_for_timeout.assert_called_once_with(100)

    def test_a_receipt_cannot_substitute_for_an_absent_flash_or_tone(self):
        report = dict(streams=[dict(codec_type="video",height=1080,width=1920)],
                      pulses_ms=[1000,3000], tones=[1,3], flashes=[1,3], audio_minus_video_ms=[0,0],
                      audio_seconds=4, video_seconds=4, receiver_stop=dict(target_ms=3600,position_ms=4000))
        verify_media.check(report, 1080, 2)
        for key in ("tones","flashes"):
            with self.assertRaises(AssertionError):
                verify_media.check({**report, key:[1]}, 1080, 2)


class ViewerTimelineTest(unittest.TestCase):
    def test_legacy_windows_miss_a_stop_across_the_minute_boundary(self):
        viewer = Mock()
        viewer.evaluate.side_effect = [
            (123, 1000, 60000, [990], [60000, 60033]),
            (123, 61100, 1000, [], [61400, 61433]),
        ]
        timeline = verify_media.ViewerTimeline()
        rows = [timeline.window(viewer, ms) for ms in (60000, 1000)]
        self.assertEqual(rows, [(60000, [60000, 60033]), (1000, [61400, 61433])])
        self.assertEqual([b-a for _, (a,b) in rows], [33, 33])
        self.assertEqual(timeline.longest_gap(), dict(duration_ms=1367, start_ms=59033, end_ms=60400))

    def test_draws_during_reporting_prevent_an_artificial_gap(self):
        viewer = Mock()
        viewer.evaluate.side_effect = [
            (123, 100, 60000, [], [60060, 60090]),
            (123, 60200, 1000, [60120, 60150, 60180], [60210, 60240]),
        ]
        timeline = verify_media.ViewerTimeline()
        timeline.window(viewer, 60000)
        self.assertEqual(timeline.window(viewer, 1000), (1000, [60210, 60240]))
        self.assertEqual(timeline.longest_gap(), dict(duration_ms=30, start_ms=59960, end_ms=59990))

    def test_fewer_than_two_draws_has_no_interval(self):
        viewer = Mock()
        viewer.evaluate.side_effect = [(123, 100, 100, [80, 99], []), (123, 240, 100, [], [245])]
        timeline = verify_media.ViewerTimeline()
        self.assertIsNone(timeline.longest_gap())
        timeline.window(viewer, 100)
        timeline.window(viewer, 100)
        self.assertIsNone(timeline.longest_gap())

    def test_aligns_distinct_page_origins_without_changing_pose_time(self):
        viewer = Mock()
        viewer.evaluate.return_value = (1000700.25, 20.0, 100, [], [25, 75])
        timeline = verify_media.ViewerTimeline()
        timeline.window(viewer, 100)
        desk = dict(time_origin_ms=1000000, measurement_start_ms=695,
                    recording=dict(started_ms=640, first_pose_ms=0))
        timing = verify_media.capture_timing(timeline, desk)
        self.assertEqual(timing["viewer_time_origin_minus_desk_ms"], 700.25)
        self.assertEqual(timing["viewer_start_since_desk_measurement_ms"], 25.25)
        self.assertEqual(timing["desk"]["recording"], dict(started_ms=640, first_pose_ms=0))


class TrackingTest(unittest.TestCase):
    def interval(self, used=1, gap=100, withheld=False, recovered=None):
        return dict(tracking=dict(used=used, max_gap_pictures=gap, max_gap_ms=gap*40, withheld=withheld, recovered_ms=recovered))

    def test_rejects_missing_poses_even_when_the_tracker_replies(self):
        row = self.interval(used=0)
        row["tracking"].update(sent=150, replies=150)
        with self.assertRaisesRegex(AssertionError, "No fresh face pose"):
            verify_media.check_tracking([row], False)

    def test_checks_both_middle_and_tail_gaps(self):
        ok = self.interval(gap=300)
        verify_media.check_tracking([ok,ok], False)
        for runs in [[ok,self.interval(gap=301),ok], [ok,self.interval(gap=375)]]:
            with self.assertRaisesRegex(AssertionError, "tracking stalled"):
                verify_media.check_tracking(runs, False)

    def test_a_slow_camera_is_not_a_stalled_tracker_but_a_stopped_one_fails(self):
        row = self.interval(gap=150)
        row["tracking"]["max_gap_ms"] = 14718
        verify_media.check_tracking([row], False)
        row["tracking"].update(max_gap_pictures=0, max_gap_ms=60001)
        with self.assertRaisesRegex(AssertionError, "tracking stalled"):
            verify_media.check_tracking([row], False)

    def test_requires_a_pose_after_the_withheld_reply(self):
        for last in [self.interval(), self.interval(withheld=True)]:
            with self.assertRaisesRegex(AssertionError, "recovery missing"):
                verify_media.check_tracking([self.interval(),last], True)
        verify_media.check_tracking([self.interval(withheld=True,recovered=3300)], True)


@unittest.skipUnless(shutil.which("ffmpeg") and shutil.which("ffprobe"), "Needs FFmpeg and ffprobe")
class MediaSyncTest(unittest.TestCase):
    def clip(self, flash_ms, shift_ms=-14, *, tail_gap_ms=0, frame_size=960, onset=13712, samples=24000):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        path = Path(temp.name)/"markers.mkv"
        # The tone starts with one negative sample and stays positive across any tail gap.
        tone = f"if(eq(n,{onset}),-0.25,between(n,{onset+1},20000)*0.25)"
        timestamps = f"PTS+gte(N,1920)*{shift_ms*48}+gte(N,19200)*{tail_gap_ms*48}"
        subprocess.run([
            "ffmpeg", "-nostdin", "-v", "error", "-filter_threads", "1",
            "-f", "lavfi", "-i", "color=white:s=64x36:r=10:d=0.4",
            "-f", "lavfi", "-i", f"aevalsrc='{tone}':s=48000:n={frame_size}:d=0.5",
            "-vf", f"settb=1/1000,setpts=PTS+{flash_ms}", "-enc_time_base:v", "1:1000", "-fps_mode", "passthrough",
            "-af", f"atrim=end_sample={samples},asetpts='{timestamps}'",
            "-c:v", "ffv1", "-c:a", "pcm_s16le", "-threads", "1", path,
        ], check=True)
        return path

    def test_overlap_preserves_the_first_loud_sample_time(self):
        report = verify_media.analyze(self.clip(194))
        self.assertEqual(report["audio_minus_video_ms"], [77.667])
        self.assertAlmostEqual(report["tones"][0], 0.266 + 272/48000)
        self.assertEqual(report["audio_seconds"], 0.486)
        verify_media.check(dict(report, pulses_ms=[194]), 36, 1)

    def test_real_skew_fails_in_both_directions(self):
        for flash, shift, onset, skew in [(220, 20, 13712, 85.667), (356, -14, 13712, -84.333),
                                          (200, -14, 14113, 80.021), (360, -14, 14111, -80.021)]:
            with self.subTest(skew=skew):
                report = verify_media.analyze(self.clip(flash, shift, onset=onset))
                self.assertEqual(report["audio_minus_video_ms"], [skew])
                with self.assertRaises(AssertionError):
                    verify_media.check(dict(report, pulses_ms=[flash]), 36, 1)

    def test_exactly_80_ms_is_allowed(self):
        report = verify_media.analyze(self.clip(200, onset=14112))
        self.assertEqual(report["audio_minus_video_ms"], [80])
        verify_media.check(dict(report, pulses_ms=[200]), 36, 1)

    def test_hour_mark_keeps_millisecond_precision(self):
        flashes, count, end = verify_media.flash_times(self.clip(3620954))
        self.assertEqual((flashes, count, end), ([3620.954], 4, 3621.254))

    def test_1024_sample_frames_use_container_timestamps(self):
        # Frame 13 starts at 277 ms in the file, though 13 x 1024 samples span 277.333 ms.
        tones, _ = verify_media.tone_times(self.clip(205, shift_ms=0, frame_size=1024))
        self.assertAlmostEqual(tones[0], 0.277 + 400/48000)

    def test_end_gap_includes_last_audio_frame(self):
        report = verify_media.analyze(self.clip(200, tail_gap_ms=264))
        self.assertEqual(len(report["tones"]), 1)
        self.assertEqual((report["video_seconds"], report["audio_seconds"]), (0.5, 0.75))
        with self.assertRaises(AssertionError):
            verify_media.check(dict(report, pulses_ms=[200]), 36, 1)
        shorter = verify_media.analyze(self.clip(200, tail_gap_ms=264, samples=23999))
        self.assertAlmostEqual(shorter["audio_seconds"], 0.75 - 1/48000)
        verify_media.check(dict(shorter, pulses_ms=[200]), 36, 1)


if __name__ == "__main__":
    unittest.main()
