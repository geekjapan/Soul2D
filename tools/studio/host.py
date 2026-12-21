"""Local presentation host. Only explicitly selected files are opened by the Rust core."""
import argparse
from collections import OrderedDict
from concurrent.futures import ThreadPoolExecutor
import contextlib
import hashlib
import http.server
import json
import math
import os
import queue
from pathlib import Path
import secrets
import shutil
import struct
import subprocess
import sys
import threading
import time
import webbrowser

if __name__ == "__main__" and "__file__" in globals():
    sys.path.insert(0, str(Path(__file__).resolve().parent))
from signals import Receiver
from recording import MAX_CHUNK, Recording
from broadcast import MAX_MEDIA, Broadcast
from control import Remote

WEB = ("index.html", "studio.css", "desk.js", "motion.js", "camera.js", "vision.js", "stage.js",
       "performance.js", "performance_ui.js", "visemes.js", "hands.js", "wardrobe.js", "wardrobe_ui.js",
       "peer.js", "remote_motion.js", "guest.js",
       "audio.js", "media.js", "webm.js", "live.js")
TYPES = {"html": "text/html; charset=utf-8", "js": "text/javascript", "mjs": "text/javascript",
         "css": "text/css", "wasm": "application/wasm", "task": "application/octet-stream"}
VISION = {"vision_bundle.mjs", "face_landmarker.task", "hand_landmarker.task", "pose_landmarker_lite.task"}
VISION.update("wasm/vision_wasm" + variant + "_internal." + ext
              for variant in ("", "_nosimd") for ext in ("js", "wasm"))
PROGRAM = {540: 960, 1080: 1920}
LAYER_SIZES = (256, 384, 512, 704, 960, 1080)
MAX_PROPS = 8
MAX_PIXELS = 1024 * 1024
MAX_PROP_BODY = 4096 + MAX_PROPS * MAX_PIXELS * 4
MAX_PIPE_REQUEST = 256 * 1024
FRAME_LIFETIME = 3
MAX_VIEW_STAMPS = FRAME_LIFETIME * 60 + 4  # Maximum desk rate plus in-flight renders.


def number(value, low, high):
    if type(value) not in (float, int) or not math.isfinite(value) or not low <= value <= high:
        raise ValueError("Number out of range")
    return value


def parameters(items):
    for item in items:
        if "groupUUID" in item:
            yield from parameters(item["children"])
        else:
            yield item


def node_names(node):
    if isinstance(node, dict):
        if "uuid" in node:
            yield node["uuid"], node.get("name") or str(node["uuid"])
        for child in node.get("children") or []:
            yield from node_names(child)


def clips(model):
    animations = model.get("animations")
    if not isinstance(animations, dict):
        return
    names = dict(node_names(model.get("nodes")))
    axes = {(p["uuid"], j) for p in parameters(model.get("param", [])) for j in range(2 if p.get("is_vec2") else 1)}
    for name, clip in animations.items():
        if not name or not isinstance(clip, dict):
            continue
        length, dt = clip.get("length"), clip.get("timestep")
        if type(length) is not int or not 1 <= length <= 1_000_000 or type(dt) not in (float, int) or not 0 < dt <= 60:
            continue
        lanes, forms = clip.get("lanes") or [], clip.get("forms") or []
        if not isinstance(lanes, list) or not isinstance(forms, list):
            continue
        if any(not isinstance(lane, dict) or type(lane.get("uuid")) is not int or type(lane.get("target")) is not int
               or (lane["uuid"], lane["target"]) not in axes for lane in lanes):
            continue
        if any(not isinstance(form, dict) or type(form.get("node")) is not int for form in forms):
            continue
        targets = dict.fromkeys(f'{lane["uuid"]}:{lane["target"]}' for lane in lanes if lane.get("keyframes"))
        nodes = {f["node"]: names[f["node"]] for f in forms if f["node"] in names and f.get("keys")}
        yield name, dict(length=length, dt=dt, targets=list(targets), nodes=nodes)


class RenderError(ValueError):
    pass


def model_id(path):
    digest = hashlib.sha256()
    with path.open("rb") as model:
        for chunk in iter(lambda: model.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


class Actor:
    def __init__(self, core, path):
        if path.suffix.lower() not in (".inx", ".inp") or not path.is_file():
            raise ValueError("Select a saved INX or INP file")
        self.proc = subprocess.Popen([core, "--studio-pipe"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        try:
            opened = self.call("open", path=str(path.resolve()))
            model = opened["model"]
            params = list(parameters(model.get("param", [])))
            self.bounds = self.call("bounds")["bounds"]
            if self.bounds[2] <= self.bounds[0] or self.bounds[3] <= self.bounds[1]:
                raise ValueError("The model has no visible area")
            self.clips = dict(clips(model))
            self.assets = {}
            self.playing = False
            controls = [dict(name=p.get("name", str(p["uuid"])), uuid=p["uuid"],
                             min=p.get("min", [0, 0]), max=p.get("max", [1, 1]),
                             defaults=p.get("defaults", [0, 0]), is_vec2=p.get("is_vec2", False)) for p in params]
            self.params = {str(p["uuid"]): p for p in controls}
            profile = hashlib.sha256(os.fsencode(path.resolve()) + json.dumps(controls).encode()).hexdigest()
            self.info = dict(name=path.name, profile=profile, clips=self.clips, params=controls,
                             parts=dict(node_names(model.get("nodes"))))
        except BaseException:
            self.close()
            raise

    def close(self):
        self.proc.stdin.close()
        try:
            self.proc.wait(2)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        self.proc.stdout.close()

    def call(self, op, capture=None, pixels=None, **args):
        data = json.dumps(dict(op=op, **args), allow_nan=False, ensure_ascii=False, separators=(",", ":")).encode()
        if len(data) >= MAX_PIPE_REQUEST:
            raise ValueError("Studio request is too large")
        self.proc.stdin.write(data + b"\n")
        if pixels is not None:
            self.proc.stdin.write(pixels)
        self.proc.stdin.flush()
        reply = json.loads(self.proc.stdout.readline())
        if not reply["succeeded"]:
            raise RenderError(reply.get("message", "Core refused the operation"))
        if op == "render":
            length = 4 * args["width"] * args["height"]
            if reply["result"]["bytes"] != length:
                raise ValueError("Unexpected frame size")
            pixels = self.proc.stdout.read(length)
            if len(pixels) != length:
                raise ValueError("Incomplete frame")
            if capture is not None:
                capture["values"] = reply["result"]["values"]
            return pixels
        return reply["result"]

    def frame(self, request, size, assets=None):
        clip = request.get("clip")
        values = {}
        if clip:
            length = self.clips[clip]["length"]
            frame = number(request["frame"], 0, length)
            preview = self.call("animation.seek", name=clip, frame=frame, compact=True)
            request["values"] = preview.get("values", {})
            self.playing = True
        else:
            for uid, pair in request["values"].items():
                p = self.params[uid]
                if not isinstance(pair, list) or len(pair) != 2:
                    raise ValueError("Expected two axes")
                values[uid] = [number(v, p["min"][i], p["max"][i]) for i, v in enumerate(pair)]
            if self.playing:
                self.call("animation.reset")
                self.playing = False
        x0, y0, x1, y1 = self.bounds
        zoom = number(request["zoom"], .75, 5)
        offset = number(request["offset"], -1, 1)
        side = max(x1-x0, y1-y0) * 1.05 / zoom
        x = (x0+x1-side)/2
        y = (y0+y1-side)/2 + offset*(y1-y0)/2
        options = {} if clip else {"values": values}
        if request.get("visibility"):
            options["visibility"] = request["visibility"]
        if request.get("props"):
            items = request["props"]
            if not isinstance(items, list) or len(items) > MAX_PROPS:
                raise ValueError("Invalid prop list")
            for item in items:
                slot = item["slot"]
                if type(slot) is not int or slot not in assets:
                    raise RenderError("Missing prop")
                image = assets[slot]
                if self.assets.get(slot) != image[0]:
                    key, width, height, pixels = image
                    self.call("asset", pixels=pixels, slot=slot, width=width, height=height)
                    self.assets[slot] = key
            options.update(props=items, zoom=zoom)
        if request.get("layers"):
            if clip:
                raise ValueError("Use animation or live layers separately")
            options.update(layers=request["layers"], capture=request)
        return self.call("render", width=size, height=size, bounds=[x, y, x+side, y+side], **options)


class VirtualCamera:
    """Keep the most recent RGB frame. Optional device dependencies are loaded only on request."""
    HEADER = struct.Struct("<Q3sB")  # Published sequence, margin color and format version.
    ROW = struct.Struct("<HH")  # Left edge and pixel count.

    def __init__(self, factory=None, height=540):
        if factory is None:
            import pyvirtualcam
            factory = pyvirtualcam.Camera
        import numpy as np
        self.height, self.width = height, PROGRAM[height]
        self.header_bytes = self.HEADER.size + height * self.ROW.size
        self.max_bytes = self.header_bytes + self.width * height * 3
        self.device = factory(width=self.width, height=height, fps=30)
        self.blank = np.zeros((height, self.width, 3), dtype=np.uint8)
        self.frame = (0, self.blank)
        self.closed = False
        self.error = None
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def run(self):
        try:
            while not self.closed:
                stamp, image = self.frame
                self.device.send(image if time.monotonic() - stamp < FRAME_LIFETIME else self.blank)
                self.device.sleep_until_next_frame()
        except Exception as error:
            self.error = str(error)
        finally:
            self.device.close()

    def send(self, data):
        import numpy as np
        if self.error:
            raise ValueError(self.error)
        pixels = np.frombuffer(data, dtype=np.uint8).reshape(self.height, self.width, 4)
        self.frame = (time.monotonic(), pixels[:, :, :3].copy())

    def decode_rows(self, data):
        import numpy as np
        if self.error:
            raise ValueError(self.error)
        offset = self.header_bytes
        if not offset <= len(data) <= self.max_bytes:
            raise ValueError("Invalid camera frame length")
        seq, color, version = self.HEADER.unpack_from(data)
        if version != 1 or not 0 < seq < 2**53:
            raise ValueError("Invalid camera frame header")
        rgb = np.empty((self.height, self.width, 3), dtype=np.uint8)
        # Broadcast a complete margin row so NumPy can copy contiguous blocks.
        rgb[:] = np.frombuffer(color * self.width, dtype=np.uint8).reshape(self.width, 3)
        source = memoryview(data)
        target = memoryview(rgb).cast("B")
        for y, (left, count) in enumerate(self.ROW.iter_unpack(source[self.HEADER.size:offset])):
            size = count * 3
            if left + count > self.width or offset + size > len(source):
                raise ValueError("Invalid camera row")
            if size:
                start = (y * self.width + left) * 3
                target[start:start+size] = source[offset:offset+size]
                offset += size
        if offset != len(source):
            raise ValueError("Unexpected camera pixels")
        return seq, rgb

    def hide(self, mask, actors, background):
        stamp, image = self.frame
        if not stamp or time.monotonic() - stamp >= FRAME_LIFETIME:
            return
        # Cover the entire square, including the overlap between two performers. Keep
        # the rest of the composite until stage.js sends the fully drawn Away card.
        colors = {"green": (0,255,0), "blue": (0,0,255), "dark": (13,20,32), "alpha": (0,0,0)}
        rgb = image.copy()
        scale = self.height // 540
        half = self.height // 2
        for i in range(actors):
            if mask & (1 << i):
                x = (2*i + 1) * self.width // (2*actors)
                rgb[:, max(0,x-half):x+half] = colors[background]
                rgb[half-48*scale:half+48*scale, x-146*scale:x+146*scale] = (15,33,58)
        self.frame = (stamp, rgb)

    def close(self):
        self.closed = True
        self.thread.join(2)


class Studio:
    def __init__(self, actors, receiver=None, camera=None, replicas=(), height=540, recording=None, sender=None,
                 remote=None, rtmp_core=None):
        self.actors = actors
        self.assets = [(None, {}) for _ in actors]
        self.pending_assets = [None for _ in actors]
        self.remote = remote
        self.receiver = receiver
        self.camera = camera
        self.camera_seq = 0
        self.height = height
        self.recording = recording
        self.broadcast = Broadcast(sender, rtmp_core) if sender else None
        self.control = secrets.token_urlsafe(32)
        self.program = secrets.token_urlsafe(32)
        self.pool = queue.Queue(1 + len(replicas))
        self.second = ThreadPoolExecutor(max_workers=1) if len(actors) == 2 else None
        self.workers = 1 + len(replicas)
        for group in [actors, *replicas]:
            self.pool.put(group)
        self.ready = threading.Condition()
        self.issued = self.epoch = 0
        self.latest = (0, 0, b"")
        self.published_away = 0
        self.view_stamps = OrderedDict()

    def close(self):
        if self.broadcast:
            self.broadcast.close()
        if self.recording:
            self.recording.abort()
        if self.second:
            self.second.shutdown()

    def accept_props(self, actor, version):
        pending = self.pending_assets[actor]
        if pending and version == pending[0]:
            self.assets[actor], self.pending_assets[actor] = pending, None

    def camera_rows(self, data):
        seq, rgb = self.camera.decode_rows(data)
        with self.ready:
            # Recheck after decoding. An Away, a new desk or a newer upload can win the race.
            stamp, hidden = self.view_stamps.get(str(seq).encode(), (0, 0))
            if (seq <= max(self.epoch, self.camera_seq) or hidden or not stamp
                    or time.monotonic() - stamp >= FRAME_LIFETIME):
                return
            self.camera_seq = seq
            self.camera.frame = (stamp, rgb)

    def props(self, body):
        end = body.find(b"\n", 0, 4096)
        if end < 0:
            raise ValueError("Expected prop metadata")
        header = json.loads(body[:end])
        actor, images = header["actor"], header["images"]
        if type(actor) is not int or not 0 <= actor < len(self.actors):
            raise ValueError("Unknown performer")
        if not isinstance(images, list) or len(images) > MAX_PROPS:
            raise ValueError("Too many props")
        start = end + 1
        assets = {}
        for row in images:
            slot, w, h = row["slot"], row["width"], row["height"]
            if type(slot) is not int or not 0 <= slot < MAX_PROPS or slot in assets:
                raise ValueError("Invalid prop slot")
            if type(w) is not int or type(h) is not int or not 1 <= w <= 1024 or not 1 <= h <= 1024:
                raise ValueError("Invalid prop dimensions")
            end = start + 4 * w * h
            pixels = memoryview(body)[start:end]
            assets[slot] = ((w, h, hashlib.sha256(pixels).digest()), w, h, pixels)
            start = end
        if start != len(body):
            raise ValueError("Wrong prop size")
        version = secrets.token_hex(10)
        with self.ready:
            self.accept_props(actor, header.get("previous"))
            self.pending_assets[actor] = (version, assets)
        return {"version":version}

    def render(self, req):
        if len(req["actors"]) != len(self.actors):
            raise ValueError("Actor count")
        size = req["size"]
        if type(size) is not int or size not in LAYER_SIZES:
            raise ValueError("Unknown size")
        height = req.get("height", self.height)
        if type(height) is not int or height not in PROGRAM or (self.camera and height != self.height):
            raise ValueError("Unknown or locked program height")
        background = req["background"]
        if background not in ("alpha", "green", "blue", "dark"):
            raise ValueError("Background")
        effects = [command.get("effect") for command in req["actors"]]
        if any(effect not in ("", "heart", "confetti", "away") for effect in effects):
            raise ValueError("Effect")
        away = sum(1 << i for i, effect in enumerate(effects) if effect == "away")
        with self.ready:
            seq = req.get("seq", self.issued + 1)
            epoch = req.get("epoch", 0)
            if type(seq) is not int or type(epoch) is not int or not 0 <= epoch < seq < 2**53:
                raise ValueError("Frame sequence")
            if seq <= self.latest[0] or epoch < self.epoch:
                return None
            try:
                group = self.pool.get_nowait()
            except queue.Empty:
                raise ValueError("All render workers are busy") from None
            self.issued = max(seq, self.issued)
            for i, command in enumerate(req["actors"]):
                self.accept_props(i, command.get("propVersion"))
            assets = self.assets.copy()
            newly_away = away & ~self.published_away
            if epoch > self.epoch or newly_away:
                self.epoch = epoch
                # Away also retires earlier workers if the caller kept the same epoch.
                self.latest = (seq - 1 if newly_away else epoch, 0, b"")
                if newly_away:
                    # A skipped or failed render must never bring a hidden pose back.
                    if self.camera:
                        self.camera.hide(newly_away, len(self.actors), background)
                    for cursor, (stamp, mask) in self.view_stamps.items():
                        self.view_stamps[cursor] = (stamp, mask | newly_away)
                self.ready.notify_all()

        def layer(i):
            command = req["actors"][i]
            command.pop("skipped", None)
            if effects[i] == "away":
                command["values"] = {}
                return b""
            def attempt(candidate):
                if candidate.get("props"):
                    version, images = assets[i]
                    if version is None or version != candidate.get("propVersion"):
                        raise RenderError("Reload the prop set")
                    return group[i].frame(candidate, size, images)
                return group[i].frame(candidate, size)

            try:
                return attempt(command)
            except RenderError:
                wardrobe = bool(command.get("props") or command.get("visibility"))
                clip = bool(command.get("layers") or command.get("clip"))
                if not (wardrobe or clip):
                    raise
                retries = ["wardrobe", "clip", "both"] if wardrobe and clip else ["wardrobe" if wardrobe else "clip"]
                for reason in retries:
                    candidate = dict(command, skipped=reason)
                    if reason != "clip":
                        candidate.pop("props", None)
                        candidate.pop("visibility", None)
                    if reason != "wardrobe":
                        if candidate.pop("clip", None):
                            candidate["values"] = {}
                        candidate.pop("layers", None)
                    try:
                        pixels = attempt(candidate)
                    except RenderError:
                        continue
                    command.clear()
                    command.update(candidate)
                    return pixels
                raise

        try:
            extra = self.second.submit(layer, 1) if self.second else None
            try:
                first = layer(0)
            finally:
                second = extra.result() if extra else b""
            stamp = time.monotonic()
            header = dict(seq=seq, size=size, height=height, width=PROGRAM[height], background=background,
                          effects=effects, phase=int(stamp * 1000) % 3000)
            data = b"".join((json.dumps(header).encode(), b"\n", first, second))
            with self.ready:
                if epoch != self.epoch or seq <= self.latest[0]:
                    return None
                if self.recording:
                    self.recording.remember(seq, req["actors"])
                self.latest = (seq, stamp, data)
                self.published_away = away
                # Keep publication time and actors hidden since then, without retaining pixels.
                self.view_stamps[str(seq).encode()] = (stamp, 0)
                while (len(self.view_stamps) > MAX_VIEW_STAMPS
                       or stamp - next(iter(self.view_stamps.values()))[0] > FRAME_LIFETIME):
                    self.view_stamps.popitem(last=False)
                self.ready.notify_all()
                return data
        finally:
            self.pool.put(group)


class Handler(http.server.BaseHTTPRequestHandler):
    disable_nagle_algorithm = True

    def parse_request(self):
        # The short idle timeout must not apply to a subsequent upload.
        self.connection.settimeout(5)
        return super().parse_request()

    def handle_one_request(self):
        # Chromium can discard a speculative connection before sending a request line.
        self.raw_requestline = b""
        try:
            super().handle_one_request()
        except (ConnectionResetError, ConnectionAbortedError):
            if self.raw_requestline:
                raise
            self.close_connection = True

    def log_message(self, *args):
        pass

    def reply(self, data=b"", status=200, mime="application/json", skipped=(), away=0):
        self.send_response(status)
        # Opt in only after accepting a complete, authorized frame request. BaseHTTPRequestHandler
        # defaults to closing HTTP/1.0 responses and checks the headers again on the next request.
        reuse = (self.command == "POST" and status < 300 and self.request_version == "HTTP/1.1"
                 and self.path in ("/render", "/view", "/live/chunk", "/record/chunk", "/camera/rows")
                 and "close" not in self.headers.get("Connection", "").lower())
        if reuse:
            self.send_header("Connection", "keep-alive")
            self.send_header("Keep-Alive", "timeout=1")
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("X-Content-Type-Options", "nosniff")
        if skipped:
            self.send_header("X-Studio-Skipped", ",".join(map(str, skipped)))
        if away:
            self.send_header("X-Studio-Away", str(away))
        self.send_header("Content-Security-Policy",
                         "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; img-src 'self' data:; "
                         "object-src 'none'; base-uri 'none'; frame-ancestors 'none'")
        # Closing a tab or worker can cancel a pending asset, including its response headers.
        try:
            self.end_headers()
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            self.close_connection = True
            return
        if reuse:
            self.connection.settimeout(1)

    def allowed(self):
        return (self.headers.get("Host") == self.server.address
                and self.headers.get("Origin", "http://" + self.server.address) == "http://" + self.server.address)

    def do_GET(self):
        if not self.allowed():
            return self.reply(status=403)
        name = self.path[1:] or "index.html"
        if name.startswith("download/") and self.server.studio.recording:
            try:
                with self.server.studio.recording.file(name[9:]) as video:
                    self.send_response(200)
                    self.send_header("Content-Type", "video/webm")
                    self.send_header("Content-Length", str(os.fstat(video.fileno()).st_size))
                    self.send_header("Cache-Control", "no-store")
                    self.send_header("Content-Disposition", 'attachment; filename="Soul2D.webm"')
                    self.send_header("X-Content-Type-Options", "nosniff")
                    self.end_headers()
                    shutil.copyfileobj(video, self.wfile, 256*1024)
                return
            except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError, TimeoutError):
                self.close_connection = True
                return
            except (OSError, ValueError):
                return self.reply(status=404)
        if name in WEB:
            return self.reply(self.server.web[name], mime=TYPES[name.split(".")[-1]])
        if self.server.assets and name.startswith("vision/") and name[7:] in VISION:
            return self.reply(self.server.assets[name[7:]], mime=TYPES[name.split(".")[-1]])
        return self.reply(status=404)

    def do_POST(self):
        app = self.server.studio
        auth = self.headers.get("Authorization", "")
        token = app.program if self.path == "/view" else app.control
        if not self.allowed() or not secrets.compare_digest(auth.encode(), ("Bearer " + token).encode()):
            return self.reply(status=403)
        lengths = self.headers.get_all("Content-Length", ["0"])
        if "Transfer-Encoding" in self.headers or len(lengths) != 1 or not lengths[0].isdigit():
            return self.reply(status=400)
        try:
            limit = PROGRAM[app.height]*app.height*4 if self.path == "/camera" else 65536
            if self.path == "/camera/rows" and app.camera:
                limit = app.camera.max_bytes
            if self.path == "/render":
                limit = len(app.actors) * MAX_PIPE_REQUEST + 4096
            if self.path == "/record/chunk":
                limit = MAX_CHUNK
            if self.path == "/props":
                limit = MAX_PROP_BODY
            if self.path == "/live/chunk":
                limit = MAX_MEDIA+256
            n = int(lengths[0])
            if not 0 <= n <= limit:
                return self.reply(b'{"error":"Studio request exceeds the size limit."}', status=413)
            body = self.rfile.read(n)
            if len(body) != n:
                raise ValueError("Incomplete upload")
            if self.path == "/info":
                info = dict(actors=[a.info for a in app.actors], output=app.program, workers=app.workers,
                            recordings=str(app.recording.root) if app.recording else None,
                            height=app.height, program=PROGRAM, sizes=LAYER_SIZES, seq=app.issued,
                            vision=bool(self.server.assets), external=bool(app.receiver), camera=bool(app.camera),
                            mcp=bool(app.remote))
                return self.reply(json.dumps(info).encode())
            if self.path == "/control" and app.remote:
                return self.reply(json.dumps(app.remote.exchange(json.loads(body))).encode())
            if self.path == "/props":
                return self.reply(json.dumps(app.props(body)).encode())
            if self.path == "/signals" and app.receiver:
                return self.reply(json.dumps(app.receiver.read()).encode())
            if self.path.startswith("/record/") and app.recording:
                result = self.record(app, body)
                return self.reply(json.dumps(result).encode())
            if self.path.startswith("/live/") and app.broadcast:
                result = self.live(app.broadcast,body)
                return self.reply(json.dumps(result).encode())
            if self.path == "/render":
                request = json.loads(body)
                frame = app.render(request)
                if frame is None:
                    return self.reply(status=204)
                skipped = [f'{i}.{actor["skipped"]}' for i, actor in enumerate(request["actors"]) if actor.get("skipped")]
                return self.reply(frame, mime="application/octet-stream", skipped=skipped)
            if self.path == "/camera" and app.camera:
                app.camera.send(body)
                return self.reply(status=204)
            if self.path == "/camera/rows" and app.camera:
                app.camera_rows(body)
                return self.reply(status=204)
            if self.path == "/view":
                def changed():
                    seq, stamp, _ = app.latest
                    cursor = app.view_stamps.get(body)
                    return not cursor or cursor[1] or (stamp and body != str(seq).encode())

                with app.ready:
                    if body in app.view_stamps:
                        remaining = app.view_stamps[body][0] + FRAME_LIFETIME - time.monotonic()
                        app.ready.wait_for(changed, timeout=min(.1, remaining))
                    seq, stamp, data = app.latest
                    away = 0
                    if not stamp:
                        stamp, away = app.view_stamps.get(body, (0, 0))
                if not stamp or time.monotonic()-stamp > FRAME_LIFETIME:
                    return self.reply(status=205)
                if away:
                    return self.reply(status=205, away=away)
                if not data or body == str(seq).encode():
                    return self.reply(status=204)
                return self.reply(data, mime="application/octet-stream")
            if self.path == "/quit":
                threading.Thread(target=self.server.shutdown, daemon=True).start()
                return self.reply(status=204)
            return self.reply(status=404)
        except (KeyError, ValueError, TypeError, IndexError, AttributeError, OverflowError, RecursionError) as error:
            return self.reply(json.dumps({"error": str(error)[:256]}).encode(), 400)
        except (BrokenPipeError, ConnectionResetError, TimeoutError):
            self.close_connection = True
        except OSError:
            return self.reply(b'{"error":"Check recording folder permissions and disk space."}', 500)

    def live(self, broadcast, body):
        if self.path == "/live/chunk":
            return broadcast.append(body)
        try:
            request = json.loads(body)
            if not isinstance(request, dict):
                raise ValueError
        except (ValueError, RecursionError):
            raise ValueError("Invalid broadcast request.") from None
        if self.path == "/live/start":
            return broadcast.start(request)
        if self.path == "/live/retry":
            return broadcast.retry(request)
        if self.path == "/live/stop":
            return broadcast.stop(request)
        raise ValueError("Unknown broadcast operation.")

    def record(self, app, body):
        recording = app.recording
        if self.path == "/record/chunk":
            return recording.append(body)
        if self.path == "/record/export":
            return recording.export()
        if self.path == "/record/clips":
            minutes = json.loads(body)["minutes"]
            if type(minutes) is not int:
                raise ValueError("Invalid clip length")
            return recording.export(clip_minutes=minutes)
        if self.path == "/record/download":
            return recording.ticket()
        req = json.loads(body)
        if self.path == "/record/start":
            with app.ready:
                if not app.latest[1] or time.monotonic()-app.latest[1] > FRAME_LIFETIME:
                    raise ValueError("Wait for program output before recording")
            session = recording.start(req["height"], req["audio"])
            with app.ready:
                return dict(session, after=app.issued)
        if self.path == "/record/finish":
            return recording.finish(req)
        if self.path == "/record/abort":
            with recording.lock:
                recording.require(req)
                recording.abort()
            return {}
        raise ValueError("Unknown recording operation")


class Server(http.server.ThreadingHTTPServer):
    # Join in-flight requests before ExitStack closes the renderer and devices.
    daemon_threads = False
    request_queue_size = 16

    def get_request(self):
        conn, addr = super().get_request()
        conn.settimeout(5)
        return conn, addr


def main(web=None, managed=False, sender=None, initial=b""):
    parser = argparse.ArgumentParser(prog="Soul2D Studio", description=__doc__)
    parser.add_argument("models", type=Path, nargs="+")
    parser.add_argument("--core", type=Path, required=True)
    parser.add_argument("--assets", type=Path)
    parser.add_argument("--port", type=int, default=0)
    parser.add_argument("--workers", type=int, choices=range(1, 5), default=1)
    parser.add_argument("--height", type=int, choices=PROGRAM, default=540,
                        help="Initial program height. Fixed while the virtual camera is open.")
    parser.add_argument("--osc-port", type=int)
    parser.add_argument("--virtual-camera", action="store_true")
    parser.add_argument("--recordings", type=Path, default=Path.home()/"Videos"/"Soul2D",
                        help="Parent directory for program recordings and editable performances")
    parser.add_argument("--no-browser", action="store_true")
    parser.add_argument("--mcp", action="store_true", help="Offer performance status and playback on stdio")
    parser.add_argument("--desk-file", type=Path, help="New private file for the desk URL when using --mcp")
    args = parser.parse_args()
    if args.mcp and args.no_browser and not args.desk_file:
        parser.error("Use --desk-file with --mcp --no-browser")
    if args.desk_file and not args.mcp:
        parser.error("--desk-file requires --mcp")
    if len(args.models) > 2:
        parser.error("Select one or two performers")
    if args.workers > 1 and len(args.models) != 1:
        parser.error("Parallel frames require one performer")
    with contextlib.ExitStack() as stack:
        actors = [stack.enter_context(contextlib.closing(Actor(args.core.resolve(), p))) for p in args.models]
        for actor, path in zip(actors, args.models):
            actor.info["modelId"] = model_id(path)
        receiver = stack.enter_context(contextlib.closing(Receiver(args.osc_port))) if args.osc_port else None
        camera = stack.enter_context(contextlib.closing(VirtualCamera(height=args.height))) if args.virtual_camera else None
        replicas = [[stack.enter_context(contextlib.closing(Actor(args.core.resolve(), args.models[0])))]
                    for _ in range(args.workers-1)]
        recording = Recording(args.recordings.resolve(), args.models, args.core.resolve())
        sender = sender or Path(__file__).with_name("publish.py").read_text(encoding="utf-8")
        remote = Remote(len(actors)) if args.mcp else None
        rtmp_core = args.core.resolve() if sys.platform == "win32" else None
        studio = Studio(actors, receiver, camera, replicas, args.height, recording, sender, remote, rtmp_core)
        app = stack.enter_context(contextlib.closing(studio))
        server = stack.enter_context(Server(("127.0.0.1", args.port), Handler))
        server.studio = app
        server.web = web or {k: Path(__file__).with_name(k).read_bytes() for k in WEB}
        server.assets = {k: (args.assets/k).read_bytes() for k in VISION} if args.assets else {}
        server.address = "127.0.0.1:" + str(server.server_port)
        url = "http://" + server.address + "/#desk=" + app.control
        if args.desk_file:
            fd = os.open(args.desk_file, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            with os.fdopen(fd, "w", encoding="ascii") as out:
                print(url, file=out)
        elif not remote:
            print(url, flush=True)
        if not args.no_browser:
            webbrowser.open(url)
        if remote:
            threading.Thread(target=remote.serve, args=(server.shutdown, initial), daemon=True).start()
        elif managed:
            def watch_parent():
                # Leave the buffered stdin lock available to Python during a browser-initiated Quit.
                os.read(sys.stdin.fileno(), 1)
                server.shutdown()
            threading.Thread(target=watch_parent, daemon=True).start()
        try:
            server.serve_forever(.2)
        except KeyboardInterrupt:
            pass


if __name__ == "__main__" and "__file__" in globals():
    main()
