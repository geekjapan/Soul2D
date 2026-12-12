#!/usr/bin/env python3
"""Connect an already running local agent to one test ACP session on Unix.

Launch with --serve /private/dir/turn.sock as the ACP command. The caller must
own the directory (mode 0700). An operator sends one JSON object per connection
through --connect. {} reads the current prompt. Copy its turn into each request
with method and params, or use {"turn": ..., "done": "..."} to answer. This
transport contains no task scripts, model, file tools or approval responder.
Only use it with a trusted local account and isolated test projects.
"""
import argparse
import contextlib
import http.client
import json
import os
import secrets
import socket
import sys
import threading
from pathlib import Path
from urllib.parse import urlsplit

LIMIT = 8 * 1024 * 1024
ALLOWED = {"tools/list", "tools/call", "resources/list", "resources/read", "resources/templates/list"}


def offer(params):
    servers = [s for s in params["mcpServers"] if s["type"] == "http"]
    if len(servers) != 1:
        raise ValueError("expected one server")
    server = servers[0]
    address = urlsplit(server["url"])
    if (address.scheme != "http" or address.hostname not in ("127.0.0.1", "::1") or not address.port
            or address.path != "/mcp" or address.username or address.password or address.query or address.fragment):
        raise ValueError("expected a local MCP endpoint")
    auth, = [h["value"] for h in server["headers"] if h["name"].lower() == "authorization"]
    if not auth.startswith("Bearer ") or len(auth.split()) != 2:
        raise ValueError("expected an authenticated server")
    return address.hostname, address.port, auth


def dispatch(endpoint, method, params, number):
    host, port, auth = endpoint
    data = json.dumps({"jsonrpc": "2.0", "id": number, "method": method, "params": params}).encode()
    with contextlib.closing(http.client.HTTPConnection(host, port, timeout=140)) as client:
        client.request("POST", "/mcp", data, {"Content-Type": "application/json", "Authorization": auth})
        reply = client.getresponse()
        if reply.status != 200:
            raise ValueError("MCP transport failure")
        result = json.load(reply)
        if result.get("id") != number:
            raise ValueError("unexpected reply")
        return result


class Session:
    def __init__(self, events=None):
        self.events = events
        self.lock = threading.Lock()
        self.id = secrets.token_hex(16)
        self.endpoint = self.prompt = None
        self.count = 0

    def send(self, **message):
        print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)
        if self.events:
            entry = message.get("params", {}) if "method" in message else message.get("result", {})
            if "update" in entry or "stopReason" in entry:
                print(json.dumps(entry), file=self.events, flush=True)

    def update(self, kind, **update):
        self.send(method="session/update", params={"sessionId": self.id,
                                                  "update": {"sessionUpdate": kind, **update}})

    def acp(self, msg):
        with self.lock:
            method, params, request = msg.get("method"), msg.get("params", {}), msg.get("id")
            if method == "initialize":
                self.send(id=request, result={"protocolVersion": 1, "authMethods": [],
                          "agentInfo": {"name": "local-operator", "version": "1"},
                          "agentCapabilities": {"loadSession": False, "mcpCapabilities": {"http": True}}})
            elif method == "ping":
                self.send(id=request, result={})
            elif method == "session/new" and self.endpoint is None:
                try:
                    self.endpoint = offer(params)
                except (KeyError, ValueError, TypeError, AttributeError):
                    self.send(id=request, error={"code": -32602, "message": "invalid local MCP offer"})
                    return
                self.send(id=request, result={"sessionId": self.id})
            elif method == "session/prompt" and params.get("sessionId") == self.id and not self.prompt and self.endpoint:
                self.prompt = {"turn": secrets.token_hex(16), "prompt": params["prompt"], "request": request}
            elif method == "session/cancel" and params.get("sessionId") == self.id and self.prompt:
                self.send(id=self.prompt["request"], result={"stopReason": "cancelled"})
                self.prompt = None
            elif request is not None:
                self.send(id=request, error={"code": -32601, "message": "unavailable request"})

    def operator(self, msg):
        with self.lock:
            if msg == {}:
                return self.prompt or {"turn": None}
            if not self.prompt or msg.get("turn") != self.prompt["turn"]:
                return {"error": "inactive turn"}
            if isinstance(msg.get("done"), str):
                self.update("agent_message_chunk", content={"type": "text", "text": msg["done"]})
                self.send(id=self.prompt["request"], result={"stopReason": "end_turn"})
                self.prompt = None
                return {"ok": True}
            method, params = msg.get("method"), msg.get("params", {})
            if method not in ALLOWED or not isinstance(params, dict):
                return {"error": "unsupported request"}
            self.count += 1
            number = self.count
            title = params.get("name") if method == "tools/call" else method
            if not isinstance(title, str) or not title:
                return {"error": "no tool name"}
            self.update("tool_call", toolCallId=str(number), title="mcp__soul2d__" + title, status="in_progress")
        # Keep cancellation responsive while the host is waiting for a decision.
        try:
            reply = dispatch(self.endpoint, method, params, number)
        except (OSError, ValueError, http.client.HTTPException):
            reply = {"error": "local MCP request failed"}
        with self.lock:
            if not self.prompt or msg["turn"] != self.prompt["turn"]:
                return {"error": "turn ended"}
            failed = "error" in reply or reply.get("result", {}).get("isError")
            content = [{"type": "content", "content": {"type": "text", "text": "Host refused the call"}}] if failed else []
            self.update("tool_call_update", toolCallId=str(number), status="failed" if failed else "completed",
                        content=content)
            return reply


def listen(server, session):
    while True:
        conn, _ = server.accept()
        with conn, contextlib.suppress(OSError):
            conn.settimeout(150)
            try:
                with conn.makefile("rb") as stream:
                    line = stream.readline(LIMIT + 1)
                if len(line) > LIMIT or not isinstance(msg := json.loads(line), dict):
                    raise ValueError()
                response = session.operator(msg)
            except (TypeError, ValueError):
                response = {"error": "invalid request"}
            conn.sendall(json.dumps(response).encode() + b"\n")


def serve(path, events):
    session = Session(events)
    with socket.socket(socket.AF_UNIX) as server:
        server.bind(str(path))
        try:
            server.listen(1)
            threading.Thread(target=listen, args=(server, session), daemon=True).start()
            for line in sys.stdin:
                session.acp(json.loads(line))
        finally:
            path.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--serve", type=Path)
    group.add_argument("--connect", type=Path)
    parser.add_argument("--events", type=Path, help="write ACP updates and stop reasons to a new test log")
    args = parser.parse_args()
    path = args.serve or args.connect
    if os.name != "posix" or not path.is_absolute():
        parser.error("an absolute Unix socket path is required")
    parent = path.parent.stat()
    if path.parent.is_symlink() or parent.st_uid != os.getuid() or parent.st_mode & 0o077:
        parser.error("use a private directory owned by this user")
    if args.serve:
        with args.events.open("x") if args.events else contextlib.nullcontext() as events:
            serve(path, events)
    else:
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(155)
            client.connect(str(path))
            client.sendall(json.dumps(json.load(sys.stdin)).encode() + b"\n")
            with client.makefile("rb") as stream:
                sys.stdout.buffer.write(stream.readline())


if __name__ == "__main__":
    main()
