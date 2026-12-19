import json
from pathlib import Path
import sys
import threading
import time
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import broadcast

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

    def test_bad_input_cannot_launch_a_process_or_echo_a_key(self):
        invalid = [dict(server=s) for s in (
            "file:///tmp/output", "https://host/live", "rtmp://host", "rtmp://host/../live",
            "rtmp://test-key@host/live", "rtmps://host/live?key=test-key", "rtmp://host:65536/app",
            "rtmp://host/live#test-key", "rtmp://host/live\n", "rtmp://127.0.0.1:0/live")]
        invalid += [dict(key=k) for k in ("", "\ntest-key", "a b", 1, "a"*1025)]
        invalid += [dict(bitrate=rate) for rate in (399, 20000, True, 2400.1)]
        invalid += [dict(height=512),dict(audio=1)]
        with patch.object(broadcast,"Connection") as start:
            for values in invalid:
                with self.subTest(values=values), self.assertRaises(ValueError) as error:
                    self.stream.start(dict(CONFIG,**values))
                self.assertNotIn("test-key",str(error.exception))
            start.assert_not_called()

    def packet(self, handle, data=b"media"):
        return json.dumps(dict(handle,index=0)).encode()+b"\n"+data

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
        handle = self.stream.start(CONFIG)
        with self.stream.lock:
            endpoint = self.stream.connection
            self.stream.updated = time.monotonic()-2*broadcast.DEADLINE
        self.assertTrue(endpoint.closed.wait(3))
        with self.assertRaises(ValueError):
            self.stream.retry(handle)
        self.assertIsNone(self.stream.config)


if __name__ == "__main__":
    unittest.main()
