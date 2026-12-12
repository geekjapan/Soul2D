#!/usr/bin/env python3
"""Check desktop playback of a local model3 package inside a private 1600x1000 Xvfb server."""

import argparse
import contextlib
import hashlib
import json
import math
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
NATIVE = runpy.run_path(str(ROOT / 'tools/verify-editor-native-preview.py'))
POSES = runpy.run_path(str(ROOT / 'tools/verify-model-poses.py'))
PEER = NATIVE["PEER"]
BG = NATIVE["BG"]


def private_display():
    display = os.environ.get("DISPLAY", "")
    if not display.startswith(":") or not display[1:].isdigit():
        raise RuntimeError("run with xvfb-run -a -s '-screen 0 1600x1000x24'")
    pid = int(Path(f"/tmp/.X{display[1:]}-lock").read_text())
    proc = Path("/proc") / str(pid)
    command = (proc / "cmdline").read_bytes().decode().split("\0")
    if not (proc.stat().st_uid == os.getuid() and Path(command[0]).name == "Xvfb" and display in command
            and "-auth" in command and Path(command[command.index("-auth") + 1]).samefile(os.environ["XAUTHORITY"])):
        raise RuntimeError("capture needs a private Xvfb display")


def region(rgb, rect):
    left, top, right, bottom = rect
    return b"".join(rgb[(y * 1600 + left) * 3:(y * 1600 + right) * 3] for y in range(top, bottom))


def changed(a, b, threshold=8):
    assert len(a) == len(b)
    return sum(max(abs(a[i + k] - b[i + k]) for k in range(3)) > threshold for i in range(0, len(a), 3))


def interior(path, viewport, points, rect):
    """Compare opaque regions with the core at the same bounds, allowing for linear window scaling."""
    scale = min(1.0, 768.0 / max(points))
    w, h = (math.floor(x * scale + .5) for x in points)
    rgba = subprocess.run(["convert", str(path), "-depth", "8", "RGBA:-"], capture_output=True,
                          check=True, timeout=10).stdout
    assert len(rgba) == w * h * 4
    width, height = rect[2] - rect[0], rect[3] - rect[1]
    count, matched, bases, maximum = 0, 0, set(), 0
    for y in range(1, height - 1, 2):
        v = (y + .5) * h / height - .5
        fy = v - math.floor(v)
        for x in range(1, width - 1, 2):
            u = (x + .5) * w / width - .5
            fx = u - math.floor(u)
            i = (math.floor(v) * w + math.floor(u)) * 4
            j = i + 4 * w
            if rgba[i+3] != 255 or rgba[i+7] != 255 or rgba[j+3] != 255 or rgba[j+7] != 255:
                continue
            # The desktop uses bilinear sampling of the preview. Avoid assuming uniform artwork.
            k = (y * width + x) * 3
            error = 0
            for c in range(3):
                top = rgba[i+c] * (1 - fx) + rgba[i+c+4] * fx
                bottom = rgba[j+c] * (1 - fx) + rgba[j+c+4] * fx
                expected = round(top * (1 - fy) + bottom * fy)
                error = max(error, abs(viewport[k+c] - expected))
            count += 1
            maximum = max(error, maximum)
            if error <= 2:
                matched += 1
                bases.add(viewport[k:k+3])
    return dict(samples=count, matched=matched, colors=len(bases), maxChannel=maximum)


def check(peer, model, run, report):
    original = peer.snapshot()
    assert original["documentFormat"] == "live2d.can3" and not original["modified"]
    rev = original["revision"]
    peer.op("live2d_model_attach", path=str(model), resourceGuid="res-guid")
    peer.op("editor_viewport_set", background=list(BG), vertices=False, bounds=False, orientation=False)
    peer.op("editor_grid_set", show=False)
    peer.op("editor_guides_set", show=False)
    peer.op("live2d_animation_seek", sceneGuid="scene-guid", frame=0)
    camera = peer.op("editor_camera_fit")["camera"]
    camera = peer.op("editor_camera_set", zoom=camera["zoom"] * .88, mirror=False)["camera"]
    points = camera["viewSize"]
    cx, cy = camera["centre"]
    dx, dy = (x / (2 * camera["zoom"]) for x in points)
    scale = min(1., 768. / max(points))
    w, h = (math.floor(x * scale + .5) for x in points)
    report["camera"] = camera
    rect, stages = None, []
    report["poses"] = []
    for frame in (0, 5, 10, 0):
        peer.op("live2d_animation_seek", sceneGuid="scene-guid", frame=frame)
        snapshot = peer.snapshot()
        active = snapshot["nativePlayback"]["active"]
        assert active["sceneGuid"] == "scene-guid" and active["frame"] == frame
        assert snapshot["nativePlayback"]["resourceGuid"] == "res-guid"
        name = f"stage-{len(stages)}-frame-{frame}"
        png = run / f"{name}-render.png"
        peer.op("render", path=str(png), width=w, height=h, bounds=[cx-dx, cy-dy, cx+dx, cy+dy])
        # Let the window present its frame after the synchronous seek and before taking a screenshot.
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            assert PEER.state(peer)["camera"] == camera
            rgb, observation = NATIVE["capture"](run, name, deadline)
            if rect is None:
                rect, _ = NATIVE["viewport"](1600, 1000, rgb, points)
                report["rect"] = rect
            crop = region(rgb, rect)
            stats = interior(png, crop, points, rect)
            if (stats["samples"] >= 5000 and stats["matched"] >= .99 * stats["samples"]
                    and stats["colors"] >= 400 and (not stages or changed(crop, stages[-1]) >= 20)):
                break
            if time.monotonic() + 1 >= deadline:
                raise AssertionError(f"frame {frame} did not appear: {stats}")
        else:
            raise AssertionError(f"capture deadline at frame {frame}")
        assert peer.snapshot()["nativePlayback"]["active"] == active
        report["poses"].append(dict(frame=frame, capture=observation, interior=stats, render=PEER.digest(png),
                                    viewport=hashlib.sha256(crop).hexdigest()))
        stages.append(crop)
        print(frame, stats, flush=True)
    report["changedPixels"] = [changed(stages[a], stages[b]) for a, b in [(0, 1), (1, 2), (0, 2), (0, 3)]]
    assert min(report["changedPixels"][:3]) >= 20 and report["changedPixels"][3] == 0
    # A bad reattachment must leave the active resource, current pose and timeline intact.
    before = peer.snapshot()
    for path, guid in [(run / "missing.model3.json", "res-guid"), (model, "unknown")]:
        response = peer.rpc("tools/call", dict(name="live2d_model_attach", arguments=dict(path=str(path), resourceGuid=guid)))
        assert response["isError"] and peer.snapshot() == before
    live = peer.op("editor_playback_control", action="play", expectedRevision=rev, sceneGuid="scene-guid", loop=True)
    assert live["transport"] == dict(playing=True, target=dict(sceneGuid="scene-guid"), loop=True)
    clocks = []
    for _ in range(8):
        active = peer.snapshot()["nativePlayback"]["active"]
        clocks.append(active["clockFrame"])
        if len(set(clocks)) >= 3:
            break
        time.sleep(.05)
    assert len(set(clocks)) >= 3, clocks
    stopped = peer.op("editor_playback_control", action="pause", expectedRevision=rev)
    assert not stopped["transport"]["playing"]
    after = peer.snapshot()
    time.sleep(.12)
    assert after["nativePlayback"]["active"] == peer.snapshot()["nativePlayback"]["active"]
    assert all(original.get(k) == after.get(k) for k in ("revision", "modified", "history", "model"))
    report.update(clock=clocks, paused=after["nativePlayback"]["active"]["clockFrame"], revision=rev)


@contextlib.contextmanager
def editor_session(editor, run, project=None):
    """Start one production editor with isolated settings, a private display and an MCP transcript."""
    private_display()
    env = PEER.HARNESS.editor_env(run)
    env.pop("WAYLAND_DISPLAY", None)
    env.update(LIBGL_ALWAYS_SOFTWARE="1", WINIT_X11_SCALE_FACTOR="1")
    settings = run / "config/settings.json"
    settings.write_text(json.dumps(dict(json.loads(settings.read_text()), WinW=1440, WinH=900, WinMax=False)))
    command = [editor, "--mcp"]
    if project is not None:
        command.extend(["--open", project])
    with (run / "wire.jsonl").open("w", encoding="utf-8") as wire, (run / "editor.log").open("wb") as stderr:
        proc = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr, env=env, bufsize=0)
        try:
            os.set_blocking(proc.stdin.fileno(), False)
            os.set_blocking(proc.stdout.fileno(), False)
            peer = PEER.Mcp(proc, wire)
            peer.rpc("initialize", {})
            yield peer
        finally:
            PEER.HARNESS.stop_owned(proc)


def verify(editor, model, run):
    clip = POSES["clip"](run, "ParamAngleX", 30)
    report = dict(status="FAIL", editor=PEER.digest(editor), model=PEER.digest(model), clip=PEER.digest(clip))
    try:
        with editor_session(editor, run, clip) as peer:
            check(peer, model, run, report)
            assert report["clip"] == PEER.digest(clip) and report["model"] == PEER.digest(model)
            report["status"] = "PASS"
    finally:
        (run / "result.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print("PASS. Changed pixels", report["changedPixels"], "clock", report["clock"], "paused", report["paused"])


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("model", type=Path, help="Local CC0 Arch-chan model3.json with its referenced files")
    p.add_argument("--editor", type=Path, default=ROOT / "out/rust/debug/soul2d-editor")
    p.add_argument("--output", type=Path, help="New directory for the clip, screenshots, MCP transcript and report")
    args = p.parse_args()
    if args.output:
        args.output.mkdir(mode=0o700, parents=True)
        verify(args.editor.resolve(), args.model.resolve(), args.output.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="soul2d-model3-") as directory:
            verify(args.editor.resolve(), args.model.resolve(), Path(directory))
