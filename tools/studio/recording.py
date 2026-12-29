from collections import OrderedDict
from datetime import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import tempfile
import threading
import time

from takes import MAX_POSE, OWN_GROUP, digest, export_take, process, running

MAX_CHUNK = 16 * 1024 * 1024
MAX_PENDING = 240
WEBM = bytes.fromhex("1a45dfa3")
STALLED = 20  # Seconds without an upload after which the page that recorded counts as gone.


def split_media(folder, minutes):
    if type(minutes) is not int or minutes not in (1, 5, 15, 30):
        raise ValueError("Select a supported clip length")
    clips = Path(tempfile.mkdtemp(prefix="clips-", dir=folder))
    try:
        with process(["ffmpeg", "-nostdin", "-loglevel", "error", "-xerror", "-protocol_whitelist", "file",
                      "-f", "matroska", "-i", "../program.webm", "-map", "0:v:0", "-map", "0:a:0?", "-c", "copy",
                      "-f", "segment", "-segment_time", str(60*minutes), "-segment_list", "times.csv",
                      "-reset_timestamps", "1", "clip-%04d.webm"], "FFmpeg", timeout=1800, cwd=clips):
            pass
        count = sum(1 for _ in clips.glob("clip-*.webm"))
        if not count:
            raise ValueError("No clips created")
        return dict(count=count, directory=str(clips))
    except (OSError, ValueError, subprocess.SubprocessError):
        shutil.rmtree(clips, ignore_errors=True)
        raise ValueError("Cannot write clips. Check FFmpeg and free space.") from None


def integer(value, low, high):
    if type(value) is not int or not low <= value <= high:
        raise ValueError("Invalid recording sequence or time")
    return value


class Recording:
    def __init__(self, root, models, core):
        self.root = Path(root)
        self.models = models
        self.core = core
        self.sources = [dict(name=p.name, sha256=digest(p)) for p in models]
        self.lock = threading.RLock()
        # Session transitions take both locks in this order. Publishing a pose must not wait for disk I/O.
        self.pose_lock = threading.Lock()
        self.recent = OrderedDict()
        self.active = self.exporting = self.oversized = False
        self.key = self.download = None
        self.saved = self.folder = None
        self.size = self.updated = 0
        self.last_ms = -1
        self.failure = ""

    def remember(self, seq, actors):
        with self.pose_lock:
            if not self.active or self.oversized:
                return
            poses = [dict(values=a.get("values", {}), zoom=a["zoom"], offset=a["offset"],
                          effect=a["effect"]) for a in actors]
            data = json.dumps(poses, separators=(",", ":"), allow_nan=False).encode()
            if len(data) > MAX_POSE:
                # Let the next authenticated recording request close the files, never the render thread.
                self.oversized = True
                return
            self.recent[seq] = data
            if len(self.recent) > MAX_PENDING:
                self.recent.popitem(last=False)

    def start(self, height, audio):
        with self.lock:
            if self.active and time.monotonic() - self.updated > STALLED:
                self.abort("Recording interrupted")
            if self.active or self.exporting:
                raise ValueError("A recording or export is already in progress")
            if type(audio) is not bool or type(height) is not int or height not in (540,1080):
                raise ValueError("Invalid recording settings")
            self.root.mkdir(mode=0o700, parents=True, exist_ok=True)
            prefix = datetime.now().strftime("Studio-%Y%m%d-%H%M%S-")
            self.folder = Path(tempfile.mkdtemp(prefix=prefix, dir=self.root))
            self.video = (self.folder/"program.part.webm").open("xb")
            try:
                self.journal = (self.folder/"poses.part.jsonl").open("xb")
            except BaseException:
                self.video.close()
                raise
            self.info = dict(version=1, models=self.sources, audio=audio, fps=30, width=height*16//9,
                             height=height, frames=0)
            self.key = secrets.token_urlsafe(24)
            self.updated = self.start_time = time.monotonic()
            self.index = self.size = 0
            self.last_chunk = None
            self.last_seq = self.last_ms = -1
            self.failure = ""
            with self.pose_lock:
                self.oversized = False
                self.active = True
            return dict(id=self.key, directory=str(self.folder))

    def require(self, header):
        if not isinstance(header, dict) or header.get("id") != self.key or not self.active:
            raise ValueError(self.failure or "No matching recording")
        with self.pose_lock:
            oversized = self.oversized
        if oversized:
            self.abort("Pose too large for an editable recording")
            raise ValueError(self.failure)

    def append(self, body):
        split = body.find(b"\n", 0, 16384)
        if split < 0 or len(body) > MAX_CHUNK:
            raise ValueError("Invalid recording chunk")
        header = json.loads(body[:split])
        fingerprint = hashlib.sha256(body).digest()
        with self.lock:
            self.require(header)
            index = integer(header["index"], 0, 2**53)
            # A response can be lost after both files are flushed. Only acknowledge
            # the last exact upload again, including its original pose timestamps.
            if index == self.index-1 and fingerprint == self.last_chunk:
                return dict(bytes=self.size, frames=self.info["frames"])
            if index != self.index:
                raise ValueError("Recording chunk out of order")
            data = memoryview(body)[split+1:]
            prefix = WEBM[self.size:self.size+len(data)]
            if data[:len(prefix)] != prefix:
                raise ValueError("Missing WebM header")
            stamps = header["frames"]
            if not isinstance(stamps,list) or len(stamps) > MAX_PENDING:
                raise ValueError("Too many frames in one recording chunk")
            rows = []
            previous, last = self.last_seq, self.last_ms
            with self.pose_lock:
                for ms, seq in stamps:
                    last = integer(ms, max(last,0), self.elapsed_limit())
                    previous = integer(seq, previous+1, 2**53-1)
                    if seq not in self.recent:
                        raise ValueError("Recording fell behind. Stop and reduce the target frame rate.")
                    rows.append((ms, self.recent[seq]))
            try:
                self.video.write(data)
                self.journal.writelines(b'{"ms":%d,"actors":'%ms + pose + b'}\n' for ms, pose in rows)
                self.video.flush()
                self.journal.flush()
            except OSError:
                self.abort("Recording write failed. Check free disk space.")
                raise ValueError(self.failure) from None
            self.updated = time.monotonic()
            self.last_seq, self.last_ms = previous, last
            self.info["frames"] += len(rows)
            self.size += len(data)
            self.last_chunk = fingerprint
            self.index += 1
            return dict(bytes=self.size, frames=self.info["frames"])

    def elapsed_limit(self):
        return int((time.monotonic()-self.start_time+5)*1000)

    def finish(self, header):
        with self.lock:
            self.require(header)
            duration = integer(header["durationMs"], max(self.last_ms,1), self.elapsed_limit())
            if self.index != header["chunks"] or self.size < len(WEBM) or not self.info["frames"]:
                raise ValueError("Incomplete recording. Keep the program running until you see the first frame.")
            self.info["durationMs"] = duration
            try:
                for stream in (self.video, self.journal):
                    stream.flush()
                    os.fsync(stream.fileno())
                    stream.close()
                (self.folder/"session.part.json").write_text(json.dumps(self.info, indent=2)+"\n", encoding="utf-8")
                for stem, ext in (("program","webm"), ("poses","jsonl"), ("session","json")):
                    (self.folder/f"{stem}.part.{ext}").rename(self.folder/f"{stem}.{ext}")
            except OSError:
                self.abort("Cannot finalize recording. Check the recording folder.")
                raise ValueError(self.failure) from None
            self.saved = self.folder
            with self.pose_lock:
                self.recent.clear()
                self.active = False
            self.download = None
            return dict(directory=str(self.saved), bytes=self.size, frames=self.info["frames"],
                        seconds=duration/1000)

    def stop_any(self):
        """Save what has arrived when the page cannot finish. Return the take, {} if no frame came, or None if idle."""
        with self.lock:
            if not self.active:
                return None
            try:
                return self.finish(dict(id=self.key, durationMs=max(self.last_ms, 1), chunks=self.index))
            except ValueError as error:
                self.abort(str(error))
                return {}

    def status(self):
        # Without the lock: finishing holds it for the disk, and a status must not wait for that.
        return dict(seconds=max(self.last_ms, 0)/1000, bytes=self.size,
                    directory=str(self.folder) if self.folder else None)

    def takes(self):
        """The newest finished takes. A take is only ever named by its folder."""
        rows = []
        for folder in sorted(self.root.glob("Studio-*"), key=lambda path: path.name, reverse=True):
            try:
                info = json.loads((folder/"session.json").read_text(encoding="utf-8"))
                row = dict(name=folder.name, seconds=info["durationMs"]/1000, frames=info["frames"])
                row["exports"] = sorted(p.name for p in folder.iterdir()
                                        if p.name.startswith(("clips-", "takes-")) and p.is_dir())
            except (OSError, ValueError, KeyError, TypeError):
                continue
            rows.append(row)
            if len(rows) == 20:
                break
        return rows

    def take(self, name=None):
        """The folder of a finished take: the named one, or the last one of this host."""
        if name is not None and not re.fullmatch(r"Studio-[A-Za-z0-9_-]+", name):
            raise ValueError("No finished take has this name")
        folder = self.saved if name is None else self.root/name
        if folder is None:
            raise ValueError("Finish the recording first")
        if folder.is_symlink() or not (folder/"session.json").is_file():
            raise ValueError("No finished take has this name")
        return folder

    def ticket(self):
        with self.lock:
            if not self.saved:
                raise ValueError("No completed recording")
            self.download = secrets.token_urlsafe(24)
            self.expiry = time.monotonic()+60
            return dict(download=self.download)

    def file(self, key):
        with self.lock:
            if not self.download or time.monotonic()>self.expiry or not secrets.compare_digest(self.download, key):
                raise ValueError("Expired download")
            self.download = None
            return (self.saved/"program.webm").open("rb")

    def export(self, take=None, *, clip_minutes=None, iki=False):
        with self.lock:
            if self.active or self.exporting:
                raise ValueError("Finish the recording first")
            folder = self.take(take)
            self.exporting = True
        try:
            if clip_minutes is not None:
                return split_media(folder, clip_minutes)
            return export_take(self.core, self.models, folder, iki=iki)
        finally:
            with self.lock:
                self.exporting = False

    def cancel_export(self):
        """Stop the export that runs. It removes what it wrote."""
        for _ in range(10):  # It can be between two programs.
            if not self.exporting:
                break
            for child in list(running):
                child.kill()
            time.sleep(.1)

    def abort(self, message="Recording interrupted"):
        with self.lock:
            if self.active:
                self.failure = message
                with self.pose_lock:
                    self.active = False
                    self.recent.clear()
                for stream in (self.video, self.journal):
                    try:
                        stream.close()
                    except OSError:
                        pass
