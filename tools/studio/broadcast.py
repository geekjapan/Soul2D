from collections import deque
import hashlib
import ipaddress
import json
import os
import re
import secrets
import shutil
import subprocess
import threading
import time
from urllib.parse import urlsplit

from recording import OWN_GROUP, WEBM

MAX_MEDIA = 4 * 1024 * 1024
MAX_PENDING_BYTES = 5 * MAX_MEDIA
MAX_PENDING_CHUNKS = 20
DEADLINE = 12
# Rendering and tracking use every CPU that they find. On Windows they took the time of the encoder, whose queue then
# filled until the stream was lost. Other systems let a user only lower a priority.
URGENT = dict(OWN_GROUP)
if os.name == "nt":
    URGENT["creationflags"] |= subprocess.ABOVE_NORMAL_PRIORITY_CLASS


def before_rendering():
    """Let this process answer while rendering uses every CPU. Its children keep the usual priority."""
    if os.name == "nt":
        import ctypes
        kernel = ctypes.windll.kernel32
        kernel.SetPriorityClass(ctypes.c_void_p(kernel.GetCurrentProcess()), subprocess.ABOVE_NORMAL_PRIORITY_CLASS)


def settings(data):
    try:
        server, key = data["server"], data["key"]
        if not all(isinstance(s, str) and re.fullmatch(r"[!-~]{1,1024}", s) for s in (server, key)):
            raise ValueError
        url = urlsplit(server)
        if (url.scheme not in ("rtmp", "rtmps") or not url.hostname or url.username is not None
                or url.query or url.fragment or url.port == 0 or "\\" in server or "#" in key
                or key.startswith("/") or not re.fullmatch(r"/[A-Za-z0-9._~/-]+", url.path)):
            raise ValueError
        if ":" in url.hostname:
            ipaddress.IPv6Address(url.hostname)
        elif not re.fullmatch(r"[A-Za-z0-9.-]+", url.hostname):
            raise ValueError
        if not url.path.strip("/") or any(p in (".","..") for p in url.path.split("/")):
            raise ValueError
        bitrate, height, audio = data["bitrate"], data["height"], data["audio"]
        # Older desks supplied only an average video target.
        rate_control = data.get("rateControl", "average")
        if rate_control not in ("capped", "average"):
            raise ValueError
        if type(bitrate) is not int or not 400 <= bitrate <= 16000:
            raise ValueError
        if type(height) is not int or height not in (540,1080) or type(audio) is not bool:
            raise ValueError
        return dict(server=server.rstrip("/"), key=key, bitrate=bitrate, height=height, audio=audio,
                    rate_control=rate_control)
    except (ValueError, TypeError, KeyError):
        raise ValueError("Check the RTMP(S) server, stream key and bitrate.") from None


def available_cpus():
    # Python 3.13 accounts for process affinity. On older Linux, ask the scheduler directly.
    count = getattr(os, "process_cpu_count", None)
    try:
        if count is not None:
            return count() or 1
        return len(os.sched_getaffinity(0))
    except (AttributeError, OSError):
        return os.cpu_count() or 1


def full_range(data):
    """Whether the header of a WebM says that its pictures use the full range (Colour, Range 2)."""
    return b"\x55\xb9\x81\x02" in data[:1024]


def command(ffmpeg, height, bitrate, audio, rate_control="average", full=False):
    rate = str(bitrate)+"k"
    if rate_control == "capped":
        # The encoder shares the CPU with the trackers, renderer and WebM recording.
        preset = "medium" if height == 1080 and available_cpus() > 4 else "veryfast"
        quality = "24" if height == 1080 else "22"
        control = ["-crf", quality]
    else:
        preset, control = "ultrafast", ["-b:v", rate]
    source = "in_range=full:in_color_matrix=bt709:" if full else ""
    # Frame threading delays both FLV tracks by one input frame when the stage renders slowly.
    args = [ffmpeg, "-nostdin", "-loglevel", "error", "-protocol_whitelist", "pipe",
            "-probesize", "65536", "-analyzeduration", "150000", "-threads", "2",
            "-flags:v", "+low_delay", "-f", "matroska", "-i", "pipe:0", "-map", "0:v:0",
            # Services expect the limited range of BT.709. FFmpeg takes every VP8 picture for limited BT.601.
            "-vf", f"fps=30,scale={height*16//9}:{height}:{source}out_range=limited:out_color_matrix=bt709,format=yuv420p",
            "-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
            "-c:v", "libx264", "-threads", "3", "-preset", preset,
            "-tune", "zerolatency", "-g", "60", "-sc_threshold", "0", *control, "-maxrate", rate,
            "-bufsize", str(bitrate*2)+"k"]
    if audio:
        args.extend(["-map", "0:a:0", "-af", "aresample=48000:async=250:first_pts=0",
                     "-c:a", "aac", "-b:a", "128k", "-ar", "48000"])
    return [*args, "-flush_packets", "1", "-flvflags", "no_duration_filesize", "-f", "flv", "pipe:1"]


def reap(process, timeout):
    if process is None:
        return
    try:
        process.wait(timeout)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


class Connection:
    def __init__(self, sender_args, config):
        exe = shutil.which("ffmpeg")
        if not exe:
            raise ValueError("Install FFmpeg with H.264 and AAC support to broadcast.")
        self.encoder = self.sender = None
        self.progress = self.sample = time.monotonic()
        self.sent = self.previous = self.kbps = self.index = 0
        self.prefix = bytearray()
        self.pending = deque()
        self.pending_bytes = 0
        self.available = threading.Condition()
        self.stopped = False
        self.failed = threading.Event()
        self.threads = []
        try:
            self.sender = subprocess.Popen(sender_args,
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, **URGENT)
            address = {k:config[k] for k in ("server", "key", "height")}
            self.sender.stdin.write(json.dumps(address).encode()+b"\n")
            self.sender.stdin.flush()
            self.arguments = lambda full: command(
                exe,config["height"],config["bitrate"],config["audio"],config["rate_control"],full)
            self.work(self.measure)
        except OSError:
            self.close()
            raise ValueError("Could not start the streaming encoder.") from None

    def work(self, method):
        worker = threading.Thread(target=method,daemon=True)
        worker.start()
        self.threads.append(worker)

    def encode(self, data):
        """Start the encoder once the first data tells how the colours are coded."""
        try:
            self.encoder = subprocess.Popen(self.arguments(full_range(data)),
                stdin=subprocess.PIPE, stdout=self.sender.stdin, stderr=subprocess.DEVNULL, **URGENT)
            self.sender.stdin.close()
            self.work(self.feed)
        except OSError:
            self.failed.set()

    def feed(self):
        try:
            with self.encoder.stdin as stream:
                while True:
                    with self.available:
                        self.available.wait_for(lambda: self.pending or self.stopped)
                        if self.stopped:
                            return
                        block = self.pending.popleft()
                        self.pending_bytes -= len(block)
                    # The pipe may stall. Keep accepting bounded uploads and allow Stop.
                    stream.write(block)
                    stream.flush()
        except OSError:
            self.failed.set()

    def measure(self):
        with self.sender.stdout as stream:
            for line in stream:
                if not line.strip().isdigit():
                    break
                now = time.monotonic()
                current = int(line)
                if current <= self.sent:
                    continue
                self.progress = now
                self.sent = current
                if now-self.sample >= 1:
                    self.kbps = round((self.sent-self.previous)*.008/(now-self.sample))
                    self.sample, self.previous = now, self.sent
        self.failed.set()

    def send(self, index, data):
        if type(index) is not int or index != self.index or not 0 < len(data) <= MAX_MEDIA:
            raise ValueError("Unexpected live program chunk.")
        if len(self.prefix)<len(WEBM):
            self.prefix.extend(data[:len(WEBM)-len(self.prefix)])
            if not WEBM.startswith(self.prefix):
                raise ValueError("Live input must start with WebM.")
        if self.encoder is None:
            self.encode(data)
        status = self.sender.poll()
        if status==3:
            raise ValueError("RTMPS certificate verification failed. Check the server name and trusted certificates.")
        if (self.failed.is_set() or status is not None or self.encoder is None or self.encoder.poll() is not None
                or time.monotonic()-self.progress>DEADLINE):
            return dict(state="lost")
        # Count small packets and bytes independently. A few small arrivals should
        # not reserve the entire space available for full-size WebM chunks.
        with self.available:
            if self.stopped:
                return dict(state="lost")
            pending = len(self.pending)
            if pending >= MAX_PENDING_CHUNKS or self.pending_bytes + len(data) > MAX_PENDING_BYTES:
                return dict(state="lost", backlog=True)
            self.pending.append(data)
            self.pending_bytes += len(data)
            self.available.notify()
        self.index += 1
        stalled = time.monotonic()-self.progress>2
        state = "stalled" if self.sent and stalled else "live" if self.sent else "connecting"
        status = dict(state=state, bytes=self.sent, kbps=0 if stalled else self.kbps)
        if pending >= 2:
            status["backlog"] = True
            status["pending"] = pending
        return status

    def close(self):
        with self.available:
            self.stopped = True
            self.pending.clear()
            self.pending_bytes = 0
            self.available.notify()
        reap(self.encoder,.65)
        reap(self.sender,.65)
        for worker in self.threads:
            worker.join(.5)
        for pipe in (self.encoder and self.encoder.stdin, self.sender and self.sender.stdin,
                     self.sender and self.sender.stdout):
            if pipe:
                pipe.close()


class Broadcast:
    def __init__(self, rtmp_core):
        self.sender_args = [str(rtmp_core), "--studio-publish"]
        self.lock = threading.Lock()
        self.connection = self.config = self.token = None
        self.closed = False
        self.attempt = 0
        self.destinations = {}
        self.silent = lambda: None  # Called after a broadcast ended because its page sent nothing.

    def arm(self, name, server, key):
        """Keep a destination a person entered, in memory only. A page or an agent then starts it by name."""
        config = settings(dict(server=server, key=key, bitrate=3200, height=540, audio=True))
        self.destinations[name] = dict(server=config["server"], key=key)
        return config["server"].lower().startswith("rtmps:")

    def start(self, request):
        if "destination" in request:
            armed = self.destinations.get(request["destination"]) if isinstance(request["destination"], str) else None
            if not armed:
                raise ValueError("A person must prepare this destination first.")
            request = dict(request, **armed)
        config = settings(request)
        with self.lock:
            if self.closed or self.config:
                raise ValueError("Another broadcast is active.")
            self.connection = Connection(self.sender_args, config)
            self.updated = self.started = time.monotonic()
            self.config = config
            self.token = secrets.token_urlsafe(24)
            self.last_chunk = None
            self.attempt = 0
            self.done = threading.Event()
            threading.Thread(target=self.watch, args=(self.done,), daemon=True).start()
            return dict(id=self.token, attempt=0)

    def watch(self, done):
        while not done.wait(1):
            with self.lock:
                silent = self.done is done and time.monotonic()-self.updated>DEADLINE
                if silent:
                    self.end()
            if silent:
                self.silent()

    def require(self, request):
        if (not self.config or not isinstance(request,dict) or request.get("id")!=self.token
                or type(request.get("attempt")) is not int or request["attempt"]!=self.attempt):
            raise ValueError("No matching live session.")

    def append(self, body):
        split = body.find(b"\n",0,256)
        if split<=0:
            raise ValueError("Missing live program header.")
        header = json.loads(body[:split])
        fingerprint = hashlib.sha256(body).digest()
        with self.lock:
            self.require(header)
            # Teardown may outlast the first HTTP attempt. Preserve the cause of a loss
            # on a duplicate without enqueueing media or extending the progress deadline.
            if self.last_chunk == fingerprint:
                return self.last_reply
            if not self.connection:
                return dict(state="lost")
            self.updated = time.monotonic()
            status = self.connection.send(header["index"],body[split+1:])
            if status["state"]=="lost":
                self.connection.close()
                self.connection = None
            self.last_chunk, self.last_reply = fingerprint, status
            return status

    def retry(self, request):
        with self.lock:
            self.require(request)
            if self.connection:
                self.connection.close()
                self.connection = None
            self.connection = Connection(self.sender_args, self.config)
            self.last_chunk = None
            self.updated = time.monotonic()
            self.attempt += 1
            return dict(id=self.token,attempt=self.attempt)

    def end(self):
        if self.config:
            self.done.set()
            self.config = self.token = None
            if self.connection:
                self.connection.close()
                self.connection = None

    def stop(self, request):
        with self.lock:
            if self.token and request.get("id")!=self.token:
                raise ValueError("No matching live session.")
            self.end()
            return dict(state="idle")

    def stop_any(self, token=None):
        """End the stream whoever started it, or only the one with this token. Tell whether it was running."""
        with self.lock:
            running = bool(self.config) and token in (None, self.token)
            if running:
                self.end()
            return running

    def status(self):
        # Without the lock: ending a stream holds it for seconds, and a status must not wait for that.
        link = self.connection
        if not self.config:
            return dict(kbps=0, seconds=0, attempt=0, backlog=0)
        return dict(kbps=link.kbps if link else 0, seconds=int(time.monotonic()-self.started),
                    attempt=self.attempt, backlog=len(link.pending) if link else 0)

    def close(self):
        with self.lock:
            self.closed = True
            self.end()
