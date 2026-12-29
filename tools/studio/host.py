"""Local presentation host. Only explicitly selected files are opened by the Rust core."""
import argparse
from collections import OrderedDict
from concurrent.futures import ThreadPoolExecutor
import contextlib
from datetime import datetime, timezone
import hashlib
import http.server
import json
import math
import os
import queue
from pathlib import Path
import re
import secrets
import shutil
import signal
import socket
import socketserver
import stat
import struct
import subprocess
import sys
import threading
import time
import weakref
import webbrowser

if __name__ == "__main__" and "__file__" in globals():
    sys.path.insert(0, str(Path(__file__).resolve().parent))
import crew
from signals import Receiver
from recording import MAX_CHUNK, OWN_GROUP, STALLED, Recording
from takes import MODEL_OPERATIONS
from broadcast import MAX_MEDIA, Broadcast, available_cpus
from browser import Browser, BrowserError, Supervisor, find
from control import GRANTS, PROTOCOLS, NotOwner, Refused, Remote, client_name, rpc_error

WEB = ("index.html", "studio.css", "desk.js", "motion.js", "camera.js", "vision.js", "stage.js",
       "performance.js", "performance_ui.js", "visemes.js", "hands.js", "wardrobe.js", "wardrobe_ui.js",
       "peer.js", "remote_motion.js", "guest.js",
       "audio.js", "media.js", "webm.js", "live.js", "agent_motion.js", "voice.js", "agent_desk.js", "library.js")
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
MIB = 1024 * 1024
MAX_BLOBS, BLOB_LIFETIME = 160 * MIB, 60
MAX_CALL = MIB
LIMITS = {"/control": MIB, "/control/blob": 48 * MIB + 4096, "/checkpoint": 100 * MIB, "/record/chunk": MAX_CHUNK,
          "/props": MAX_PROP_BODY, "/live/chunk": MAX_MEDIA + 256}
UNATTENDED = 600  # Seconds without anybody after which a Studio that nobody can reach ends.
SAVE_WAIT = 12  # Seconds the desk has to finish a recording when the Studio ends.
EXPORT_WAIT = 30  # Seconds a running export has then as well, except after a signal. What it wrote is removed at last.
LEAVE_WAIT = 5  # Seconds after which the Studio leaves without closing what still hangs.
NEW_WORK = ("/record/start", "/record/export", "/record/iki", "/record/clips", "/live/start", "/live/retry")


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
        # Iki keeps the end key in the INX timeline. The final endpoint is not another interval.
        if isinstance(clip.get("ikiMotion"), dict):
            length = max(1, length - 1)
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
        operation = MODEL_OPERATIONS.get(path.suffix.lower())
        if not operation or not path.is_file():
            raise ValueError("Select a saved INX, INP or Iki file")
        self.proc = subprocess.Popen([core, "--studio-pipe"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, **OWN_GROUP)
        try:
            opened = self.call(operation, path=str(path.resolve()))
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
            physics = model.get("physics")
            self.iki_physics = isinstance(physics, dict) and bool(physics.get("ikiSprings") or physics.get("ikiChains"))
            if self.iki_physics:
                self.info["ikiPhysics"] = True
            if "imported" in opened:
                self.info["imported"] = opened["imported"]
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
            if "dynamics" in args:
                args["dynamics"]["state"] = reply["result"]["dynamics"]
            return pixels
        return reply["result"]

    def frame(self, request, size, assets=None, *, dynamics=None):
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
        if request.get("layers") or dynamics is not None:
            if clip:
                raise ValueError("Use animation or live layers separately")
            options.update(layers=request.get("layers") or [], capture=request)
            if dynamics is not None:
                options["dynamics"] = dynamics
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


class Blobs:
    """Files an agent named, on their way to the desk. Each can be fetched once."""
    def __init__(self):
        self.lock = threading.Lock()
        self.items = OrderedDict()

    def expire(self):
        while self.items and time.monotonic() - next(iter(self.items.values()))[0] > BLOB_LIFETIME:
            self.items.popitem(last=False)

    def put(self, data):
        with self.lock:
            self.expire()
            if len(data) + sum(len(blob) for _, blob in self.items.values()) > MAX_BLOBS:
                raise Refused("busy", "Earlier files are still on their way to the desk. Try again.")
            token = secrets.token_hex(16)
            self.items[token] = (time.monotonic(), data)
            return token

    def take(self, token):
        with self.lock:
            self.expire()
            return self.items.pop(token, (0, None))[1]


def is_wav(data):
    """Whether this is PCM or float sound that the page plays, 300 s at most."""
    if data[:4] != b"RIFF" or data[8:12] != b"WAVE":
        return False
    pos, rate = 12, 0
    while pos + 8 <= len(data):
        kind, size = struct.unpack_from("<4sI", data, pos)
        pos += 8
        if kind == b"fmt " and 16 <= size <= len(data) - pos:
            tag, channels, rate, _, block, bits = struct.unpack_from("<HHIIHH", data, pos)
            if tag == 0xfffe and size >= 40:
                tag = struct.unpack_from("<H", data, pos + 24)[0]
            if (bits not in {1: (8, 16, 24, 32), 3: (32, 64)}.get(tag, ()) or channels not in (1, 2)
                    or not 8000 <= rate <= 96000 or block != channels * bits // 8):
                return False
        elif kind == b"data":
            # A program that writes to a pipe cannot fill in the size.
            return bool(rate) and 0 < min(size, len(data) - pos) <= 300 * rate * block
        pos += size + size % 2
    return False


def is_png(data):
    return (data[:16] == b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" and len(data) > 24
            and all(1 <= side <= 1024 for side in struct.unpack_from(">II", data, 16)))


def is_profile(data):
    try:
        return isinstance(json.loads(data), dict)
    except (ValueError, RecursionError):
        return False


class Hooks:
    """What the ledger needs from the host. Agents name files here; the desk never sees a path."""
    def __init__(self, app, folders=()):
        self.app = app
        self.folders = list(map(Path, folders))
        pose = next(tool for tool in app.definition["tools"] if tool["name"] == "studio_pose")
        channels = pose["inputSchema"]["properties"]["values"]["properties"]
        self.one_sided = {name for name, schema in channels.items() if schema["minimum"] == 0}

    def place(self, arg, text, new=False):
        """The real path of a file to read, or of a new one to write."""
        path = Path(text)
        if not path.is_absolute():
            raise Refused("invalid_argument", f"{arg} must be an absolute path.", dict(path=arg))
        recording = self.app.recording
        roots = [recording.root, *(model.parent for model in recording.models), *self.folders] if new else self.folders
        roots = [Path(root).absolute() for root in roots]

        def check(place, roots):
            if roots and not any(place.is_relative_to(root) for root in roots):
                raise Refused("file_refused", f"{arg} must be in one of these folders: "
                              + ", ".join(dict.fromkeys(map(str, roots))) + ".")

        # Before the first look at the disk: that would tell whether a file exists, and on Windows call a named server.
        real_roots = [root.resolve() for root in roots]
        check(Path(os.path.normpath(path)), roots + real_roots)
        try:
            real = path.parent.resolve(strict=True)/path.name if new else path.resolve(strict=True)
            check(real, real_roots)
            mode = os.stat(real.parent if new else real).st_mode
        except (OSError, RuntimeError, ValueError):
            raise Refused("file_refused", f"{arg}: there is no such {'folder' if new else 'file'}.") from None
        if not (stat.S_ISDIR if new else stat.S_ISREG)(mode):
            raise Refused("file_refused", f"{arg} must name a file.")
        return real

    def load(self, arg, text, mib, valid, kind):
        try:
            with self.place(arg, text).open("rb") as source:
                data = source.read(mib * MIB + 1)
        except OSError:
            raise Refused("file_refused", f"{arg} cannot be read.") from None
        if len(data) > mib * MIB or not valid(data):
            raise Refused("file_refused", f"{arg} must be {kind}, at most {mib} MiB.")
        return self.app.blobs.put(data)

    def prepare(self, tool, args):
        args = dict(args)
        if tool == "studio_say" and "wav" in args:
            return args, self.load("wav", args.pop("wav"), 64, is_wav,
                                   "a WAV file, PCM or float, 1 or 2 channels, 8 to 96 kHz, at most 300 s")
        if tool == "studio_library" and "png" in args.get("item", {}):
            args["item"] = dict(args["item"])
            return args, self.load("item.png", args["item"].pop("png"), 6, is_png,
                                   "a PNG of at most 1024 by 1024 pixels")
        if tool == "studio_profile":
            path = args.pop("path")
            if args["operation"] == "load":
                return args, self.load("path", path, 48, is_profile, "a saved profile")
            if os.path.lexists(self.place("path", path, new=True)):
                raise Refused("file_refused", "path exists already. Choose a new file.")
        if tool == "studio_broadcast" and args["operation"] == "start":
            armed = list(self.app.broadcast.destinations)
            if not armed or args.get("destination", armed[0]) not in armed:
                raise Refused("not_ready", "A person must prepare this destination first, on the desk or in the "
                              "environment of the host.")
            if "destination" not in args and len(armed) > 1:
                raise Refused("invalid_argument", "Two destinations are ready. Name one.", dict(path="destination"))
            args.setdefault("destination", armed[0])
        return args, None

    def run(self, tool, args, online):
        recording, operation = self.app.recording, args.get("operation")
        if tool == "studio_record" and operation.startswith("export"):
            if recording.active or recording.exporting:
                raise Refused("not_ready", "Finish the recording or the running export first.")
            try:
                recording.take(args.get("take"))
            except ValueError as error:
                raise Refused("unknown_name" if "take" in args else "not_ready", str(error)+".") from None
            return lambda: self.export(args)
        if online:
            return None
        if tool == "studio_record" and operation == "stop":
            if not recording.active:
                raise Refused("not_active", "Nothing is recording.")
            return self.save
        if tool == "studio_broadcast" and operation == "stop":
            if not self.app.broadcast.config:
                raise Refused("not_active", "No broadcast runs.")
            return self.end_stream
        if tool == "studio_quit":
            return lambda: self.finish_all(args.get("finish", True))
        return None

    def export(self, args):
        minutes = args.get("minutes", 5) if args["operation"] == "export_clips" else None
        try:
            result = self.app.recording.export(args.get("take"), clip_minutes=minutes,
                                               iki=args["operation"] == "export_iki")
        except ValueError as error:
            raise Refused("operation_failed", str(error)) from None
        self.app.remote.event("record", "exported", result["directory"])
        return result

    def save(self):
        saved = self.app.recording.stop_any()
        if not saved:
            raise Refused("operation_failed", "The recording had no complete frame. Its partial files stay.")
        self.app.remote.event("record", "saved", saved["directory"])
        return saved

    def end_stream(self):
        if self.app.broadcast.stop_any():
            self.app.remote.event("broadcast", "ended")
        return {}

    def finish_all(self, finish):
        recording = self.app.recording
        saved = (recording.stop_any() if finish else recording.abort()) or None
        if saved:
            self.app.remote.event("record", "saved", saved["directory"])
        live = bool(self.app.broadcast.config)
        self.end_stream()
        return dict(recording=saved, broadcast=live)

    def finish(self, command, kind, header, data):
        if kind == "profile":
            return self.write_profile(command["args"]["path"], data)
        app, frame = self.app, header["frame"]
        with app.ready:
            stamp, hidden = app.view_stamps.get(str(frame).encode(), (0, 0))
            pose = app.poses.get(frame)
        # Like camera_rows: a performer who has gone away since must not appear.
        if hidden or not stamp or time.monotonic() - stamp >= FRAME_LIFETIME:
            return None
        actors = []
        for i, sent in enumerate(pose):
            away = sent["effect"] == "away"
            shown = header["actors"][i]
            row = dict(actor=i+1, away=away, expression=None if away else shown["expression"],
                       playing=None if away else shown["playing"])
            if command["args"].get("values"):
                row["values"] = self.values(i, sent)["channels"]
            actors.append(row)
        return dict(actors=actors)

    def write_profile(self, path, data):
        if not is_profile(data):
            raise Refused("operation_failed", "The desk sent no profile.")
        path = self.place("path", path, new=True)
        try:
            write_private(path, data)
        except FileExistsError:
            raise Refused("file_refused", "path exists already. Choose a new file.") from None
        except (OSError, ValueError):
            raise Refused("file_refused", "The profile cannot be written. Check the folder and the free space.") from None
        return dict(path=str(path), bytes=len(data))

    def values(self, i, sent):
        """The parameters of performer i in a frame, and its channels in the range studio_pose takes."""
        if sent["effect"] == "away":
            return dict(actor=i+1, parameters=None, channels=None)
        library = self.app.remote.sections.get("library") or {}
        rows = next((actor["axes"] for actor in library.get("actors", ()) if actor["actor"] == i+1), ())
        mapped = {axis["key"]: axis["channel"] for axis in rows}
        given, parameters, channels = sent.get("values") or {}, {}, {}
        for p in self.app.actors[i].info["params"]:
            pair = given.get(str(p["uuid"]), p["defaults"])
            for j in range(2 if p["is_vec2"] else 1):
                key, value = f'{p["uuid"]}:{j}', pair[j]
                low, high, rest = p["min"][j], p["max"][j], p["defaults"][j]
                parameters[key] = value
                channel = mapped.get(key)
                if channel in self.one_sided:
                    value, span = value - low, high - low
                elif channel:
                    span = high - rest if value >= rest else rest - low
                    value -= rest
                if channel:
                    channels[channel] = round(value / span, 4) if span else 0
        return dict(actor=i+1, parameters=parameters, channels=channels)

    def status(self, status, include):
        app = self.app
        status["desk"]["restarts"] = app.supervisor.restarts if app.supervisor else 0
        slow = status["program"] and self.slow(status)
        if slow:
            status["program"]["slow"] = slow
        if app.recording:
            status["record"].update(app.recording.status())
            if app.recording.exporting:
                status["record"]["state"] = "exporting"
            elif app.recording.active and not status["connected"]:
                status["record"]["state"] = "recording"
        status["broadcast"].update(app.broadcast.status())
        if app.broadcast.config and not status["connected"]:
            status["broadcast"]["state"] = "stalled"
        stamp = app.camera.frame[0] if app.camera else 0
        status["camera"] = dict(enabled=bool(app.camera), error=app.camera.error if app.camera else None,
                                lastFrameAgeMs=int((time.monotonic() - stamp) * 1000) if stamp else None)
        if "values" in include:
            with app.ready:
                frame, pose = next(reversed(app.poses.items()), (None, []))
                _, hidden = app.view_stamps.get(str(frame).encode(), (0, 0))
            status["values"] = dict(frame=frame, actors=[
                self.values(i, dict(effect="away") if hidden & (1 << i) else sent) for i, sent in enumerate(pose)])
        if "takes" in include:
            status["takes"] = app.recording.takes()
        if "output" in include:
            status["output"] = dict(url=f"http://{app.address}/#view={app.program}", height=status["program"]["height"]
                                    if status["program"] else app.height)
            status["output"]["width"] = PROGRAM[status["output"]["height"]]
        return status

    def slow(self, status):
        """What to change if the program runs clearly below its frame rate, or None."""
        program, desk = status["program"], status["desk"]
        target = min(program["fps"], status["broadcast"].get("renderLimit") or 60)
        if not program["ready"] or program["actualFps"] is None or program["actualFps"] >= .75*target:
            return None
        if desk["hidden"]:
            change = "the desk is in a hidden tab, which the browser slows down. A person must bring it to the front."
        else:
            app, size = self.app, program["size"]
            most = 4 if len(app.actors) == 1 else 1
            smaller = [f"a size below {size}"] if size > LAYER_SIZES[0] else []
            lower = [f"fps below {program['fps']}"] if program["fps"] > 15 else []
            change = "use studio_set with program " + " or ".join(smaller + lower) if smaller or lower else ""
            if app.workers < most:
                change += (", or " if change else "") + (f"start the Studio with more workers ({app.workers} of {most} "
                                                         "now)")
            change = (change or "use a simpler model or a faster computer") + "."
        return f"{program['actualFps']} of {target} frames per second: {change}"

    def quit(self, finish):
        self.app.stop(finish)


class Studio:
    def __init__(self, actors, receiver=None, camera=None, replicas=(), height=540, recording=None,
                 rtmp_core=None):
        self.actors = actors
        self.assets = [(None, {}) for _ in actors]
        self.pending_assets = [None for _ in actors]
        self.dynamics = [None for _ in actors]
        self.remote = self.agent = self.supervisor = self.ice = None
        self.blobs = Blobs()
        self.receiver = receiver
        self.camera = camera
        self.camera_seq = 0
        self.height = height
        self.recording = recording
        self.broadcast = Broadcast(rtmp_core) if rtmp_core else None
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
        self.poses = OrderedDict()  # What each frame in view_stamps was drawn from.
        self.desk = self.checkpoint = self.fatal = None
        self.version = "dev"
        self.address = ""
        self.began = time.monotonic()
        self.viewed = 0
        self.unreachable = self.ending = False
        self.ended = threading.Event()
        self.shutdown = self.unregister = lambda: None

    def connect(self, definition, agent=False, grants=("record",), folders=()):
        """Open the ledger. Pages use it with or without an agent; agent opens /mcp and /api."""
        self.definition = definition
        self.agent = secrets.token_hex(32) if agent else None
        self.remote = Remote(len(self.actors), definition, grants, [self.control, self.program, self.agent],
                             Hooks(self, folders), [self.ice and self.ice["password"]])
        if self.broadcast:
            self.broadcast.silent = lambda: self.remote.event(
                "broadcast", "failed", "The page that was live sends no more.")

    def arm(self, name, server, key):
        secure = self.broadcast.arm(name, server, key)
        self.remote.arm(name, secure, (key, server, server.rstrip("/")))
        return dict(name=name, secure=secure)

    # The page that performs

    def exchange(self, body):
        reply = self.remote.exchange(body)
        with self.ready:
            previous, self.desk = self.desk, body["desk"]
        if previous not in (None, self.desk):
            # The former page has stopped. Do not keep the new one waiting for the disk or the encoder.
            threading.Thread(target=self.drop_outputs).start()
        return reply

    def drop_recording(self):
        """Save what a page recorded that sends no more."""
        saved = self.recording.stop_any() if self.recording else None
        if saved is not None:
            self.remote.event("record", "failed", "The page sends no more. " + (
                f"What it recorded is in {saved['directory']}" if saved else self.remote.scrub(self.recording.failure)))

    def browser_ended(self):
        self.remote.browser_ended()
        self.drop_outputs()

    def drop_outputs(self):
        """End what a page that is gone was recording and sending."""
        # Saving can take a while. A broadcast that the next page starts meanwhile goes on.
        live = self.broadcast and self.broadcast.token
        self.drop_recording()
        if live and self.broadcast.stop_any(live):
            self.remote.event("broadcast", "failed", "The page that was live is gone.")

    def keep(self, body):
        actors = body.get("actors")
        if (not isinstance(actors, list) or len(actors) != len(self.actors)
                or not all(isinstance(actor, dict) for actor in actors)):
            raise ValueError("Invalid checkpoint")
        self.checkpoint = {name: body.get(name) for name in ("actors", "program", "audio")}

    def restore(self):
        """The last checkpoint. A page that dies right after Away must not come back with the pose."""
        saved, hidden = self.checkpoint, self.published_away
        if not saved and not hidden:
            return None
        actors = [dict(actor) for actor in saved["actors"]] if saved else [
            dict(profile=None, source="idle", clip=None, expression="neutral", away=False, awayBy=None)
            for _ in self.actors]
        for i, actor in enumerate(actors):
            if hidden & (1 << i) and not actor.get("away"):
                # In a window a person may have pressed it, and then the agent must not undo it.
                actor.update(away=True, awayBy="operator" if self.remote.kind == "window" else "agent")
        return dict(saved or dict(program=None, audio=None), actors=actors)

    # The end

    def stop(self, finish=True, limit=None):
        """Every way of ending the Studio comes here. Returns at once. limit is the most seconds for saving."""
        if limit is None:
            limit = SAVE_WAIT + (EXPORT_WAIT if finish and self.recording and self.recording.exporting else 0)
        timer = threading.Timer(limit + LEAVE_WAIT, self.abandon)
        timer.daemon = True
        timer.start()
        with self.ready:
            if self.ending:
                return
            self.ending = True
        if self.remote:
            self.remote.closing = True
        threading.Thread(target=self.end, args=(finish, limit)).start()

    def end(self, finish, limit):
        deadline = time.monotonic() + limit
        try:
            if self.recording and not finish:
                self.recording.abort()
            elif self.recording and self.recording.active:
                # The encoder is in the page. Without one, save what has arrived.
                self.remote.save_recording(min(limit, SAVE_WAIT))
                self.recording.stop_any()
            while finish and self.recording and self.recording.exporting and time.monotonic() < deadline:
                time.sleep(.1)
        finally:
            if self.recording:
                self.recording.cancel_export()
            self.remote.close()
            self.ended.set()
            self.shutdown()

    def abandon(self):
        self.unregister()
        os._exit(1)

    def watch(self):
        """Notice what nobody reports: a silent recorder, a failed camera and a Studio that nobody uses."""
        camera_failed = False
        while not self.ended.wait(1):
            if self.recording and self.recording.active and time.monotonic() - self.recording.updated > STALLED:
                self.drop_recording()
            if self.camera and self.camera.error and not camera_failed:
                camera_failed = True
                self.remote.event("camera", "failed", "The virtual camera stopped.")
            if self.unattended():
                self.stop()

    def unattended(self):
        busy = (self.recording and (self.recording.active or self.recording.exporting)
                or self.broadcast and self.broadcast.config or self.camera and not self.camera.error)
        if busy or not self.unreachable:
            return False
        ages = self.remote.ages()
        now = time.monotonic()
        quiet = min(age for age in (now - self.began, now - self.viewed, ages["agent"], ages["person"])
                    if age is not None)
        return quiet > UNATTENDED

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
                self.dynamics = [None if epoch > self.epoch or newly_away & (1 << i) else prev
                                 for i, prev in enumerate(self.dynamics)]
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

            # Replicas render concurrently. Only the last published pose can seed another frame.
            started = time.monotonic()
            dynamics = [None] * len(group)
            for i, command in enumerate(req["actors"]):
                if (command.get("ikiPhysics") is True and getattr(group[i], "iki_physics", False)
                        and effects[i] != "away" and not command.get("clip")):
                    prev = self.dynamics[i]
                    if prev and 0 <= started - prev[0] <= FRAME_LIFETIME:
                        dynamics[i] = dict(dt=min(.1, started - prev[0]), state=prev[1])
                    else:
                        dynamics[i] = dict(dt=0)

        def layer(i):
            command = req["actors"][i]
            command.pop("skipped", None)
            if effects[i] == "away":
                command["values"] = {}
                return b""
            def attempt(candidate):
                motion = {} if dynamics[i] is None else {"dynamics": dynamics[i]}
                if candidate.get("props"):
                    version, images = assets[i]
                    if version is None or version != candidate.get("propVersion"):
                        raise RenderError("Reload the prop set")
                    return group[i].frame(candidate, size, images, **motion)
                return group[i].frame(candidate, size, **motion)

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
                self.dynamics = [(started, step["state"]) if step is not None else None for step in dynamics]
                self.latest = (seq, stamp, data)
                self.published_away = away
                # Keep publication time and actors hidden since then, without retaining pixels.
                self.view_stamps[str(seq).encode()] = (stamp, 0)
                self.poses[seq] = req["actors"]
                while (len(self.view_stamps) > MAX_VIEW_STAMPS
                       or stamp - next(iter(self.view_stamps.values()))[0] > FRAME_LIFETIME):
                    cursor, _ = self.view_stamps.popitem(last=False)
                    self.poses.pop(int(cursor), None)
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

    def reply(self, data=b"", status=200, mime="application/json", skipped=(), away=0, session=None):
        self.send_response(status)
        if session:
            self.send_header("Mcp-Session-Id", session)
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
        if self.path == "/render" and self.server.studio.remote:
            self.send_header("X-Studio-Commands", str(self.server.studio.remote.latest()))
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

    def json(self, data, status=200):
        self.reply(json.dumps(data).encode(), status)

    def fail(self, code, message, details=None):
        """A failure of the agent's routes. The desk routes keep their own short form."""
        self.json(dict(ok=False, error=dict(code=code, message=message, details=details or {})),
                  self.server.studio.definition["codes"][code])

    def for_agent(self):
        return bool(self.server.studio.agent) and (self.path in ("/mcp", "/api", "/openapi.json")
                                                   or self.path.startswith("/api/"))

    def admitted(self):
        """Whether an agent's request may go on. Otherwise it has its reply."""
        given = self.headers.get("Authorization", "").encode()
        if not self.allowed():
            self.fail("forbidden_origin", "Use the address and origin of this Studio.")
        elif not secrets.compare_digest(given, ("Bearer " + self.server.studio.agent).encode()):
            self.fail("unauthorized", "Send the bearer token of this Studio, from its mcp-<port>.token file.")
        else:
            return True
        return False

    def do_DELETE(self):
        if self.for_agent():
            if self.admitted():
                self.fail("method_not_allowed", "Use POST for calls and GET for definitions.")
        else:
            self.reply(status=405 if self.allowed() else 403)

    do_PUT = do_PATCH = do_OPTIONS = do_DELETE

    def definitions(self):
        app = self.server.studio
        tools = app.remote.tools()
        if self.path == "/mcp":
            return self.do_DELETE()
        if not self.admitted():
            return None
        if self.path == "/api":
            return self.json(dict(ok=True, result=dict(tools=tools)))
        if self.path == "/openapi.json":
            return self.json(openapi(tools, "http://" + self.server.address, app.version))
        tool = next((tool for tool in tools if tool["name"] == self.path[5:]), None)
        if tool is None:
            return self.fail("unknown_tool", "No Studio tool has this name. GET /api lists them.")
        return self.json(dict(ok=True, result=tool))

    def do_GET(self):
        if self.for_agent():
            return self.definitions()
        if not self.allowed():
            return self.reply(status=403)
        if self.path == "/health":
            return self.json(dict(service="soul2d", kind="studio", version=self.server.studio.version, pid=os.getpid()))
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

    def fail_unread(self, code, message):
        self.fail(code, message)
        self.drop_body()

    def drop_body(self):
        """After a refusal. Closing with unread bytes would reset the connection, and the reply would be lost."""
        deadline = time.monotonic() + 1
        with contextlib.suppress(OSError):
            self.connection.settimeout(1)
            while time.monotonic() < deadline and self.rfile.read1(65536):
                pass

    def call(self):
        """POST /mcp and /api/<tool>, for the agent token only."""
        lengths = self.headers.get_all("Content-Length", ["0"])
        if not self.admitted():
            return self.drop_body()
        if "Transfer-Encoding" in self.headers:
            return self.fail_unread("length_required", "Send Content-Length, not a chunked body.")
        if len(lengths) != 1 or not lengths[0].isdigit():
            return self.fail_unread("bad_request", "Send one Content-Length.")
        if int(lengths[0]) > MAX_CALL:
            return self.fail_unread("too_large", "A call has at most 1 MiB.")
        try:
            body = self.rfile.read(int(lengths[0]))
        except TimeoutError:
            return self.fail("request_timeout", "The body did not arrive in time.")
        except OSError:
            self.close_connection = True
            return None
        if self.path in ("/api", "/openapi.json"):
            return self.do_DELETE()
        if self.headers.get("MCP-Protocol-Version", PROTOCOLS[0]) not in PROTOCOLS:
            return self.fail("unsupported_protocol", "Use one of " + ", ".join(PROTOCOLS) + ".")
        app = self.server.studio
        # A host that forwards calls names its own client. Otherwise it is who said initialize, or the program.
        client = (self.headers.get("X-Soul2D-Client") or app.remote.sessions.get(self.headers.get("Mcp-Session-Id"))
                  or re.split("[/ ]", self.headers.get("User-Agent", ""))[0])[:48] or None
        try:
            request = json.loads(body or b"{}") if len(body) == int(lengths[0]) else None
        except (ValueError, RecursionError):
            if self.path == "/mcp":
                return self.json(rpc_error(-32700, "Invalid JSON."))
            request = None
        if self.path == "/mcp":
            reply, name = app.remote.request(request, client), client_name(request)
            return self.reply(status=204) if reply is None else self.reply(
                json.dumps(reply).encode(), session=app.remote.session(name) if name else None)
        if not isinstance(request, dict):
            return self.fail("bad_request", "The body is the arguments as one JSON object.")
        try:
            result, images = app.remote.call(self.path[5:], request, client)
        except Refused as refusal:
            return self.fail(refusal.code, refusal.message, refusal.details)
        return self.json(dict(ok=True, result=result, **(dict(images=images) if images else {})))

    def owner(self, body):
        """Only the page that performs may go on."""
        if not self.server.studio.remote.owns(body.get("desk")):
            raise NotOwner(dict(error="Another page performs the show.", code="not_owner"))

    def desk(self, app, body):
        """The routes between a page and the ledger. None if the path is another."""
        if self.path == "/control":
            return self.json(app.exchange(json.loads(body)))
        if self.path == "/control/blob":
            end = body.find(b"\n", 0, 4096)
            if end < 0:
                raise ValueError("Expected file metadata")
            return self.json(app.remote.accept(json.loads(body[:end]), body[end+1:]))
        request = json.loads(body)
        if self.path == "/control/blob/get":
            self.owner(request)
            data = app.blobs.take(request["blob"])
            return self.reply(status=404) if data is None else self.reply(data, mime="application/octet-stream")
        if self.path == "/checkpoint":
            self.owner(request)
            app.keep(request)
            return self.reply(status=204)
        if self.path == "/checkpoint/get":
            saved = app.restore()
            return self.json(saved) if saved else self.reply(status=204)
        if self.path == "/agent":
            return self.json(app.remote.agent(request.get("paused"), request.get("grants")))
        return self.json(app.arm("desk", request.get("server"), request.get("key")))

    def do_POST(self):
        app = self.server.studio
        if self.for_agent():
            return self.call()
        auth = self.headers.get("Authorization", "")
        token = app.program if self.path == "/view" else app.control
        if not self.allowed() or not secrets.compare_digest(auth.encode(), ("Bearer " + token).encode()):
            return self.reply(status=403)
        lengths = self.headers.get_all("Content-Length", ["0"])
        if "Transfer-Encoding" in self.headers or len(lengths) != 1 or not lengths[0].isdigit():
            return self.reply(status=400)
        try:
            limit = PROGRAM[app.height]*app.height*4 if self.path == "/camera" else LIMITS.get(self.path, 65536)
            if self.path == "/camera/rows" and app.camera:
                limit = app.camera.max_bytes
            if self.path == "/render":
                limit = len(app.actors) * MAX_PIPE_REQUEST + 4096
            n = int(lengths[0])
            if not 0 <= n <= limit:
                return self.reply(b'{"error":"Studio request exceeds the size limit."}', status=413)
            body = self.rfile.read(n)
            if len(body) != n:
                raise ValueError("Incomplete upload")
            if app.ending and self.path in NEW_WORK:
                raise ValueError("The Studio is closing.")
            if self.path == "/info":
                info = dict(actors=[a.info for a in app.actors], output=app.program, workers=app.workers,
                            recordings=str(app.recording.root) if app.recording else None,
                            height=app.height, program=PROGRAM, sizes=LAYER_SIZES, seq=app.issued,
                            vision=bool(self.server.assets), external=bool(app.receiver), camera=bool(app.camera),
                            mcp=bool(app.remote), ice=app.ice, opener=app.remote.opener if app.remote else None)
                return self.reply(json.dumps(info).encode())
            if app.remote and self.path in ("/control", "/control/blob", "/control/blob/get", "/checkpoint",
                                            "/checkpoint/get", "/agent", "/live/destination"):
                return self.desk(app, body)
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
                if "desk" in request:
                    self.owner(request)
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
                app.viewed = time.monotonic()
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
                self.reply(status=204)
                return app.stop()
            return self.reply(status=404)
        except NotOwner as error:
            return self.json(error.body, 409)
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
        if self.path == "/record/iki":
            return recording.export(iki=True)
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


class Server(http.server.HTTPServer):
    request_queue_size = 16

    def __init__(self, *args):
        self.open, self.busy = weakref.WeakSet(), set()
        super().__init__(*args)

    def process_request(self, request, client_address):
        self.busy = {done for done in self.busy if not done.is_set()}
        self.busy.add(crew.run(self.serve, request, client_address))

    def serve(self, request, client_address):
        try:
            self.finish_request(request, client_address)
        except Exception:
            self.handle_error(request, client_address)
        finally:
            self.shutdown_request(request)

    def server_bind(self):
        """As in http.server, but without its lookup of the host name. That took 35 s on a Mac."""
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]

    def get_request(self):
        conn, addr = super().get_request()
        conn.settimeout(5)
        self.open.add(conn)
        return conn, addr

    def cut(self, how):
        for conn in list(self.open):
            with contextlib.suppress(OSError):
                conn.shutdown(how)

    def server_close(self):
        """Let what is being worked on send its reply, before ExitStack closes the renderer and devices. Who sends or
        reads slowly cannot hold up the end."""
        self.cut(socket.SHUT_RD)
        timer = threading.Timer(2, self.cut, [socket.SHUT_RDWR])
        timer.start()
        super().server_close()
        for done in self.busy:
            done.wait()
        timer.cancel()


def openapi(tools, base, version):
    """The same document as rust/src/openapi.rs."""
    def reply(description, schema):
        return dict(description=description, content={"application/json": dict(
            schema={"$ref": "#/components/schemas/" + schema})})

    picture = dict(type="object", required=["mimeType", "data"], properties=dict(
        mimeType=dict(type="string"), data=dict(type="string", contentEncoding="base64")))
    error = dict(type="object", required=["code", "message", "details"], properties=dict(
        code=dict(type="string"), message=dict(type="string"), details=dict(type="object")))
    return dict(
        openapi="3.1.0", info=dict(title="Soul2D Studio", version=version), servers=[dict(url=base)],
        security=[dict(bearer=[])],
        paths={"/api/" + tool["name"]: dict(post=dict(
            operationId=tool["name"], summary=tool["title"], description=tool["description"],
            requestBody=dict(content={"application/json": dict(schema=tool["inputSchema"])}),
            responses={"200": reply("The call succeeded.", "Success"), "default": reply("The call failed.", "Failure")}))
            for tool in tools},
        components=dict(securitySchemes=dict(bearer=dict(type="http", scheme="bearer")), schemas=dict(
            Success=dict(type="object", required=["ok", "result"], properties=dict(
                ok=dict(const=True), result={}, images=dict(type="array", items=picture))),
            Failure=dict(type="object", required=["ok", "error"], properties=dict(ok=dict(const=False), error=error)))))


def write_desk(path, url):
    """Write --desk-file. The file of a Studio that did not end in order is replaced, any other is kept."""
    try:
        try:
            write_private(path, url)
        except FileExistsError:
            if path.is_symlink() or not path.is_file() or not re.fullmatch(
                    rb"http://127\.0\.0\.1:\d+/#desk=[\w-]+\n", path.read_bytes()[:200]):
                raise
            path.unlink()
            write_private(path, url)
    except FileExistsError:
        sys.exit("file_refused: --desk-file exists already. Choose a new file.")
    except OSError:
        sys.exit("file_refused: --desk-file cannot be written. Check its folder and the free space.")


def write_private(path, data):
    """Create a new file that only this account can read, whole or not at all."""
    with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0), 0o600), "wb") as out:
        try:
            out.write(data)
            out.flush()
        except OSError:
            os.unlink(path)
            raise


def config_dir():
    """The settings folder, as resolve_config_dir in rust/src/settings.rs finds it."""
    env = {name: os.environ.get(name) for name in ("INOCHI_CONFIG_PATH", "AppData", "XDG_CONFIG_HOME")}
    if env["INOCHI_CONFIG_PATH"]:
        return Path(env["INOCHI_CONFIG_PATH"])
    if os.name == "nt":
        return Path(env["AppData"] or ".")/".soul2d"
    if sys.platform == "darwin":
        base = Path.home()/"Library/Application Support"
    elif sys.platform == "linux":
        base = Path(env["XDG_CONFIG_HOME"] or Path.home()/".config")
    else:
        return Path.home()/".soul2d"
    return base/".soul2d" if (base/".soul2d").exists() else base/"soul2d"


def register(folder, app, port, title, desk=None):
    """Write mcp-<port>.token and mcp-<port>.json for njc and the core, and mcp-<port>.desk for the person if nobody
    sees the desk. Returns the function that removes them."""
    record = dict(schema=1, kind="studio", pid=os.getpid(), address=app.address, url=f"http://{app.address}/mcp",
                  auth="token-file", version=app.version, title=title,
                  startedAt=datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"))
    texts = {folder/f"mcp-{port}.token": f"{app.address}\n{app.agent}\n", folder/f"mcp-{port}.json": json.dumps(record)}
    if desk:
        texts[folder/f"mcp-{port}.desk"] = desk + "\n"

    def remove():
        for path in texts:
            path.unlink(missing_ok=True)

    folder.mkdir(parents=True, exist_ok=True)
    try:
        for path, text in texts.items():
            swap = path.with_name(f"{path.name}.{os.getpid()}.tmp")
            swap.unlink(missing_ok=True)
            write_private(swap, text.encode())
            os.replace(swap, path)
    except OSError:
        remove()
        raise
    return remove


def allowed_grants(text):
    """record, and each name of a list with commas. none takes away what came before it."""
    grants = {"record"}
    for name in filter(None, (part.strip() for part in text.split(","))):
        if name == "none":
            grants.clear()
        elif name in GRANTS:
            grants.add(name)
        else:
            raise ValueError
    return grants


def stream_secrets():
    """Take the person's secrets out of the environment, so that no child process inherits them."""
    server, key, ice = (os.environ.pop("SOUL2D_" + name, "") for name in ("STREAM_SERVER", "STREAM_KEY", "STUDIO_ICE"))
    if ice:
        given = json.loads(ice)
        ice = dict(url="", user="", password="", relay=False)
        if (not isinstance(given, dict) or given.keys() - ice.keys()
                or any(type(value) is not type(ice[name]) for name, value in given.items())):
            raise ValueError
        ice.update(given)
    return server, key, ice or None


def main(web=None, managed=False, initial=b""):
    parser = argparse.ArgumentParser(prog="Soul2D Studio", description=__doc__)
    parser.add_argument("models", type=Path, nargs="+")
    parser.add_argument("--core", type=Path, required=True,
                        help="The soul2d-core program. soul2d-core --studio gives it by itself")
    parser.add_argument("--assets", type=Path)
    parser.add_argument("--port", type=int, default=0)
    parser.add_argument("--workers", type=int, choices=range(1, 5),
                        help="Processes that draw one performer. Default: with --headless half the processors, 1 to 4, "
                        "otherwise 1")
    parser.add_argument("--height", type=int, choices=PROGRAM, default=540,
                        help="Initial program height. Fixed while the virtual camera is open.")
    parser.add_argument("--osc-port", type=int)
    parser.add_argument("--virtual-camera", action="store_true")
    parser.add_argument("--recordings", type=Path, default=Path.home()/"Videos"/"Soul2D",
                        help="Parent directory for program recordings and editable performances")
    parser.add_argument("--no-browser", action="store_true", help="Open no browser. A person opens the desk URL")
    parser.add_argument("--headless", action="store_true",
                        help="Perform without a person, in a private Chromium without a window")
    parser.add_argument("--browser", help="The Chromium or Chrome program for --headless, also SOUL2D_STUDIO_BROWSER")
    parser.add_argument("--browser-no-sandbox", action="store_true",
                        help="Start that browser without its sandbox, also SOUL2D_STUDIO_NO_SANDBOX=1")
    parser.add_argument("--mcp", action="store_true",
                        help="Let an agent perform: MCP on stdio, and what --mcp-http offers")
    parser.add_argument("--mcp-http", action="store_true",
                        help="Let an agent perform over HTTP: /mcp and /api on the port")
    parser.add_argument("--announce", action="store_true", help="Print one line of JSON with port and pid once it runs")
    parser.add_argument("--config-dir", type=Path,
                        help="Folder for the port and token files. Default: Soul2D's settings folder")
    parser.add_argument("--agent-allow", metavar="LIST",
                        help="What the agent may do besides record: devices,guest,broadcast. none takes away what came "
                        "before it. Default: SOUL2D_STUDIO_ALLOW")
    parser.add_argument("--agent-files", type=Path, action="append", default=[], metavar="DIR",
                        help="Let the agent read files in this folder only, and also save profiles there. Can be repeated")
    parser.add_argument("--exit-with-client", action="store_true",
                        help="End, with the recording saved, when the program that started the Studio closes stdin")
    parser.add_argument("--desk-file", type=Path, help="New private file for the desk URL when an agent performs")
    args = parser.parse_args()
    agent = args.mcp or args.mcp_http
    if agent and args.no_browser and not args.desk_file and not args.headless:
        parser.error("Use --desk-file with --mcp --no-browser")
    if args.desk_file and not agent and not args.headless:
        parser.error("--desk-file requires --mcp, --mcp-http or --headless")
    if args.announce and args.mcp:
        parser.error("--announce and --mcp both need stdout. Use --mcp-http")
    if len(args.models) > 2:
        parser.error("Select one or two performers")
    if args.workers is None:
        spare = args.headless and len(args.models) == 1
        args.workers = max(1, min(4, available_cpus()//2)) if spare else 1
    if args.workers > 1 and len(args.models) != 1:
        parser.error("Parallel frames require one performer")
    try:
        allow = args.agent_allow
        grants = allowed_grants(os.environ.get("SOUL2D_STUDIO_ALLOW", "") if allow is None else allow)
    except ValueError:
        parser.error("Agent grants are none, " + ", ".join(GRANTS))
    try:
        server_name, stream_key, ice = stream_secrets()
    except (ValueError, RecursionError):
        parser.error('SOUL2D_STUDIO_ICE is {"url","user","password","relay"} as JSON')
    files = dict(web or {name: Path(__file__).with_name(name).read_bytes() for name in (*WEB, "tools.json")})
    definition = json.loads(files.pop("tools.json"))
    try:
        if args.headless:
            find(args.browser)
    except BrowserError as error:
        sys.exit(f"{error.code}: {error.message}")
    with contextlib.ExitStack() as stack:
        actors = [stack.enter_context(contextlib.closing(Actor(args.core.resolve(), p))) for p in args.models]
        for actor, path in zip(actors, args.models):
            actor.info["modelId"] = model_id(path)
        receiver = stack.enter_context(contextlib.closing(Receiver(args.osc_port))) if args.osc_port else None
        camera = stack.enter_context(contextlib.closing(VirtualCamera(height=args.height))) if args.virtual_camera else None
        replicas = [[stack.enter_context(contextlib.closing(Actor(args.core.resolve(), args.models[0])))]
                    for _ in range(args.workers-1)]
        recording = Recording(args.recordings.resolve(), args.models, args.core.resolve())
        app = stack.enter_context(contextlib.closing(
            Studio(actors, receiver, camera, replicas, args.height, recording, rtmp_core=args.core.resolve())))
        app.version = files.pop("version", b"dev").decode()
        app.ice = ice
        app.connect(definition, agent, grants, args.agent_files)
        if server_name or stream_key:
            try:
                app.arm("env", server_name, stream_key)
            except ValueError:
                parser.error("Check SOUL2D_STREAM_SERVER and SOUL2D_STREAM_KEY")
        server = stack.enter_context(Server(("127.0.0.1", args.port), Handler))
        server.studio = app
        server.web = files
        server.assets = {k: (args.assets/k).read_bytes() for k in VISION} if args.assets else {}
        app.address = server.address = "127.0.0.1:" + str(server.server_port)
        app.shutdown = server.shutdown
        # Before anybody learns the address. nohup and a background shell ignore some of them on purpose.
        for name in ("SIGINT", "SIGTERM", "SIGHUP", "SIGBREAK"):
            number = getattr(signal, name, None)
            if number and signal.getsignal(number) != signal.SIG_IGN:
                signal.signal(number, lambda *_: app.stop(limit=SAVE_WAIT))
        url = "http://" + server.address + "/#desk=" + app.control
        if args.desk_file:
            write_desk(args.desk_file, (url + "\n").encode("ascii"))
            stack.callback(args.desk_file.unlink, missing_ok=True)
        elif not agent:
            print(url, flush=True)
        if agent:
            app.unregister = register(args.config_dir or config_dir(), app, server.server_port,
                                      ", ".join(path.name for path in args.models), url if args.headless else None)
            stack.callback(app.unregister)
            if args.headless:
                app.remote.opener = f"njc open studio --port {server.server_port}"
            print(f"http://{server.address}/mcp", file=sys.stderr, flush=True)

        def announce():
            if args.announce:
                # The launcher may be gone already. The show goes on.
                with contextlib.suppress(OSError):
                    os.write(1, json.dumps(dict(port=server.server_port, pid=os.getpid())).encode() + b"\n")

        def fatal(error):
            app.fatal = error
            app.stop()

        def client_left():
            if args.exit_with_client:
                app.stop()
            else:
                app.unreachable = True

        def watch_parent():
            # Leave the buffered stdin lock available to Python during a browser-initiated Quit.
            while data := os.read(sys.stdin.fileno(), 4096):
                # A host that ends asks for this, also when a person has paused the agent.
                if managed and data.strip() == b"end":
                    return app.stop(limit=SAVE_WAIT)
            client_left()

        def launch():
            browser = Browser(url + "&headless=1", "devices" in grants, path=args.browser,
                              sandbox=not (args.browser_no_sandbox or os.environ.get("SOUL2D_STUDIO_NO_SANDBOX") == "1"))
            browser.start()
            return browser

        if args.headless:
            app.unreachable = not args.mcp
            app.supervisor = stack.enter_context(contextlib.closing(Supervisor(
                launch, lambda: (app.remote.kind, app.remote.ages()["desk"]), app.browser_ended,
                lambda code, text: app.remote.event("desk", code, text), announce, fatal)))
            app.supervisor.thread.start()
        else:
            if not args.no_browser:
                webbrowser.open(url)
            announce()
        threading.Thread(target=app.watch, daemon=True).start()
        if args.mcp:
            threading.Thread(target=app.remote.serve, args=(client_left, initial), daemon=True).start()
        elif managed or args.exit_with_client:
            threading.Thread(target=watch_parent, daemon=True).start()
        server.serve_forever(.2)
    if app.fatal:
        sys.exit(app.remote.scrub(f"{app.fatal.code}: {app.fatal.message}"))


if __name__ == "__main__" and "__file__" in globals():
    main()
