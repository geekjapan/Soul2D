"""Perform an avatar through every Studio tool as an agent does over HTTP and stdio, with a person who interferes.

Builds its own performer, starts the Studio with a headless Chromium and prints one JSON result. Needs FFmpeg, and
Linux or macOS. Set SOUL2D_STUDIO_NO_SANDBOX=1 where Chromium's sandbox does not start.
"""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import secrets
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import traceback
import wave
import zlib

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from browser import find
from portrait import Client

FFMPEG = ["ffmpeg", "-nostdin", "-v", "error"]
SECRET = secrets.token_hex(16)
# What each gesture has to move by at least a tenth of its travel.
GESTURES = dict(nod="pitch", shake="yaw", tilt="roll", bow="pitch", laugh="pitch", think="gazeX", look_around="yaw",
                sway="bodyZ", bounce="bodyY", shrug="shoulderL", wave="wristR")


def png(path, color, size=128):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind+data))

    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
                     + chunk(b"IDAT", zlib.compress((b"\0" + bytes(color)*size)*size)) + chunk(b"IEND", b""))


def performer(core, folder):
    """A red face that turns with yaw, a green mouth and a blue arm, side by side. No other channel changes a pixel."""
    signed = ("AngleX AngleY AngleZ BodyAngleX BodyAngleY BodyAngleZ EyeBallX EyeBallY MouthForm ShoulderL ShoulderR "
              "ArmR WristR").split()
    path = folder/"Agent.inx"
    with subprocess.Popen([core, "--mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8") as proc:
        call = Client(proc)
        call("new")
        for name, color in dict(Face=(220, 40, 40, 255), Mouth=(40, 220, 40, 255), Arm=(40, 40, 220, 255)).items():
            png(folder/f"{name}.png", color)
        names = ("Face", "Mouth", "Arm")
        parts = dict(zip(names, call("merge_images", paths=[str(folder/f"{name}.png") for name in names])["created"]))
        ids = {}
        for name in (*signed, "EyeLOpen", "EyeROpen", "MouthOpenY", "ElbowR", "HandROpen", "HandRVisible"):
            low = -1 if name in signed else 0
            call("parameter_create", dimensions=1, name="Param"+name, min=[low, 0], max=[1, 1])
        for param in call("snapshot")["model"]["param"]:
            ids[param["name"].removeprefix("Param")] = param["uuid"]
        # A signed parameter has its rest at key 1.
        for name, part, places in (("AngleX", "Face", ([-60, 0], [0, 0], [60, 0])),
                                   ("MouthOpenY", "Mouth", ([0, 140], [0, 200])),
                                   ("WristR", "Arm", ([200, 0], [230, 0], [260, 0]))):
            for key, place in enumerate(places):
                call("binding_set_trs", parameter=ids[name], nodes=[parts[part]], key=[key, 0], translation=place)
        call("animation_create", name="Sway")
        call("animation_set", name="Sway", timestep=1/30, length=30)
        for frame, value in ((0, 0), (15, 1), (29, 0)):
            call("animation_key_set", name="Sway", axis=0, parameter=ids["AngleX"], frame=frame, value=value)
        call("save", path=str(path))
        proc.stdin.close()
    assert proc.returncode == 0
    return path, ids


def vowel(path, seconds=1.2):
    """An open A at 150 Hz. The lips follow vowels, so a pure tone would hardly part them."""
    parts = [(150*k, sum(1/(1+((150*k-peak)/90)**2) for peak in (800, 1200))) for k in range(1, 25)]
    period = [sum(size*math.sin(i*math.tau*pitch/48000) for pitch, size in parts) for i in range(320)]
    top = max(map(abs, period))
    with wave.open(str(path), "wb") as sound:
        sound.setparams((1, 2, 48000, 0, "NONE", ""))
        sound.writeframes(b"".join(struct.pack("<h", int(12000*x/top)) for x in period)*int(150*seconds))


def until(check, seconds=10, what="condition"):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if value := check():
            return value
        time.sleep(.03)
    raise AssertionError(f"Timeout waiting for {what}")


def ended(process, seconds=20):
    assert process.wait(seconds) == 0, f"The Studio ended with status {process.returncode}"


class Studio:
    """One Studio process and what the agent and the person know of it."""
    def __init__(self, args, folder, models, *options, browser='exec "$0" "$@" --use-fake-device-for-media-stream', **env):
        self.root = folder
        folder.mkdir()
        # Chromium brings a microphone that beeps. The Studio has no option for it.
        script, browser = browser, folder/find().name
        browser.write_text(f"#!/bin/sh\n{script.replace('$0', str(find()))}\n")
        browser.chmod(0o700)
        self.errors = (folder/"stderr").open("w+", encoding="utf-8")
        env = {**os.environ, "TMPDIR": str(folder), **env}
        for name in ("SOUL2D_STUDIO_ALLOW", "SOUL2D_STUDIO_BROWSER", "SOUL2D_STUDIO_ICE"):
            env.pop(name, None)
        command = [sys.executable, "-I", HERE/"host.py", "--core", args.bin/"soul2d-core", "--headless",
                   "--browser", browser, "--config-dir", folder/"config", "--recordings", folder/"shows",
                   "--desk-file", folder/"desk", *options, *models]
        self.said, self.used = [], set()
        self.process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.errors,
                                        encoding="utf-8", env=env)

    def connect(self):
        def token():
            assert self.process.poll() is None, (self.root/"stderr").read_text()
            return next((self.root/"config").glob("mcp-*.token"), None)

        self.address, self.token = until(token, 20, "the token file").read_text().splitlines()
        self.desk = (self.root/"desk").read_text().strip().split("#desk=")[1]
        try:
            until(lambda: self.status()["connected"] and self.status()["program"]["ready"], 75, "the desk")
        except OSError:
            self.process.wait(10)
            raise AssertionError((self.root/"stderr").read_text()) from None

    def post(self, path, body, token):
        client = http.client.HTTPConnection(self.address, timeout=60)
        try:
            client.request("POST", path, json.dumps(body), {"Authorization": "Bearer "+token})
            reply = client.getresponse()
            text = reply.read().decode()
        finally:
            client.close()
        return reply.status, text

    def api(self, tool, arguments):
        status, text = self.post("/api/"+tool, arguments, self.token)
        self.said.append(text)
        self.used.add(tool)
        reply = json.loads(text)
        assert reply["ok"] == (status == 200), (status, reply)
        return reply

    def __call__(self, tool, **arguments):
        reply = self.api("studio_"+tool, arguments)
        assert reply["ok"], (tool, arguments, reply["error"])
        return reply["result"]

    def refused(self, code, tool, **arguments):
        reply = self.api("studio_"+tool, arguments)
        assert not reply["ok"] and reply["error"]["code"] == code, (code, tool, arguments, reply)

    def definitions(self):
        client = http.client.HTTPConnection(self.address, timeout=10)
        client.request("GET", "/api", headers={"Authorization": "Bearer "+self.token})
        with client.getresponse() as reply:
            return json.loads(reply.read())["result"]["tools"]

    def person(self, **patch):
        status, text = self.post("/agent", patch, self.desk)
        assert status == 200, text
        return json.loads(text)

    def status(self, *include):
        return self("status", **(dict(include=include) if include else {}))

    def actor(self, i=0):
        return self.status()["actors"][i]

    def channels(self, i=0):
        return self.status("values")["values"]["actors"][i]["channels"]

    def browser(self):
        """The process number of the browser."""
        rows = subprocess.check_output(["ps", "-A", "-o", "pid=,ppid=,args="], text=True).splitlines()
        return next(int(row.split()[0]) for row in rows
                    if row.split()[1] == str(self.process.pid) and "--user-data-dir=" in row)

    def close(self):
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(20)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        for stream in (self.process.stdin, self.process.stdout, self.errors):
            stream.close()


class Viewer(threading.Thread):
    """Reads the program output as a browser source does and notes when each frame arrives."""
    def __init__(self, studio):
        super().__init__(daemon=True)
        self.address, self.token = studio.address, studio.status("output")["output"]["url"].split("#view=")[1]
        self.frames = []    # (seconds, sequence, digest of the picture)
        self.failure = None
        self.active = True
        self.start()

    def run(self):
        client, seen = http.client.HTTPConnection(self.address, timeout=10), ""
        try:
            while self.active:
                client.request("POST", "/view", seen, {"Authorization": "Bearer "+self.token})
                reply = client.getresponse()
                data = reply.read()
                if reply.status != 200:
                    continue
                now = time.monotonic()
                header, _, pixels = data.partition(b"\n")
                sequence = json.loads(header)["seq"]
                seen = str(sequence)
                self.frames.append((now, sequence, hashlib.blake2b(pixels, digest_size=8).digest()))
        except Exception as error:
            self.failure = error
        finally:
            client.close()

    def close(self):
        self.active = False
        self.join()
        if self.failure:
            raise self.failure


def loudest(path):
    """The loudest sample of the audio track, from 0 to 32768."""
    raw = subprocess.check_output([*FFMPEG, "-i", path, "-vn", "-ac", "1", "-f", "s16le", "-"], timeout=20)
    assert raw, f"No sound in {path.name}"
    return max(abs(x) for x, in struct.iter_unpack("<h", raw))


def rgb(image):
    """The colors of a picture that the agent received, as a set of coarse RGB values."""
    raw = subprocess.run([*FFMPEG, "-i", "-", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], check=True, timeout=20,
                         input=base64.b64decode(image["data"]), stdout=subprocess.PIPE).stdout
    return {tuple(x//64 for x in pixel) for pixel in struct.iter_unpack("BBB", raw)}


RED = (3, 0, 0)  # The face in rgb().


# The checks. Each leaves the performer as it found it.

def pose(show, files):
    record = show("pose", actor=1, id="turn", values=dict(yaw=.8), holdMs=900, releaseMs=100, wait="settled")
    assert record["state"] == "settled" and record["frame"] and record["data"]["channels"] == ["yaw"], record
    assert abs(show.channels()["yaw"]-.8) < .03, "Settled before the pose is reached"
    again = show("pose", actor=1, id="turn", values=dict(yaw=.8), holdMs=900, releaseMs=100, wait="ended")
    assert again["seq"] == record["seq"] and again["state"] == "ended", again
    show.refused("id_conflict", "pose", actor=1, id="turn", values=dict(yaw=-.8))
    until(lambda: abs(show.channels()["yaw"]) < .01, 3, "the end of the pose")
    show("pose", actor=1, look=dict(x=1, y=.5), holdMs=600, wait="settled")
    looks = show.channels()
    assert looks["gazeX"] > .6 and looks["gazeY"] > .2 and looks["yaw"] > .1, looks
    first = show("pose", actor=1, id="one", values=dict(roll=.5), holdMs=300, releaseMs=0)
    second = show("pose", actor=1, values=dict(roll=-.5), holdMs=900, start=dict(after="one"), wait="settled")
    assert second["frame"] > first["frame"] and abs(show.channels()["roll"]+.5) < .03
    third = show("pose", actor=1, values=dict(pitch=.9), holdMs=900)
    picture = show("picture", after=third["id"], values=True)
    assert picture["frame"] > third["frame"] and picture["actors"][0]["values"]["pitch"] > .87, picture
    show.refused("unmapped_channels", "pose", actor=1, values=dict(cheek=1))
    show.refused("invalid_argument", "pose", actor=1, values=dict(yaw=2))


def gestures(show, files):
    assert set(show.actor()["names"]["gestures"]) == set(GESTURES)
    for name, channel in GESTURES.items():
        rest, travel = show.channels()[channel], 0
        # A slow computer draws and answers so rarely that a look can miss the short top of a movement.
        for speed in (2, 1, .5):
            record = show("motion", actor=1, gesture=name, speed=speed, releaseMs=50)
            while show("wait", ids=[record["id"]], until="ended", timeoutMs=0)["timedOut"]:
                travel = max(travel, abs(show.channels()[channel]-rest))
            if travel > .1:
                break
        assert travel > .1, (name, channel, travel)
        assert show("wait", ids=[record["id"]], until="ended")["commands"][0]["state"] == "ended"
    keys = [dict(t=0, values=dict(roll=0)), dict(t=150, values=dict(roll=.6)), dict(t=300, values=dict(roll=0))]
    record = show("motion", actor=1, keys=keys, repeat=2, releaseMs=0, wait="ended")
    assert record["state"] == "ended" and record["data"]["durationMs"] == 600, record


def speech(show, files):
    record = show("say", actor=1, wav=str(files.voice), id="first", wait="settled")
    assert record["data"]["audible"] and record["data"]["durationMs"] == 1200, record
    joined = show("say", actor=1, wav=str(files.voice), start=dict(after="first"), wait="none")
    assert until(lambda: show.channels()["mouth"] > .5, 2, "the lips")
    # The desk reports the sound level a few times a second, so it can follow the lips by one report.
    until(lambda: show.status()["audio"]["level"] > 0, 1, "the sound level")
    assert show.actor()["speaking"]["id"] == "first"
    assert show("wait", ids=[joined["id"]], until="ended")["commands"][0]["state"] == "ended"
    cues = [dict(t=0, vowel="A"), dict(t=500, vowel="N")]
    record = show("say", actor=1, cues=cues, wait="settled")
    assert not record["data"]["audible"] and record["data"]["mouth"] == "cues", record
    until(lambda: show.channels()["mouth"] > .3, 2, "the cued lips")
    show("say", actor=1, wav=str(files.voice), wait="settled")
    stopped = show("stop", actor=1, scope="say", fadeMs=50, wait="ended")
    assert len(stopped["data"]["cancelled"]) == 1 and show.actor()["speaking"] is None, stopped
    show.refused("file_refused", "say", actor=1, wav=str(files.model))


def looks(show, files):
    def library(kind, name, **item):
        return show("library", actor=1, kind=kind, operation="save", name=name, item=item, wait="ended")

    axis = f"{files.ids['AngleX']}:0"
    library("expression", "Proud", values={axis: .5}, fade=0)
    library("mix", "Dance", clip="Sway", loop=True, fade=.1)
    parts = show.status("library")["library"]["actors"][0]["parts"]
    arm = next(node for node, name in parts.items() if name.startswith("Arm"))
    library("outfit", "Bare", visibility={arm: False})
    library("prop", "Badge", png=str(files.badge), x=0, y=-.3, size=.2, shown=False)
    library("trigger", "cue1", destination="expression/Proud")
    show("play", actor=1, action="cue1", wait="ended")
    show("play", actor=1, action="outfit", name="Bare", wait="ended")
    show("play", actor=1, action="prop", name="Badge", shown=True, wait="ended")
    show("play", actor=1, action="mix", name="Dance", wait="settled")
    now = show.actor()
    assert (now["expression"], now["outfit"], now["props"][0]["shown"], now["playing"][0]["name"]) == (
        "Proud", "Bare", True, "Dance"), now
    shown = show("picture", format="png", width=480)["frame"]
    assert shown > 0
    show("play", actor=1, action="stop", wait="ended")
    assert show.actor()["playing"] == [] and show.actor()["expression"] == "neutral"
    profile = files.folder/"profile.json"
    saved = show("profile", actor=1, operation="save", path=str(profile), wait="ended")["data"]
    assert saved["bytes"] == profile.stat().st_size and profile.stat().st_mode & 0o77 == 0, saved
    show.refused("file_refused", "profile", actor=1, operation="save", path=str(profile))
    show("library", actor=1, kind="expression", operation="delete", name="Proud")
    show.refused("unknown_name", "play", actor=1, action="expression", name="Proud")
    show("profile", actor=1, operation="load", path=str(profile), wait="ended")
    assert "Proud" in show.actor()["names"]["expressions"]
    show("play", actor=1, action="outfit", name="Original")
    show("play", actor=1, action="prop", name="Badge", shown=False)


def actions(show, files):
    show("play", actor=1, action="clip", name="Sway", wait="settled")
    show.refused("clip_controls_pose", "pose", actor=1, values=dict(yaw=1))
    show("play", actor=1, action="pause", wait="ended")
    show("play", actor=1, action="resume", wait="ended")
    show("play", actor=1, action="stop", wait="ended")
    assert show.actor()["source"] == "idle"
    for effect in ("heart", "confetti"):
        show("play", actor=1, action=effect, wait="settled")
        assert show.actor()["effect"] == effect
    show("stop", actor=1, scope="effects")
    show("set", program=dict(background="blue", height=1080), audio=dict(volume=.33), wait="ended")
    show("set", actor=1, framing=dict(zoom=1.5), speech=dict(driver="level"), presetFade=0, wait="ended")
    status = show.status("settings")
    assert (status["program"]["height"], status["audio"]["volume"]) == (1080, .33), status["program"]
    assert status["settings"]["actors"][0]["framing"]["zoom"] == 1.5
    show("set", program=dict(background="alpha", height=540), audio=dict(volume=1), wait="ended")
    show("set", actor=1, framing=dict(zoom=1), wait="ended")
    show.refused("not_ready", "set", actor=1, source="device")


def pictures(show, files):
    reply = show.api("studio_picture", dict(values=True))
    assert reply["images"][0]["mimeType"] == "image/jpeg" and RED in rgb(reply["images"][0]), reply["result"]
    assert reply["result"]["actors"][0]["values"].keys() >= {"yaw", "mouth"}, reply["result"]
    away = show("play", actor=1, action="away", id="hide")
    hidden = show.api("studio_picture", dict(values=True, format="png", width=640, after="hide"))
    actor = hidden["result"]["actors"][0]
    assert hidden["result"]["frame"] >= away["frame"], hidden["result"]
    assert (hidden["result"]["width"], hidden["result"]["height"]) == (640, 360)
    assert actor == dict(actor=1, away=True, expression=None, playing=None, values=None), actor
    assert RED not in rgb(hidden["images"][0]), "The picture shows a performer who is away"
    assert show.channels() is None and show.actor()["agent"] is None
    show("play", actor=1, action="return", wait="ended")
    assert RED in rgb(show.api("studio_picture", dict(format="png", afterFrame=away["frame"]+1))["images"][0])


def recording(show, files):
    folder = Path(show("record", operation="start", wait="settled")["data"]["directory"])
    show.refused("already_active", "record", operation="start")
    show.refused("program_locked", "set", program=dict(height=1080))
    show("say", actor=1, wav=str(files.voice), wait="ended")
    saved = show("record", operation="stop", wait="ended")["data"]
    assert Path(saved["directory"]) == folder and saved["frames"] > 10, saved  # A slow computer drops some
    assert loudest(folder/"program.webm") > 1000, "The recording is silent"
    subprocess.run([*FFMPEG, "-xerror", "-i", folder/"program.webm", "-f", "null", "-"], check=True, timeout=30)
    editable = Path(show("record", operation="export_inx", wait="ended")["data"]["directory"])
    assert list(editable.glob("*.inx")), editable
    clips = show("record", operation="export_clips", minutes=1, take=folder.name, wait="ended")["data"]
    assert clips["count"] == 1 and len(list(Path(clips["directory"]).glob("*.webm"))) == 1, clips
    show.refused("not_active", "record", operation="stop")


def broadcasting(show, files):
    show.refused("grant_required", "broadcast", operation="start")
    assert "broadcast" in show.person()["wanted"]
    show.person(grants=["record", "broadcast"])
    received = files.folder/"received.flv"
    with subprocess.Popen([*FFMPEG, "-listen", "1", "-timeout", "30", "-analyzeduration", "500000", "-i",
                           f"{files.server}/{SECRET}", "-map", "0:v", "-map", "0:a", "-c", "copy", received],
                          stderr=subprocess.DEVNULL) as receiver:
        try:
            time.sleep(.5)
            show("broadcast", operation="start", destination="env", wait="settled")
            assert show.status()["broadcast"]["state"] == "live"
            show("say", actor=1, wav=str(files.voice), wait="ended")
            time.sleep(.5)
            show("broadcast", operation="stop", wait="ended")
            assert receiver.wait(10) == 0
        finally:
            receiver.kill()
    assert loudest(received) > 1000, "The broadcast is silent"
    frames = subprocess.check_output([*FFMPEG, "-i", received, "-map", "0:v", "-f", "framecrc", "-"], timeout=30)
    assert frames.count(b"\n0,") > 10


def interference(show, files):
    waving = show("motion", actor=1, gesture="wave", repeat=5)
    assert show.person(paused=True)["state"] == "paused"
    assert show("wait", ids=[waving["id"]], until="ended")["commands"][0]["state"] == "cancelled"
    show.refused("paused_by_operator", "pose", actor=1, values=dict(yaw=1))
    show.refused("paused_by_operator", "record", operation="start")
    show("stop", wait="ended")
    show("play", actor=1, action="away", wait="ended")
    assert show("picture")["actors"][0]["away"]
    show.refused("paused_by_operator", "play", actor=1, action="return")
    show.person(paused=False)
    show("play", actor=1, action="return", wait="ended")
    show("pose", actor=1, values=dict(yaw=.5), holdMs=200, wait="ended")


def microphone(show, files):
    show.person(grants=["record", "broadcast"])
    show.refused("grant_required", "devices", operation="list")
    show.person(grants=["record", "broadcast", "devices"])
    assert show("devices", operation="list", wait="ended")["data"]["microphones"]
    show("devices", actor=1, operation="start", microphone=True, wait="settled")
    status = show.status()
    assert status["actors"][0]["capture"]["state"] == "live" and status["audio"]["microphones"] == 1, status["audio"]
    show("devices", operation="stop", wait="ended")
    assert show.status()["audio"]["microphones"] == 0 and show.actor()["source"] == "idle"


def crash(show, files):
    """The browser dies while it records. The next one goes on with the look."""
    def codes(cursor):
        return {(event["kind"], event["code"]) for event in show("wait", after=cursor, timeoutMs=0)["events"]}

    take = Path(show("record", operation="start", wait="settled")["data"]["directory"])
    until(lambda: show.status()["record"]["bytes"], 10, "a take with something in it")
    show("set", program=dict(background="green"), wait="ended")
    show("play", actor=1, action="expression", name="Proud", wait="ended")
    show("play", actor=1, action="outfit", name="Bare", wait="ended")
    time.sleep(.5)  # The look is with the host by now.
    cursor = show.status()["cursor"]
    os.kill(show.browser(), signal.SIGKILL)
    began = time.monotonic()
    until(lambda: ("desk", "connected") in codes(cursor) and show.status()["program"]["ready"], 20, "the new browser")
    seconds = round(time.monotonic()-began, 2)
    actor, status = show.actor(), show.status()
    assert (actor["expression"], actor["outfit"], status["program"]["background"]) == ("Proud", "Bare", "green"), actor
    assert {("desk", "restarted"), ("record", "failed")} <= codes(cursor), codes(cursor)
    assert status["desk"]["restarts"] == 1
    assert (take/"session.json").is_file()
    subprocess.run([*FFMPEG, "-xerror", "-i", take/"program.webm", "-f", "null", "-"], check=True, timeout=30)
    show("pose", actor=1, values=dict(yaw=.5), holdMs=200, wait="ended")
    show("play", actor=1, action="stop", wait="ended")
    show("play", actor=1, action="outfit", name="Original", wait="ended")
    show("set", program=dict(background="alpha"), wait="ended")
    return seconds


def guest(show, other):
    """The other Studio lends its performer to the second place of this one."""
    show.person(grants=["record", "guest"])
    other.person(grants=["record", "guest"])
    invitation = show("guest", operation="invite", timeoutMs=15000)["data"]["code"]
    answer = other("guest", operation="join", code=invitation, timeoutMs=15000)["data"]["code"]
    show("guest", operation="accept", code=answer, wait="ended")
    until(lambda: other.status()["guest"]["state"] == "connected", 10, "the guest")
    other("guest", operation="share", wait="ended")
    other("pose", actor=1, values=dict(yaw=.7), holdMs=1500, wait="settled")
    until(lambda: abs(show.channels(1)["yaw"]-.7) < .05, 3, "the movement of the guest")
    show.refused("guest_controls_pose", "pose", actor=2, values=dict(yaw=1))
    other("guest", operation="pause")
    show("guest", operation="disconnect", wait="ended")
    until(lambda: show.actor(1)["source"] == "idle" and other.status()["guest"]["role"] is None, 5, "the end")


def client_leaves(other, stdio):
    """The program that speaks MCP on stdio ends. The show goes on without its movement."""
    names = {tool["name"] for tool in stdio.rpc("tools/list", {})["tools"]}
    assert len(names) == 16 and names == {tool["name"] for tool in other.definitions()}
    picture = stdio.rpc("tools/call", dict(name="studio_picture", arguments={}))
    assert [part["type"] for part in picture["content"] if part["type"] == "image"], picture
    stdio("studio_pose", actor=1, values=dict(yaw=.9), holdMs=1500, wait="settled")
    folder = Path(stdio("studio_record", operation="start", wait="settled")["data"]["directory"])
    other.process.stdin.close()
    until(lambda: abs(other.channels()["yaw"]) < .01, 5, "the pose to end")
    assert other.status()["connected"] and other.status()["record"]["state"] == "recording"
    other.process.terminate()
    ended(other.process)
    assert json.loads((folder/"session.json").read_text())["durationMs"] > 1000
    assert not list((other.root/"config").iterdir()) and not list(other.root.glob("soul2d-desk-*"))


def host_killed(args, files):
    """A browser that no pipe ends, as on Windows: its page closes itself, and its microphone with it."""
    script = ('for arg; do shift; [ "$arg" = --remote-debugging-pipe ] || set -- "$@" "$arg"; done\n'
              'exec "$0" "$@" --remote-debugging-port=0 3<&- 4>&-')
    with studio(args, files.folder/"killed", [files.model], "--mcp-http", browser=script) as show:
        show.connect()
        browser = show.browser()
        try:
            port = int(next(show.root.glob("soul2d-desk-*/DevToolsActivePort")).read_text().split()[0])

            def pages():
                client = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
                client.request("GET", "/json/list")
                with client.getresponse() as reply:
                    return [page["url"] for page in json.loads(reply.read()) if page["type"] == "page"]
            assert pages()
            show.process.kill()
            show.process.wait()
            until(lambda: not pages(), 15, "the page to close itself")
        finally:
            os.kill(browser, signal.SIGKILL)


def quits(show):
    folder = Path(show("record", operation="start", wait="settled")["data"]["directory"])
    time.sleep(.5)
    assert show("quit", wait="ended")["data"]["recording"]["directory"] == str(folder)
    ended(show.process)
    assert (folder/"program.webm").is_file() and not list((show.root/"config").iterdir())
    assert not list(show.root.glob("soul2d-desk-*")), "The browser's profile is left"


def latency(show, samples=40):
    """From sending a pose to the complete arrival of the first program frame that differs, at 30 fps.

    The pose needs one frame and the performer stands still, so the first frame with other pixels is the one."""
    show("set", program=dict(fps=30, size=512), wait="ended")
    show("set", actor=1, motion=dict(life="off", blink=False, spring=False, smoothing=0), wait="ended")
    show("pose", actor=1, values=dict(yaw=-.1), easeMs=0, holdMs=5000, wait="settled")
    viewer, seen, applied = Viewer(show), [], []
    try:
        until(lambda: len(viewer.frames) > 15, 5, "program frames")
        for i in range(samples):
            before = viewer.frames[-1]
            sent = time.monotonic()
            record = show("pose", actor=1, values=dict(yaw=.1 if i%2 == 0 else -.1), easeMs=0, holdMs=5000)
            applied.append(time.monotonic()-sent)
            first = until(lambda: next((x for x in viewer.frames if x[1] > before[1] and x[2] != before[2]), None), 3,
                          "a changed frame")
            seen.append(first[0]-sent)
            assert record["frame"] == first[1], f"Reported frame {record['frame']}, but {first[1]} changed"
            time.sleep(.1+.033*((i*.618) % 1))  # Meet every phase of the frame clock.
        times = [t for t, *_ in viewer.frames]
    finally:
        viewer.close()
    show("stop", fadeMs=0)
    show("set", actor=1, motion=dict(smoothing=.06, spring=True), wait="ended")

    def spread(values):
        values = sorted(1000*x for x in values)
        return {f"p{part}": round(values[math.ceil(part*len(values)/100)-1], 1) for part in (50, 95)}
    return dict(samples=samples, fps=round((len(times)-1)/(times[-1]-times[0]), 1), changedFrameMs=spread(seen),
                appliedReplyMs=spread(applied))


@contextmanager
def studio(*args, **env):
    process = Studio(*args, **env)
    try:
        yield process
    finally:
        process.close()


class Files:
    pass


def guests(args, files, checks):
    """Two more Studios: one with a place for a guest, and one whose agent speaks MCP on stdio."""
    with studio(args, files.folder/"duo", [files.model]*2, "--mcp-http") as duo, \
            studio(args, files.folder/"stdio", [files.model], "--mcp") as other:
        stdio = Client(other.process)
        for show in (duo, other):
            show.connect()
        checks.run("guest", guest, duo, other)
        checks.run("client leaves", client_leaves, other, stdio)
        checks.run("host killed", host_killed, args, files)
        return duo.said + other.said, duo.used | other.used


class Checks:
    def __init__(self):
        self.done = {}

    def run(self, name, check, *args):
        began = time.monotonic()
        try:
            result = check(*args)
        except Exception as error:
            place = next(row for row in reversed(traceback.extract_tb(error.__traceback__)) if row.filename == __file__)
            raise RuntimeError(f"{name}, line {place.lineno}: {type(error).__name__}: {str(error)[:1200]}") from error
        self.done[name] = round(time.monotonic()-began, 2)
        return result


def verify(args, checks, folder):
    files = Files()
    files.folder, files.voice, files.badge = folder, folder/"voice.wav", folder/"badge.png"
    vowel(files.voice)
    png(files.badge, (240, 240, 40, 255), 32)
    files.model, files.ids = performer(args.bin/"soul2d-core", folder)
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        files.server = f"rtmp://127.0.0.1:{probe.getsockname()[1]}/live"
    with studio(args, folder/"main", [files.model], "--mcp-http", "--agent-allow", "devices",
                SOUL2D_STREAM_SERVER=files.server, SOUL2D_STREAM_KEY=SECRET) as show, \
            ThreadPoolExecutor(max_workers=1) as pool:
        show.connect()
        result = dict(latency=checks.run("latency", latency, show))
        others = pool.submit(guests, args, files, checks)
        for check in (pose, gestures, speech, looks, actions, pictures, recording, broadcasting, interference,
                      microphone):
            checks.run(check.__name__, check, show, files)
        result["browserBackSeconds"] = checks.run("crash", crash, show, files)
        checks.run("quit", quits, show)
        said, used = others.result()
        said = "".join(show.said + said) + (show.root/"stderr").read_text()
        assert SECRET not in said and files.server not in said and show.desk not in said, "A reply shows a secret"
        tools = {tool["name"] for tool in json.loads((HERE/"tools.json").read_bytes())["tools"] if "hosts" not in tool}
        result["tools"] = len(tools & (used | show.used))
        assert result["tools"] == len(tools), tools - used - show.used
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True, help="Directory containing the built core")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Enable assertions")
    args.bin = args.bin.resolve()
    began, checks, result = time.monotonic(), Checks(), {}
    folder = Path(tempfile.mkdtemp(prefix="soul2d-agent-")).resolve()
    try:
        result = dict(ok=True, **verify(args, checks, folder))
    except Exception as error:
        result = dict(ok=False, error=str(error))
    finally:
        shutil.rmtree(folder, ignore_errors=True)
    print(json.dumps(dict(result, seconds=round(time.monotonic()-began, 1), checks=checks.done)))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
