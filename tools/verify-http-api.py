#!/usr/bin/env python3
"""Drive the HTTP API of soul2d-core as a client would: routes, statuses, events, limits and the end of the host.

Usage: python3 -I tools/verify-http-api.py [--core out/rust/debug/soul2d-core]
Uses the standard library and a private config directory. Takes about 12 seconds, the time of one request timeout.
"""

import argparse
import concurrent.futures
import contextlib
import http.client
import json
import os
import socket
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CALLS = 100


class Host:
    def __init__(self, core, config):
        environment = {name: value for name, value in os.environ.items() if name != "SOUL2D_MCP_BEARER"}
        self.child = subprocess.Popen([str(core), "--mcp-port", "0"], stdin=subprocess.DEVNULL, stderr=subprocess.PIPE,
                                      text=True, env=environment | {"INOCHI_CONFIG_PATH": str(config)})
        address = self.child.stderr.readline().strip()
        assert address.startswith("headless MCP host listening on http://"), address
        self.port = int(address.rsplit(":", 1)[1].split("/")[0])
        self.token_file = Path(self.child.stderr.readline().strip().removeprefix("bearer token written to "))
        self.record_file = self.token_file.with_suffix(".json")
        self.token = self.token_file.read_text().splitlines()[1]

    def connection(self):
        return http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)

    def send(self, connection, method, path, body=None, **headers):
        """One request; the status, the headers and the body."""
        connection.request(method, path, body if body is None or isinstance(body, (bytes, str)) else json.dumps(body),
                           {"Authorization": f"Bearer {self.token}"} | {k.replace("_", "-"): v for k, v in headers.items()})
        reply = connection.getresponse()
        return reply.status, reply.headers, reply.read()

    def once(self, method, path, body=None, **headers):
        with contextlib.closing(self.connection()) as connection:
            return self.send(connection, method, path, body, **headers)

    def call(self, tool, **arguments):
        status, _, body = self.once("POST", f"/api/{tool}", arguments)
        reply = json.loads(body)
        assert status == 200 and reply["ok"] is True, (tool, status, reply)
        return reply["result"]

    def raw(self, data):
        """Bytes on a fresh socket; all bytes that come back until the host closes it."""
        with socket.create_connection(("127.0.0.1", self.port), timeout=30) as peer:
            peer.sendall(data)
            reply = b""
            while chunk := peer.recv(65536):
                reply += chunk
        return int(reply.split(b" ", 2)[1]), None, reply.split(b"\r\n\r\n", 1)[1]


def statuses(host):
    """Every refusal that a client can cause, with its status and code."""
    long_head = {"X_Long": "x" * 20000}
    cases = [
        (400, "bad_request", host.once("POST", "/api/undo", "{")),
        (400, "invalid_argument", host.once("POST", "/api/wait_for_change", {"timeoutMs": -1})),
        (400, "unsupported_protocol", host.once("POST", "/mcp", {}, MCP_Protocol_Version="1999-01-01")),
        (401, "unauthorized", host.once("GET", "/api", Authorization="Bearer wrong")),
        (403, "forbidden_origin", host.once("GET", "/health", Origin="http://evil.example")),
        (403, "forbidden_origin", host.once("GET", "/openapi.json", Host="evil.example")),
        (404, "not_found", host.once("GET", "/events")),
        (404, "unknown_tool", host.once("POST", "/api/no_such_tool", {})),
        (405, "method_not_allowed", host.once("GET", "/mcp")),
        (409, "revision_conflict", host.once("POST", "/api/node_rename", {"id": 1, "name": "x", "expectedRevision": 999})),
        (409, "unsaved_changes", host.once("POST", "/api/new", {})),
        (411, "length_required", host.raw(f"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {host.token}"
                                          "\r\n\r\n".encode())),
        (413, "too_large", host.once("POST", "/api/undo", b" " * (9 << 20))),
        (422, "operation_failed", host.once("POST", "/api/open", {"path": "/no/such/file.inx", "discardUnsaved": True,
                                                                  "expectedRevision": host.call("history_summary")["revision"]})),
        (431, "headers_too_large", host.once("GET", "/api", **long_head)),
        (501, "needs_editor", host.once("POST", "/api/editor_quit", {})),
        (503, "studio_offline", host.once("POST", "/api/studio_status", {})),
    ]
    for status, code, (seen, _, body) in cases:
        reply = json.loads(body)
        assert seen == status and reply["ok"] is False and reply["error"]["code"] == code, (status, code, seen, reply)
    return len(cases)


def events(host):
    """Reads two events, reconnects after the first and gets the second again."""
    def follow(last=None):
        connection = host.connection()
        connection.request("GET", "/api/events", headers={"Authorization": f"Bearer {host.token}"}
                           | ({"Last-Event-ID": last} if last else {}))
        reply = connection.getresponse()
        assert reply.status == 200 and reply.headers["Content-Type"] == "text/event-stream"
        return connection, reply

    def event(stream):
        fields = {}
        while (line := stream.readline().decode().rstrip("\n")) or not fields:
            if line and not line.startswith(":"):
                name, _, value = line.partition(": ")
                fields[name] = value
        return fields

    connection, stream = follow()
    host.call("parameter_create", dimensions=1, name="First")
    host.call("parameter_create", dimensions=1, name="Second")
    first, second = event(stream), event(stream)
    connection.close()
    assert first["event"] == second["event"] == "document", (first, second)
    connection, stream = follow(first["id"])
    assert event(stream) == second
    connection.close()


def crowd(host):
    """Calls beside a silent peer, a stalled one and one that does not read its reply; milliseconds per call."""
    with contextlib.ExitStack() as peers:
        silent, stalled, slow = (peers.enter_context(socket.create_connection(("127.0.0.1", host.port))) for _ in range(3))
        stalled.sendall(b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\n")
        listing = (f"GET /openapi.json HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {host.token}\r\n\r\n").encode()
        slow.sendall(listing * 30)
        connection = host.connection()
        times = []
        for _ in range(CALLS):
            started = time.perf_counter()
            status, _, _ = host.send(connection, "POST", "/api/history_summary", {})
            times.append((time.perf_counter() - started) * 1000)
            assert status == 200
        connection.close()
        assert max(times) < 1000, max(times)
        # The host tells the stalled peer after ten seconds.
        stalled.settimeout(20)
        assert stalled.recv(65536).startswith(b"HTTP/1.1 408 "), "408"
        del silent
    return statistics.median(times), max(times)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--core", type=Path, default=ROOT / "out/rust/debug/soul2d-core")
    core = parser.parse_args().core.resolve()
    with tempfile.TemporaryDirectory(prefix="soul2d-http-api-") as config:
        host = Host(core, config)
        try:
            health = json.loads(host.once("GET", "/health", Authorization="")[2])
            assert health["service"] == "soul2d" and health["kind"] == "core" and health["pid"] == host.child.pid, health
            record = json.loads(host.record_file.read_text())
            assert record["pid"] == host.child.pid and record["auth"] == "token-file", record
            tools = json.loads(host.once("GET", "/api")[2])["result"]["tools"]
            paths = json.loads(host.once("GET", "/openapi.json")[2])["paths"]
            assert set(paths) == {"/api/" + tool["name"] for tool in tools}
            events(host)
            print(f"statuses: {statuses(host)} refusals have their code")
            with concurrent.futures.ThreadPoolExecutor() as pool:
                seq = host.call("wait_for_change", timeoutMs=0)["seq"]
                waits = [pool.submit(host.call, "wait_for_change", sinceSeq=seq, timeoutMs=20000) for _ in range(8)]
                host.call("parameter_create", dimensions=1, name="Third")
                assert all(wait.result()["events"][0]["type"] == "document" for wait in waits)
            median, slowest = crowd(host)
            print(f"{CALLS} calls beside three bad peers: median {median:.1f} ms, slowest {slowest:.1f} ms")
            revision = host.call("history_summary")["revision"]
            assert host.call("host_shutdown", discardUnsaved=True, expectedRevision=revision)["closing"] is True
            assert host.child.wait(timeout=20) == 0
            assert not host.token_file.exists() and not host.record_file.exists()
        finally:
            host.child.kill()
            host.child.wait()
    print("PASS HTTP API")


if __name__ == "__main__":
    main()
