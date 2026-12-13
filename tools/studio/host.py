"""Local presentation host. Only explicitly selected files are opened by the Rust core."""
import argparse
import contextlib
import hashlib
import http.server
import json
import math
import os
import queue
from pathlib import Path
import secrets
import subprocess
import sys
import threading
import time
import webbrowser

if __name__ == "__main__" and "__file__" in globals():
    sys.path.insert(0, str(Path(__file__).resolve().parent))
from signals import Receiver

WEB = ("index.html", "studio.css", "desk.js", "motion.js", "camera.js", "vision.js", "stage.js")
TYPES = {"html": "text/html; charset=utf-8", "js": "text/javascript", "mjs": "text/javascript",
         "css": "text/css", "wasm": "application/wasm", "task": "application/octet-stream"}
VISION = {"vision_bundle.mjs", "face_landmarker.task", "hand_landmarker.task", "pose_landmarker_lite.task"}
VISION.update("wasm/vision_wasm" + variant + "_internal." + ext
              for variant in ("", "_nosimd") for ext in ("js", "wasm"))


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


class Actor:
    def __init__(self, core, path):
        if path.suffix.lower() not in (".inx", ".inp") or not path.is_file():
            raise ValueError("Select a saved INX or INP file")
        self.proc = subprocess.Popen([core], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        try:
            opened = self.call("open", path=str(path.resolve()))
            model = opened["model"]
            params = list(parameters(model.get("param", [])))
            self.bounds = self.call("bounds")["bounds"]
            if self.bounds[2] <= self.bounds[0] or self.bounds[3] <= self.bounds[1]:
                raise ValueError("The model has no visible area")
            self.clips = {name: {"length": clip["length"], "dt": clip["timestep"]}
                          for name, clip in model.get("animations", {}).items()
                          if clip.get("length", 0) > 0 and clip.get("timestep", 0) > 0}
            self.playing = False
            controls = [dict(name=p.get("name", str(p["uuid"])), uuid=p["uuid"],
                             min=p.get("min", [0, 0]), max=p.get("max", [1, 1]),
                             defaults=p.get("defaults", [0, 0]), is_vec2=p.get("is_vec2", False)) for p in params]
            self.params = {str(p["uuid"]): p for p in controls}
            profile = hashlib.sha256(os.fsencode(path.resolve()) + json.dumps(controls).encode()).hexdigest()
            self.info = dict(name=path.name, profile=profile, clips=self.clips, params=controls)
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

    def call(self, op, **args):
        self.proc.stdin.write(json.dumps(dict(op=op, **args), allow_nan=False).encode() + b"\n")
        self.proc.stdin.flush()
        reply = json.loads(self.proc.stdout.readline())
        if not reply["succeeded"]:
            raise ValueError(reply.get("message", "Core refused the operation"))
        return reply["result"]

    def frame(self, request, size):
        clip = request.get("clip")
        values = {}
        if clip:
            length = self.clips[clip]["length"]
            frame = number(request["frame"], 0, length)
            self.call("animation.seek", name=clip, frame=frame, compact=True)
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
        return self.call("render", width=size, height=size, bounds=[x, y, x+side, y+side], **options)["png"]


class VirtualCamera:
    """Keep the most recent RGB frame. Optional device dependencies are loaded only on request."""
    def __init__(self, factory=None):
        if factory is None:
            import pyvirtualcam
            factory = pyvirtualcam.Camera
        import numpy as np
        self.device = factory(width=960, height=540, fps=30)
        self.blank = np.zeros((540, 960, 3), dtype=np.uint8)
        self.frame = (0, self.blank)
        self.closed = False
        self.error = None
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def run(self):
        try:
            while not self.closed:
                stamp, image = self.frame
                self.device.send(image if time.monotonic() - stamp < 3 else self.blank)
                self.device.sleep_until_next_frame()
        except Exception as error:
            self.error = str(error)
        finally:
            self.device.close()

    def send(self, data):
        import numpy as np
        if self.error:
            raise ValueError(self.error)
        self.frame = (time.monotonic(), np.frombuffer(data, dtype=np.uint8).reshape(540, 960, 4)[:, :, :3].copy())

    def close(self):
        self.closed = True
        self.thread.join(2)


class Studio:
    def __init__(self, actors, receiver=None, camera=None, replicas=()):
        self.actors = actors
        self.receiver = receiver
        self.camera = camera
        self.control = secrets.token_urlsafe(32)
        self.program = secrets.token_urlsafe(32)
        self.pool = queue.Queue()
        self.workers = 1 + len(replicas)
        for group in [actors, *replicas]:
            self.pool.put(group)
        self.ready = threading.Condition()
        self.issued = self.completed = 0
        self.latest = (0, 0, b"")

    def render(self, req):
        if len(req["actors"]) != len(self.actors):
            raise ValueError("Actor count")
        size = req["size"]
        if type(size) is not int or size not in (256, 384, 512, 704, 960):
            raise ValueError("Unknown size")
        background = req["background"]
        if background not in ("alpha", "green", "blue", "dark"):
            raise ValueError("Background")
        with self.ready:
            self.issued += 1
            ticket = self.issued
        group = self.pool.get()
        data = None
        try:
            layers = []
            for actor, command in zip(group, req["actors"]):
                effect = command.get("effect")
                if effect not in ("", "heart", "confetti", "away"):
                    raise ValueError("Effect")
                image = actor.frame(command, size) if effect != "away" else None
                layers.append(dict(image=image, effect=effect))
            data = json.dumps(dict(layers=layers, background=background)).encode()
            return data
        finally:
            self.pool.put(group)
            # A slow frame cannot overwrite a newer pose. Failed requests also retire.
            with self.ready:
                self.ready.wait_for(lambda: self.completed == ticket - 1)
                self.completed = ticket
                if data is not None:
                    self.latest = (ticket, time.monotonic(), data)
                self.ready.notify_all()


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, data=b"", status=200, mime="application/json"):
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Content-Security-Policy",
                         "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; img-src 'self' data:; "
                         "object-src 'none'; base-uri 'none'; frame-ancestors 'none'")
        self.end_headers()
        self.wfile.write(data)

    def allowed(self):
        return (self.headers.get("Host") == self.server.address
                and self.headers.get("Origin", "http://" + self.server.address) == "http://" + self.server.address)

    def do_GET(self):
        if not self.allowed():
            return self.reply(status=403)
        name = self.path[1:] or "index.html"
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
        try:
            limit = 960*540*4 if self.path == "/camera" else 65536
            n = int(self.headers.get("Content-Length", "0"))
            if not 0 <= n <= limit:
                return self.reply(status=413)
            body = self.rfile.read(n)
            if self.path == "/info":
                info = dict(actors=[a.info for a in app.actors], output=app.program, workers=app.workers,
                            vision=bool(self.server.assets), external=bool(app.receiver), camera=bool(app.camera))
                return self.reply(json.dumps(info).encode())
            if self.path == "/signals" and app.receiver:
                return self.reply(json.dumps(app.receiver.read()).encode())
            if self.path == "/render":
                return self.reply(app.render(json.loads(body)))
            if self.path == "/camera" and app.camera:
                app.camera.send(body)
                return self.reply(status=204)
            if self.path == "/view":
                with app.ready:
                    if body == str(app.latest[0]).encode():
                        app.ready.wait_for(lambda: body != str(app.latest[0]).encode(), timeout=.1)
                    seq, stamp, data = app.latest
                if time.monotonic()-stamp > 3:
                    return self.reply(status=205)
                if body == str(seq).encode():
                    return self.reply(status=204)
                return self.reply(str(seq).encode()+b"\n"+data, mime="text/plain")
            if self.path == "/quit":
                threading.Thread(target=self.server.shutdown, daemon=True).start()
                return self.reply(status=204)
            return self.reply(status=404)
        except (KeyError, ValueError, TypeError, IndexError, AttributeError, OverflowError, RecursionError) as error:
            return self.reply(json.dumps({"error": str(error)[:256]}).encode(), 400)
        except (BrokenPipeError, ConnectionResetError, TimeoutError):
            self.close_connection = True


class Server(http.server.ThreadingHTTPServer):
    # Join in-flight requests before ExitStack closes the renderer and devices.
    daemon_threads = False
    request_queue_size = 16

    def get_request(self):
        conn, addr = super().get_request()
        conn.settimeout(5)
        return conn, addr


def main(web=None, managed=False):
    parser = argparse.ArgumentParser(prog="Soul2D Studio", description=__doc__)
    parser.add_argument("models", type=Path, nargs="+")
    parser.add_argument("--core", type=Path, required=True)
    parser.add_argument("--assets", type=Path)
    parser.add_argument("--port", type=int, default=0)
    parser.add_argument("--workers", type=int, choices=range(1, 5), default=1)
    parser.add_argument("--osc-port", type=int)
    parser.add_argument("--virtual-camera", action="store_true")
    parser.add_argument("--no-browser", action="store_true")
    args = parser.parse_args()
    if len(args.models) > 2:
        parser.error("Select one or two performers")
    if args.workers > 1 and len(args.models) != 1:
        parser.error("Parallel frames require one performer")
    with contextlib.ExitStack() as stack:
        actors = [stack.enter_context(contextlib.closing(Actor(args.core.resolve(), p))) for p in args.models]
        receiver = stack.enter_context(contextlib.closing(Receiver(args.osc_port))) if args.osc_port else None
        camera = stack.enter_context(contextlib.closing(VirtualCamera())) if args.virtual_camera else None
        replicas = [[stack.enter_context(contextlib.closing(Actor(args.core.resolve(), args.models[0])))]
                    for _ in range(args.workers-1)]
        app = Studio(actors, receiver, camera, replicas)
        server = stack.enter_context(Server(("127.0.0.1", args.port), Handler))
        server.studio = app
        server.web = web or {k: Path(__file__).with_name(k).read_bytes() for k in WEB}
        server.assets = {k: (args.assets/k).read_bytes() for k in VISION} if args.assets else {}
        server.address = "127.0.0.1:" + str(server.server_port)
        url = "http://" + server.address + "/#desk=" + app.control
        print(url, flush=True)
        if not args.no_browser:
            webbrowser.open(url)
        if managed:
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
