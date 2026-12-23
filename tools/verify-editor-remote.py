#!/usr/bin/env python3
"""Drive a real editor window as a remote client: how it is found, how fast it answers, dialogs, drafts, unsaved
changes, autosaves, stdio, and the flags of the command line.

Usage: xvfb-run -a python3 -I tools/verify-editor-remote.py [--editor out/rust/debug/soul2d-editor]
Needs a display with OpenGL, Chromium, and xdotool for the keys that open a dialog. Uses the standard library and private config
directories. The CAN3 deletion dialog needs clicks in a tree and is covered by the unit tests of `editor_ui.rs`.
"""

import argparse
import contextlib
import ctypes
import http.client
import json
import os
import signal
import socket
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CALLS = 100
LIMIT_MS = 50  # A slow computer takes 24. A window that only looks for calls ten times a second takes 85.


def wait(what, check, seconds=20):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        found = check()
        if found:
            return found
        time.sleep(0.05)
    raise AssertionError(f"no {what} within {seconds} s")


def environment(config, **more):
    return {name: value for name, value in os.environ.items() if name != "SOUL2D_MCP_BEARER"} \
        | {"INOCHI_CONFIG_PATH": str(config), "GTK_USE_PORTAL": "0"} | more


class ClientMessage(ctypes.Structure):
    _fields_ = [("type", ctypes.c_int), ("serial", ctypes.c_ulong), ("send_event", ctypes.c_int), ("display", ctypes.c_void_p),
                ("window", ctypes.c_ulong), ("message_type", ctypes.c_ulong), ("format", ctypes.c_int),
                ("data", ctypes.c_long * 5), ("rest", ctypes.c_long * 24)]


def ask_to_close(window):
    """What the close button of a window manager sends; Xvfb has no window manager."""
    x11 = ctypes.CDLL("libX11.so.6")
    x11.XOpenDisplay.restype = ctypes.c_void_p
    x11.XInternAtom.restype = ctypes.c_ulong
    display = ctypes.c_void_p(x11.XOpenDisplay(None))
    protocols, delete = (x11.XInternAtom(display, name, False) for name in (b"WM_PROTOCOLS", b"WM_DELETE_WINDOW"))
    message = ClientMessage(type=33, window=window, message_type=protocols, format=32, data=(delete, 0, 0, 0, 0))
    x11.XSendEvent(display, ctypes.c_ulong(window), False, ctypes.c_long(0), ctypes.byref(message))
    x11.XCloseDisplay(display)


class Editor:
    """An editor of its own, found through the files it writes."""

    def __init__(self, editor, config, *arguments, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, **more):
        self.log = open(config / "editor.log", "ab")
        self.child = subprocess.Popen([str(editor), "--mcp-port", "0", *map(str, arguments)], stdin=stdin, stdout=stdout,
                                      stderr=self.log, env=environment(config, **more))
        self.config = config
        self.record_file = wait("host file", self.find)
        self.record = json.loads(self.record_file.read_text())
        self.port = int(self.record["url"].rsplit(":", 1)[1].split("/")[0])
        self.token_file = self.record_file.with_suffix(".token")
        self.token = more.get("SOUL2D_MCP_BEARER") or self.token_file.read_text().splitlines()[1]
        self.http = http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)

    def find(self):
        assert self.child.poll() is None, f"the editor ended: {(self.config / 'editor.log').read_text()[-2000:]}"
        for path in self.config.glob("mcp-*.json"):
            if json.loads(path.read_text())["pid"] == self.child.pid:
                return path
        return None

    def rpc(self, method, params):
        message = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
        self.http.request("POST", "/mcp", message, {"Authorization": f"Bearer {self.token}", "Content-Type": "application/json"})
        return json.loads(self.http.getresponse().read())["result"]

    def tool(self, tool, /, **arguments):
        result = self.rpc("tools/call", {"name": tool, "arguments": arguments})
        assert not result["isError"], (tool, result)
        return result.get("structuredContent")

    def refused(self, tool, /, **arguments):
        result = self.rpc("tools/call", {"name": tool, "arguments": arguments})
        assert result["isError"], (tool, result)
        return result["structuredContent"]["error"]

    def state(self, *include):
        return self.tool("editor_state", include=list(include))

    def revision(self):
        return self.state("document")["document"]["revision"]

    def dialog(self, kind):
        def shown():
            dialog = self.state()["dialog"]
            return dialog if dialog and dialog["kind"] == kind else None
        return wait(f"{kind} dialog", shown)

    def window(self):
        return subprocess.run(["xdotool", "search", "--onlyvisible", "--pid", str(self.child.pid)], check=True,
                              capture_output=True, text=True).stdout.split()[-1]

    def key(self, keys):
        subprocess.run(["xdotool", "windowfocus", "--sync", self.window()], check=True)
        subprocess.run(["xdotool", "key", keys], check=True)

    def answer(self, dialog, answer, **more):
        return self.tool("editor_dialog_answer", expectedDialogIdentity=dialog["identity"], answer=answer, **more)

    def ended(self):
        return self.child.wait(20)

    def close(self):
        if self.child.poll() is None:
            self.child.kill()
            self.child.wait()
        self.http.close()
        self.log.close()


@contextlib.contextmanager
def running(*arguments, **more):
    editor = Editor(*arguments, **more)
    try:
        yield editor
    finally:
        editor.close()


def found_and_fast(editor, config):
    """The files name the host, the token is needed, and an idle window answers at once."""
    record, state = editor.record, editor.state("mcp")
    assert record["kind"] == "editor" and record["auth"] == "token-file", record
    assert editor.token_file.stat().st_mode & 0o777 == 0o600
    assert state["mcp"] == {"running": True, "url": record["url"], "auth": "token-file", "error": None,
                            "hostFile": str(editor.record_file)}, state["mcp"]
    assert editor.token not in json.dumps(editor.state("mcp", "windows", "agent"))
    anonymous = http.client.HTTPConnection("127.0.0.1", editor.port, timeout=10)
    anonymous.request("POST", "/mcp", "{}", {"Content-Type": "application/json"})
    assert anonymous.getresponse().status == 401
    time.sleep(1)
    took = []
    for _ in range(CALLS):
        started = time.perf_counter()
        editor.tool("history_summary")
        took.append((time.perf_counter() - started) * 1000)
    median, high = statistics.median(took), statistics.quantiles(took, n=20)[-1]
    print(f"history_summary: p50 {median:.1f} ms, p95 {high:.1f} ms over {CALLS} calls")
    assert median <= LIMIT_MS
    performance = editor.state("performance")["performance"]
    assert performance["frameMs"] > 0 and performance["fps"] > 0, performance
    assert editor.tool("editor_coding_agent_read")["items"] == []


def browse(editor, command):
    """Runs a native command through the Command Browser, which a client can work without the keyboard."""
    def step(tool, **arguments):
        view = wait("Browser", lambda: (state := editor.state("windows"))["commandBrowserView"]["catalogue"] == "ready" and state)
        editor.tool(tool, expectedViewIdentity=view["commandBrowserView"]["identity"], expectedRevision=editor.revision(), **arguments)
        wait("Browser operation", lambda: editor.state("windows")["commandBrowserOperation"]["state"] not in ("waiting_for_reply", "idle"))

    editor.tool("editor_command_browser_set", open=True)
    step("editor_command_browser_edit", action="select", id=command)
    step("editor_command_browser_run_view", id=command)


def dialogs(editor, config):
    """The keys open a dialog; the client reads it, is refused meanwhile, and answers it."""
    project = config / "face.inx"
    editor.tool("node_create", className="Node", parents=[1], name="Kept")
    error = editor.refused("open", path=str(project))
    assert error["code"] == "unsaved_changes" and error["details"]["revision"] == editor.revision(), error

    editor.key("ctrl+n")
    dialog = editor.dialog("unsaved")
    error = editor.refused("new")
    assert error["code"] == "dialog_open" and error["details"]["dialog"] == dialog, error
    assert editor.refused("editor_dialog_answer", expectedDialogIdentity="unsaved:0", answer="cancel")["code"] == "identity_conflict"
    assert editor.answer(dialog, "cancel") == {"answered": True, "dialog": None}
    editor.key("ctrl+n")
    again = editor.dialog("unsaved")
    assert again["identity"] != dialog["identity"]
    editor.answer(again, "save", path=str(project))
    assert project.is_file() and editor.state("document")["document"]["modified"] is False

    browse(editor, "FileCommand.ShowOpenFileDialog")
    prompt = editor.dialog("path")
    assert prompt["purpose"] == "open" and prompt["answers"] == ["accept", "cancel"], prompt
    assert editor.refused("editor_dialog_answer", expectedDialogIdentity=prompt["identity"], answer="accept")["code"] == "invalid_argument"
    editor.answer(prompt, "accept", path=str(project))
    wait("title in the host file", lambda: json.loads(editor.record_file.read_text())["title"] == project.name)
    recent = editor.state("windows")["recentProjects"]
    assert recent[0] == {"path": str(project), "exists": True}, recent


def system_chooser(binary, config):
    """While a person has the file chooser of the system open, a client is answered and told so."""
    chosen, project = config / "chosen", config / "face.inx"
    zenity = config / "bin/zenity"
    zenity.parent.mkdir()
    zenity.write_text(f'#!/bin/sh\nwhile [ ! -e "{chosen}" ]; do sleep 0.05; done\necho "{project}"\n')
    zenity.chmod(0o755)
    # Without a session bus the chooser is the zenity of PATH.
    with running(binary, config, PATH=f"{zenity.parent}:{os.environ['PATH']}", DBUS_SESSION_BUS_ADDRESS="unix:path=/nonexistent") as editor:
        browse(editor, "FileCommand.ShowOpenFileDialog")
        editor.dialog("path")
        editor.key("Tab")
        editor.key("space")
        chooser = editor.dialog("system")
        assert chooser["answers"] == [], chooser
        assert editor.refused("editor_dialog_answer", expectedDialogIdentity=chooser["identity"], answer="cancel")["code"] == "person_only"
        chosen.touch()
        editor.dialog("path")
        editor.key("Tab")
        editor.key("space")
        wait("chosen document", lambda: editor.state("document")["document"]["path"] == str(project))


def drafts(editor, config):
    """An open draft holds up a save, is named in the refusal, and is resolved by the client that asks for it."""
    def flip(tool, **arguments):
        view = editor.state("drafts")["flipPairingView"]["identity"]
        editor.tool(tool, expectedRevision=editor.revision(), expectedViewIdentity=view, **arguments)

    def flip_draft():
        return next((draft for draft in editor.state("drafts")["drafts"] if draft["panel"] == "windows" and draft["dirty"]), None)

    first, second = (editor.tool("node_create", className="Node", parents=[1], name=name)["created"][0]["uuid"] for name in ("Left", "Right"))
    for action in ("discard", "apply"):
        target = config / f"{action}.inx"
        flip("editor_flip_pairing_open")
        wait("flip window", lambda: editor.state("drafts")["flipPairingOperation"]["state"] == "opened")
        for step in ({"action": "pick", "uuid": first}, {"action": "add"}):
            flip("editor_flip_pairing_edit", **step)
            wait("flip edit", lambda: editor.state("drafts")["flipPairingOperation"]["state"] == "applied")
        draft = wait("flip draft", flip_draft)
        for tool, arguments in (("save", {"path": str(target)}), ("editor_quit", {})):
            error = editor.refused(tool, **arguments)
            assert error["code"] == "draft_open", error
            assert [draft] == [open_ for open_ in error["details"]["drafts"] if open_["dirty"]], error
        assert not target.exists()
        named = {"panel": draft["panel"], "action": action}
        assert editor.refused("editor_draft_resolve", expectedIdentity="windows:0", **named)["code"] == "identity_conflict"
        assert editor.tool("editor_draft_resolve", expectedIdentity=draft["identity"], **named)["drafts"] == []
        editor.tool("save", path=str(target))
        assert target.is_file()
    editor.tool("node_delete", nodes=[first, second])


def window_set(editor):
    """What has no tool of its own: Settings and its pages, the node tree, and an edit mode with its options."""
    wanted = {"settingsPage": "files", "nodeTree": {"filter": "", "follow": True}, "formEdit": False}
    answer = editor.tool("editor_window_set", **wanted)
    assert answer["settings"] == {"open": True, "page": "files"} and answer["nodeTree"]["follow"] is True, answer
    editor.tool("editor_window_set", settings="closed")
    assert editor.state("windows")["windows"]["settings"] == {"open": False, "page": None}
    grid = editor.tool("node_create", className="GridDeformer", parents=[1], name="Grid")["created"][0]["uuid"]
    tool = editor.tool("editor_window_set", mode="depth", target=grid, tool="ring", toolOptions={"amount": 0.25})["tool"]
    assert tool["mode"] == "depth" and tool["options"]["amount"] == {"value": 0.25, "min": -2.0, "max": 2.0}, tool
    time.sleep(0.5)
    assert editor.state("view")["tool"] == tool, "the next frame keeps the mode"
    assert editor.tool("editor_window_set", mode="model")["tool"]["mode"] == "model"
    for key, value in (("AutosaveInterval", 4), ("SaveProjectOnClose", "Ask")):
        assert editor.tool("editor_settings_set", key=key, value=value)["setting"]["value"] == value


def settings_command(binary, config):
    """`--settings` works while no editor is open, and never prints what may be secret."""
    def run(*arguments):
        return subprocess.run([str(binary), "--settings", *arguments], env=environment(config, DISPLAY=""), capture_output=True,
                              text=True, timeout=30)

    with running(binary, config):
        held = run("set", "AutosaveInterval", "9")
        assert held.returncode == 1 and "open editor" in held.stderr, held
    assert json.loads(run("set", "AutosaveInterval", "9").stdout)["value"] == 9
    assert json.loads(run("get", "AutosaveInterval").stdout)["value"] == 9
    secret = config / "command.txt"
    secret.write_text("agent --key placeholder\n")
    assert json.loads(run("set", "ACP.Command", f"@{secret}").stdout)["value"] == "set"
    listed = run("list")
    assert listed.returncode == 0 and "placeholder" not in listed.stdout, listed
    assert run("set", "ACP.Command", "").returncode == 0
    assert run("set", "MCP.Port", "0").returncode == 1 and run("list", "all").returncode == 2


def quits(editor):
    """Unsaved changes hold a quit until they are given up at the revision that has them."""
    editor.tool("node_create", className="Node", parents=[1], name="Lost")
    assert editor.refused("editor_quit")["code"] == "unsaved_changes"
    assert editor.refused("editor_quit", discardUnsaved=True, expectedRevision=0)["code"] == "revision_conflict"
    editor.tool("editor_quit", discardUnsaved=True, expectedRevision=editor.revision())
    assert editor.ended() == 0
    assert not editor.record_file.exists() and not editor.token_file.exists(), "the files outlived the host"


def restores(binary, config):
    """An editor that was killed leaves an autosave; the next one asks, and a client answers."""
    project = config / "face.inx"
    settings = config / "settings.json"
    stored = json.loads(settings.read_text())
    settings.write_text(json.dumps(stored | {"AutosaveEnabled": True, "AutosaveInterval": 1}))
    with running(binary, config, "--open", project) as editor:
        editor.tool("node_create", className="Node", parents=[1], name="Autosaved")
        saved = wait("autosave", lambda: editor.tool("editor_autosave_list")["items"], 100)[0]
        assert saved["project"] == str(project), saved
    with running(binary, config, "--open", project) as editor:
        prompt = editor.dialog("restorePrompt")
        assert editor.answer(prompt, "restore")["dialog"] is None
        assert "Autosaved" in json.dumps(editor.tool("snapshot")["model"])
        revision = editor.revision()
        assert editor.refused("editor_autosave_restore", id=saved["id"])["code"] == "unsaved_changes"
        editor.tool("editor_autosave_restore", id=saved["id"], discardUnsaved=True, expectedRevision=revision)
        # Closing the window asks too. The answer reaches the client before the editor ends.
        ask_to_close(int(editor.window()))
        question = editor.dialog("unsaved")
        assert question["action"] == "close", question
        editor.answer(question, "discard", expectedRevision=editor.revision())
        assert editor.ended() == 0


def flags(binary, config, everything):
    """stdio and HTTP serve one document; `--tools core` shortens the list; a taken port ends the start."""
    with running(binary, config, "--mcp", "--tools", "core", stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                 SOUL2D_MCP_BEARER="a-token-of-this-check") as editor:
        assert editor.record["auth"] == "env" and not editor.token_file.exists()

        def send(message):
            editor.child.stdin.write(json.dumps({"jsonrpc": "2.0"} | message).encode() + b"\n")
            editor.child.stdin.flush()

        def receive():
            return json.loads(editor.child.stdout.readline())

        send({"id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                                                          "clientInfo": {"name": "check", "version": "1"}}})
        assert receive()["id"] == 1
        send({"id": 2, "method": "tools/list"})
        listed = {tool["name"] for tool in receive()["result"]["tools"]}
        assert listed < everything, (len(listed), len(everything))
        assert editor.tool("tool_call", name="history_summary", arguments={})["count"] == 0
        send({"id": 3, "method": "tools/call", "params": {"name": "wait_for_change", "arguments": {"timeoutMs": 30000}}})
        send({"id": 4, "method": "tools/call", "params": {"name": "history_summary", "arguments": {}}})
        assert receive()["id"] == 4, "the wait held up the next call"
        editor.tool("node_create", className="Node", parents=[1], name="From HTTP")
        waited = receive()
        assert waited["id"] == 3 and waited["result"]["structuredContent"]["events"], waited

        taken = subprocess.run([str(binary), "--mcp-port", str(editor.port)], env=environment(config), capture_output=True,
                               text=True, timeout=30)
        assert taken.returncode == 1 and taken.stderr.strip(), taken
        assert editor.record_file.exists(), "the failed start removed the files of the running host"
        editor.tool("editor_quit", discardUnsaved=True, expectedRevision=editor.revision())
        assert editor.ended() == 0

    # From the settings a taken port is a message, not the end.
    with socket.create_server(("127.0.0.1", 0)) as other:
        port = other.getsockname()[1]
        settings = config / "settings.json"
        settings.write_text(json.dumps(json.loads(settings.read_text()) | {"MCP.Enabled": True, "MCP.Port": port}))
        child = subprocess.Popen([str(binary), "--mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                 env=environment(config))
        try:
            call = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "editor_state", "arguments": {"include": ["mcp"]}}}
            child.stdin.write(json.dumps(call).encode() + b"\n")
            child.stdin.flush()
            mcp = json.loads(child.stdout.readline())["result"]["structuredContent"]["mcp"]
            assert mcp["running"] is False and mcp["error"], mcp
            child.stdin.close()
            assert child.wait(20) == 0
        finally:
            child.kill()


def interrupted(binary, config):
    """Ctrl+C in the terminal ends the editor. The headless Studio that it started saves its recording first."""
    with running(binary, config, SOUL2D_STUDIO_NO_SANDBOX="1") as editor:
        editor.tool("parameter_create", name="A", dimensions=1)
        editor.tool("save", path=str(config / "show.inx"))
        studio = editor.tool("studio_start", models=[str(config / "show.inx")], recordings=str(config / "takes"))
        wait("Studio", lambda: editor.tool("studio_status")["connected"], 75)
        take = Path(editor.tool("studio_record", operation="start", wait="settled")["data"]["directory"])
        wait("recording with data", lambda: editor.tool("studio_status")["record"]["bytes"])
        editor.child.send_signal(signal.SIGINT)
        assert editor.child.wait(30) == 130
        assert (take / "session.json").is_file(), sorted(take.iterdir())
        with contextlib.suppress(ProcessLookupError):
            os.kill(studio["pid"], 0)
            raise AssertionError("the Studio goes on")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--editor", type=Path, default=ROOT / "out/rust/debug/soul2d-editor")
    binary = parser.parse_args().editor.resolve()
    with tempfile.TemporaryDirectory(prefix="soul2d-editor-remote-") as name:
        config = Path(name)
        with running(binary, config) as editor:
            everything = {tool["name"] for tool in editor.rpc("tools/list", {})["tools"]}
            found_and_fast(editor, config)
            dialogs(editor, config)
            drafts(editor, config)
            window_set(editor)
            quits(editor)
        system_chooser(binary, config)
        settings_command(binary, config)
        restores(binary, config)
        flags(binary, config, everything)
        interrupted(binary, config)
    print("editor remote: ok")


if __name__ == "__main__":
    main()
