"""Private MCP remote for a running Studio desk. Only the desk applies actions."""
from copy import deepcopy
import json
import os
import sys
import threading
import time

NAMED = {"expression": "expressions", "clip": "clips", "mix": "mixes"}
ACTIONS = [*NAMED, "stop", "away", "return", "heart", "confetti", *(f"cue{i}" for i in range(1, 17))]
SOURCES = ("idle", "demo", "external", "device", "pad", "clip", "remote")
MAX_LINE = 65536
TOOLS = [
    dict(name="studio_status", description="Check the connection and available actions for each actor in desk order.",
         inputSchema=dict(type="object", properties={}, additionalProperties=False)),
    dict(name="studio_play", description="Queue an action. Stop resets local playback and keeps remote input connected.",
         inputSchema=dict(type="object", required=["actor", "action"], additionalProperties=False, properties={
             "actor": dict(type="integer", enum=[1, 2]),
             "action": dict(type="string", enum=ACTIONS),
             "name": dict(type="string", minLength=1, maxLength=96,
                          description="Required only for expression, clip and mix. Use a name from studio_status."),
         })),
]


def valid_actor(actor):
    if (not isinstance(actor, dict) or actor.keys() != {"source", "away", "expression", *NAMED.values(), "playing"}
            or actor["source"] not in SOURCES or type(actor["away"]) is not bool):
        return False
    for field in (*NAMED.values(), "playing"):
        names = actor[field]
        if not isinstance(names, list) or len(names) > 64:
            return False
        for name in names:
            if (not isinstance(name, str) or not 1 <= len(name) <= 96 or not name.isprintable()
                    or "/" in name or "\\" in name):
                return False
    return actor["expression"] in actor["expressions"]


def allowed(args, actors):
    index, action = args.get("actor"), args.get("action")
    if type(index) is not int or not 1 <= index <= len(actors) or action not in ACTIONS:
        return False
    if action in NAMED:
        return args.keys() == {"actor", "action", "name"} and args["name"] in actors[index-1][NAMED[action]]
    return args.keys() == {"actor", "action"}


def error(code, message, request_id=None):
    return dict(jsonrpc="2.0", id=request_id, error=dict(code=code, message=message))


class Remote:
    def __init__(self, actor_count):
        if type(actor_count) is not int or actor_count not in (1, 2):
            raise ValueError("Expected one or two actors.")
        self.actor_count = actor_count
        self.lock = threading.Lock()
        self.state = self.updated = None
        self.pending = []

    def _expire(self, now):
        # Each poll drains the queue, so no queued action predates the last poll.
        if self.updated is not None and now - self.updated > 2:
            self.pending.clear()
            self.state = None

    def exchange(self, state):
        if (not isinstance(state, dict) or state.keys() != {"height", "record", "broadcast", "actors"}
                or type(state["height"]) is not int or state["height"] not in (540, 1080)
                or type(state["record"]) is not bool or type(state["broadcast"]) is not bool
                or not isinstance(state["actors"], list) or len(state["actors"]) != self.actor_count
                or not all(map(valid_actor, state["actors"]))):
            raise ValueError("Invalid Studio status.")
        snapshot = deepcopy(state)
        with self.lock:
            now = time.monotonic()
            self._expire(now)
            commands, self.pending = self.pending, []
            self.state, self.updated = snapshot, now
        return [args for args in commands if allowed(args, snapshot["actors"])]

    def _call(self, tool, args):
        with self.lock:
            now = time.monotonic()
            self._expire(now)
            if tool == "studio_status":
                if args != {}:
                    raise ValueError("studio_status takes no arguments.")
                age = None if self.updated is None else int((now - self.updated) * 1000)
                return dict(self.state or {"actors": []}, connected=self.state is not None, ageMs=age)
            if self.state is None:
                raise ValueError("Wait for the Studio desk to connect.")
            if not isinstance(args, dict) or not allowed(args, self.state["actors"]):
                raise ValueError("Use an actor, action and matching name from studio_status.")
            if len(self.pending) >= 16:
                raise ValueError("Studio action queue is full.")
            self.pending.append(args.copy())
            return {"queued": True}

    def request(self, req):
        if (not isinstance(req, dict) or req.get("jsonrpc") != "2.0" or not isinstance(req.get("method"), str)
                or ("id" in req and type(req["id"]) not in (str, int))):
            return error(-32600, "Invalid request.")
        if "id" not in req:
            return None
        method, params, ident = req["method"], req.get("params", {}), req["id"]
        if not isinstance(params, dict):
            return error(-32602, "Invalid parameters.", ident)
        if method == "initialize":
            result = dict(protocolVersion="2024-11-05", capabilities={"tools": {}},
                          serverInfo=dict(name="soul2d-studio", version="1.0"))
        elif method == "ping":
            result = {}
        elif method == "tools/list":
            result = {"tools": TOOLS}
        elif method == "tools/call":
            if params.get("name") not in ("studio_status", "studio_play"):
                return error(-32602, "Unknown Studio tool.", ident)
            try:
                data = self._call(params["name"], params.get("arguments", {}))
                text = json.dumps(data, ensure_ascii=False)
                result = dict(isError=False, structuredContent=data, content=[dict(type="text", text=text)])
            except ValueError as exc:
                result = dict(isError=True, content=[dict(type="text", text=str(exc))])
        else:
            return error(-32601, "Method not found.", ident)
        return dict(jsonrpc="2.0", id=ident, result=result)

    def serve(self, shutdown, initial=b""):
        # Use raw descriptors so a daemon blocked on a pipe cannot hold a buffered stream lock at exit.
        chunk, pending, oversized = initial, b"", False
        try:
            while True:
                lines = (pending + chunk).split(b"\n")
                pending = lines.pop()
                for line in lines:
                    if oversized or len(line) > MAX_LINE:
                        reply = error(-32700, "Request too large.")
                        oversized = False
                    elif line.strip():
                        try:
                            reply = self.request(json.loads(line.decode("utf-8")))
                        except (ValueError, RecursionError):
                            reply = error(-32700, "Invalid JSON.")
                    else:
                        continue
                    if reply is not None:
                        data = memoryview(json.dumps(reply).encode() + b"\n")
                        while data:
                            data = data[os.write(1, data):]
                if oversized or len(pending) > MAX_LINE:
                    oversized, pending = True, b""
                chunk = os.read(sys.stdin.fileno(), 8192)
                if not chunk:
                    break
        except OSError:
            pass
        finally:
            shutdown()
