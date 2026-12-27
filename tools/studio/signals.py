"""Small receive-only loopback bridge for local tracker and event applications."""
from collections import deque
import json
import math
import socket
import struct
import threading
import time

CHANNELS = set("""
yaw pitch roll gazeX gazeY eyeL eyeR browL browR mouth smile bodyX bodyY bodyZ
mouthWidth mouthRound mouthLeft mouthRight cheek hairLeft hairRight cloth vowelA vowelI vowelU vowelE vowelO
handL handR handLX handLY handRX handRY breath hair1 hair2
leanX leanY hipX hipZ
""".split())
CHANNELS.update(name+side for side in "LR"
                for name in ("shoulder", "arm", "elbow", "wrist", "thumb", "index", "middle", "ring", "little", "pinch"))
CHANNELS.update(("handLVisible", "handRVisible"))
# The desk subtracts the neutral pose from these and limits the result to 1. For an angle, 3 is 90 degrees.
WIDE = {"yaw", "pitch", "roll", "gazeX", "gazeY", "bodyX", "bodyY", "bodyZ"}
ACTIONS = {"neutral", "smile", "surprise", "sad", "wink", "away", "heart", "confetti"}
ACTIONS.update(f"cue{i}" for i in range(1, 17))
BLENDS = {
    "blink_l": ("eyeL", -1), "blink_r": ("eyeR", -1),
    "eyeblinkleft": ("eyeL", -1), "eyeblinkright": ("eyeR", -1),
    # The opening of each vowel is the one in visemes.js.
    "a": ("mouth", 1), "i": ("mouth", .34), "u": ("mouth", .31), "e": ("mouth", .63), "o": ("mouth", .74),
    "jawopen": ("mouth", 1), "joy": ("smile", 1),
    "happy": ("smile", 1), "mouthsmileleft": ("smile", 1), "mouthsmileright": ("smile", 1),
    "browouterupleft": ("browL", 1), "browouterupright": ("browR", 1),
}


def channel(name, value):
    if type(value) not in (int, float) or not math.isfinite(value):
        raise ValueError("Invalid signal")
    if name in CHANNELS:
        limit = 3 if name in WIDE else 1
        return {name: max(-limit, min(limit, value))}
    name = name.lower()
    if name == "blink":
        return {"eyeL": 1 - value, "eyeR": 1 - value}
    if name in BLENDS:
        key, scale = BLENDS[name]
        return {key: 1 - value if scale == -1 else value*scale}
    return {}


def strongest(key, values):
    """Join the aliases of one channel. A sender may report the ones it does not use as 0."""
    return min(values) if key in ("eyeL", "eyeR") else max(values)


def osc_string(data, pos):
    end = data.index(b"\0", pos)
    return data[pos:end].decode("utf-8"), (end + 4) & ~3


def rotation(name, quaternion):
    scale = math.hypot(*quaternion)
    if not math.isfinite(scale) or scale < 1e-6:
        raise ValueError("Invalid bone rotation")
    x, y, z, w = (v/scale for v in quaternion)
    # Unity's axes, avatar facing +Z: +X nods down, +Y turns to picture left, +Z leans to picture right.
    angles = (
        -math.asin(max(-1, min(1, 2*(w*y-z*x)))),
        -math.atan2(2*(w*x+y*z), 1-2*(x*x+y*y)),
        math.atan2(2*(w*z+x*y), 1-2*(y*y+z*z)),
    )
    keys = ("yaw", "pitch", "roll") if name == "Head" else ("bodyX", "bodyY", "bodyZ")
    return {key: max(-3, min(3, math.degrees(value)/30)) for key, value in zip(keys, angles)}


def osc(data, depth=0):
    if depth > 3:
        raise ValueError("Bundle nesting")
    if data.startswith(b"#bundle\0"):
        pos = 16
        while pos < len(data):
            n, = struct.unpack_from(">I", data, pos)
            pos += 4
            if not n or pos + n > len(data):
                raise ValueError("Bundle length")
            yield from osc(data[pos:pos+n], depth+1)
            pos += n
        return
    address, pos = osc_string(data, 0)
    tags, pos = osc_string(data, pos)
    if address == "/VMC/Ext/Blend/Val" and tags == ",sf":
        name, pos = osc_string(data, pos)
        yield 0, channel(name, struct.unpack_from(">f", data, pos)[0]), None, name.lower()
    elif address == "/VMC/Ext/Bone/Pos" and tags == ",sfffffff":
        name, pos = osc_string(data, pos)
        if name in ("Head", "Chest"):
            yield 0, rotation(name, struct.unpack_from(">ffff", data, pos+12)), None, ""
    elif address.startswith("/studio/") and tags in (",f", ",i"):
        name = address[8:]
        index = 0
        if name.startswith(("0/", "1/")):
            index, name = int(name[0]), name[2:]
        value, = struct.unpack_from(">" + tags[1], data, pos)
        yield index, channel(name, value), name if name in ACTIONS and value > 0 else None, ""


def parse(data):
    """Yield the actor, its values, an action and the VMC expression that the values come from."""
    if data.startswith((b"/", b"#")):
        yield from osc(data)
        return
    obj = json.loads(data)
    if not isinstance(obj, dict) or not isinstance(obj.get("values", {}), dict):
        raise ValueError("Expected object")
    index = obj.get("actor", 0)
    if type(index) is not int or index not in (0, 1):
        raise ValueError("Actor index")
    values = {}
    for key, value in obj.get("values", {}).items():
        for name, amount in channel(key, value).items():
            values[name] = strongest(name, (values.get(name, amount), amount))
    action = obj.get("action")
    yield index, values, action if action in ACTIONS else None, ""


class Receiver:
    def __init__(self, port):
        self.socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.socket.bind(("127.0.0.1", port))
        self.socket.settimeout(.25)
        self.lock = threading.Lock()
        self.values = [{}, {}]
        self.actions = [deque(maxlen=16), deque(maxlen=16)]
        self.closed = False
        threading.Thread(target=self.listen, daemon=True).start()

    def listen(self):
        while not self.closed:
            try:
                events = list(parse(self.socket.recv(65535)))  # VSeeFace sends over 10 KB in one packet.
                now = time.monotonic()
                with self.lock:
                    for index, values, action, source in events:
                        for key, value in values.items():
                            self.values[index].setdefault(key, {})[source] = value, now
                        if action:
                            self.actions[index].append((action, now))
            except (ValueError, TypeError, RecursionError, OverflowError, struct.error, TimeoutError):
                continue
            except OSError:
                return

    def read(self):
        now = time.monotonic()
        with self.lock:
            result = []
            for values, events in zip(self.values, self.actions):
                fresh = {}
                for key, sources in values.items():
                    if recent := [v for v, stamp in sources.values() if now - stamp < .45]:
                        fresh[key] = strongest(key, recent)
                while events and now - events[0][1] >= 1:
                    events.popleft()
                action = events.popleft()[0] if events else None
                result.append(dict(values=fresh, action=action))
            return result

    def close(self):
        self.closed = True
        self.socket.close()
