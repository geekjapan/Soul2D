import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import threading
import time
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import broadcast
import crew

CONFIG = dict(server="rtmps://studio.invalid:443/live", key="test-key", bitrate=2400, height=1080, audio=True)


class Endpoint:
    def __init__(self, source, config):
        self.closed = threading.Event()
        self.config = config
        self.index = 0

    def send(self, index, data):
        if data == b"lost":
            return dict(state="lost")
        if index != self.index:
            raise ValueError
        self.index += 1
        return dict(state="live")

    def close(self):
        self.closed.set()


class BroadcastTest(unittest.TestCase):
    def setUp(self):
        self.stream = broadcast.Broadcast("test")
        self.addCleanup(self.stream.close)

    def test_server_and_key_are_never_encoder_arguments(self):
        for server in ("rtmps://live.example:443/app/", "rtmp://[::1]:1935/studio"):
            values = broadcast.settings(dict(CONFIG,server=server))
            self.assertEqual(values["server"],server.rstrip("/"))
            args = broadcast.command("ffmpeg",values["height"],values["bitrate"],values["audio"])
            self.assertIn("2400k",args)
            self.assertIn("0:a:0",args)
            self.assertIn("libx264",args)
            self.assertNotIn(CONFIG["key"]," ".join(args))
            self.assertNotIn(server.rstrip("/")," ".join(args))
            self.assertEqual(args[-1],"pipe:1")
        self.assertNotIn("0:a:0",broadcast.command("ffmpeg",540,700,False))

    @patch.object(broadcast, "available_cpus", lambda: 8)
    def test_rate_control_preserves_the_limit_and_legacy_average_target(self):
        self.assertEqual(broadcast.settings(CONFIG)["rate_control"], "average")
        for mode in ("capped", "average"):
            for rate in (400, 3200, 16000):
                with self.subTest(mode=mode, bitrate=rate):
                    cfg = broadcast.settings(dict(CONFIG, bitrate=rate, rateControl=mode))
                    args = broadcast.command("ffmpeg", 1080, rate, True, cfg["rate_control"])
                    self.assertEqual(args[args.index("-maxrate")+1], f"{rate}k")
                    self.assertEqual(args[args.index("-bufsize")+1], f"{2*rate}k")
                    self.assertEqual(args[args.index("-tune")+1], "zerolatency")
                    self.assertEqual(args[args.index("-b:a")+1], "128k")
                    if mode == "capped":
                        self.assertNotIn("-b:v", args)
                        self.assertEqual(args[args.index("-crf")+1], "24")
                        self.assertEqual(args[args.index("-preset")+1], "medium")
                    else:
                        self.assertEqual(args, broadcast.command("ffmpeg", 1080, rate, True))
                        self.assertEqual(args[args.index("-b:v")+1], f"{rate}k")
                        self.assertNotIn("-crf", args)

    def test_four_cpu_broadcast_keeps_the_1080p_program_and_rate_limit(self):
        for cpus, preset in ((1, "veryfast"), (4, "veryfast"), (5, "medium"), (16, "medium")):
            with self.subTest(cpus=cpus), patch.object(broadcast, "available_cpus", return_value=cpus):
                args = broadcast.command("ffmpeg", 1080, 3200, True, "capped")
                self.assertEqual(args[args.index("-preset")+1], preset)
                self.assertEqual(args[args.index("-crf")+1], "24")
                self.assertIn("fps=30,scale=1920:1080:out_range=limited:out_color_matrix=bt709,format=yuv420p", args)
                self.assertIn("3200k", args)
                full = broadcast.command("ffmpeg", 1080, 3200, True, "capped", True)
                self.assertIn("fps=30,scale=1920:1080:in_range=full:in_color_matrix=bt709:"
                              "out_range=limited:out_color_matrix=bt709,format=yuv420p", full)
                self.assertIn("6400k", args)
                self.assertIn("0:a:0", args)
                legacy = broadcast.command("ffmpeg", 1080, 3200, True)
                self.assertIn("ultrafast", legacy)
                self.assertNotIn("-crf", legacy)

    def test_encoder_prefers_process_cpu_availability_and_tolerates_an_unknown_count(self):
        with patch.object(broadcast.os, "process_cpu_count", lambda: 3, create=True):
            self.assertEqual(broadcast.available_cpus(), 3)
        with patch.object(broadcast.os, "process_cpu_count", None, create=True), \
                patch.object(broadcast.os, "sched_getaffinity", lambda pid: {1, 3}, create=True):
            self.assertEqual(broadcast.available_cpus(), 2)
        with patch.object(broadcast.os, "process_cpu_count", None, create=True), \
                patch.object(broadcast.os, "sched_getaffinity", side_effect=OSError, create=True), \
                patch.object(broadcast.os, "cpu_count", side_effect=[8, None]):
            self.assertEqual(broadcast.available_cpus(), 8)
            self.assertEqual(broadcast.available_cpus(), 1)

    def test_capped_540p_keeps_the_light_encoder(self):
        args = broadcast.command("ffmpeg", 540, 1600, False, "capped")
        self.assertEqual(args[args.index("-crf")+1], "22")
        self.assertEqual(args[args.index("-preset")+1], "veryfast")
        self.assertEqual(args[args.index("-maxrate")+1], "1600k")
        self.assertNotIn("0:a:0", args)

    @patch.object(broadcast.shutil, "which", lambda name: "ffmpeg")
    @patch.object(broadcast.Connection, "feed", lambda self: None)
    @patch.object(broadcast.Connection, "measure", lambda self: None)
    @patch.object(broadcast.subprocess, "Popen")
    def test_core_gets_the_original_protocol_and_key_on_the_pipe_even_on_retry(self, launch):
        launch.return_value.poll.return_value = None
        core = Path("Studio Build")/"soul2d-core.exe"
        for scheme in ("rtmp", "RTMP", "rtmps", "RTMPS"):
            with self.subTest(scheme=scheme):
                launch.reset_mock()
                app = broadcast.Broadcast(core)
                server = scheme + "://studio.invalid/live"
                try:
                    handle = app.start(dict(CONFIG, server=server))
                    app.append(self.packet(handle, broadcast.WEBM))
                    app.append(self.packet(app.retry(handle), broadcast.WEBM))
                finally:
                    app.close()
                self.assertEqual(launch.call_count, 4)
                expected = [str(core), "--studio-publish"]
                self.assertEqual([call.args[0] for call in launch.call_args_list[::2]], [expected, expected])
                for call in launch.call_args_list:
                    self.assertNotIn(CONFIG["key"], " ".join(call.args[0]))
                    self.assertNotIn(server, " ".join(call.args[0]))
                writes = launch.return_value.stdin.write.call_args_list
                self.assertEqual(len(writes), 2)
                for call in writes:
                    self.assertEqual(json.loads(call.args[0]), dict(server=server, key=CONFIG["key"], height=1080))

    @patch.object(broadcast.shutil, "which", lambda name: "ffmpeg")
    @patch.object(broadcast.Connection, "feed", lambda self: None)
    @patch.object(broadcast.Connection, "measure", lambda self: None)
    @patch.object(broadcast.subprocess, "Popen")
    def test_retry_keeps_the_selected_encoder_and_private_key_separate(self, launch):
        handle = self.stream.start(dict(CONFIG, rateControl="capped"))
        self.stream.append(self.packet(handle, broadcast.WEBM))
        self.stream.append(self.packet(self.stream.retry(handle), broadcast.WEBM + b"\x55\xb9\x81\x02"))
        self.assertEqual(launch.call_count, 4)
        first, retry = [call.args[0] for call in launch.call_args_list[1::2]]
        self.assertIn("-crf", first)
        # Each attempt reads from its own header how the colours are coded.
        self.assertIn("in_range=full", retry[retry.index("-vf")+1])
        self.assertEqual([arg for arg in first if "scale=" not in arg], [arg for arg in retry if "scale=" not in arg])
        for call in launch.call_args_list:
            self.assertNotIn(CONFIG["key"], " ".join(call.args[0]))

    @unittest.skipUnless(shutil.which("ffmpeg") and shutil.which("ffprobe"), "Needs FFmpeg and ffprobe")
    def test_sparse_video_does_not_hold_back_live_audio_until_eof(self):
        encoders = subprocess.check_output(["ffmpeg", "-hide_banner", "-encoders"])
        if not all(codec in encoders for codec in (b"libvpx-vp9", b"libopus", b"libx264")):
            self.skipTest("Needs VP9, Opus and H.264 encoders")
        # At 4 fps the last two pictures have timestamps 1.75 and 2.00 seconds.
        webm = subprocess.check_output([
            "ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "color=s=160x90:r=4:d=2.25",
            "-f", "lavfi", "-i", "anullsrc=r=48000:d=2.25", "-c:v", "libvpx-vp9", "-threads", "1",
            "-c:a", "libopus", "-cluster_time_limit", "250", "-f", "webm", "pipe:1"])
        args = broadcast.command("ffmpeg", 540, 2400, True)
        with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as encoder:
            encoder.stdin.write(webm)
            encoder.stdin.flush()
            # Keep stdin open. EOF would release any frames still waiting for another picture.
            try:
                output = subprocess.check_output([
                    "ffprobe", "-v", "error", "-f", "flv", "-analyzeduration", "100000", "-probesize", "4096",
                    "-read_intervals", "%1.85", "-show_entries", "packet=codec_type,pts_time", "-of", "json", "pipe:0"],
                    stdin=encoder.stdout, timeout=10)
            except subprocess.TimeoutExpired:
                self.fail("Live FLV did not reach 1.85 seconds while the WebM input was open")
            finally:
                try:
                    encoder.communicate(timeout=10)
                except subprocess.TimeoutExpired:
                    encoder.kill()
                    encoder.communicate()
                    self.fail("Live FLV encoder did not finish after EOF")
        self.assertEqual(encoder.returncode, 0)
        last = {packet["codec_type"]: float(packet["pts_time"]) for packet in json.loads(output)["packets"]}
        for stream in ("audio", "video"):
            self.assertGreater(last[stream], 1.8)

    def test_bad_input_cannot_launch_a_process_or_echo_a_key(self):
        invalid = [dict(server=s) for s in (
            "file:///tmp/output", "https://host/live", "rtmp://host", "rtmp://host/../live",
            "rtmp://test-key@host/live", "rtmps://host/live?key=test-key", "rtmp://host:65536/app",
            "rtmp://host/live#test-key", "rtmp://host/live\n", "rtmp://127.0.0.1:0/live")]
        invalid += [dict(key=k) for k in ("", "\ntest-key", "a b", 1, "a"*1025)]
        invalid += [dict(bitrate=rate) for rate in (399, 20000, True, 2400.1)]
        invalid += [dict(rateControl=mode) for mode in (False, None, [], "cbr", "-preset veryfast")]
        invalid += [dict(height=512),dict(audio=1)]
        with patch.object(broadcast,"Connection") as start:
            for values in invalid:
                with self.subTest(values=values), self.assertRaises(ValueError) as error:
                    self.stream.start(dict(CONFIG,**values))
                self.assertNotIn("test-key",str(error.exception))
            start.assert_not_called()

    def packet(self, handle, data=b"media", index=0):
        return json.dumps(dict(handle,index=index)).encode()+b"\n"+data

    @patch.object(broadcast.shutil, "which", lambda name: "ffmpeg")
    @patch.object(broadcast.Connection, "feed", lambda self: None)
    @patch.object(broadcast.Connection, "measure", lambda self: None)
    @patch.object(broadcast.subprocess, "Popen")
    def test_certificate_error_is_actionable_and_private(self, launch):
        handle = self.stream.start(CONFIG)
        launch.return_value.poll.return_value = 3
        with self.assertRaisesRegex(ValueError, "certificate verification failed") as error:
            self.stream.append(self.packet(handle, broadcast.WEBM))
        for value in (CONFIG["server"], CONFIG["key"]):
            self.assertNotIn(value, str(error.exception))
        self.assertEqual(launch.call_count, 2)

    @patch.object(broadcast.shutil, "which", lambda name: "ffmpeg")
    @patch.object(broadcast.Connection, "feed", lambda self: None)
    @patch.object(broadcast.Connection, "measure", lambda self: None)
    @patch.object(broadcast.subprocess, "Popen")
    def test_backlog_warns_before_queue_loss_and_resets_on_retry(self, launch):
        launch.return_value.poll.return_value = None
        first = self.stream.start(CONFIG)
        self.stream.connection.sent = 1234
        live = dict(state="live", bytes=1234, kbps=0)
        for index in range(20):
            status = self.stream.append(self.packet(first, broadcast.WEBM, index))
            self.assertEqual(status, live if index<2 else dict(live, backlog=True, pending=index))
        failed = self.packet(first, broadcast.WEBM, 20)
        self.assertEqual(self.stream.append(failed), dict(state="lost", backlog=True))
        # Teardown can take longer than the desk's upload timeout.
        self.assertIsNone(self.stream.connection)
        self.assertEqual(self.stream.append(failed), dict(state="lost", backlog=True))
        self.assertEqual(self.stream.append(self.packet(first, b"other", 20)), dict(state="lost"))
        self.assertEqual(launch.call_count, 2)

        second = self.stream.retry(first)
        status = self.stream.append(self.packet(second, broadcast.WEBM))
        self.assertEqual(status, dict(state="connecting", bytes=0, kbps=0))
        for index in range(1,20):
            self.stream.append(self.packet(second, broadcast.WEBM, index))
        # A failed sender takes precedence even when the queue is also full.
        self.stream.connection.failed.set()
        lost = self.packet(second, broadcast.WEBM, 20)
        self.assertEqual(self.stream.append(lost), dict(state="lost"))
        self.assertEqual(self.stream.append(lost), dict(state="lost"))
        with self.assertRaises(ValueError):
            self.stream.append(failed)

    @patch.object(broadcast.shutil, "which", lambda name: "ffmpeg")
    @patch.object(broadcast.Connection, "feed", lambda self: None)
    @patch.object(broadcast.Connection, "measure", lambda self: None)
    @patch.object(broadcast.subprocess, "Popen")
    def test_pending_live_media_has_a_separate_byte_limit_and_is_discarded_on_loss(self, launch):
        launch.return_value.poll.return_value = None
        first = self.stream.start(CONFIG)
        connection = self.stream.connection
        packets = [broadcast.WEBM, b"1", b"2", b"3", b"four", b"five", b"six"]
        size = sum(map(len, packets))
        with patch.object(broadcast, "MAX_PENDING_BYTES", size):
            for index, packet in enumerate(packets):
                self.assertEqual(self.stream.append(self.packet(first, packet, index))["state"], "connecting")
            self.assertEqual(list(connection.pending), packets)
            self.assertEqual(connection.pending_bytes, size)
            failed = self.packet(first, b"7", 7)
            self.assertEqual(self.stream.append(failed), dict(state="lost", backlog=True))
            self.assertEqual(self.stream.append(failed), dict(state="lost", backlog=True))
        self.assertEqual(connection.pending_bytes, 0)
        self.assertFalse(connection.pending)

    @unittest.skipUnless(os.name == "nt", "Only Windows lets a user raise a priority")
    def test_the_encoder_goes_before_rendering_on_windows(self):
        ask = "import ctypes; k = ctypes.windll.kernel32; print(k.GetPriorityClass(ctypes.c_void_p(-1)))"
        shown = subprocess.check_output([sys.executable, "-I", "-c", ask], text=True, **broadcast.URGENT)
        self.assertEqual(int(shown), subprocess.ABOVE_NORMAL_PRIORITY_CLASS)

    @patch.object(broadcast.shutil, "which", lambda name: "ffmpeg")
    @patch.object(broadcast.subprocess, "Popen")
    def test_a_broadcast_does_not_wait_for_new_threads(self, launch):
        """On Windows under load a new thread took up to three seconds to begin."""
        launch.return_value.poll.return_value = None
        launch.return_value.stdout.__enter__.return_value = []
        crew.run(int).wait(5)
        begin, late = threading.Thread.start, threading.Event()
        self.addCleanup(late.set)

        def slow(thread):
            late.wait(20)
            begin(thread)

        with patch.object(threading.Thread, "start", slow):
            began = time.monotonic()
            handle = self.stream.start(CONFIG)
            self.stream.append(self.packet(handle, broadcast.WEBM))
            self.stream.stop(handle)
            self.assertLess(time.monotonic()-began, 5)
            late.set()

    @patch.object(broadcast.shutil, "which", lambda name: "ffmpeg")
    @patch.object(broadcast.Connection, "measure", lambda self: None)
    @patch.object(broadcast.subprocess, "Popen")
    def test_pipe_stall_does_not_block_uploads_and_drains_exactly_in_order(self, launch):
        launch.return_value.poll.return_value = None
        entered, resume, done = threading.Event(), threading.Event(), threading.Event()
        packets = [broadcast.WEBM] + [bytes([n]) for n in range(12)]
        written = []

        def write(block):
            if not written:
                entered.set()
                if not resume.wait(5):
                    return
            written.append(block)
            if len(written) == len(packets):
                done.set()

        launch.return_value.stdin.__enter__.return_value.write.side_effect = write
        handle = self.stream.start(CONFIG)
        connection = self.stream.connection
        try:
            self.stream.append(self.packet(handle, packets[0]))
            self.assertTrue(entered.wait(5))
            for i, packet in enumerate(packets[1:], 1):
                self.assertEqual(self.stream.append(self.packet(handle, packet, i))["state"], "connecting")
            self.assertEqual(connection.pending_bytes, 12)
        finally:
            resume.set()
        self.assertTrue(done.wait(5))
        self.assertEqual(written, packets)
        self.assertEqual(connection.pending_bytes, 0)
        self.stream.stop(handle)
        self.assertTrue(all(done.is_set() for done in connection.threads))

    @patch.object(broadcast,"Connection",Endpoint)
    def test_only_the_same_live_chunk_can_recover_its_acknowledgement_in_this_attempt(self):
        first = self.stream.start(CONFIG)
        packet = self.packet(first,b"one")
        result = self.stream.append(packet)
        self.assertEqual(self.stream.append(packet),result)
        self.assertEqual(self.stream.connection.index,1)
        with self.assertRaises(ValueError):
            self.stream.append(self.packet(first,b"changed"))
        self.stream.append(self.packet(first,b"two",1))
        with self.assertRaises(ValueError):
            self.stream.append(packet)
        second = self.stream.retry(first)
        with self.assertRaises(ValueError):
            self.stream.append(packet)
        self.stream.append(self.packet(second,b"one"))
        self.assertEqual(self.stream.connection.index,1)

    @patch.object(broadcast,"Connection",Endpoint)
    def test_retry_requires_current_handle_and_releases_the_previous_encoder(self):
        first = self.stream.start(CONFIG)
        original = self.stream.connection
        self.assertNotIn("test-key",json.dumps(first))
        with self.assertRaises(ValueError):
            self.stream.start(CONFIG)
        with self.assertRaises(ValueError):
            self.stream.stop({"id":"other"})
        self.assertEqual(self.stream.append(self.packet(first,b"lost"))["state"],"lost")
        self.assertTrue(original.closed.is_set())
        second = self.stream.retry(first)
        self.assertNotIn("test-key",json.dumps(second))
        self.assertEqual(self.stream.append(self.packet(second))["state"],"live")
        with self.assertRaises(ValueError):
            self.stream.append(self.packet(first))
        with self.assertRaises(ValueError):
            self.stream.retry(first)
        current = self.stream.connection
        self.stream.stop(first)
        self.assertTrue(current.closed.is_set())
        self.assertIsNone(self.stream.config)
        with self.assertRaises(ValueError):
            self.stream.retry(second)
        newer = self.stream.start(CONFIG)
        with self.assertRaises(ValueError):
            self.stream.stop(second)
        self.stream.close()
        self.assertIsNone(self.stream.config)
        with self.assertRaises(ValueError):
            self.stream.append(self.packet(newer))

    @patch.object(broadcast,"Connection",Endpoint)
    def test_no_program_frames_release_both_the_sender_and_the_key(self):
        told = threading.Event()
        self.stream.silent = told.set
        handle = self.stream.start(CONFIG)
        with self.stream.lock:
            endpoint = self.stream.connection
            self.stream.updated = time.monotonic()-2*broadcast.DEADLINE
        self.assertTrue(endpoint.closed.wait(3))
        self.assertTrue(told.wait(3))
        with self.assertRaises(ValueError):
            self.stream.retry(handle)
        self.assertIsNone(self.stream.config)

    @patch.object(broadcast,"Connection",Endpoint)
    def test_an_armed_destination_starts_by_name_and_is_never_in_a_reply(self):
        self.assertTrue(self.stream.arm("desk", CONFIG["server"]+"/", CONFIG["key"]))
        self.assertFalse(self.stream.arm("env", "rtmp://127.0.0.1:1935/live", "other"))
        with self.assertRaises(ValueError) as error:
            self.stream.arm("env", "http://host/live", "test-key")
        self.assertNotIn("test-key", str(error.exception))
        options = dict(bitrate=3200, rateControl="capped", height=540, audio=False)
        for name in ("other", None, ["desk"]):
            with self.assertRaises(ValueError):
                self.stream.start(dict(options, destination=name))
        # What the page sends cannot redirect the key.
        handle = self.stream.start(dict(options, destination="desk", server="rtmp://attacker/live"))
        config = self.stream.connection.config
        self.assertEqual((config["server"], config["key"], config["bitrate"]), (CONFIG["server"], CONFIG["key"], 3200))
        self.assertNotIn("test-key", json.dumps(handle))

    @patch.object(broadcast,"Connection",Endpoint)
    def test_the_host_reports_and_ends_a_stream_it_did_not_start(self):
        idle = dict(kbps=0, seconds=0, attempt=0, backlog=0)
        self.assertEqual(self.stream.status(), idle)
        self.assertFalse(self.stream.stop_any())
        self.stream.retry(self.stream.start(CONFIG))
        connection = self.stream.connection
        connection.kbps, connection.pending = 900, [b"1", b"2"]
        self.stream.started -= 60
        self.assertEqual(self.stream.status(), dict(kbps=900, seconds=60, attempt=1, backlog=2))
        self.assertTrue(self.stream.stop_any())
        self.assertTrue(connection.closed.is_set())
        self.assertEqual(self.stream.status(), idle)
        self.stream.start(CONFIG)


if __name__ == "__main__":
    unittest.main()
