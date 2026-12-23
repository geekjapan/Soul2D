from concurrent.futures import ThreadPoolExecutor
import contextlib
import json
from pathlib import Path
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from recording import Recording, MAX_PENDING

FIRST = b"\x1aE\xdf\xa3webm"


class TestRecording(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.model = self.root/"source.inx"
        self.model.write_bytes(b"stage")
        self.writer = Recording(self.root/"shows", [self.model], None)
        self.addCleanup(self.writer.abort)
        self.key = self.writer.start(1080, True)["id"]

    def pose(self, seq):
        self.writer.remember(seq, [dict(zoom=1, offset=0, effect="", values={"1":[seq/100,0]},
                                        ignored="private")])

    def chunk(self, index, frames, data=FIRST):
        head = json.dumps(dict(id=self.key, index=index, frames=frames)).encode()
        return self.writer.append(head+b"\n"+data)

    def stop(self, count, end=200):
        return self.writer.finish(dict(id=self.key, durationMs=end, chunks=count))

    def render_during_flush(self, save, sequences):
        entered, release = threading.Event(), threading.Event()
        flush = self.writer.video.flush

        def slow_flush():
            entered.set()
            self.assertTrue(release.wait(2), "remember() blocked on the video flush")
            flush()

        with patch.object(self.writer.video, "flush", slow_flush), ThreadPoolExecutor(max_workers=1) as worker:
            saving = worker.submit(save)
            try:
                self.assertTrue(entered.wait(2))
                for seq in sequences:
                    self.pose(seq)
            finally:
                release.set()
            return saving.result(timeout=2)

    def test_append_keeps_accepting_poses_during_flush(self):
        self.pose(1)
        newest = MAX_PENDING+2
        self.render_during_flush(lambda: self.chunk(0, [[0,1]]), range(2, newest+1))
        with self.assertRaisesRegex(ValueError, "fell behind"):
            self.chunk(1, [[10,2]])
        self.chunk(1, [[10,3], [20,newest]], b"last")
        folder = Path(self.stop(2)["directory"])
        rows = (folder/"poses.jsonl").read_text().splitlines()
        self.assertEqual([json.loads(row)["actors"][0]["values"]["1"][0] for row in rows],
                         [1/100, 3/100, newest/100])

    def test_finish_does_not_block_or_leak_new_poses(self):
        self.pose(1)
        self.chunk(0, [[0,1]])
        saved = self.render_during_flush(lambda: self.stop(1), [2])
        self.assertEqual(saved["frames"], 1)
        self.key = self.writer.start(540, False)["id"]
        with self.assertRaisesRegex(ValueError, "fell behind"):
            self.chunk(0, [[0,2]])

    def test_oversized_pose_during_slow_flush_fails_only_that_take(self):
        self.pose(1)
        with patch("recording.MAX_POSE", 1):
            self.render_during_flush(lambda: self.chunk(0, [[0,1]]), [2])
        with self.assertRaisesRegex(ValueError, "Pose too large"):
            self.chunk(1, [[10,2]])
        self.assertTrue(self.writer.journal.closed and self.writer.video.closed)
        self.assertFalse((self.writer.folder/"session.json").exists())
        self.key = self.writer.start(540, False)["id"]
        self.pose(3)
        self.chunk(0, [[0,3]])
        self.assertEqual(self.stop(1)["frames"], 1)

    def test_only_presented_poses_are_journaled_and_download_is_single_use(self):
        for seq in (1, 2, 3):
            self.pose(seq)
        self.chunk(0, [[0,1]])
        self.chunk(1, [[80,3]], b"\0last")
        folder = Path(self.stop(2)["directory"])
        self.assertFalse(list(folder.glob("*.part.*")))
        self.assertEqual((folder/"program.webm").read_bytes(), FIRST+b"\0last")
        rows = (folder/"poses.jsonl").read_text().splitlines()
        self.assertEqual([json.loads(line)["ms"] for line in rows], [0,80])
        self.assertNotIn("private", "".join(rows))
        info = json.loads((folder/"session.json").read_text())
        self.assertEqual((info["frames"], info["width"], info["height"], info["audio"]), (2,1920,1080,True))
        key = self.writer.ticket()["download"]
        with self.assertRaises(ValueError):
            self.writer.file("other")
        with self.writer.file(key) as data:
            self.assertEqual(data.read(), FIRST+b"\0last")
        with self.assertRaises(ValueError):
            self.writer.file(key)
        with self.assertRaises(ValueError):
            self.chunk(2, [])
        self.assertEqual(self.model.read_bytes(), b"stage")

    def test_only_an_exact_retry_of_the_last_committed_chunk_is_idempotent(self):
        self.pose(1)
        first = self.chunk(0, [[0,1]])
        # On a lost response the client may retry after the pose left the render cache.
        for seq in range(2, MAX_PENDING+2):
            self.pose(seq)
        self.assertEqual(self.chunk(0, [[0,1]]), first)
        for stamps, payload in [([[1,1]], FIRST), ([[0,1]], FIRST+b"x")]:
            with self.assertRaisesRegex(ValueError, "out of order"):
                self.chunk(0, stamps, payload)
        second = self.chunk(1, [[25,2]], b"next")
        self.assertEqual(self.chunk(1, [[25,2]], b"next"), second)
        with self.assertRaisesRegex(ValueError, "out of order"):
            self.chunk(0, [[0,1]])
        saved = self.stop(2)
        self.assertEqual(saved["frames"], 2)
        self.assertEqual((self.writer.folder/"program.webm").read_bytes(), FIRST+b"next")
        self.assertEqual(len((self.writer.folder/"poses.jsonl").read_bytes().splitlines()), 2)

    def test_out_of_order_or_missing_data_does_not_finalize(self):
        self.pose(1)
        for index, frames, data in [(1, [], FIRST), (0, [[0,2]], FIRST), (0, [], b"bad"),
                                    (0, [[0,1],[1,1]], FIRST), (0, [[-1,1]], FIRST)]:
            with self.assertRaises(ValueError):
                self.chunk(index, frames, data)
        self.chunk(0, [[10,1]])
        with self.assertRaises(ValueError):
            self.stop(2)
        with self.assertRaises(ValueError):
            self.stop(1, end=5)
        with self.assertRaises(ValueError):
            self.writer.start(540,False)
        self.writer.abort()
        self.assertFalse((self.writer.folder/"session.json").exists())
        self.assertEqual((self.writer.folder/"program.part.webm").read_bytes(), FIRST)
        self.assertNotEqual(self.writer.start(540, False)["id"], self.key)
        with self.assertRaises(ValueError):
            self.chunk(0, [])

    def test_chromium_can_split_the_container_header_after_one_byte(self):
        self.pose(1)
        self.chunk(0, [[1,1]], FIRST[:1])
        with self.assertRaises(ValueError):
            self.stop(1)
        with self.assertRaises(ValueError):
            self.chunk(1, [], b"other")
        self.chunk(1, [], FIRST[1:])
        saved = self.stop(2)
        self.assertEqual((Path(saved["directory"])/"program.webm").read_bytes(), FIRST)

    def test_backpressure_and_storage_failure_retain_the_partial_file(self):
        for seq in range(1, MAX_PENDING+2):
            self.pose(seq)
        with self.assertRaisesRegex(ValueError, "fell behind"):
            self.chunk(0, [[1,1]])
        self.chunk(0, [[2,2]])
        with patch.object(self.writer.video, "write", side_effect=OSError("disk full")):
            with self.assertRaisesRegex(ValueError, "disk space"):
                self.chunk(1, [[3,3]], b"lost")
        self.assertFalse(self.writer.active)
        self.assertEqual((self.writer.folder/"program.part.webm").read_bytes(), FIRST)
        with self.assertRaises(ValueError):
            self.writer.ticket()

    def test_quit_and_stalled_upload_release_files(self):
        self.pose(1)
        self.chunk(0, [[10,1]])
        self.writer.updated -= 21
        folder = self.writer.folder
        self.writer.start(540,False)
        self.assertNotEqual(self.writer.folder, folder)
        self.assertEqual((folder/"program.part.webm").read_bytes(), FIRST)
        self.writer.abort()
        self.assertTrue(self.writer.journal.closed and self.writer.video.closed)

    def test_a_recording_without_its_page_ends_at_the_last_part_that_arrived(self):
        self.pose(1)
        self.pose(2)
        self.chunk(0, [[0,1], [80,2]])
        self.assertEqual(self.writer.status(), dict(seconds=.08, bytes=len(FIRST), directory=str(self.writer.folder)))
        saved = self.writer.stop_any()
        self.assertEqual(saved, dict(directory=str(self.writer.folder), bytes=len(FIRST), frames=2, seconds=.08))
        self.assertEqual(json.loads((self.writer.folder/"session.json").read_text())["durationMs"], 80)
        self.assertIsNone(self.writer.stop_any())
        # Nothing to save: the partial files stay.
        self.writer.start(540, False)
        self.assertEqual(self.writer.stop_any(), {})
        self.assertFalse(self.writer.active)
        self.assertTrue((self.writer.folder/"program.part.webm").exists())

    def test_takes_lists_finished_folders_and_only_those_can_be_named(self):
        self.pose(1)
        self.chunk(0, [[40,1]])
        first = self.writer.stop_any()["directory"]
        self.writer.start(540, False)
        self.assertEqual([take["name"] for take in self.writer.takes()], [Path(first).name])
        self.writer.abort()
        (Path(first)/"clips-1").mkdir()
        for i in range(21):
            older = self.writer.root/f"Studio-2000{i:02}"
            older.mkdir()
            (older/"session.json").write_text('{"durationMs":1500,"frames":3}')
        takes = self.writer.takes()
        self.assertEqual(takes[0], dict(name=Path(first).name, seconds=.04, frames=1, exports=["clips-1"]))
        self.assertEqual(takes[1], dict(name="Studio-200020", seconds=1.5, frames=3, exports=[]))
        self.assertEqual(len(takes), 20)
        self.assertEqual(self.writer.take(), Path(first))
        self.assertEqual(self.writer.take("Studio-200000"), self.writer.root/"Studio-200000")
        (self.root/"Studio-outside").mkdir()
        (self.root/"Studio-outside"/"session.json").write_text("{}")
        with contextlib.suppress(OSError):  # Windows needs a privilege for links.
            (self.writer.root/"Studio-link").symlink_to(self.root/"Studio-outside", target_is_directory=True)
        for name in ("../Studio-outside", "Studio-link", "Studio-missing", "", "Studio-2000 1"):
            with self.assertRaises(ValueError):
                self.writer.take(name)
        with patch("recording.export_take", return_value=dict(files=[])) as export:
            self.writer.export("Studio-200000")
            self.writer.export()
        self.assertEqual([call.args[2] for call in export.call_args_list],
                         [self.writer.root/"Studio-200000", Path(first)])


if __name__ == "__main__":
    unittest.main()
