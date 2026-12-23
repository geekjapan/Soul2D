from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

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
